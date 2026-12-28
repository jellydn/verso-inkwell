//! The place its ebook is at, offered in this audiobook (`crate::handoff`).

use std::sync::Arc;

use verso_core::audio::handoff::{AudioOutline, Handoff};
use verso_core::library::audio::BookChapter;
use verso_core::store::audio::Track;

use super::open::Job;
use super::{AudioEvent, AudioHandoff, AudioPoint, AudioTrack, Phase, Session};
use crate::handoff::{Ask, Chapters, Found, LazySpot, Step};

/// The least a chapter's match can tell apart: a minute, or in a short book
/// a hundredth.
const STEP_MS: u64 = 60_000;
const MAX_STEP: u64 = 100;

/// `lengths` are the tracks', from the player where the files say none.
fn with_outline<T>(
    tracks: &[AudioTrack],
    lengths: &[u64],
    chapters: &Chapters<BookChapter>,
    f: impl FnOnce(&AudioOutline<'_>) -> T,
) -> T {
    let named = tracks.iter().zip(lengths).map(|(track, &duration_ms)| Track { name: &track.name, duration_ms });
    f(&AudioOutline::new(&named.collect::<Vec<_>>(), &chapters.list, chapters.names()))
}

impl Session {
    /// Where the audio is, as the ebook can look for it. None in a book never
    /// played.
    pub(super) fn spot(&self) -> Option<LazySpot> {
        if self.phase != Phase::Open || !self.started {
            return None;
        }
        let (tracks, lengths, chapters) = (self.tracks.clone(), self.lengths.clone(), self.chapters.clone());
        let (track, ms) = self.here;
        Some(Arc::new(move || with_outline(&tracks, &lengths, &chapters, |outline| outline.spot(track, ms))))
    }

    pub(super) fn request_handoff(&mut self, request_id: u64, ask: Ask) {
        let replaced = self.handoff.ask(request_id, ask);
        self.no_handoff(replaced);
        self.step_handoff();
    }

    /// Takes the request under way as far as it goes now.
    pub(super) fn step_handoff(&mut self) {
        if self.phase == Phase::Ended {
            let left = self.handoff.end();
            return self.no_handoff(left);
        }
        if !self.chapters_read {
            return;
        }
        match self.handoff.step() {
            Some(Step::Look(request_id, ask)) => {
                let job = Job::Handoff { request_id, ask, used: self.last_used, chapters: self.chapters.clone() };
                if self.jobs.as_ref().is_none_or(|jobs| jobs.send(job).is_err()) {
                    self.handoff_found(request_id, None);
                }
            }
            Some(Step::Decide(request_id, found)) => {
                let offer = self.offer(&found);
                self.events.push(AudioEvent::Handoff { request_id, offer });
            }
            None => {}
        }
    }

    pub(super) fn handoff_found(&mut self, request_id: u64, found: Option<Found>) {
        let without = self.handoff.found(request_id, found);
        self.no_handoff(without);
    }

    fn no_handoff(&mut self, request: Option<u64>) {
        self.events.extend(request.map(|request_id| AudioEvent::Handoff { request_id, offer: None }));
    }

    fn offer(&self, found: &Found) -> Option<AudioHandoff> {
        with_outline(&self.tracks, &self.lengths, &self.chapters, |outline| {
            let here = outline.spot(self.here.0, self.here.1);
            let Handoff { place, matched, chapter, progress } = outline.find(&found.spot)?;
            // At the beginning by default, a book never played is in no chapter.
            let same = self.started && outline.find(&here).is_some_and(|now| now.chapter == chapter);
            let total = self.lengths.iter().fold(0u64, |sum, &ms| sum.saturating_add(ms));
            let step = (STEP_MS * 10_000).checked_div(total).unwrap_or(MAX_STEP).min(MAX_STEP) as u32;
            found.is_worth(matched, here.progress(), progress, step, same).then(|| AudioHandoff {
                from: found.from.clone(),
                matched: matched.into(),
                chapter: chapter.map(|(_, name)| name).unwrap_or_default(),
                progress,
                at: AudioPoint { track: place.track_index, position_ms: place.position_ms },
            })
        })
    }
}
