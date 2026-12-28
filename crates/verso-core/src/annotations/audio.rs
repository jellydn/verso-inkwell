//! Audio bookmarks: page bookmarks of a place in the audio, with no text
//! position. The range is empty; `audio_ms` into track
//! `audio_track` (named `audio_file` in a folder) is the place,
//! `chapter` is the chapter's name as saved when the bookmark was made, and
//! `quotation` the sentence a readaloud spoke there, empty without one.
//! `fingerprint` is never empty, so no build takes one for a bookmark
//! awaiting its opening words; older builds list it as unresolved.
//!
//! Text checks skip them (`document/thread/placement`), page marks never
//! show them and clippings sync, which sends highlights only, never sends
//! them. With no reader open `toggle` writes them; a reader holding the book
//! (a readaloud) adds `Annotation::audio_bookmark` itself and finds the ones
//! at a place with `at`.
use super::{Annotation, Attribution, Collection, Kind, digest};
use crate::library::{Book, fingerprint, format::BookFormat};
use crate::store::Store;
use crate::store::audio::{AudioPlace, Track};
use anyhow::Result;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

// A bad value costs itself, never the record. A bad time stays a time, so the
// record stays an audio bookmark.
pub(super) fn lenient_ms<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    let value = Value::deserialize(d)?;
    Ok((!value.is_null()).then(|| value.as_u64().unwrap_or(0)))
}
pub(super) fn lenient_track<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    Ok(Value::deserialize(d)?.as_u64().and_then(|n| n.try_into().ok()))
}
pub(super) fn lenient_file<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Value::deserialize(d)?.as_str().map(str::to_owned))
}

/// The same stable names used by the player. A cache miss leaves a
/// readaloud bookmark at its saved index until the next open.
pub fn known_tracks(store: &Store, book: &Book) -> Vec<(String, u64)> {
    if book.format() == Some(BookFormat::Audio) {
        crate::store::audio::tracks(book).iter().map(|t| (t.name.to_owned(), t.duration_ms)).collect()
    } else {
        #[cfg(feature = "audio")]
        if book.metadata.has_readaloud {
            return crate::audio::smil::cached_tracks(&store.paths().cache, book)
                .into_iter()
                .map(|t| (t.path, t.duration_ms))
                .collect();
        }
        let _ = store;
        Vec::new()
    }
}

/// A time into a track as shown: "14:22", or "1:04:22" from an hour on.
pub fn timestamp(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// What a new bookmark keeps of its place to be recognized by.
#[derive(Clone, Debug, Default)]
pub struct Words {
    pub chapter: String,
    /// The sentence spoken there; empty in an audiobook.
    pub spoken: String,
}

/// An audio bookmark's label: "14:22 · Ch. 3", the time alone without a
/// chapter.
pub(super) fn label(ms: u64, chapter: &str) -> String {
    let chapter = super::export::one_line(chapter);
    let time = timestamp(ms);
    if chapter.is_empty() { time } else { format!("{time} · {chapter}") }
}

impl Annotation {
    /// Whether it marks a place in the audio, with none in the text.
    pub fn is_audio(&self) -> bool {
        self.audio_ms.is_some()
    }

    /// The track and time into it: where `tracks` have the saved place
    /// (`AudioPlace::find`), else as saved. None for a text entry.
    pub fn audio_position(&self, tracks: &[Track]) -> Option<(usize, u64)> {
        let place = AudioPlace {
            track_index: self.audio_track.unwrap_or(0),
            track: self.audio_file.clone().unwrap_or_default(),
            position_ms: self.audio_ms?,
        };
        Some(place.find(tracks).unwrap_or((place.track_index as usize, place.position_ms)))
    }

    /// [`label`] of an audio bookmark, None for a text entry.
    pub fn audio_label(&self, tracks: &[Track]) -> Option<String> {
        self.audio_position(tracks).map(|(_, ms)| label(ms, &self.chapter))
    }

    /// A new audio bookmark (not yet saved) at `place` of the book with this
    /// annotation identity and content fingerprint, which must not be empty.
    pub fn audio_bookmark(book: &str, fingerprint: &str, place: &AudioPlace, chapter: String) -> Self {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let id = digest(format!("{book}:{nanos}:audio:{}:{}", place.track_index, place.position_ms).as_bytes());
        Self {
            version: 1,
            kind: Kind::Bookmark,
            style: Default::default(),
            color: Default::default(),
            id,
            book: book.to_owned(),
            fingerprint: fingerprint.to_owned(),
            range: crate::document::TextRange {
                start: crate::document::Position(String::new()),
                end: crate::document::Position(String::new()),
            },
            quotation: String::new(),
            created: super::created_now(),
            chapter,
            note: None,
            provenance: None,
            audio_ms: Some(place.position_ms),
            audio_track: Some(place.track_index),
            audio_file: (!place.track.is_empty()).then(|| place.track.clone()),
        }
    }
}

/// The ids of the audio bookmarks at `place`: in the same track, by name or
/// without one by index, and in the same second, so with the same time shown.
/// Both as saved: `AudioPlace::find` gives a track that is gone another one's
/// place, and removing by it would take that track's bookmarks along.
pub fn at(records: &[Annotation], place: &AudioPlace) -> Vec<String> {
    let same_track = |a: &Annotation| {
        let name = a.audio_file.as_deref().unwrap_or_default();
        name == place.track && (!name.is_empty() || a.audio_track.unwrap_or(0) == place.track_index)
    };
    records
        .iter()
        .filter(|a| a.audio_ms.is_some_and(|ms| ms / 1000 == place.position_ms / 1000) && same_track(a))
        .map(|a| a.id.clone())
        .collect()
}

/// What [`toggle`] did or needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Toggled {
    /// A bookmark was added, with this id.
    Added(String),
    /// Every bookmark there was removed.
    Removed,
    /// One there has a note: ask, then toggle with `confirmed`.
    Confirm,
    /// Nothing: a reader holds the book and makes the change, or the book is gone.
    Held,
}

