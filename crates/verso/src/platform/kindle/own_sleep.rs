//! Sleep on a Kindle without powerd: under a replacement home screen such
//! as Inkwell no Amazon userspace runs, so Verso runs the Kobo's sleep
//! machine (`kobo_sleep.rs`) with the Kindle's power button devices
//! (`input::open_power_keys`), the idle timeout from Settings → Display
//! (15 minutes by default, as Inkwell's apps) and a `mem` suspend, as
//! Inkwell's own apps do.
//!
//! Differences from the Kobo: no `state-extended` (the PW4 has none), no
//! power-off (the home screen owns it; a 2 s hold suspends instead), and
//! every resume wakes, since the press that woke the Kindle may be gone with
//! the suspend; presses in the second after a resume are dropped, so that
//! press can't put it straight back to sleep. The PW4 reports one press on
//! two devices (`OnePress`). The light goes off before the first suspend
//! of a sleep and back at the wake, written to sysfs
//! (`kindle_profiles::Backlight`).
//!
//! Wi-Fi goes down for each suspend and comes back after it, through the
//! home screen's own `wlan` script when it has one (Inkwell's
//! `/usr/local/bin/wlan`). The PW4's Broadcom driver does not survive a
//! suspend while loaded, and only a reboot frees it; `wlan` unloads and
//! reloads it, and restarts wpa_supplicant and udhcpc. Wi-Fi comes back
//! after a resume, after a refused suspend (EBUSY: a press during it, or the
//! USB cable in), at the wake, or when Verso exits. Each retry takes it down
//! again: kept down across a refused suspend, later `wlan` calls all failed
//! on a PW4 (#17), so the driver is cycled every retry instead. `up`
//! returns at once and finishes in the background. A `down` that fails
//! skips the suspend, as Inkwell's own sleep does, and the sleep machine
//! tries again. `down` takes up to seconds, so it runs on its own thread
//! (`WlanDown`) while the main loop keeps reading the power button: a press
//! then wakes at once, and the suspend waits, a settle at a time, until
//! `down` is done. A wake or an exit before that has the thread run `up`
//! after its `down`, so two `wlan` calls never overlap (it takes a lock).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::platform::Event;
use crate::platform::kindle_profiles::Backlight;
use crate::platform::kobo_sleep::{Action, OnePress, Sleeper, Timeouts};

/// Inkwell's idle sleep, until the setting arrives (`set_idle`).
const IDLE: Duration = Duration::from_secs(15 * 60);
/// Presses this soon after a resume or a wake are the one that woke the
/// Kindle, or presses queued behind it.
const AFTER_RESUME: Duration = Duration::from_secs(1);
/// The home screen's Wi-Fi script: `wlan down` before a suspend, `wlan up`
/// after it. Inkwell's does nothing on a PW3.
const WLAN: &str = "/usr/local/bin/wlan";

pub struct OwnSleep {
    sleeper: Sleeper,
    presses: OnePress,
    backlight: Option<Backlight>,
    /// The light's value before the sleep turned it off.
    light: Option<u16>,
    /// `prepare_sleep` ran: the sleep screen is on the panel.
    sleep_screen: bool,
    /// `awake::postponed` when last seen.
    postponed: u32,
    ignore_keys_until: Option<Instant>,
    /// `wlan down` ran and its `up` is still to come.
    wifi_down: bool,
    /// A `wlan up` failed: tried again at the wake and when Verso exits.
    wifi_up_failed: bool,
    /// `wlan down` running before a suspend.
    wlan_down: Option<WlanDown>,
}

impl OwnSleep {
    pub fn new(backlight: Option<Backlight>, now: Instant) -> Self {
        Self {
            sleeper: Sleeper::new(Timeouts { sleep: Some(IDLE), power_off: None }, false, now),
            presses: OnePress::default(),
            backlight,
            light: None,
            sleep_screen: false,
            postponed: crate::platform::awake::postponed(),
            ignore_keys_until: None,
            wifi_down: false,
            wifi_up_failed: false,
            wlan_down: None,
        }
    }

    /// Settings → Display → Sleep after.
    pub fn set_idle(&mut self, after: Duration) {
        if self.sleeper.timeouts().sleep != Some(after) {
            log::info!("sleep after {} min without input", after.as_secs() / 60);
            self.sleeper.set_sleep(Some(after));
        }
    }

    pub fn describe(&self) -> String {
        format!("Verso's own (no powerd), {:?}", self.sleeper.timeouts())
    }

    pub fn sleep_screen_shown(&mut self) {
        self.sleep_screen = true;
    }

    /// The drawer's Sleep tile.
    pub fn request(&mut self, queue: &mut VecDeque<Event>) {
        let action = self.sleeper.sleep_tile();
        self.act(action, queue);
    }

