//! Which folders the scan lists as one audiobook (`library::audiobook`).
//!
//! `scan` finds each folder with tracks directly in it, and `settle` decides
//! what it is, reading only files the last scan didn't. New folders are read
//! later (`Settled::Later`), like other new books, so a large audio library
//! doesn't hold up the rest. A folder keeps its book while a passing failure
//! hides part of it.
use super::scan::stamp;
use super::*;
use crate::library::audio;
use crate::library::audiobook::{AudioBookMeta, MAX_TRACKS, TrackFile, may_be_one_book, total_stamp};

/// A folder with tracks directly in it.
pub(super) struct AudioFolder {
    pub path: PathBuf,
    /// The tracks' file names.
    pub tracks: Vec<String>,
    /// Whether a subfolder holds audio.
    pub nested: bool,
    /// Whether all of it could be listed.
    pub certain: bool,
    /// The picture that would be its cover.
    pub cover: Option<String>,
}

pub(super) enum Settled {
    /// Its files are books of their own. The record, if one was just made,
    /// remembers what was read.
    Files(Option<Book>),
    /// One book, as read.
    Book(Book),
    /// To be read by [`read`]: a new folder, hidden until then, or one read by
    /// an older version, shown as it was.
    Later(Book, Vec<TrackFile>),
}

/// Decides what `folder` is. `old` finds an entry of the last scan. `None`
/// when `cancelled`.
pub(super) fn settle<'a>(
    folder: &AudioFolder,
    old: &impl Fn(&Path) -> Option<&'a Book>,
    reads: &mut usize,
    errors: &mut Vec<String>,
    cancelled: &impl Fn() -> bool,
) -> Option<Settled> {
    let cached = old(&folder.path).filter(|b| b.audio.is_some());
    if folder.nested || folder.tracks.len() > MAX_TRACKS || (folder.certain && folder.tracks.len() < 2) {
        return Some(Settled::Files(None));
    }
    let mut certain = folder.certain;
    let mut files = Vec::with_capacity(folder.tracks.len());
    for name in &folder.tracks {
        if cancelled() {
            return None;
        }
        let path = folder.path.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => match stamp(&meta) {
                Ok(stamp) => files.push(TrackFile { name: name.clone(), stamp }),
                Err(_) => certain = false,
            },
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => certain = false,
        }
    }
    if !certain {
        // Guessing from part of a folder would swap the book for its files.
        return Some(match cached.filter(|b| b.available) {
            Some(book) => Settled::Book(book.clone()),
            None => Settled::Files(None),
        });
    }
    if !may_be_one_book(files.iter().map(|f| &f.stamp), folder.nested) {
        return Some(Settled::Files(None));
    }
    let cover = folder_cover(folder, cached);
    let with_cover = |mut book: Book| {
        set_cover(&mut book, cover.clone());
        book
    };
    if let Some(book) = cached.filter(|b| !b.metadata_pending) {
        let meta = book.audio.as_ref().expect("filtered above");
        if book.metadata.audio_version < audio::VERSION {
            if book.available {
                return Some(Settled::Later(with_cover(book.clone()), files));
            }
        } else if meta.describes(&files) {
            if !meta.is_one_book() {
                return Some(Settled::Files(None));
            }
            let mut book = book.clone();
            book.available = true;
            if meta.named_by_folder {
                // Renamed in the app, which moves the entry as it is.
                book.metadata.title = collections::name(&folder.path);
            }
            return Some(Settled::Book(with_cover(book)));
        }
    } else if files.iter().all(|f| old(&folder.path.join(&f.name)).is_none()) {
        let mut book = crate::library::intake::unread_book(&folder.path, total_stamp(files.iter().map(|f| &f.stamp)));
        // `fingerprint_books` hashes it once it is read.
        book.fingerprint_attempted = false;
        book.metadata.title = collections::name(&folder.path);
        book.audio = Some(Box::default());
        return Some(Settled::Later(with_cover(book), files));
    }
    let ahead = &mut audio::ReadAhead::default();
    let book = with_cover(read(&folder.path, &files, cached, ahead, reads, errors, cancelled)?);
    Some(if book.available { Settled::Book(book) } else { Settled::Files(Some(book)) })
}

/// The stamp of `folder`'s cover picture, with the one stat it takes. A
/// passing failure keeps what `cached` had.
fn folder_cover(folder: &AudioFolder, cached: Option<&Book>) -> Option<TrackFile> {
    let name = folder.cover.as_ref()?;
    match std::fs::symlink_metadata(folder.path.join(name)) {
        Ok(meta) if meta.is_file() => stamp(&meta).ok().map(|stamp| TrackFile { name: name.clone(), stamp }),
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => cached.and_then(|b| b.audio.as_ref()?.cover.clone()),
    }
}