/// Toggles the bookmark at `place` of `book` and commits it, unless a reader
/// holds the book or it was deleted after `since` (`Store::book_saves`).
/// `words` are a new bookmark's. Reads and writes files: not for a
/// thread that mustn't block.
pub fn toggle(
    store: &Store,
    book: &Book,
    since: u64,
    place: &AudioPlace,
    words: Words,
    confirmed: bool,
) -> Result<Toggled> {
    let fingerprint = known_fingerprint(store, book)?;
    let toggled = edit(store, book, since, |c, key| {
        let there = at(&c.records, place);
        if there.is_empty() {
            return (Toggled::Added(add_to(c, key, &fingerprint, place, words)), true);
        }
        if !confirmed && c.records.iter().any(|a| there.contains(&a.id) && a.note.is_some()) {
            return (Toggled::Confirm, false);
        }
        there.iter().for_each(|id| c.remove(id));
        (Toggled::Removed, true)
    })?;
    Ok(toggled.unwrap_or(Toggled::Held))
}

/// The id of the bookmark at `place`, added like [`toggle`]'s unless one is
/// there. None where [`toggle`] does nothing.
pub fn add(store: &Store, book: &Book, since: u64, place: &AudioPlace, words: Words) -> Result<Option<String>> {
    let fingerprint = known_fingerprint(store, book)?;
    edit(store, book, since, |c, key| match at(&c.records, place).into_iter().next() {
        Some(id) => (id, false),
        None => (add_to(c, key, &fingerprint, place, words), true),
    })
}

/// Removes the audio bookmark `id`, also one with a note; one already gone is
/// fine. None where [`toggle`] does nothing.
pub fn remove(store: &Store, book: &Book, since: u64, id: &str) -> Result<Option<()>> {
    edit(store, book, since, |c, _| {
        let there = c.records.iter().any(|a| a.id == id && a.is_audio());
        if there {
            c.remove(id);
        }
        ((), there)
    })
}

/// Sets the note of audio bookmark `id` (blank removes it): a new record in its
/// place. None where [`toggle`] does nothing, and when it is gone.
pub fn set_note(store: &Store, book: &Book, since: u64, id: &str, note: Option<&str>) -> Result<Option<()>> {
    let found = edit(store, book, since, |c, _| {
        let Some(old) = c.records.iter().find(|a| a.id == id && a.is_audio()) else { return (false, false) };
        let note = note.and_then(super::capped_note);
        if note == old.note {
            return (true, false);
        }
        let new = old.with_note(note);
        (true, c.replace(id, new))
    })?;
    Ok(found.filter(|&found| found).map(drop))
}

/// `book`'s audio bookmarks in playing order, each with its track and time
/// (`Annotation::audio_position`).
pub fn list(store: &Store, book: &Book) -> Result<Vec<(Annotation, usize, u64)>> {
    let known = known_tracks(store, book);
    let tracks: Vec<_> = known.iter().map(|(name, duration_ms)| Track { name, duration_ms: *duration_ms }).collect();
    let records = Collection::load(store, key(book))?.records;
    let mut marks: Vec<_> =
        records.into_iter().filter_map(|a| a.audio_position(&tracks).map(|(track, ms)| (a, track, ms))).collect();
    marks.sort_by_key(|&(_, track, ms)| (track, ms));
    Ok(marks)
}

fn key(book: &Book) -> &str {
    if book.annotation_id.is_empty() { &book.id } else { &book.annotation_id }
}

/// Needed before `edit`, which holds up every reader that is opening.
fn known_fingerprint(store: &Store, book: &Book) -> Result<String> {
    if book.fingerprint.is_empty() {
        fingerprint::of_library_book(store, book, &store.library().books, &|| false)
    } else {
        Ok(book.fingerprint.clone())
    }
}

fn add_to(c: &mut Collection, key: &str, fingerprint: &str, place: &AudioPlace, words: Words) -> String {
    let new =
        Annotation { quotation: words.spoken, ..Annotation::audio_bookmark(key, fingerprint, place, words.chapter) };
    let id = new.id.clone();
    c.add(new);
    id
}

/// Runs `change` on `book`'s collection and commits it when that returns true.
/// None when a reader holds the book, or it was deleted after `since`.
fn edit<T>(
    store: &Store,
    book: &Book,
    since: u64,
    change: impl FnOnce(&mut Collection, &str) -> (T, bool),
) -> Result<Option<T>> {
    let key = key(book);
    let owners = store.annotation_owners().clone();
    let edited = owners.edit(key, || -> Result<Option<T>> {
        // Here, as the fingerprint may have taken long.
        if store.book_removed_since(&book.id, since) {
            return Ok(None);
        }
        let mut c = Collection::load(store, key)?;
        let (result, changed) = change(&mut c, key);
        if changed {
            c.manifest.book = Some(Attribution::of(book));
            c.commit(store, key)?;
        }
        Ok(Some(result))
    });
    edited.unwrap_or(Ok(None))
}

#[cfg(test)]
mod tests;
