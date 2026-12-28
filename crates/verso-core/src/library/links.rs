//! Which ebook and audiobook are the same book (`book-links.json`, `audio`
//! feature). Both stay books of their own in the library; the link lets the
//! app switch between them and carry the place over (`audio::handoff`).
//!
//! A book has at most one link. The file holds book ids only:
//! `{ "version": 1, "links": [{ "ebook_id", "audio_id", "source", "created_at" }],
//! "dismissed": [{ "ebook_id", "audio_id" }] }`. A dismissed pair is one the
//! user refused, unlinked or replaced: it is never linked or suggested again
//! by itself, but can still be linked by hand.
//!
//! **Ids.** An id stays with a book that is moved, renamed or edited, and with
//! one that is gone for a while (a revoked folder, a missing card): the index
//! keeps an entry for it with `available` false. So a link isn't dropped
//! because a book is missing; only `Store::remove_books`, a real deletion,
//! takes it away, dismissals included. An id with no entry at all belongs to a
//! book replaced by another one. Its link is kept, as the index may only be
//! incomplete, but doesn't count as one when the partner is offered other
//! books.
//!
//! **Who writes.** `Store` methods below, from any thread that may wait for the
//! disk. Each reads, changes and saves the file under `Store::lock_books`; the
//! two that add links refuse books deleted since the request (`since`, from
//! `Store::book_saves`). A read needs no lock.
//!
//! **Bad files.** One entry that makes no sense costs only itself. A file that
//! doesn't parse reads as empty. Either way the file is left alone until the
//! next change, which first keeps it as `book-links.json.bad`. A file from a
//! newer version, over [`MAX_BYTES`] or unreadable is an error and is never
//! replaced; a change that would pass the limit fails.
//!
//! **Matching** is [`Matcher`]'s, which the app keeps on a worker:
//! `Store::auto_link` after each library publication (it returns at once when
//! nothing it compares changed), and [`Matcher::suggestions`] and
//! [`Matcher::ranked`] when a book's details or the picker ask.
//!
//! A readaloud takes no part: it is text and audio in one, with a place in each
//! already, and next to a plain copy of the book it would only make every
//! match ambiguous. An EPUB not yet looked at for overlays may be one, so it
//! isn't linked by itself until then. Nor does a comic take part, whose
//! audiobook has the novel's words.

mod matching;
pub(crate) mod names;

pub use matching::{Candidate, Confidence, Matcher};

use super::format::BookFormat;
use super::{Book, LibraryIndex};
use crate::store::{Store, atomic_bytes, set_aside};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::Ordering;

/// The file name under the store's data folder.
pub const FILE: &str = "book-links.json";
/// Format written by this version.
pub const VERSION: u32 = 1;
/// The largest file read or written.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ID_BYTES: usize = 256;

/// What a book can be in a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Ebook,
    Audio,
}

/// The side `book` would be on; None for one that takes no part.
pub fn side(book: &Book) -> Option<Side> {
    match book.format()? {
        BookFormat::Audio => Some(Side::Audio),
        BookFormat::Comic => None,
        _ => (!book.metadata.has_readaloud).then_some(Side::Ebook),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkSource {
    Auto,
    /// Also what a source this version doesn't know reads as.
    #[serde(other)]
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookLink {
    pub ebook_id: String,
    pub audio_id: String,
    pub source: LinkSource,
    /// Unix seconds.
    pub created_at: u64,
}

impl BookLink {
    fn has(&self, id: &str) -> bool {
        self.ebook_id == id || self.audio_id == id
    }
    /// The other book.
    pub fn partner(&self, id: &str) -> &str {
        if self.ebook_id == id { &self.audio_id } else { &self.ebook_id }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Pair {
    pub ebook_id: String,
    pub audio_id: String,
}

/// Every link and refused pair.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Links {
    links: Vec<BookLink>,
    dismissed: Vec<Pair>,
}

impl Links {
    pub fn all(&self) -> &[BookLink] {
        &self.links
    }
    /// `id`'s link, whichever side it is on.
    pub fn of(&self, id: &str) -> Option<&BookLink> {
        self.links.iter().find(|link| link.has(id))
    }
    /// Takes out every link of these two books, and returns them.
    fn unlink(&mut self, ids: [&str; 2]) -> Vec<BookLink> {
        self.links.extract_if(.., |link| ids.iter().any(|id| link.has(id))).collect()
    }
    fn dismiss(&mut self, ebook_id: &str, audio_id: &str) {
        let pair = Pair { ebook_id: ebook_id.to_owned(), audio_id: audio_id.to_owned() };
        if !self.dismissed.contains(&pair) {
            self.dismissed.push(pair);
        }
    }
}

/// Why links weren't read or changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// Not an ebook and an audiobook ([`side`]).
    NotAPair,
    /// One of the books was deleted since the request.
    Removed,
    Failed {
        message: String,
    },
}
impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAPair => write!(f, "only an ebook and an audiobook can be linked"),
            Self::Removed => write!(f, "the book was deleted"),
            Self::Failed { message } => write!(f, "{message}"),
        }
    }
}
impl std::error::Error for LinkError {}

