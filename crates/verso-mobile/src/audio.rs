//! The audio session: one audiobook, or one readaloud, open
//! for listening. Kotlin plays the tracks and says what it played; the session
//! saves the place, the reading status and the listening time by the rules of
//! `verso_core`. Kotlin's calls and `drain` all come from its one bridge
//! dispatcher; nothing here waits for the disk.
//!
//! - **One writer.** A readaloud shares the book's position writer with its
//!   reader until both sessions close (see `crate::turns`).
//! - **Opening.** `Opened` brings the tracks and the saved place; calls before it
//!   save nothing. Chapters follow as their files are read (`Chapters`), those
//!   of the track to play first. A linked book's file is checked against its
//!   listing first (`AudioFailure`), and only files in the phone's own storage
//!   are read for chapters: another app may download one whole. Closing stops
//!   a read, so a slow provider never holds up the next player.
//! - **Places.** Only `playing`, `paused`, `seeked` and `ended` give a place to
//!   the writer: what was heard, never a seek still loading. `playing` comes
//!   every few seconds, or every half minute or later while the app is hidden
//!   and the phone sleeps; it queues a place at most every [`SAVE_EVERY`].
//! - **Time listened.** The clock says how long, sleep included, but never more
//!   than the place moved by at its speed (`ListeningTracker`).
//! - **Ends.** `paused`, `seeked`, `ended`, `flush` and `close_book` write what is
//!   owed. Only the `Flushed` with the call's id, or `Closed`, says that it is on
//!   disk. Every request gets its answer, also when a thread died.
//! - **The library stays in reach.** A status changed there is taken over
//!   (`follow_record`). When the book is deleted the session ends by itself,
//!   and nothing heard since counts as saved.
//!
//! Children: `types` (what crosses the bridge), `open` (the worker and closing),
//! `playing` (saving while listening), `bookmarks` and `handoff` (the place the
//! book's ebook is at).

mod bookmarks;
mod handoff;
mod open;
mod playing;
mod storyteller;
#[cfg(test)]
pub(crate) mod tests;
mod types;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::turns::Writer;
use verso_core::library::Book;
use verso_core::library::audio::BookChapter;
use verso_core::lock::MutexExt;
use verso_core::reader::status::ReadStatus;
use verso_core::stats::tracker::Moment;
use verso_core::stats::tracker::listening::ListeningTracker;
use verso_core::store::Store;
use verso_core::store::audio::AudioPosition;

use crate::bridge::{self, Bridge};
use crate::error::MobileError;
use crate::handoff::{Ask, Chapters, LazySpot, Places, Request};
use crate::jobs::JobWorker;
use crate::library::{AudioKind, Library};
use crate::settings::SavedSettings;
use crate::storyteller::StorytellerSyncHub;
use crate::turns::Claim;
use bookmarks::Work;
use open::{Job, Note, Removal};
pub use types::{
    AudioBookmark, AudioBookmarkChange, AudioChapter, AudioEvent, AudioFailure, AudioHandoff, AudioOpened, AudioPoint,
    AudioSource, AudioSyncOffer, AudioTrack, ReadaloudMode,
};

/// How often a place is saved while audio plays on in one track: what a killed
/// app may lose, against a wakeup of the storage each time. Pauses, jumps,
/// flushes and the close save at once.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// Hidden, the app reports as often as that; one that comes a little early must
/// not wait for the next.
const SAVE_EARLY: Duration = Duration::from_secs(2);

/// An open audiobook or readaloud. Dropping it without `close_book` still
/// saves, but waits for it.
#[derive(uniffi::Object)]
pub struct AudioSession {
    book_id: String,
    bridge: Arc<Bridge<Note>>,
    state: Mutex<Session>,
    places: Arc<Places>,
    next_request: AtomicU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Waiting for the book's turn, or its saved state is being read.
    Loading,
    Open,
    /// Closed or failed: nothing more is saved.
    Ended,
}

struct Session {
    book: Book,
    kind: AudioKind,
    store: Store,
    library: Weak<Library>,
    bridge: Arc<Bridge<Note>>,
    /// Both None once ended: the closing thread has them.
    jobs: Option<JobWorker<Job>>,
    claim: Option<Claim>,
    /// Set at the end: the files not read yet are left.
    stop: Arc<AtomicBool>,
    phase: Phase,
    events: Vec<AudioEvent>,
    writer: Option<Writer>,
    tracks: Arc<[AudioTrack]>,
    /// Each track's length, from its file or else the player; 0 when unknown.
    /// Apart from `tracks`, whose lengths decide what progress is saved.
    lengths: Vec<u64>,
    chapters: Chapters<BookChapter>,
    /// `chapters` has every file's.
    chapters_read: bool,

