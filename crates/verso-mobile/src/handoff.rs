//! Carrying the place from a book to its companion (`library::companions`),
//! for the reader and the audio session alike.
//!
//! - **Asking.** The session of the book gone to is asked (`request_handoff`),
//!   and answers once it can: it needs its own chapters and place. Its worker
//!   finds the companion and reads its record (`Ask::look`), and the session
//!   finds the place in its own book and decides. Nothing moves by itself, and
//!   nothing is written here: a book's place stays with its one writer.
//! - **From where.** The companion's session, open or closed last in this run
//!   of the app, gives a `Spot` with its chapter ([`Places`]). Without one, or
//!   when its record was read or synced further since, the saved progress
//!   serves, by percentage alone.
//! - **Off the bridge thread.** What a place is found by grows with the chapters
//!   (up to 4,000). A session gives its [`LazySpot`] as shared data only, at its
//!   close too, companion or not; the worker that asks makes the `Spot`, and
//!   cuts the titles of its own book ([`Chapters`]) before the session decides.
//! - **When not.** No companion, no place in it, or one finished or at its
//!   end; a place too close to the one here to tell apart
//!   ([`Found::is_worth`]). Unless the reader is `switching` books, neither a
//!   place behind this one, nor any of a companion used before this book was:
//!   who read on here has answered.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use verso_core::audio::handoff::{ChapterNames, Matched, Spot};
use verso_core::document::TocEntry;
use verso_core::library::audio::BookChapter;
use verso_core::lock::MutexExt;
use verso_core::store::Store;

use crate::audio::AudioSession;
use crate::bridge;
use crate::reader::ReaderSession;

/// How the place was found in the other book.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum HandoffMatch {
    /// As far into the same chapter.
    Chapter,
    /// At the start of the same chapter.
    ChapterStart,
    /// The same share of the book: a page or a few minutes off.
    Progress,
}

impl From<Matched> for HandoffMatch {
    fn from(matched: Matched) -> Self {
        match matched {
            Matched::Chapter => Self::Chapter,
            Matched::ChapterStart => Self::ChapterStart,
            Matched::Progress => Self::Progress,
        }
    }
}

/// A book's chapters and, once something needed them, their cut names, which
/// its clones share.
#[derive(Clone)]
pub(crate) struct Chapters<T> {
    pub(crate) list: Arc<[T]>,
    names: Arc<OnceLock<ChapterNames>>,
}

impl<T> Chapters<T> {
    pub(crate) fn new(list: Arc<[T]>) -> Self {
        Self { list, names: Arc::default() }
    }
}

impl Chapters<TocEntry> {
    pub(crate) fn names(&self) -> &ChapterNames {
        self.names.get_or_init(|| ChapterNames::of_text(&self.list))
    }
}

impl Chapters<BookChapter> {
    pub(crate) fn names(&self) -> &ChapterNames {
        self.names.get_or_init(|| ChapterNames::of_audio(&self.list))
    }
}

/// Makes the `Spot` a session was at, on a worker: that is slow in a book of
/// many chapters.
pub(crate) type LazySpot = Arc<dyn Fn() -> Spot + Send + Sync>;

/// Where a book is, as its own session knows it.
#[derive(Clone)]
pub(crate) struct Known {
    book_id: String,
    spot: LazySpot,
    /// When its session ended (Unix seconds); None while it is open.
    left_at: Option<u64>,
}

/// The sessions open now, and where those closed last were. Every call but
/// `left_*` belongs to the bridge thread.
#[derive(Default)]
pub(crate) struct Places {
    reader: Mutex<Weak<ReaderSession>>,
    audio: Mutex<Weak<AudioSession>>,
    read: Mutex<Option<Known>>,
    heard: Mutex<Option<Known>>,
}

impl Places {
    pub(crate) fn reading(&self, session: &Arc<ReaderSession>) {
        *self.reader.lock_unpoisoned() = Arc::downgrade(session);
    }

    pub(crate) fn listening(&self, session: &Arc<AudioSession>) {
        *self.audio.lock_unpoisoned() = Arc::downgrade(session);
    }

    pub(crate) fn left_reading(&self, book_id: &str, spot: LazySpot, at: u64) {
        *self.read.lock_unpoisoned() = Some(Known { book_id: book_id.to_owned(), spot, left_at: Some(at) });
    }

    pub(crate) fn left_listening(&self, book_id: &str, spot: LazySpot, at: u64) {
        *self.heard.lock_unpoisoned() = Some(Known { book_id: book_id.to_owned(), spot, left_at: Some(at) });
    }

    /// Where ebooks are, for an audiobook. Locks the reader session.
    pub(crate) fn of_reader(&self) -> Vec<Known> {
        let open = self.reader.lock_unpoisoned().upgrade();
        let open = open.and_then(|s| Some(Known { spot: s.spot()?, book_id: s.book_id(), left_at: None }));
        open.into_iter().chain(self.read.lock_unpoisoned().clone()).collect()
    }

