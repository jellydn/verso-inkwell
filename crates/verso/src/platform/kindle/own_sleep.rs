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
//! tries again. A `down` that works settles once more before the suspend,
//! so a press made while it ran (up to seconds) wakes the book instead of
//! being lost.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::platform::Event;
use crate::platform::eink::input::SystemKey;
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

    /// A power button change on the device at `device`.
    pub fn key(&mut self, device: &str, key: SystemKey, now: Instant, queue: &mut VecDeque<Event>) {
        let SystemKey::Power(down) = key else { return };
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
                    self.wifi_up();
                    self.light_on();
                    log::info!("waking up");
                    queue.push_back(Event::Wake);
                    // Presses queued while `wlan down` ran arrive together: a
                    // second one would send Sleep after this Wake, and
                    // `resume` clears the queue, so the machine would wait for
                    // a sleep screen that never comes.
                    self.ignore_keys_until = Some(now + AFTER_RESUME);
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
                Action::Suspend if !self.wifi_down => {
                    if wlan("down") {
                        // `wlan down` takes up to seconds, with no key read: a
                        // press then would wait past the suspend and fall in
                        // AFTER_RESUME, so the wake takes two. Settle once more,
                        // reading keys, and suspend after that.
                        self.wifi_down = true;
                        self.sleeper.prepared(true, Instant::now());
                        None
                    } else {
                        log::info!("suspend skipped: Wi-Fi did not go down");
                        wlan("up"); // whatever part of it stopped
                        self.sleeper.suspended(Err(()), Instant::now())
                    }
                }
                Action::Suspend => {
                    log::info!("suspending");
                    // SAFETY: sync(2) takes no arguments and can't fail.
                    unsafe { libc::sync() };
                    match std::fs::write("/sys/power/state", "mem") {
                        Ok(()) => {
                            let now = Instant::now();
                            log::info!("resumed");
                            self.wifi_up();
                            self.ignore_keys_until = Some(now + AFTER_RESUME);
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

    fn wifi_up(&mut self) {
        if std::mem::take(&mut self.wifi_down) {
            wlan("up");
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
        self.wifi_up();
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