/// Gives a folder's book its cover picture, and says whether it has art.
fn set_cover(book: &mut Book, cover: Option<TrackFile>) {
    let Some(audio) = &mut book.audio else { return };
    audio.cover = cover;
    let art = audio.cover_track().is_some() || audio.cover.is_some();
    book.metadata.cover = art.then(|| audio::COVER.to_owned());
}

/// The book of a linked folder with these files, whose app has listed it. Its
/// new and changed files are read, unless `names_only`: reading them may
/// download them whole. Not available when `files` don't make one book.
/// `cached` is the folder's book until now, wherever it was. Fails when a file
/// can't be read for now, and in any way when `cancelled`; the next call goes on
/// from what `ahead` has.
pub fn linked_folder_book(
    path: &Path,
    files: &[TrackFile],
    cover: Option<TrackFile>,
    names_only: bool,
    cached: Option<&Book>,
    ahead: &mut audio::ReadAhead,
    cancelled: &impl Fn() -> bool,
) -> Result<Book> {
    let book = if names_only {
        let meta = AudioBookMeta::listed(files.to_vec());
        let mut book = crate::library::intake::unread_book(path, meta.stamp());
        book.metadata = Metadata {
            title: collections::name(path),
            synopsis: Some(false),
            audio_version: audio::VERSION,
            version: Metadata::VERSION,
            ..Metadata::default()
        };
        book.available = meta.is_one_book();
        book.metadata_pending = false;
        book.audio = Some(Box::new(meta));
        book
    } else {
        let mut errors = Vec::new();
        let known = cached.map(|b| Book { path: path.to_owned(), available: false, ..b.clone() });
        let timed_out = || std::io::Error::from(std::io::ErrorKind::TimedOut);
        let book = read(path, files, known.as_ref(), ahead, &mut 0, &mut errors, cancelled);
        anyhow::ensure!(errors.is_empty(), "{}", errors.join("; "));
        book.ok_or_else(timed_out)?
    };
    Ok(with_cover(&book, cover).unwrap_or(book))
}

/// `book` with `cover` as its folder's picture, if that isn't what it has.
pub fn with_cover(book: &Book, cover: Option<TrackFile>) -> Option<Book> {
    let audio = book.audio.as_ref().filter(|audio| audio.cover != cover)?;
    let before = audio.external_cover().cloned();
    let mut book = book.clone();
    set_cover(&mut book, cover);
    if book.audio.as_ref().and_then(|audio| audio.external_cover()) != before.as_ref() {
        book.cover = Cover::Pending;
    }
    Some(book)
}

/// The folder's book with its new and changed files read, keeping `cached`'s
/// identity. Not available when `files` don't make one book.
pub(super) fn read(
    path: &Path,
    files: &[TrackFile],
    cached: Option<&Book>,
    ahead: &mut audio::ReadAhead,
    reads: &mut usize,
    errors: &mut Vec<String>,
    cancelled: &impl Fn() -> bool,
) -> Option<Book> {
    let known = cached
        .filter(|b| !b.metadata_pending && b.metadata.audio_version >= audio::VERSION)
        .and_then(|b| Some((b.audio.as_deref()?, &b.metadata)));
    let mut failed = Vec::new();
    let (meta, metadata): (AudioBookMeta, Metadata) =
        audio::read_folder(path, files, known, ahead, reads, &mut failed, cancelled)?;
    let incomplete = !failed.is_empty();
    failed.into_iter().for_each(|e| super::types::push_error(errors, e));
    if incomplete && let Some(book) = cached.filter(|b| b.available && !b.metadata_pending) {
        return Some(book.clone());
    }
    let stamp = meta.stamp();
    let mut book = match cached {
        Some(cached) => cached.clone(),
        None => crate::library::intake::unread_book(path, stamp.clone()),
    };
    let same_cover =
        known.is_some_and(|(old, _)| old.cover_track().map(|t| &t.file) == meta.cover_track().map(|t| &t.file));
    if book.stamp != stamp || !same_cover {
        book.cover = Cover::Pending;
    }
    // A changed folder hashes anew. One still to be read keeps what the scan
    // made of these files, when it looked like a moved book.
    if book.fingerprint.is_empty() || !cached.is_some_and(|b| b.metadata_pending) {
        (book.fingerprint, book.fingerprint_attempted) = (String::new(), false);
    }
    book.legacy_id = book_id_with_size(path, stamp.size).unwrap_or_default();
    book.available = meta.is_one_book();
    book.metadata_pending = false;
    book.error = None;
    book.stamp = stamp;
    book.metadata = metadata;
    let cover = cached.and_then(|b| b.audio.as_ref()?.cover.clone());
    book.audio = Some(Box::new(meta));
    set_cover(&mut book, cover);
    Some(book)
}
