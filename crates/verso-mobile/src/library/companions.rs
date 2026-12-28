//! Which ebook and audiobook are the same book, for the phone: a *companion*
//! is the other half of a `links::BookLink` (a "linked book" here is one in a
//! chosen folder).
//!
//! - **Linking by itself.** Every index a drain takes comes here with a
//!   `Store::book_saves` from before it was made, so a book deleted meanwhile
//!   is never linked. The pass runs on the job thread once no other job waits,
//!   and only for the newest index. One the scan is still filling is left out:
//!   a namesake may be yet to come.
//! - **Telling.** `LibraryEvent::Companions` has every pair, sent as the thread
//!   starts and whenever they differ from those sent last: after a pass, an
//!   edit, and a deletion (whose index brings a pass). A book of a pair that is
//!   missing is still in the snapshot, not `available`.
//! - **Asking.** Everything about one book is answered here, with the partner's
//!   own record, as the snapshot may be held back while a book is open.

use std::sync::Arc;

use verso_core::library::LibraryIndex;
use verso_core::library::links::{self, BookLink, Confidence, LinkError, LinkSource, Matcher, Side};
use verso_core::library::search::{Scope, SearchCache, fold};
use verso_core::store::Store;

use super::jobs::LibraryJob;
use super::types::Saved;
use super::{BookItem, Library, LibraryEvent};
use crate::bridge::{self, Bridge};
use crate::error::MobileError;

/// The most books suggested for one.
const MAX_SUGGESTIONS: usize = 3;
/// The most books in one answer for the picker; searching finds the others.
const MAX_CANDIDATES: usize = 100;

/// An ebook and an audiobook that are the same book.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CompanionPair {
    pub ebook_id: String,
    pub audio_id: String,
    /// Verso linked them by itself.
    pub auto: bool,
}

impl From<&BookLink> for CompanionPair {
    fn from(link: &BookLink) -> Self {
        Self { ebook_id: link.ebook_id.clone(), audio_id: link.audio_id.clone(), auto: link.source == LinkSource::Auto }
    }
}

/// What a book is in a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CompanionSide {
    Ebook,
    Audio,
}

/// The other half of a book.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CompanionBook {
    pub pair: CompanionPair,
    /// With its saved state. None when the library has no trace of it, so
    /// other books are suggested again; one that is only missing isn't
    /// `available`.
    pub book: Option<BookItem>,
}

/// What there is to know about one book's companion.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct CompanionInfo {
    /// None for a book that can't have one: a readaloud or a comic.
    pub side: Option<CompanionSide>,
    pub companion: Option<CompanionBook>,
    /// The books that are likely its other half, best first, with their saved
    /// state. Empty while it has a companion.
    pub suggestions: Vec<BookItem>,
    /// Why nothing could be read.
    pub error: Option<CompanionError>,
}

/// A book the picker offers.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CompanionCandidate {
    /// Without its saved state.
    pub book: BookItem,
    /// Probably the same book; these come first.
    pub likely: bool,
}

/// The books to choose a companion from.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct CompanionCandidates {
    /// The best matches first, then by title; the first [`MAX_CANDIDATES`].
    pub books: Vec<CompanionCandidate>,
    /// How many there are in all.
    pub total: u32,
    pub error: Option<CompanionError>,
}

/// Why companions weren't read or changed.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CompanionError {
    /// Not an ebook and an audiobook.
    NotAPair,
    /// The book, or one of the two, isn't in the library any more.
    Removed,
    /// The file can't be read or saved, or is a newer version's.
    Failed { message: String },
}

impl From<LinkError> for CompanionError {
    fn from(error: LinkError) -> Self {
        match error {
            LinkError::NotAPair => Self::NotAPair,
            LinkError::Removed => Self::Removed,
            LinkError::Failed { message } => Self::Failed { message },
        }
    }
}

pub(super) enum CompanionEdit {
    Link(String, String),
    Unlink(String),
    Dismiss(String, String),
}

/// The job thread's side.
#[derive(Default)]
pub(super) struct Companions {
    matcher: Matcher,
    /// An index to look for pairs in, with its `since`.
    waiting: Option<(Arc<LibraryIndex>, u64)>,
    sent: Option<Vec<CompanionPair>>,
    /// `Store::link_saves` as of `sent`: every index of a scan comes here, and
    /// the file is read only after a change.
    read: Option<u64>,
    /// The last pass's error, so each is logged once.
    failed: Option<LinkError>,
}