    status: ReadStatus,
    /// Counts the changes of `status` made here or in the book's reader, so a
    /// record read before the latest one doesn't replace it.
    status_changes: u64,
    /// `Store::book_saves` when the record's status was last asked for.
    book_saves: u64,
    removal: Removal,
    /// One for as long as the session: the writer tells sittings apart by
    /// session and key.
    stats: ListeningTracker,
    settings: Arc<SavedSettings>,
    /// The book's own speed; None follows the phone's setting.
    speed: Option<f32>,
    /// The slowest speed since listening was last counted: a change comes
    /// without the place it was made at.
    slowest: f32,
    playing: bool,
    /// A `playing` came since audio started or jumped, so the next one means
    /// that it played on by itself.
    went_on: bool,
    /// The book played out, and nothing was heard or sought since.
    ended: bool,
    /// The record was asked for as the audio started, and hasn't come yet.
    asked_at_start: bool,
    /// Heard and not queued yet.
    heard: Option<AudioPosition>,
    /// The track and time of the last place heard.
    last_heard: (usize, u64),
    /// The track and time the book is at: where it opened, then as heard or
    /// sought.
    here: (usize, u64),
    /// When the book was last used before this session (Unix seconds).
    last_used: u64,
    handoff: Request,
    places: Arc<Places>,
    storyteller: storyteller::StorytellerState,
    storyteller_sync: Arc<StorytellerSyncHub>,
    /// Loaded for Storyteller Readalouds so Listen-Only maps `(track, ms) ↔ (spine_href, #id)`.
    readaloud_map: Option<Box<storyteller::ReadaloudMap>>,
    /// When a place was last queued (`Moment::with_sleep`), and its track.
    last_save: Option<(Instant, u32)>,
    /// The book has a place, saved or from this session.
    started: bool,

    /// The closing thread.
    closing: Option<JoinHandle<()>>,
    /// Whether everything was saved, once `Closed` was sent.
    closed: Option<bool>,
    /// Flushes asked for while the close writes.
    flushes_at_close: Vec<u64>,
}

impl AudioSession {
    /// As `ReaderSession::with`: a panic ends the session, and after the end
    /// calls do nothing.
    fn with<T>(&self, what: &str, f: impl FnOnce(&mut Session) -> T) -> Result<T, MobileError> {
        let mut state = self.state.lock_unpoisoned();
        let result = bridge::call(what, || {
            // First what the book's reader did before this call.
            state.receive_notices();
            Ok(f(&mut state))
        });
        if result.is_err() {
            let _ = bridge::call("ending the audio session", || {
                state.lost();
                Ok(())
            });
        }
        if !state.events.is_empty() {
            self.bridge.wake();
        }
        result
    }

    /// `with` for a request that is answered by an event with the id returned.
    fn request(&self, what: &str, f: impl FnOnce(&mut Session, u64)) -> Result<u64, MobileError> {
        let request_id = self.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        self.with(what, |s| f(s, request_id))?;
        Ok(request_id)
    }
}

#[uniffi::export]
impl AudioSession {
    pub fn book_id(&self) -> String {
        self.book_id.clone()
    }

    /// Takes every ready reply and returns the events they make.
    pub fn drain(&self) -> Result<Vec<AudioEvent>, MobileError> {
        self.with("AudioSession::drain", |s| {
            for note in self.bridge.drain() {
                s.note(note);
            }
            s.end_if_removed(Moment::now());
            s.step_handoff();
            s.receive_storyteller();
            std::mem::take(&mut s.events)
        })
    }

    /// Audio is playing at this place: call it when sound starts, not when it
    /// is asked for, every few seconds while it goes on (less often off the
    /// screen), and at once when the next track starts. `duration_ms` is the
    /// track's as the player knows it, 0 when it doesn't. A track or time out of
    /// range is brought within it.
    pub fn playing(&self, track: u32, position_ms: u64, duration_ms: u64) -> Result<(), MobileError> {
        self.with("AudioSession::playing", |s| s.playing(track, position_ms, duration_ms, Moment::now()))
    }

    /// The audio stopped here, whatever for (pause, another app's sound, a
    /// player error): the place and the time listened are written.
    pub fn paused(&self, track: u32, position_ms: u64, duration_ms: u64) -> Result<u64, MobileError> {
        self.request("AudioSession::paused", |s, id| s.paused(id, track, position_ms, duration_ms, Moment::now()))
    }

    /// The player landed here after a jump, playing or not. A book never
    /// played stays unstarted.
    pub fn seeked(&self, track: u32, position_ms: u64, duration_ms: u64) -> Result<u64, MobileError> {
        self.request("AudioSession::seeked", |s, id| s.seeked(id, track, position_ms, duration_ms, Moment::now()))
    }

