//! A readaloud's narration. The book opens and draws its pages without it:
//! `NarrationAvailable` says at once that there is some, while the session's
//! own thread reads the timeline (`Job::Timeline`). The clips and the pages'
//! sentences come when Kotlin requests them (`attach_narration`) for playback
//! or double-tap to play, or when the reader goes to what was heard last.
//! Pages drawn before that get their sentences by `Command::PageCues`,
//! without being drawn again; later ones carry them.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use verso_core::audio::smil::SmilTimeline;
use verso_core::document::readaloud::ReadaloudCueGeometry;
use verso_core::document::thread::{Command, Page};
use verso_core::geom::Rect;
use verso_core::library::Book;
use verso_core::store::Store;
use verso_core::store::audio::{AudioPlace, AudioState, ReadaloudMode, Track};

use super::open::Job;
use super::selection::evened;
use super::types::{CueEnds, CueGeometry, CueLine, ReaderCue, ReaderEvent};
use super::{Phase, Session};

#[derive(Default)]
pub(super) struct Narration {
    /// The book narrates its text, as far as is known: false again once its
    /// timeline can't be read.
    pub(super) available: bool,
    /// Read, whether wanted or not.
    pub(super) timeline: Option<Arc<SmilTimeline>>,
    wanted: bool,
    /// Heard last, as saved when the book opened.
    heard: Option<AudioPlace>,
    /// That was after the last page read.
    listened: bool,
    /// The reader is on its way to that place. The page the book opened on isn't
    /// read until another one shows: saved, it would undo the place.
    pub(super) awaiting_heard: bool,
}

impl Narration {
    /// The timeline the book thread has, or gets with the next `Open`.
    pub(super) fn attached(&self) -> Option<&Arc<SmilTimeline>> {
        self.timeline.as_ref().filter(|_| self.wanted)
    }
}

/// Reads the timeline, on the session's own thread. None when it can't be
/// read, or the session ended (`stop`).
pub(super) fn load(store: &Store, book: &Book, stop: &AtomicBool) -> Option<Arc<SmilTimeline>> {
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    match SmilTimeline::load(&store.paths().cache, book, stop) {
        Ok(timeline) => Some(Arc::new(timeline)),
        Err(error) => {
            log::warn!("reading without narration: {error:#}");
            None
        }
    }
}

/// The sentences for Kotlin, the edges of each one's lines evened within
/// `tolerance`.
pub(super) fn shapes(cue_rects: &[ReadaloudCueGeometry], tolerance: i32) -> Vec<CueGeometry> {
    let line = |l: &verso_core::document::TextLine| CueLine {
        baseline: l.baseline,
        x_height: l.x_height,
        underline: l.underline,
    };
    let shape = |shape: &ReadaloudCueGeometry| CueGeometry {
        cues: shape.cues.iter().map(|&i| i as u32).collect(),
        rects: evened(&shape.rects, tolerance),
        lines: shape.lines.iter().map(|l| l.as_ref().map(line)).collect(),
        ends: shape.rects.iter().map(|rect| ends(rect, cue_rects)).collect(),
        from: shape.from,
        to: shape.to,
    };
    cue_rects.iter().map(shape).collect()
}

/// Which sides of `rect` are free of narrated text on the same line. An
/// element around it, such as its paragraph, isn't beside it.
fn ends(rect: &Rect, cue_rects: &[ReadaloudCueGeometry]) -> CueEnds {
    let (middle, near) = (rect.center(), rect.h);
    let mut ends = CueEnds { left: true, right: true };
    for other in cue_rects.iter().flat_map(|shape| &shape.rects) {
        if other.y > middle.y || other.bottom() <= middle.y {
            continue;
        }
        // Farther away is another column.
        if other.x < rect.x && other.right() < middle.x && rect.x - other.right() < near {
            ends.left = false;
        }
        if other.right() > rect.right() && other.x > middle.x && other.x - rect.right() < near {
            ends.right = false;
        }
    }
    ends
}

impl Session {
    /// The book is on its way to the book thread: says whether it is narrated,
    /// and has its timeline read.
    pub(super) fn open_narration(&mut self, audio: Option<AudioState>) {
        if !self.book.metadata.has_readaloud {
            return;
        }
        let listened = audio.as_ref().is_some_and(|a| a.last_mode == Some(ReadaloudMode::Listen));
        let heard = audio.and_then(|a| a.place);
        // The reader goes to what was heard last, player or not.
        let wanted = listened && heard.is_some();
        // A passage chosen to open, or the beginning to read again, is read as any page.
        let awaiting_heard = wanted && !self.sync.chosen;
        self.narration = Narration { available: true, timeline: None, wanted, heard, listened, awaiting_heard };
        self.events.push(ReaderEvent::NarrationAvailable { listened });
        // A dead thread says so itself.
        let _ = self.jobs.send(Job::Timeline(Box::new(self.book.clone())));
    }

    pub(super) fn timeline_read(&mut self, timeline: Option<Arc<SmilTimeline>>) {
        // Closed meanwhile.
        if self.phase != Phase::Open {
            return;
        }
        if timeline.is_none() {
            self.narration = Narration::default();
            self.events.push(ReaderEvent::NarrationFailed);
            return;
        }
        self.narration.timeline = timeline;
        self.announce_narration();
    }

    pub(super) fn attach_narration(&mut self) -> bool {
        if self.phase != Phase::Open || !self.narration.available {
            return false;
        }
        if std::mem::replace(&mut self.narration.wanted, true) {
            // Another reader screen may have taken the first answer.
            self.request_bare_pages();
        } else {
            self.announce_narration();
        }
        true
    }

    /// Once the narration is both wanted and read: gives it to the book thread
    /// and Kotlin, with the sentences of the pages drawn without it.
    fn announce_narration(&mut self) {
        let Some(timeline) = self.narration.attached().cloned() else { return };
        let tracks: Vec<_> =
            timeline.tracks.iter().map(|t| Track { name: &t.path, duration_ms: t.duration_ms }).collect();
        let place = self
            .narration
            .heard
            .as_ref()
            .and_then(|place| place.find(&tracks))
            .map(|(track, position_ms)| crate::AudioPoint { track: track as u32, position_ms });
        // Nowhere to go: the page shown is read as any page.
        self.narration.awaiting_heard &= place.is_some();
        let cues = timeline
            .cues
            .iter()
            .map(|c| ReaderCue { track: c.track as u32, begin_ms: c.begin_ms, end_ms: c.end_ms })
            .collect();
        self.events.push(ReaderEvent::Narration { cues, place, listened: self.narration.listened });
        self.send(Command::AttachReadaloud { path: self.book.path.clone(), timeline });
        self.request_bare_pages();
    }

    /// `request_cues` for the pages kept, the one on the screen first.
    fn request_bare_pages(&self) {
        let (mut pages, beside): (Vec<_>, Vec<_>) =
            self.cache.pages().cloned().partition(|page| page.number == self.target.0);
        pages.extend(beside);
        pages.iter().for_each(|page| self.request_cues(page));
    }

    /// Asks for the sentences of a page drawn before the book thread had the
    /// timeline.
    pub(super) fn request_cues(&self, page: &Page) {
        if page.cue_rects.is_none() && self.narration.attached().is_some() {
            self.send(Command::PageCues { generation: page.generation, number: page.number });
        }
    }
}