    /// A touch or a page key: the idle timer starts over.
    pub fn activity(&mut self, now: Instant) {
        self.sleeper.activity(now);
    }

    /// A power button change (`down`) on the device at `device`.
    pub fn power(&mut self, device: &str, down: bool, now: Instant, queue: &mut VecDeque<Event>) {
        if self.ignore_keys_until.is_some_and(|until| now < until) || !self.presses.accept(device, down, now) {
            return;
        }
        let action = self.sleeper.power(down, now);
        self.act(action, queue);
    }

    /// Does what is due (the sleep screen is up, the idle timer, a hold, a
    /// settle) and says when to look again.
    pub fn run(&mut self, now: Instant, queue: &mut VecDeque<Event>) -> Option<Instant> {
        if std::mem::take(&mut self.sleep_screen) && self.sleeper.drawing() {
            let action = self.sleeper.screen_shown();
            self.act(action, queue);
        }
        let kept_awake = crate::platform::awake::kept_awake().unwrap_or(false);
        let postponed = crate::platform::awake::postponed();
        if std::mem::replace(&mut self.postponed, postponed) != postponed {
            self.sleeper.activity(now);
        }
        if self.sleeper.deadline(kept_awake).is_some_and(|due| now >= due) {
            let action = self.sleeper.tick(now, kept_awake);
            self.act(action, queue);
        }
        self.sleeper.deadline(kept_awake)
    }

    fn act(&mut self, mut action: Option<Action>, queue: &mut VecDeque<Event>) {
        while let Some(a) = action.take() {
            log::debug!("sleep: {a:?} in {:?}", self.sleeper.state());
            let now = Instant::now();
            action = match a {
                Action::Sleep => {
                    log::info!("going to sleep");
                    queue.push_back(Event::Sleep);
                    None
                }
                Action::Wake => {
                    self.stop_wlan_down();
                    self.wifi_up();
                    self.light_on();
                    log::info!("waking up");
                    queue.push_back(Event::Wake);
                    // Presses queued while `wlan down` ran arrive together: a
                    // second one would send Sleep after this Wake, and
                    // `resume` clears the queue, so the machine would wait for
                    // a sleep screen that never comes.
                    self.ignore_keys(now);
                    None
                }
                // The light goes off as soon as the sleep screen is up, as
                // on the Kobo, not only at the first suspend.
                Action::Darken => {
                    self.light_off();
                    self.sleeper.darkened(now)
                }
                Action::Prepare { .. } => {
                    self.sleeper.prepared(true, now);
                    None
                }
                Action::Suspend if !self.wifi_down => match self.wlan_down.as_ref().map(WlanDown::result) {
                    // Started, or still running: settle again, reading keys.
                    None | Some(None) => {
                        self.wlan_down.get_or_insert_with(WlanDown::start);
                        self.sleeper.prepared(true, now);
                        None
                    }
                    Some(Some(ok)) => {
                        if let Some(down) = self.wlan_down.take() {
                            down.join();
                        }
                        if ok {
                            self.wifi_down = true;
                            Some(Action::Suspend)
                        } else {
                            log::info!("suspend skipped: Wi-Fi did not go down");
                            wlan("up"); // whatever part of it stopped
                            self.sleeper.suspended(Err(()), now)
                        }
                    }
                },
                Action::Suspend => {
                    log::info!("suspending");
                    // SAFETY: sync(2) takes no arguments and can't fail.
                    unsafe { libc::sync() };
                    match std::fs::write("/sys/power/state", "mem") {
                        Ok(()) => {
                            let now = Instant::now();
                            log::info!("resumed");
                            self.wifi_up();
                            self.ignore_keys(now);
                            self.sleeper.woke(now)
                        }
                        // A busy driver, a press during the suspend or the USB
                        // cable in: stays on the sleep screen and tries again,
                        // with Wi-Fi back up meanwhile (#17).
                        Err(e) => {
                            log::info!("suspend refused: {e}");
                            self.wifi_up();
                            self.sleeper.suspended(Err(()), Instant::now())
                        }
                    }
                }
                // Only on MediaTek, which a Kindle running this isn't.
                Action::ReadPlugged => self.sleeper.plugged(false, now),
                Action::PowerOff => {
                    log::info!("no power-off without powerd; suspending instead");
                    // A long hold skips Darken, so the suspend comes without it.
                    self.light_off();
                    self.sleeper.power_off_unavailable(now)
                }
            };
        }
    }

    /// The press filter starts over too: a release dropped in the window
    /// would leave its device marked as a duplicate, and the next press
    /// from it would lose its release and read as a hold.
    fn ignore_keys(&mut self, now: Instant) {
        self.ignore_keys_until = Some(now + AFTER_RESUME);
        self.presses = OnePress::default();
    }