impl Companions {
    /// Work is left for when no job waits.
    pub(super) fn waits(&self) -> bool {
        self.waiting.is_some()
    }

    pub(super) fn published(&mut self, index: Arc<LibraryIndex>, since: u64) {
        // Of an index no pass came to, only that is kept.
        let since = self.waiting.as_ref().map_or(since, |(_, earlier)| since.min(*earlier));
        self.waiting = Some((index, since));
    }

    pub(super) fn pass(&mut self, store: &Store, bridge: &Bridge<LibraryEvent>) {
        let Some((index, since)) = self.waiting.take() else { return };
        let result = bridge::call("linking companions", || Ok(store.auto_link(&mut self.matcher, &index, since)));
        // One failure must not end the thread all the lists come from.
        let linked = result.unwrap_or_else(|e| {
            self.matcher = Matcher::default();
            Err(LinkError::Failed { message: e.to_string() })
        });
        let failed = match linked {
            Ok(new) => {
                for link in &new {
                    log::info!("linked ebook {} with audiobook {}", link.ebook_id, link.audio_id);
                }
                None
            }
            Err(e) => Some(e),
        };
        if failed != self.failed {
            if let Some(e) = &failed {
                log::error!("linking companions: {e}");
            }
            self.failed = failed;
        }
        self.tell(store, bridge);
    }

    /// Sends the pairs, whatever was sent before.
    pub(super) fn tell_again(&mut self, store: &Store, bridge: &Bridge<LibraryEvent>) {
        (self.sent, self.read) = (None, None);
        self.tell(store, bridge);
    }

    /// Sends the pairs when they aren't those sent last.
    pub(super) fn tell(&mut self, store: &Store, bridge: &Bridge<LibraryEvent>) {
        let saves = store.link_saves();
        if self.read == Some(saves) {
            return;
        }
        // Unreadable: a request says so, and the pairs stay as they were.
        let Ok(links) = store.book_links() else { return };
        self.read = Some(saves);
        let pairs: Vec<CompanionPair> = links.all().iter().map(CompanionPair::from).collect();
        if self.sent.as_ref() != Some(&pairs) {
            self.sent = Some(pairs.clone());
            bridge.post_always(LibraryEvent::Companions { pairs });
        }
    }

    pub(super) fn info(&mut self, store: &Store, index: &LibraryIndex, id: &str) -> CompanionInfo {
        let failed = |error| CompanionInfo { error: Some(error), ..CompanionInfo::default() };
        let find = |id: &str| index.books.iter().find(|book| book.id == id);
        let item = |id: &str| find(id).map(|book| BookItem::from(book).with_saved(Saved::of(&store.book(&book.id))));
        let Some(book) = find(id) else { return failed(CompanionError::Removed) };
        let side = links::side(book).map(|side| match side {
            Side::Ebook => CompanionSide::Ebook,
            Side::Audio => CompanionSide::Audio,
        });
        let links = match store.book_links() {
            Ok(links) => links,
            Err(e) => return CompanionInfo { side, ..failed(e.into()) },
        };
        let companion = links.of(id).map(|link| CompanionBook { pair: link.into(), book: item(link.partner(id)) });
        self.matcher.sync(index, &store.library_folders());
        let suggested = self.matcher.suggestions(&links, id);
        let suggestions = suggested.iter().filter_map(|c| item(&c.id)).take(MAX_SUGGESTIONS).collect();
        CompanionInfo { side, companion, suggestions, error: None }
    }

