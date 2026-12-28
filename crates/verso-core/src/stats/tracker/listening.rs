//! Times audio as it plays, into sittings of its own.
//!
//! The player calls `play` when audio starts and again while it plays: every
//! few seconds, or far apart when the app is hidden and the device sleeps.
//! It calls `pause` when audio stops and `stop` at a barrier (close, quit),
//! then writes what `take` hands out as a reader does. Time is wall clock
//! time, not book time: 10 minutes at 2x speed are 10 minutes.
//!
//! Moments come from `Moment::with_sleep`, as audio plays on while the device
//! sleeps. A long silence between calls may also be a stuck player, so the time
//! counted never exceeds what the audio's place moved by (`heard`).
//!
//! Sittings merge, split at midnight and are dropped when short as reading's
//! are (`ReadingTracker`), but hold only `listening_secs`.

use super::{Moment, ReadingTracker};
use crate::stats::{SESSION_MERGE_GAP, Sitting, Totals, Zone};
use std::time::{Duration, Instant};

/// The most one call adds when nothing says how far the audio moved.
pub const MAX_TICK: Duration = Duration::from_secs(60);

/// How far the place may lag behind the clock: players tell it a little late
/// or early. A stuck player gets this much once, not at every call.
const SLACK: Duration = Duration::from_secs(5);

/// A span is added in pieces this long: `ReadingTracker::add` splits at one
/// midnight only.
const PIECE: Duration = Duration::from_secs(12 * 60 * 60);

/// Set in every listening sitting's key, so a book's writer never takes one
/// for a `ReadingTracker`'s of the same number.
const KEY: u64 = 1 << 63;

#[derive(Default)]
pub struct ListeningTracker {
    /// Holds the sittings; its page timing is unused.
    sittings: ReadingTracker,
    /// Up to when playing audio has been counted; None while it isn't.
    since: Option<Moment>,
    /// Heard by the place but not by the clock yet, at most `SLACK`.
    spare: Duration,
}

impl ListeningTracker {
    pub fn with_zone(zone: Zone) -> Self {
        Self { sittings: ReadingTracker::with_zone(zone), ..Self::default() }
    }

    /// Audio is playing at `at`. `heard` is how long the audio between the last
    /// call's place and this one takes at its speed; None when that can't be
    /// told, as after a jump.
    pub fn play(&mut self, at: Moment, heard: Option<Duration>) {
        self.sittings.last_checkpoint.get_or_insert(at.mono);
        self.count_to(at, heard);
        self.since = Some(at);
    }

    /// The audio stopped; `heard` as for `play`.
    pub fn pause(&mut self, at: Moment, heard: Option<Duration>) {
        self.count_to(at, heard);
        self.since = None;
    }

    /// Close or quit: the sitting ends.
    pub fn stop(&mut self, at: Moment) {
        self.pause(at, None);
        self.sittings.end_sitting();
    }

    /// As `ReadingTracker::checkpoint_due`.
    pub fn checkpoint_due(&self, now: Instant) -> bool {
        self.sittings.checkpoint_due(now)
    }

    /// The sittings to write: those ended, and the open one when it grew.
    pub fn take(&mut self, now: Instant) -> Vec<Sitting> {
        let sittings = self.sittings.take(now).into_iter();
        sittings
            // A sliver before midnight can hold no whole second.
            .filter(|s| s.totals.secs > 0)
            .map(|s| Sitting {
                key: s.key | KEY,
                totals: Totals { listening_secs: s.totals.secs, ..Default::default() },
                ..s
            })
            .collect()
    }