    /// Where audiobooks are, for an ebook. Locks the audio session.
    pub(crate) fn of_audio(&self) -> Vec<Known> {
        let open = self.audio.lock_unpoisoned().upgrade();
        let open = open.and_then(|s| Some(Known { spot: s.spot()?, book_id: s.book_id(), left_at: None }));
        open.into_iter().chain(self.heard.lock_unpoisoned().clone()).collect()
    }
}

/// A question for a session's worker.
pub(crate) struct Ask {
    pub(crate) switching: bool,
    pub(crate) known: Vec<Known>,
}

/// The companion's place.
pub(crate) struct Found {
    /// The companion.
    pub(crate) from: String,
    pub(crate) spot: Spot,
    switching: bool,
}

impl Ask {
    /// Reads files. `used` is when book `id` was last used before this open;
    /// `cut` cuts its chapters' names, for the session to find the place by.
    pub(crate) fn look(self, store: &Store, id: &str, used: u64, cut: impl FnOnce()) -> Option<Found> {
        let links = store.book_links().inspect_err(|e| log::warn!("no place to go on from: {e}")).ok()?;
        let from = links.of(id)?.partner(id).to_owned();
        let saved = store
            .book_state_to_edit(&from)
            .inspect_err(|e| log::warn!("no place to go on from in {from}: {e:#}"))
            .ok()?
            .unwrap_or_default();
        if (saved.finished && !saved.rereading) || (!self.switching && saved.last_opened <= used) {
            return None;
        }
        // A record without a place is of a book deleted and added again since.
        let current = |known: &Known| known.left_at.is_none_or(|left| saved.has_place() && saved.last_opened <= left);
        let known = self.known.into_iter().find(|known| known.book_id == from && current(known));
        let spot = match known {
            // A panic must not end the worker of the book asking.
            Some(known) => bridge::call("the companion's place", || Ok((known.spot)())).ok()?,
            None => saved.has_place().then(|| Spot::at_progress(saved.progress))?,
        };
        // Marked unfinished, a book may still be at its end.
        if spot.progress() >= 10_000 {
            return None;
        }
        cut();
        Some(Found { from, spot, switching: self.switching })
    }
}

/// The most two places found by percentage can differ and still be the same.
const SAME_BY_PROGRESS: u32 = 100;

impl Found {
    /// Whether going from `here` to `there` (0–10000 of this book) is worth
    /// offering. `step` is the least that a chapter's match can tell apart;
    /// `same_chapter` when both are in one.
    pub(crate) fn is_worth(&self, matched: Matched, here: u32, there: u32, step: u32, same_chapter: bool) -> bool {
        let least = match matched {
            Matched::Chapter => step,
            // Only the chapter is known, and it is this one.
            Matched::ChapterStart if same_chapter => return false,
            Matched::ChapterStart => step,
            Matched::Progress => SAME_BY_PROGRESS.max(step),
        };
        here.abs_diff(there) >= least.max(1) && (self.switching || there > here)
    }
}

/// A session's request, one at a time. Every id that goes in comes out once,
/// to be answered.
#[derive(Default)]
pub(crate) struct Request(Option<(u64, Stage)>);

enum Stage {
    /// Until the session has a place of its own.
    Asked(Ask),
    /// The worker has it.
    Looking,
    /// Until the book is laid out again.
    Found(Found),
}

/// What a request needs from its session next.
pub(crate) enum Step {
    /// Hand it to the worker.
    Look(u64, Ask),
    /// Answer it with an offer or without.
    Decide(u64, Found),
}

impl Request {
    /// Returns the request this one replaces.
    pub(crate) fn ask(&mut self, id: u64, ask: Ask) -> Option<u64> {
        self.0.replace((id, Stage::Asked(ask))).map(|(replaced, _)| replaced)
    }

    /// The session's answer to [`Step::Look`]. Returns the request when there
    /// is nothing to offer.
    pub(crate) fn found(&mut self, id: u64, found: Option<Found>) -> Option<u64> {
        let (_, stage) = self.0.as_mut().filter(|(asked, _)| *asked == id)?;
        match found {
            Some(found) => {
                *stage = Stage::Found(found);
                None
            }
            None => self.end(),
        }
    }

    /// Call it only while the session is ready.
    pub(crate) fn step(&mut self) -> Option<Step> {
        match self.0.take()? {
            (id, Stage::Asked(ask)) => {
                self.0 = Some((id, Stage::Looking));
                Some(Step::Look(id, ask))
            }
            (id, Stage::Found(found)) => Some(Step::Decide(id, found)),
            looking => {
                self.0 = Some(looking);
                None
            }
        }
    }

    /// Gives the request up, and returns it.
    pub(crate) fn end(&mut self) -> Option<u64> {
        self.0.take().map(|(id, _)| id)
    }
}