    /// The last track played to its end: the book is finished (`Finished`).
    /// Only for audio that was playing, or stopped or was sought to that end
    /// just before; otherwise it just flushes. A `playing` from that end that
    /// comes late changes nothing.
    pub fn ended(&self, duration_ms: u64) -> Result<u64, MobileError> {
        self.request("AudioSession::ended", |s, id| s.ended(id, duration_ms, Moment::now()))
    }

    /// The app leaves the screen, or may be stopped soon: writes what was
    /// heard. Audio may play on.
    pub fn flush(&self) -> Result<u64, MobileError> {
        self.request("AudioSession::flush", |s, id| s.flush_now(id, Moment::now()))
    }

    /// This book's own speed, brought within the speeds a book can have; None
    /// follows the phone's setting. False for no speed at all (0, NaN) and
    /// while the book isn't open.
    pub fn set_speed(&self, speed: Option<f32>) -> Result<bool, MobileError> {
        self.with("AudioSession::set_speed", |s| s.set_speed(speed))
    }

    /// As `ReaderSession::undo_finish`; use this one while the session is open.
    pub fn undo_finish(&self) -> Result<bool, MobileError> {
        self.with("AudioSession::undo_finish", |s| s.undo_finish(Moment::now().unix))
    }

    /// Asks for the book's audio bookmarks (`Bookmarks`).
    pub fn bookmarks(&self) -> Result<u64, MobileError> {
        self.request("AudioSession::bookmarks", |s, id| s.bookmark(id, Some(Work::List)))
    }

    /// Adds a bookmark, unless one is at that second (`BookmarkChanged` has its
    /// id either way).
    pub fn add_bookmark(&self, track: u32, position_ms: u64) -> Result<u64, MobileError> {
        self.request("AudioSession::add_bookmark", |s, id| {
            let work = s.place(track, position_ms).map(Work::Add);
            s.bookmark(id, work);
        })
    }

    /// Adds a bookmark, or removes the ones at that second. One with a note is
    /// removed only when `confirmed`; `Confirm` asks for that.
    pub fn toggle_bookmark(&self, track: u32, position_ms: u64, confirmed: bool) -> Result<u64, MobileError> {
        self.request("AudioSession::toggle_bookmark", |s, id| {
            let work = s.place(track, position_ms).map(|place| Work::Toggle { place, confirmed });
            s.bookmark(id, work);
        })
    }

    /// Removes a bookmark, also one with a note.
    pub fn remove_bookmark(&self, id: String) -> Result<u64, MobileError> {
        self.request("AudioSession::remove_bookmark", |s, request| s.bookmark(request, Some(Work::Remove(id))))
    }

    /// Sets a bookmark's note; none or blank takes it away (`BookmarkChanged`).
    pub fn set_bookmark_note(&self, id: String, note: Option<String>) -> Result<u64, MobileError> {
        self.request("AudioSession::set_bookmark_note", |s, request| s.bookmark(request, Some(Work::Note { id, note })))
    }

    /// Asks where the book's ebook is, in this audio (`Handoff`). It comes once
    /// the chapters are read. `switching`: the reader asked to go on here, so
    /// a place behind this one counts too. A newer request answers this one.
    pub fn request_handoff(&self, switching: bool) -> Result<u64, MobileError> {
        // Before this session is locked, as it locks the reader's.
        let known = self.places.of_reader();
        self.request("AudioSession::request_handoff", |s, id| s.request_handoff(id, Ask { switching, known }))
    }

    /// Accepts the active Storyteller sync offer and returns the point to seek to.
    pub fn accept_sync_offer(&self) -> Result<Option<AudioPoint>, MobileError> {
        self.with("AudioSession::accept_sync_offer", |s| s.accept_sync_offer())
    }

    /// Dismisses the active Storyteller sync offer.
    pub fn dismiss_sync_offer(&self) -> Result<bool, MobileError> {
        self.with("AudioSession::dismiss_sync_offer", |s| s.dismiss_sync_offer())
    }

    /// Writes everything and lets the book go; `Closed` says how it went.
    pub fn close_book(&self) -> Result<(), MobileError> {
        self.with("AudioSession::close_book", |s| s.end(Moment::now()))
    }
}

impl AudioSession {
    /// Where the audio is, for its ebook.
    pub(crate) fn spot(&self) -> Option<LazySpot> {
        self.with("AudioSession::spot", |s| s.spot()).ok().flatten()
    }

    /// Network connectivity returned while this audio session is open.
    pub(crate) fn reconnected(&self) -> Result<(), MobileError> {
        self.with("AudioSession::reconnected", |s| s.storyteller_reconnected())
    }
}

impl Session {
    /// Something the session needs died: says so once, and ends.
    fn lost(&mut self) {
        if self.phase != Phase::Ended {
            self.events.push(AudioEvent::WorkerGone);
            self.end(Moment::now());
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end(Moment::now());
        if let Some(closing) = self.closing.take() {
            let _ = closing.join();
        }
    }
}