fn failed(message: impl Into<String>) -> LinkError {
    LinkError::Failed { message: message.into() }
}

/// The links at `path`, and what is wrong with the file when a part of it
/// was left out.
fn load(path: &Path) -> Result<(Links, Option<&'static str>), LinkError> {
    let unreadable = |e: std::io::Error| failed(format!("reading {}: {e}", path.display()));
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(unreadable(e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(unreadable)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(failed(format!("{} is over {MAX_BYTES} bytes", path.display())));
    }
    let Ok(mut document) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok((Links::default(), Some("not JSON")));
    };
    match document["version"].as_u64() {
        Some(version) if version > u64::from(VERSION) => {
            return Err(failed(format!("{} is from a newer Verso (format {version})", path.display())));
        }
        Some(version) if version == u64::from(VERSION) => {}
        _ => return Ok((Links::default(), Some("no known version"))),
    }
    let (mut links, mut whole) = (Links::default(), true);
    let mut list = |name: &str| match document.get_mut(name).map(Value::take) {
        Some(Value::Array(items)) => items,
        _ => {
            whole = false;
            Vec::new()
        }
    };
    let (linked, dismissed) = (list("links"), list("dismissed"));
    let is_id = |id: &str| !id.is_empty() && id.len() <= MAX_ID_BYTES;
    let mut seen = HashSet::new();
    for item in linked {
        match BookLink::deserialize(item) {
            Ok(link)
                if is_id(&link.ebook_id)
                    && is_id(&link.audio_id)
                    && link.ebook_id != link.audio_id
                    && !seen.contains(&link.ebook_id)
                    && !seen.contains(&link.audio_id) =>
            {
                seen.extend([link.ebook_id.clone(), link.audio_id.clone()]);
                links.links.push(link);
            }
            _ => whole = false,
        }
    }
    for item in dismissed {
        match Pair::deserialize(item) {
            Ok(pair) if is_id(&pair.ebook_id) && is_id(&pair.audio_id) => links.dismissed.push(pair),
            _ => whole = false,
        }
    }
    Ok((links, (!whole).then_some("invalid entries")))
}

impl Store {
    /// Every link. A missing or damaged file has none.
    pub fn book_links(&self) -> Result<Links, LinkError> {
        let path = self.paths().data.join(FILE);
        let (links, damage) = load(&path)?;
        if let Some(damage) = damage {
            log::warn!("reading {}: {damage}", path.display());
        }
        Ok(links)
    }

    /// Counts the changes saved through this store and its clones. Read it
    /// before `book_links`: the links are read again when it differs.
    pub fn link_saves(&self) -> u64 {
        self.link_saves.load(Ordering::Acquire)
    }