    fn count_to(&mut self, to: Moment, heard: Option<Duration>) {
        let Some(mut from) = self.since else {
            self.spare = SLACK;
            return;
        };
        let elapsed = to.mono.saturating_duration_since(from.mono);
        let mut left = match heard {
            Some(heard) => {
                let heard = self.spare.saturating_add(heard);
                let took = elapsed.min(heard);
                self.spare = (heard - took).min(SLACK);
                took
            }
            None => {
                self.spare = SLACK;
                elapsed.min(MAX_TICK)
            }
        };
        if left.is_zero() {
            return;
        }
        // The wall clock may be set forward, so it too says whether this goes
        // on from the open sitting.
        let gap = SESSION_MERGE_GAP.as_secs();
        if self.sittings.open.as_ref().is_some_and(|open| from.unix.saturating_sub(open.end) > gap) {
            self.sittings.end_sitting();
        }
        while !left.is_zero() {
            let took = left.min(PIECE);
            // It ends when the listening did, not at a later call: silence
            // after it is a pause.
            let unix = to.unix.min(from.unix + took.as_secs()).max(from.unix);
            let end = Moment { mono: from.mono + took, unix };
            self.sittings.add(from, end, took);
            from = end;
            left -= took;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::{CHECKPOINT, Day};

    /// A moment `mono` and `wall` seconds after the two clocks' starts.
    fn at(start: (Instant, u64), mono: u64, wall: u64) -> Moment {
        Moment { mono: start.0 + Duration::from_secs(mono), unix: start.1 + wall }
    }
    fn secs(secs: u64) -> Option<Duration> {
        Some(Duration::from_secs(secs))
    }
    /// Plays from `from` to `to` on both clocks, with a tick every 10 s.
    fn play(t: &mut ListeningTracker, start: (Instant, u64), from: u64, to: u64) {
        for at_secs in (from..to).step_by(10) {
            t.play(at(start, at_secs, at_secs), secs(10));
        }
        t.pause(at(start, to, to), secs(10));
    }
    /// Stops and takes every sitting: day, start, end and seconds listened.
    fn spans(t: &mut ListeningTracker, start: (Instant, u64)) -> Vec<(String, u64, u64, u64)> {
        t.stop(at(start, 1_000_000, 1_000_000));
        t.take(start.0)
            .iter()
            .map(|s| {
                let d = s.dated.unwrap();
                assert!(s.key >= KEY && s.totals.secs == 0 && s.totals.pages == 0);
                (d.day.to_string(), d.start - start.1, d.end - start.1, s.totals.listening_secs)
            })
            .collect()
    }
    fn tracker() -> ListeningTracker {
        ListeningTracker::with_zone(|_| Some(0))
    }
    fn start(day: &str, secs: u64) -> (Instant, u64) {
        (Instant::now(), Day::parse(day).unwrap().start(0) + secs)
    }

    #[test]
    fn short_pauses_continue_a_sitting_and_long_ones_on_either_clock_end_it() {
        let start = start("2026-11-23", 36_000);
        let mut t = tracker();
        play(&mut t, start, 0, 60);
        play(&mut t, start, 360, 400); // five minutes later: the same sitting
        play(&mut t, start, 701, 720); // longer: another
        // The wall clock was set an hour forward.
        t.play(at(start, 730, 4330), None);
        t.pause(at(start, 750, 4350), secs(20));
        let day = "2026-11-23".to_string();
        assert_eq!(
            spans(&mut t, start),
            [(day.clone(), 0, 400, 100), (day.clone(), 701, 720, 19), (day, 4330, 4350, 20)]
        );
    }

    #[test]
    fn a_long_silence_counts_as_far_as_the_audio_moved() {
        let start = start("2026-11-23", 36_000);
        let day = "2026-11-23".to_string();
        for (heard, counted) in [
            (secs(7200), 7200), // the device slept, the audio played on
            (secs(9000), 7200), // silence was skipped: never more than the time that passed
            (secs(1800), 1805), // it got stuck after half an hour
            (None, 60),         // nobody knows
        ] {
            let mut t = tracker();
            t.play(at(start, 0, 0), None);
            t.play(at(start, 7200, 7200), heard);
            t.pause(at(start, 7220, 7220), secs(20));
            let expected = match counted {
                7200 => vec![(day.clone(), 0, 7220, 7220)],
                _ => vec![(day.clone(), 0, counted, counted), (day.clone(), 7200, 7220, 20)],
            };
            assert_eq!(spans(&mut t, start), expected, "{heard:?}");
        }
    }

    #[test]
    fn a_stuck_player_that_keeps_calling_counts_no_hours() {
        let start = start("2026-11-23", 36_000);
        let mut t = tracker();
        play(&mut t, start, 0, 60);
        for at_secs in (60..=10_800).step_by(30) {
            t.play(at(start, at_secs, at_secs), secs(0));
        }
        assert_eq!(spans(&mut t, start)[0], ("2026-11-23".into(), 0, 65, 65));
    }

    #[test]
    fn a_place_told_early_or_late_loses_no_time() {
        let start = start("2026-11-23", 36_000);
        let mut t = tracker();
        t.play(at(start, 0, 0), None);
        // Three seconds behind, then ahead, by turns.
        for (i, heard) in [27, 33, 27, 33, 27, 33].into_iter().enumerate() {
            let now = 30 * (i as u64 + 1);
            t.play(at(start, now, now), secs(heard));
        }
        t.pause(at(start, 180, 180), secs(0));
        assert_eq!(spans(&mut t, start), [("2026-11-23".into(), 0, 180, 180)]);
    }

    #[test]
    fn playing_over_midnights_splits_the_time() {
        let start = start("2026-11-23", 86_400 - 30);
        let mut t = tracker();
        play(&mut t, start, 0, 75);
        assert_eq!(spans(&mut t, start), [("2026-11-23".into(), 0, 30, 30), ("2026-11-24".into(), 30, 75, 45)]);
        // Over two of them, told of in one call.
        let mut t = tracker();
        t.play(at(start, 0, 0), None);
        t.pause(at(start, 90_000, 90_000), secs(90_000));
        assert_eq!(
            spans(&mut t, start),
            [
                ("2026-11-23".into(), 0, 30, 30),
                ("2026-11-24".into(), 30, 86_430, 86_400),
                ("2026-11-25".into(), 86_430, 90_000, 3_570),
            ]
        );
    }

    #[test]
    fn a_checkpoint_is_due_after_one_call_held_back_by_sleep() {
        let start = start("2026-11-23", 36_000);
        let mut t = tracker();
        t.play(at(start, 0, 0), None);
        let late = CHECKPOINT.as_secs();
        t.play(at(start, late, late), secs(late));
        let now = at(start, late, late).mono;
        assert!(t.checkpoint_due(now));
        assert_eq!(t.take(now)[0].totals.listening_secs, late);
        assert!(!t.checkpoint_due(now));
    }
}