    /// A `wlan down` still running brings Wi-Fi back itself when it ends;
    /// one that ended left it down (or partly), for `wifi_up` to undo.
    /// Dropping the result lets a running thread finish on its own.
    fn stop_wlan_down(&mut self) -> Option<WlanDown> {
        let down = self.wlan_down.take()?;
        if down.stop() {
            self.wifi_down = true;
        }
        Some(down)
    }

    /// `wifi_down` clears even when `up` fails, so the next suspend takes
    /// Wi-Fi down again before the driver could be suspended loaded.
    fn wifi_up(&mut self) {
        let due = std::mem::take(&mut self.wifi_down) | std::mem::take(&mut self.wifi_up_failed);
        if due && !wlan("up") {
            self.wifi_up_failed = true;
        }
    }

    fn light_off(&mut self) {
        // Already off: reading it again would save 0 for the wake.
        if self.light.is_some() {
            return;
        }
        let Some(b) = self.backlight else { return };
        self.light = std::fs::read_to_string(b.path).ok().and_then(|v| v.trim().parse().ok());
        if let Err(e) = std::fs::write(b.path, "0") {
            log::warn!("turning the light off: {e}");
        }
    }

    fn light_on(&mut self) {
        let (Some(b), Some(value)) = (self.backlight, self.light.take()) else { return };
        if let Err(e) = std::fs::write(b.path, value.to_string()) {
            log::warn!("turning the light back on: {e}");
        }
    }
}

impl Drop for OwnSleep {
    /// Verso exiting from the sleep screen leaves Wi-Fi as it found it.
    fn drop(&mut self) {
        // Waits for a running `down` and its `up`, which the exit would end.
        if let Some(down) = self.stop_wlan_down() {
            down.join();
        }
        self.wifi_up();
    }
}

/// `wlan down` on its own thread. `stop` before it ends has the thread run
/// `up` right after, so the two never overlap.
struct WlanDown {
    state: Arc<Mutex<DownState>>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct DownState {
    /// Whether `down` worked, once it ended.
    done: Option<bool>,
    stopped: bool,
}

impl WlanDown {
    fn start() -> Self {
        let state = Arc::new(Mutex::new(DownState::default()));
        let shared = Arc::clone(&state);
        let thread = std::thread::Builder::new()
            .name("verso-wlan-down".into())
            .spawn(move || {
                let ok = wlan("down");
                let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                if s.stopped {
                    log::info!("wlan down ended after the wake; Wi-Fi comes back");
                    wlan("up");
                } else {
                    s.done = Some(ok);
                }
            })
            .expect("spawning verso-wlan-down");
        Self { state, thread }
    }

    /// `Some(worked)` once `down` ended.
    fn result(&self) -> Option<bool> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).done
    }

    /// True when `down` already ended, so Wi-Fi needs an `up` from the
    /// caller; false when the thread runs it.
    fn stop(&self) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.stopped = true;
        s.done.is_some()
    }

    fn join(self) {
        let _ = self.thread.join();
    }
}

/// Runs the home screen's `wlan` with `arg`. True when it worked, or when
/// there is no such script, so a host without one suspends as before.
fn wlan(arg: &str) -> bool {
    if !std::path::Path::new(WLAN).exists() {
        return true;
    }
    match std::process::Command::new(WLAN)
        .arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        Ok(status) if status.success() => true,
        Ok(status) => {
            log::warn!("wlan {arg}: {status}");
            false
        }
        Err(e) => {
            log::warn!("wlan {arg}: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PW4 reports each press on both devices.
    fn press(own: &mut OwnSleep, queue: &mut VecDeque<Event>, now: Instant) {
        for (device, down) in [("snvs", true), ("bd71827", true), ("snvs", false), ("bd71827", false)] {
            own.power(device, down, now, queue);
        }
    }

    #[test]
    fn presses_queued_behind_the_waking_one_are_dropped_and_the_next_sleeps() {
        let mut own = OwnSleep::new(None, Instant::now());
        let mut queue = VecDeque::new();
        press(&mut own, &mut queue, Instant::now());
        assert_eq!(queue.drain(..).collect::<Vec<_>>(), [Event::Sleep]);
        // Two presses made while `wlan down` blocked the loop, read together.
        let batch = Instant::now();
        press(&mut own, &mut queue, batch);
        press(&mut own, &mut queue, batch);
        assert_eq!(queue.drain(..).collect::<Vec<_>>(), [Event::Wake]);
        // One press after the window puts it to sleep, from either device.
        let later = Instant::now() + AFTER_RESUME + Duration::from_millis(10);
        for (device, down) in [("bd71827", true), ("snvs", true), ("bd71827", false), ("snvs", false)] {
            own.power(device, down, later, &mut queue);
        }
        assert_eq!(queue.drain(..).collect::<Vec<_>>(), [Event::Sleep]);
    }
}