    /// Changes the links under the book lock, saving only an actual change.
    fn edit_links<T>(&self, edit: impl FnOnce(&mut Links) -> Result<T, LinkError>) -> Result<T, LinkError> {
        #[derive(Serialize)]
        struct Document<'a> {
            version: u32,
            links: &'a [BookLink],
            dismissed: &'a [Pair],
        }
        let _lock = self.lock_books();
        let path = self.paths().data.join(FILE);
        let (mut links, damage) = load(&path)?;
        let before = links.clone();
        let result = edit(&mut links)?;
        if links == before {
            return Ok(result);
        }
        let document = Document { version: VERSION, links: &links.links, dismissed: &links.dismissed };
        let bytes = serde_json::to_vec(&document).map_err(|e| failed(format!("saving book links: {e}")))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(failed(format!("book links are over {MAX_BYTES} bytes as saved")));
        }
        if let Some(damage) = damage {
            set_aside(&path, &damage).map_err(|e| failed(format!("{e:#}")))?;
        }
        atomic_bytes(&path, &bytes).map_err(|e| failed(format!("saving book links: {e:#}")))?;
        self.link_saves.fetch_add(1, Ordering::Release);
        Ok(result)
    }

    /// Links an ebook and an audiobook, in either order, as the user chose.
    /// Links they had are replaced and returned; those pairs count as refused.
    pub fn link_books(&self, a: &Book, b: &Book, since: u64) -> Result<Vec<BookLink>, LinkError> {
        let (ebook, audio) = match (side(a), side(b)) {
            (Some(Side::Ebook), Some(Side::Audio)) => (&a.id, &b.id),
            (Some(Side::Audio), Some(Side::Ebook)) => (&b.id, &a.id),
            _ => return Err(LinkError::NotAPair),
        };
        self.edit_links(|links| {
            if [ebook, audio].iter().any(|id| self.book_removed_since(id, since)) {
                return Err(LinkError::Removed);
            }
            if links.of(ebook).is_some_and(|link| link.audio_id == *audio) {
                return Ok(Vec::new());
            }
            let replaced = links.unlink([ebook, audio]);
            for link in &replaced {
                links.dismiss(&link.ebook_id, &link.audio_id);
            }
            links.dismissed.retain(|pair| pair.ebook_id != *ebook || pair.audio_id != *audio);
            links.links.push(BookLink {
                ebook_id: ebook.clone(),
                audio_id: audio.clone(),
                source: LinkSource::Manual,
                created_at: crate::clock::unix_now(),
            });
            Ok(replaced)
        })
    }

    /// Takes `id`'s link away for good: the pair isn't linked or suggested
    /// again by itself. Returns the link there was.
    pub fn unlink_book(&self, id: &str) -> Result<Option<BookLink>, LinkError> {
        self.edit_links(|links| {
            let link = links.unlink([id, id]).pop();
            if let Some(link) = &link {
                links.dismiss(&link.ebook_id, &link.audio_id);
            }
            Ok(link)
        })
    }

    /// Refuses a suggested pair. A pair linked in the meantime stays linked.
    pub fn dismiss_link(&self, ebook_id: &str, audio_id: &str) -> Result<(), LinkError> {
        self.edit_links(|links| {
            if links.of(ebook_id).is_none_or(|link| link.audio_id != audio_id) {
                links.dismiss(ebook_id, audio_id);
            }
            Ok(())
        })
    }

    /// Links the pairs in `index` that are certainly one book
    /// ([`Matcher::certain`]) and returns the new links. Cheap when nothing
    /// `matcher` compares has changed since its last successful call. `since`
    /// is `Store::book_saves` from before `index` was read.
    pub fn auto_link(
        &self,
        matcher: &mut Matcher,
        index: &LibraryIndex,
        since: u64,
    ) -> Result<Vec<BookLink>, LinkError> {
        matcher.sync(index, &self.library_folders());
        if matcher.linked {
            return Ok(Vec::new());
        }
        let pairs = matcher.certain();
        let mut added = Vec::new();
        if !pairs.is_empty() {
            added = self.edit_links(|links| {
                let refused: HashSet<&Pair> = links.dismissed.iter().collect();
                let taken: HashSet<&str> =
                    links.links.iter().flat_map(|link| [link.ebook_id.as_str(), link.audio_id.as_str()]).collect();
                let free = |id: &str| !taken.contains(id) && !self.book_removed_since(id, since);
                let new: Vec<BookLink> = pairs
                    .into_iter()
                    .filter(|pair| !refused.contains(pair) && free(&pair.ebook_id) && free(&pair.audio_id))
                    .map(|pair| BookLink {
                        ebook_id: pair.ebook_id,
                        audio_id: pair.audio_id,
                        source: LinkSource::Auto,
                        created_at: crate::clock::unix_now(),
                    })
                    .collect();
                links.links.extend_from_slice(&new);
                Ok(new)
            })?;
        }
        matcher.linked = true;
        Ok(added)
    }

    /// Drops deleted books' links and refused pairs.
    pub(crate) fn remove_books_from_links(&self, ids: &[String]) -> Result<(), LinkError> {
        if !self.paths().data.join(FILE).exists() {
            return Ok(());
        }
        let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let gone = |ebook: &str, audio: &str| ids.contains(ebook) || ids.contains(audio);
        self.edit_links(|links| {
            links.links.retain(|link| !gone(&link.ebook_id, &link.audio_id));
            links.dismissed.retain(|pair| !gone(&pair.ebook_id, &pair.audio_id));
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