    /// `search` must be in step with `index`.
    pub(super) fn candidates(
        &mut self,
        store: &Store,
        index: &LibraryIndex,
        search: &SearchCache,
        id: &str,
        query: &str,
    ) -> CompanionCandidates {
        let failed = |error| CompanionCandidates { error: Some(error), ..CompanionCandidates::default() };
        if !index.books.iter().any(|book| book.id == id) {
            return failed(CompanionError::Removed);
        }
        let links = match store.book_links() {
            Ok(links) => links,
            Err(e) => return failed(e.into()),
        };
        self.matcher.sync(index, &store.library_folders());
        let query = fold(query.trim());
        let by_id: std::collections::HashMap<&str, _> = index.books.iter().map(|b| (b.id.as_str(), b)).collect();
        let mut found = CompanionCandidates::default();
        for candidate in self.matcher.ranked(&links, id) {
            let Some(book) = by_id.get(candidate.id.as_str()) else { continue };
            if !query.is_empty() && !search.matches(book, &query, &Scope::All) {
                continue;
            }
            found.total += 1;
            if found.books.len() < MAX_CANDIDATES {
                let likely = candidate.confidence < Confidence::Unlikely;
                found.books.push(CompanionCandidate { book: BookItem::from(*book), likely });
            }
        }
        found
    }

    /// Makes a change, and returns the pairs it took apart.
    pub(super) fn edit(
        &mut self,
        store: &Store,
        index: &LibraryIndex,
        edit: &CompanionEdit,
        since: u64,
    ) -> Result<Vec<CompanionPair>, CompanionError> {
        let find = |id: &str| index.books.iter().find(|book| book.id == id).ok_or(CompanionError::Removed);
        let removed = match edit {
            CompanionEdit::Link(a, b) => store.link_books(find(a)?, find(b)?, since)?,
            CompanionEdit::Unlink(id) => store.unlink_book(id)?.into_iter().collect(),
            CompanionEdit::Dismiss(a, b) => {
                let (ebook, audio) = match (links::side(find(a)?), links::side(find(b)?)) {
                    (Some(Side::Ebook), Some(Side::Audio)) => (a, b),
                    (Some(Side::Audio), Some(Side::Ebook)) => (b, a),
                    _ => return Err(CompanionError::NotAPair),
                };
                store.dismiss_link(ebook, audio)?;
                Vec::new()
            }
        };
        Ok(removed.iter().map(CompanionPair::from).collect())
    }
}

#[uniffi::export]
impl Library {
    /// Sends every pair again: a failed drain or a dead thread may have lost
    /// the last `Companions`. The next drains bring it.
    pub fn reload_companions(&self) -> Result<(), MobileError> {
        self.guarded("Library::reload_companions", || self.jobs.send(LibraryJob::ReadCompanions))
    }

    /// Asks what the companion of book `id` is, or may be (`CompanionRead`).
    pub fn request_companion(&self, id: String) -> Result<u64, MobileError> {
        self.guarded("Library::request_companion", || {
            let request_id = self.next_request();
            self.jobs.send(LibraryJob::Companion { request_id, id })?;
            Ok(request_id)
        })
    }

    /// Asks for the books of the other kind without a companion, those whose
    /// title, author, series or file name has `query` in it
    /// (`CompanionCandidates`). None for a book that has one: linking it to
    /// another needs no list, or unlink it first.
    pub fn request_companion_candidates(&self, id: String, query: String) -> Result<u64, MobileError> {
        self.guarded("Library::request_companion_candidates", || {
            let request_id = self.next_request();
            self.jobs.send(LibraryJob::CompanionCandidates { request_id, id, query })?;
            Ok(request_id)
        })
    }

    /// Links an ebook and an audiobook, in either order. The pairs either was
    /// in come apart and aren't linked again by themselves (`CompanionEdited`).
    pub fn link_companion(&self, id: String, other: String) -> Result<u64, MobileError> {
        self.edit_companion("Library::link_companion", CompanionEdit::Link(id, other))
    }

    /// Takes book `id` and its companion apart for good (`CompanionEdited`).
    pub fn unlink_companion(&self, id: String) -> Result<u64, MobileError> {
        self.edit_companion("Library::unlink_companion", CompanionEdit::Unlink(id))
    }

    /// Never suggests `other` for book `id` again, nor the other way round
    /// (`CompanionEdited`).
    pub fn dismiss_companion(&self, id: String, other: String) -> Result<u64, MobileError> {
        self.edit_companion("Library::dismiss_companion", CompanionEdit::Dismiss(id, other))
    }
}

impl Library {
    fn edit_companion(&self, what: &str, edit: CompanionEdit) -> Result<u64, MobileError> {
        self.guarded(what, || {
            let since = self.store.book_saves();
            let request_id = self.next_request();
            self.jobs.send(LibraryJob::CompanionEdit { request_id, edit, since })?;
            Ok(request_id)
        })
    }
}
