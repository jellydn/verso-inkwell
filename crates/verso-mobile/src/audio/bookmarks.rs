//! Audio bookmarks, changed on the session's worker through
//! `annotations::audio`, so no edit from Notes is lost; and [`Reply`], which
//! answers a request also when the thread that has it dies.

use std::sync::Arc;

use verso_core::annotations::Annotation;
use verso_core::annotations::audio::{self, Toggled, Words};
use verso_core::library::Book;
use verso_core::store::Store;
use verso_core::store::audio::AudioPlace;

use super::open::{Job, Note};
use super::{AudioBookmark, AudioBookmarkChange, AudioEvent, Phase, Session};
use crate::bridge::Bridge;
use crate::reader::created_minute;

pub(super) enum Work {
    List,
    Add(AudioPlace),
    Toggle { place: AudioPlace, confirmed: bool },
    Remove(String),
    Note { id: String, note: Option<String> },
}

/// What [`Work`] answers.
pub(super) enum Done {
    List(Option<Vec<AudioBookmark>>),
    Change(AudioBookmarkChange),
}

impl Done {
    pub(super) fn note(self, request_id: u64) -> Note {
        Note::Event(match self {
            Self::List(bookmarks) => AudioEvent::Bookmarks { request_id, bookmarks },
            Self::Change(change) => AudioEvent::BookmarkChanged { request_id, change },
        })
    }
}

impl Work {
    fn failed(&self) -> Done {
        match self {
            Self::List => Done::List(None),
            _ => Done::Change(AudioBookmarkChange::Failed),
        }
    }

    /// Reads and writes files. `words` are a new bookmark's.
    /// `since` is `Store::book_saves` as the book opened.
    pub(super) fn run(self, store: &Store, book: &Book, since: u64, words: Words) -> Done {
        let failed = self.failed();
        let added = |id| Done::Change(AudioBookmarkChange::Added { id });
        let done = match self {
            Self::List => audio::list(store, book).map(|marks| Some(Done::List(Some(items(marks))))),
            Self::Add(place) => audio::add(store, book, since, &place, words).map(|id| id.map(added)),
            Self::Toggle { place, confirmed } => {
                audio::toggle(store, book, since, &place, words, confirmed).map(|toggled| match toggled {
                    Toggled::Added(id) => Some(added(id)),
                    Toggled::Removed => Some(Done::Change(AudioBookmarkChange::Removed)),
                    Toggled::Confirm => Some(Done::Change(AudioBookmarkChange::Confirm)),
                    Toggled::Held => None,
                })
            }
            Self::Remove(id) => audio::remove(store, book, since, &id)
                .map(|removed| removed.map(|()| Done::Change(AudioBookmarkChange::Removed))),
            Self::Note { id, note } => audio::set_note(store, book, since, &id, note.as_deref())
                .map(|noted| noted.map(|()| Done::Change(AudioBookmarkChange::Edited))),
        };
        match done {
            Ok(Some(done)) => done,
            // Deleted, or a reader has the book open and with it the
            // annotations: the app closes it before it shows the player.
            Ok(None) => {
                log::warn!("no bookmark change: {} is being read, or it or the bookmark is gone", book.id);
                failed
            }
            Err(e) => {
                log::error!("the audio bookmarks of {}: {e:#}", book.id);
                failed
            }
        }
    }
}

fn items(marks: Vec<(Annotation, usize, u64)>) -> Vec<AudioBookmark> {
    let item = |(mark, track, position_ms): (Annotation, usize, u64)| AudioBookmark {
        track: track as u32,
        position_ms,
        created: created_minute(&mark.created),
        id: mark.id,
        chapter: mark.chapter,
        spoken: mark.quotation,
        note: mark.note,
    };
    marks.into_iter().map(item).collect()
}

/// Posts one note when it is answered or dropped, so whoever waits hears back.
pub(super) struct Reply {
    bridge: Arc<Bridge<Note>>,
    note: Option<Note>,
}

impl Reply {
    /// `failed` is posted if nothing answers.
    pub(super) fn new(bridge: &Arc<Bridge<Note>>, failed: Note) -> Self {
        Self { bridge: bridge.clone(), note: Some(failed) }
    }

    pub(super) fn answer(mut self, note: Note) {
        self.note = Some(note);
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(note) = self.note.take() {
            self.bridge.post_always(note);
        }
    }
}

impl Session {
    /// Hands `work` to the worker. None, for a place without a track, fails,
    /// as does anything while the book isn't open.
    pub(super) fn bookmark(&mut self, request_id: u64, work: Option<Work>) {
        let failed = work.as_ref().map_or(Done::Change(AudioBookmarkChange::Failed), Work::failed);
        let reply = Reply::new(&self.bridge, failed.note(request_id));
        if let (Some(work), Some(jobs), Phase::Open) = (work, &self.jobs, self.phase) {
            // A dead worker drops the reply, which then says so.
            let _ = jobs.send(Job::Bookmark { request_id, work, reply });
        }
    }
}
