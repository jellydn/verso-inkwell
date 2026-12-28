//! Folder audiobooks in a chosen folder: which listed folders may be one book,
//! and reading their tracks.
//!
//! The core decides what makes one book (`verso_core::library::audiobook`).
//! Here a folder's listing stands in for the disk. Only one that has all of the
//! folder and what is below it can make or change a book, as part of a folder
//! looks like another book. Only a complete listing of the chosen folder can
//! drop one, or tell that a new one isn't a known one that moved.
//! The folder gets a [`Route`] with [`AudioFiles`], whose display path is the
//! folder; its tracks open at the file names below that. It waits hidden until
//! its tags are read, then [`Discovery::settle_folder`] shows the book in place
//! of its files, or remembers that they are books of their own.
//!
//! Tags are read only in the phone's own storage ([`on_device`]). Another
//! app's provider may download a whole file to give its first bytes, so those
//! audiobooks are known by their listing alone: names, no times, no tags.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use verso_core::library::audiobook::{AudioBookMeta, TrackFile, cover_rank, is_too_short_to_link, may_be_one_book};
use verso_core::library::format::{TextFiles, is_audio_name, is_track_name};
use verso_core::library::worker::audio_folders;
use verso_core::library::{Book, Metadata, audio, fingerprint, intake, source};
use verso_core::lock::MutexExt;

use super::discovery::{Discovery, Found, Incoming, Key, LeftOut, Listed, leave_out, tree_key};
use super::{Directory, LinkedDocument, Links, Route, stamp_of};
use crate::import::{self, Unread};
use crate::{AudioLimit, ImportError};

/// The most audio files linked folders add in all. What is there already stays.
const MAX_FILES: usize = 20_000;
/// The longest name and document ID of an audio file, in bytes.
const MAX_NAME: usize = 1 << 10;
const MAX_ID: usize = 8 << 10;
/// The files of a folder read before the import thread's other work has its
/// turn. Each is opened twice, for its tags and for the fingerprint.
const TURN: usize = 32;

/// What a [`Route`] to a folder of tracks knows of it. Its document has no ID,
/// only the folder's name and place, and the files' total size and last change.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct AudioFiles {
    /// The files that may be tracks, by name; at least two, but for a
    /// [sound](Self::sound). Their `folders` are the folder itself.
    pub files: Vec<LinkedDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<LinkedDocument>,
    /// They were read and are no book together: books of their own, or too
    /// short in all. Also set for a [sound](Self::sound).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub split: bool,
    /// The IDs of files of a split folder that aren't books either: all of
    /// them when they are one book that is too short.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<String>,
}

impl AudioFiles {
    /// A song, a voice note or a ringtone, remembered in place of its single route so that
    /// no start of the app reads it again. The only kind with one file.
    pub fn sound(document: LinkedDocument) -> Self {
        Self { ignored: vec![document.id.clone()], files: vec![document], cover: None, split: true }
    }

    pub fn tracks(&self) -> Vec<TrackFile> {
        self.files.iter().map(track_file).collect()
    }

    /// The track or cover picture shown as `name`.
    pub fn file(&self, name: &str) -> Option<&LinkedDocument> {
        self.files.iter().chain(&self.cover).find(|document| document.file_name() == name)
    }

    /// Where the folder is, below the chosen one that shows it.
    pub fn place(&self) -> &[String] {
        self.files.first().map_or(&[], |file| &file.folders)
    }

    /// Whether the files look as they did, wherever they are now.
    fn same_files(&self, files: &[LinkedDocument]) -> bool {
        self.files.len() == files.len()
            && self
                .files
                .iter()
                .zip(files)
                .all(|(a, b)| (a.file_name(), a.size, a.modified_ms) == (b.file_name(), b.size, b.modified_ms))
    }
}

impl Route {
    /// Whether this is a folder audiobook, or may be one once it is read.
    pub(super) fn may_be_audiobook(&self) -> bool {
        self.audio.as_ref().is_some_and(|audio| !audio.split)
    }

    /// Whether this is a single audio file.
    pub(super) fn is_audio_file(&self) -> bool {
        self.audio.is_none() && is_audio_name(&self.document.file_name())
    }

    /// Whether `book` is what a read of this folder's files gave.
    pub(super) fn describes(&self, book: &Book) -> bool {
        let known = self.audio.as_ref().zip(book.audio.as_ref());
        !book.metadata_pending
            && book.metadata.audio_version >= audio::VERSION
            && known.is_some_and(|(files, meta)| meta.describes(&files.tracks()))
    }
}

fn track_file(document: &LinkedDocument) -> TrackFile {
    TrackFile { name: document.file_name(), stamp: stamp_of(document.size.unwrap_or_default(), document.modified_ms) }
}

/// Whether a provider's documents are in the phone's own storage, SD cards
/// included, so that opening one fetches nothing.
pub(crate) fn on_device(authority: &str) -> bool {
    matches!(
        authority,
        "com.android.externalstorage.documents"
            | "com.android.providers.downloads.documents"
            | "com.android.providers.media.documents"
    )
}

/// Whether an audio document's name and ID are of a sane length.
pub(super) fn is_bounded(document: &LinkedDocument) -> bool {
    document.name.len() <= MAX_NAME && document.id.len() <= MAX_ID
}

/// How many more audio files may be added.
pub(super) fn room(directory: &Directory) -> usize {
    let count = |route: &Route| match &route.audio {
        Some(audio) => audio.files.len(),
        None => usize::from(route.is_audio_file()),
    };
    MAX_FILES.saturating_sub(directory.routes.values().map(count).sum())
}

/// What a document known by its listing alone is recognized by.
pub(super) fn listed_fingerprint(document: &LinkedDocument) -> String {
    of_listing(std::slice::from_ref(document))
}

fn of_listing(files: &[LinkedDocument]) -> String {
    let names: Vec<String> = files.iter().map(LinkedDocument::file_name).collect();
    fingerprint::of_listing(names.iter().zip(files).map(|(name, file)| (name.as_str(), file.size, file.id.as_str())))
}

/// The book of a single audio file that isn't read.
pub(super) fn listed_book(path: &Path, route: &Route) -> Book {
    let mut book = intake::unread_book(path, route.stamp());
    book.metadata.synopsis = Some(false);
    book.metadata.audio_version = audio::VERSION;
    book.metadata.version = Metadata::VERSION;
    book.metadata_pending = false;
    book.fingerprint = listed_fingerprint(&route.document);
    book
}

/// A listed folder that may be one book.
struct Group {
    authority: String,
    /// The chosen folders it is in, with its place in each.
    places: Vec<(String, Vec<String>)>,
    files: Vec<LinkedDocument>,
    cover: Option<LinkedDocument>,
}

/// What a batch does to folder audiobooks, besides their routes.
#[derive(Default)]
pub(super) struct Folders {
    /// Documents that are no books of their own.
    pub claimed: HashSet<Key>,
    /// Known books in a new place, or with another cover picture.
    pub changed: Incoming,
    /// Books that are none any more.
    pub dropped: Vec<PathBuf>,
    /// Known books that are as they were.
    pub shown: Vec<PathBuf>,
    pub unread: Vec<PathBuf>,
    /// Folders that may be known ones, moved: only a complete listing tells.
    pub waiting: u32,
}

/// The folders listed to their end with nothing against being one book.
fn groups(found: &BTreeMap<Key, Found>, listed: &Listed, text: &TextFiles) -> Vec<Group> {
    type Place<'a> = (&'a str, &'a [String]);
    let mut tracks: BTreeMap<Place, Vec<(&Key, &LinkedDocument)>> = BTreeMap::new();
    let mut covers: HashMap<Place, (usize, &LinkedDocument)> = HashMap::new();
    let mut nested: HashSet<Place> = HashSet::new();
    for (key, found) in found {
        let document = &found.document;
        let name = document.file_name();
        let rank = cover_rank(&name).filter(|_| is_bounded(document));
        let is_audio = is_audio_name(&name) && import::linked_name(&name, document.size, text).is_ok();
        if rank.is_none() && !is_audio {
            continue;
        }
        for (uri, folders) in found.places.iter().filter(|(uri, folders)| listed.has(uri, folders)) {
            if !folders.iter().all(|name| intake::is_book_folder(name)) {
                continue;
            }
            let place = (uri.as_str(), folders.as_slice());
            if is_audio {
                nested.extend((0..folders.len()).map(|depth| (place.0, &folders[..depth])));
                if is_track_name(&name) {
                    tracks.entry(place).or_default().push((key, document));
                }
            } else if let Some(rank) = rank
                && covers.get(&place).is_none_or(|(best, _)| rank < *best)
            {
                covers.insert(place, (rank, document));
            }
        }
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut by_file: HashMap<&Key, usize> = HashMap::new();
    for (place, files) in tracks {
        // A second chosen folder that has the same one.
        if let Some(&known) = by_file.get(files[0].0) {
            groups[known].places.push((place.0.to_owned(), place.1.to_vec()));
            continue;
        }
        let stamps: Vec<_> = files.iter().map(|(_, document)| track_file(document).stamp).collect();
        let mut names = HashSet::new();
        if !may_be_one_book(stamps.iter(), nested.contains(&place))
            || !files.iter().all(|(_, document)| names.insert(document.file_name()))
        {
            continue;
        }
        by_file.insert(files[0].0, groups.len());
        let mut documents: Vec<_> = files.iter().map(|(_, document)| (*document).clone()).collect();
        documents.sort_by_key(LinkedDocument::file_name);
        groups.push(Group {
            authority: files[0].0.0.clone(),
            places: vec![(place.0.to_owned(), place.1.to_vec())],
            files: documents,
            cover: covers.get(&place).map(|(_, document)| (*document).clone()),
        });
    }
    groups
}

/// Pairs each group with its route until now: the one at its place, or else
/// the one it has most files of.
fn known_routes(groups: &[Group], directory: &Directory) -> Vec<Option<PathBuf>> {
    let folders = directory.routes.iter().filter_map(|(path, route)| Some((path, (route, route.audio.as_ref()?))));
    let mut left: BTreeMap<&PathBuf, (&Route, &AudioFiles)> =
        folders.filter(|(_, (_, audio))| audio.files.len() > 1).collect();
    let places: HashMap<(&str, &[String]), &PathBuf> = left
        .iter()
        .filter_map(|(path, (route, audio))| Some(((route.grants.first()?.as_str(), audio.place()), *path)))
        .collect();
    let mut known: Vec<Option<PathBuf>> = Vec::with_capacity(groups.len());
    for group in groups {
        let mut at = group.places.iter().filter_map(|(uri, folders)| places.get(&(uri.as_str(), folders.as_slice())));
        let path = at.find(|path| left.contains_key(*path)).copied();
        if let Some(path) = path {
            left.remove(path);
        }
        known.push(path.cloned());
    }
    let mut files: HashMap<(&str, &str), &PathBuf> = HashMap::new();
    for (path, (route, audio)) in &left {
        files.extend(audio.files.iter().map(|file| ((route.authority.as_str(), file.id.as_str()), *path)));
    }
    for (group, known) in groups.iter().zip(&mut known).filter(|(_, known)| known.is_none()) {
        let mut shared: BTreeMap<&PathBuf, usize> = BTreeMap::new();
        for file in &group.files {
            if let Some(path) = files.get(&(group.authority.as_str(), file.id.as_str())) {
                *shared.entry(path).or_default() += 1;
            }
        }
        let most = shared.into_iter().max_by_key(|(_, count)| *count);
        if let Some((path, count)) = most
            && let Some((_, audio)) = left.get(path)
            && count * 2 > audio.files.len()
        {
            left.remove(path);
            *known = Some(path.clone());
        }
    }
    known
}

/// The unmatched known folders of which a batch doesn't show whether they are
/// still there. A new folder with the same files may be one of them.
struct Unseen<'a> {
    files: Vec<&'a AudioFiles>,
    ids: HashSet<(&'a str, &'a str)>,
}

impl<'a> Unseen<'a> {
    fn new(directory: &'a Directory, matched: &HashSet<PathBuf>, found: &BTreeMap<Key, Found>) -> Self {
        let mut unseen = Self { files: Vec::new(), ids: HashSet::new() };
        for (path, route) in &directory.routes {
            let Some(audio) = route.audio.as_ref().filter(|audio| audio.files.len() > 1) else { continue };
            if matched.contains(path) {
                continue;
            }
            unseen.ids.extend(audio.files.iter().map(|file| (route.authority.as_str(), file.id.as_str())));
            if !audio.files.iter().all(|file| found.contains_key(&(route.authority.clone(), file.id.clone()))) {
                unseen.files.push(audio);
            }
        }
        unseen
    }

    /// The same names and sizes are what a fingerprint of the same files needs.
    fn may_be(&self, group: &Group) -> bool {
        let same = |audio: &&AudioFiles| {
            audio.files.len() == group.files.len()
                && audio.files.iter().zip(&group.files).all(|(a, b)| (a.file_name(), a.size) == (b.file_name(), b.size))
        };
        group.files.iter().any(|file| self.ids.contains(&(group.authority.as_str(), file.id.as_str())))
            || self.files.iter().any(same)
    }
}

/// Brings `directory`'s folder audiobooks in line with the listings of a
/// batch, as far as they go to a folder's end. Reads nothing: a new or changed one is left to the queue.
pub(super) fn update(
    links: &Links,
    found: &BTreeMap<Key, Found>,
    listed: &Listed,
    directory: &mut Arc<Directory>,
    books: &HashMap<&Path, &Book>,
    text: &TextFiles,
    left_out: &mut LeftOut,
) -> Result<Folders, ImportError> {
    let mut result = Folders::default();
    let complete = &listed.complete;
    let groups = groups(found, listed, text);
    let known = known_routes(&groups, directory);
    let mut room = room(directory);
    let matched: HashSet<PathBuf> = known.iter().flatten().cloned().collect();
    let stale: HashSet<PathBuf> =
        links.stale.lock_unpoisoned().iter().filter_map(|path| path.parent().map(Path::to_owned)).collect();
    // Whether the file of a sound's route is as it was, when it is listed.
    let same_sound = |route: &Route, audio: &AudioFiles| {
        let [file] = audio.files.as_slice() else { return None };
        let found = found.get(&(route.authority.clone(), file.id.clone()))?;
        Some((found, audio.same_files(std::slice::from_ref(&found.document))))
    };
    // A changed one may be a book now, also in a folder whose listing isn't complete.
    let changed_sound = |route: &Route| {
        route.audio.as_ref().and_then(|audio| same_sound(route, audio)).is_some_and(|(found, same)| {
            let is_known = || found.places.iter().any(|(uri, folders)| listed.has(uri, folders));
            !same && (!is_track_name(&found.document.file_name()) || is_known())
        })
    };
    // Before the new ones, whose files may have been in these.
    let lost: Vec<PathBuf> = directory
        .routes
        .iter()
        .filter(|(path, route)| {
            route.audio.as_ref().is_some_and(|audio| !same_sound(route, audio).is_some_and(|(_, same)| same))
                && !matched.contains(*path)
                && (route.grants.iter().any(|uri| complete.contains(uri)) || changed_sound(route))
        })
        .map(|(path, _)| path.clone())
        .collect();
    for path in lost {
        let routes = &mut Arc::make_mut(directory).routes;
        let route = routes.get_mut(&path).expect("listed above");
        let is_changed = changed_sound(route);
        route.grants.retain(|uri| !complete.contains(uri));
        if route.grants.is_empty() || is_changed {
            routes.remove(&path);
            if books.get(path.as_path()).is_some_and(|book| book.available) {
                result.dropped.push(path);
            }
        }
    }
    let unseen = Unseen::new(directory, &matched, found);
    let is_waiting = |(group, prior): (&Group, &Option<PathBuf>)| {
        prior.is_none() && !group.places.iter().any(|(uri, _)| complete.contains(uri)) && unseen.may_be(group)
    };
    let waiting: Vec<bool> = groups.iter().zip(&known).map(is_waiting).collect();
    for ((group, prior), waiting) in groups.into_iter().zip(known).zip(waiting) {
        // Its files aren't books of their own either.
        let ids = |group: &Group| -> Vec<Key> {
            group.files.iter().map(|file| (group.authority.clone(), file.id.clone())).collect()
        };
        if waiting {
            result.waiting += 1;
            result.claimed.extend(ids(&group));
            continue;
        }
        let old = prior.as_ref().and_then(|path| directory.routes.get(path)).cloned();
        if old.is_none() {
            if group.files.len() > room {
                let name = group.places[0].1.last().unwrap_or(&group.files[0].name);
                leave_out(left_out, AudioLimit::Files, name.clone());
                result.claimed.extend(ids(&group));
                continue;
            }
            room -= group.files.len();
        }
        let mut grants = old.as_ref().map(|route| route.grants.clone()).unwrap_or_default();
        grants.retain(|uri| !complete.contains(uri) || group.places.iter().any(|(at, _)| at == uri));
        for (uri, _) in &group.places {
            if !grants.contains(uri) {
                grants.push(uri.clone());
            }
        }
        let folders = match group.places.iter().find(|(uri, _)| *uri == grants[0]) {
            Some((_, folders)) => folders.clone(),
            None => old.as_ref().and_then(|route| Some(route.audio.as_ref()?.place().to_vec())).unwrap_or_default(),
        };
        let mut files = group.files;
        files.iter_mut().for_each(|file| file.folders.clone_from(&folders));
        let same =
            |audio: &&AudioFiles| audio.same_files(&files) && prior.as_ref().is_some_and(|path| !stale.contains(path));
        let read = old.as_ref().and_then(|route| route.audio.as_ref()).filter(same);
        let (split, ignored) = match read {
            // The IDs may be new ones.
            Some(audio) if audio.split => (true, ids_as_now(audio, &files)),
            _ => (false, Vec::new()),
        };
        let unchanged = read.is_some();
        let route = folder_route(directory, group.authority, grants, folders, files, group.cover, (split, ignored));
        let tree = tree_key(&route.grants[0]);
        let stays = old.as_ref().zip(prior.as_ref()).is_some_and(|(old, path)| {
            (&old.document.folders, &old.document.name) == (&route.document.folders, &route.document.name)
                && source::folder(path).is_some_and(|(root, _)| root == links.tree_root(&tree))
        });
        let path = match &prior {
            Some(path) if stays => path.clone(),
            _ => links.new_path(directory, &route, &tree)?,
        };
        let book = prior.as_ref().and_then(|path| books.get(path.as_path())).filter(|book| book.available);
        if split {
            result.dropped.extend(book.map(|book| book.path.clone()));
        } else {
            let cover = route.audio.as_ref().and_then(|audio| audio.cover.as_ref()).map(track_file);
            if let Some(book) = book {
                let mut next = audio_folders::with_cover(book, cover);
                if !stays {
                    let mut moved = next.unwrap_or_else(|| (*book).clone());
                    moved.path.clone_from(&path);
                    // The index finds them again by the old path.
                    (moved.id, moved.annotation_id) = (String::new(), String::new());
                    if moved.audio.as_ref().is_some_and(|audio| audio.named_by_folder) {
                        moved.metadata.title.clone_from(&route.document.name);
                    }
                    next = Some(moved);
                }
                result.changed.extend(next.map(|next| (prior.clone().filter(|_| !stays), next)));
                result.shown.push(path.clone());
            }
            if !(unchanged && book.is_some_and(|book| route.describes(book))) {
                result.unread.push(path.clone());
            }
        }
        let routes = &mut Arc::make_mut(directory).routes;
        if let Some(prior) = &prior {
            routes.remove(prior);
        }
        routes.insert(path, route);
    }
    for route in directory.routes.values() {
        let Some(audio) = &route.audio else { continue };
        let ids = audio.files.iter().map(|file| &file.id).filter(|id| !audio.split || audio.ignored.contains(id));
        result.claimed.extend(ids.map(|id| (route.authority.clone(), id.clone())));
    }
    Ok(result)
}

/// The IDs that `files`, the same as `audio`'s, have for its ignored ones.
fn ids_as_now(audio: &AudioFiles, files: &[LinkedDocument]) -> Vec<String> {
    let both = audio.files.iter().zip(files);
    both.filter(|(old, _)| audio.ignored.contains(&old.id)).map(|(_, new)| new.id.clone()).collect()
}

fn folder_route(
    directory: &Directory,
    authority: String,
    grants: Vec<String>,
    folders: Vec<String>,
    files: Vec<LinkedDocument>,
    cover: Option<LinkedDocument>,
    (split, ignored): (bool, Vec<String>),
) -> Route {
    let (name, parent) = match folders.split_last() {
        Some((name, parent)) => (name.clone(), parent.to_vec()),
        // The chosen folder itself, whose label can be anything.
        None => {
            let label = directory.folders.iter().find(|folder| folder.uri == grants[0]).map(|f| f.label.trim());
            let label = label.unwrap_or_default().replace(['/', '\\'], " ");
            let usable = intake::is_book_folder(&label) && label.len() <= MAX_NAME;
            (if usable { label } else { "Audiobook".to_owned() }, Vec::new())
        }
    };
    let size = files.iter().fold(0u64, |sum, file| sum.saturating_add(file.size.unwrap_or_default()));
    let document = LinkedDocument {
        id: String::new(),
        folders: parent,
        name,
        size: Some(size),
        modified_ms: files.iter().filter_map(|file| file.modified_ms).max(),
        mime_type: None,
    };
    let audio = Some(AudioFiles { files, cover, split, ignored });
    Route { authority, document, grants, size, previous: None, audio }
}

/// What was read so far of a folder audiobook, kept between the turns of
/// [`Discovery::read_folder`] and across stops, until the book is read.
#[derive(Default)]
pub(super) struct PartRead {
    files: Vec<TrackFile>,
    tags: audio::ReadAhead,
    hash: Option<fingerprint::FolderHash>,
    /// Whether the files can only be streamed, once the first was opened.
    streams: Option<bool>,
    /// The files that were known as changed under their old date.
    stale: HashSet<String>,
}

impl PartRead {
    /// Forgets what isn't about `files` as they are now.
    fn renew(&mut self, files: &[TrackFile], stale: HashSet<String>) {
        if self.files != files {
            self.files = files.to_vec();
            self.hash = None;
        }
        for name in stale.difference(&self.stale) {
            self.tags.forget(name);
            self.hash = None;
        }
        self.stale = stale;
    }
}

impl Discovery {
    /// Reads some of a folder's new and changed tracks, [`TURN`] at most, and
    /// gives the book after the last ones. It isn't available when they aren't
    /// one book.
    pub(super) fn read_folder(&mut self, path: &Path, route: &Route, books: &[Book]) -> Result<Option<Book>, Unread> {
        if let Ok(directory) = self.links.directory() {
            let directory = directory.lock_unpoisoned();
            self.parts.retain(|path, _| directory.routes.contains_key(path));
        }
        let mut part = self.parts.remove(path).unwrap_or_default();
        let result = self.read_part(path, route, books, &mut part);
        if !matches!(result, Ok(Some(_))) {
            self.parts.insert(path.to_owned(), part);
        }
        result
    }

    fn read_part(
        &self,
        path: &Path,
        route: &Route,
        books: &[Book],
        part: &mut PartRead,
    ) -> Result<Option<Book>, Unread> {
        let Some(audio) = &route.audio else { return Err(Unread::Refused(ImportError::UnsupportedFormat)) };
        let (links, stops) = (&self.links, self.stops);
        let stopped = || links.stops() != stops;
        // Asked before each file.
        let asked = Cell::new(0);
        let halted = || {
            asked.set(asked.get() + 1);
            stopped() || asked.get() > TURN
        };
        let ended = |error| match error {
            _ if stopped() => Err(Unread::Stopped),
            _ if asked.get() > TURN => Ok(None),
            error => Err(import::unreadable(error)),
        };
        let files = audio.tracks();
        let changed = |stale: &PathBuf| Some(stale.strip_prefix(path).ok()?.to_str()?.to_owned());
        let stale = links.stale.lock_unpoisoned().iter().filter_map(changed).collect();
        part.renew(&files, stale);
        let mut names_only = !on_device(&route.authority);
        // What is read now becomes what is expected, as with a single file.
        *links.pending.lock_unpoisoned() = Some((path.to_owned(), route.clone()));
        let _reading = Reading(links);
        if !names_only {
            // The first one also tells how the provider is.
            names_only = match part.streams {
                Some(streams) => streams,
                None => match source::open(&path.join(&files[0].name)) {
                    Ok(_) => false,
                    Err(error) if error.kind() == io::ErrorKind::NotSeekable => true,
                    Err(error) => return Err(Unread::Provider(error)),
                },
            };
            part.streams = Some(names_only);
        }
        let known = books.iter().find(|book| book.path == path && book.audio.is_some()).cloned().map(|mut book| {
            // One found changed is read again, also when it is listed as before.
            if let Some(meta) = &mut book.audio {
                meta.tracks.retain(|track| !part.stale.contains(&track.file.name));
            }
            book
        });
        let cover = audio.cover.as_ref().map(track_file);
        let (known, tags) = (known.as_ref(), &mut part.tags);
        let mut book = match audio_folders::linked_folder_book(path, &files, cover, names_only, known, tags, &halted) {
            Ok(book) => book,
            Err(error) => return ended(error),
        };
        // One too short isn't shown, only remembered.
        if book.available && !is_short(&book) {
            book.fingerprint = if names_only {
                of_listing(&audio.files)
            } else {
                let hash = part.hash.get_or_insert_with(|| fingerprint::FolderHash::new(files.iter()));
                match hash.read(path, &halted) {
                    Ok(fingerprint) => fingerprint,
                    Err(error) => return ended(error),
                }
            };
        }
        book.fingerprint_attempted = true;
        Ok(Some(book))
    }

    /// Takes a folder that was read into `directory`: its book in place of its
    /// files, or the files in place of a book. Queues the files to be read. A
    /// book that is too short goes, and so do its files.
    pub(super) fn settle_folder(
        &mut self,
        directory: &mut Arc<Directory>,
        book: Book,
        incoming: &mut Incoming,
        missing: &mut Vec<PathBuf>,
    ) {
        let path = book.path.clone();
        // One listed again since is read again.
        let Some(route) =
            directory.routes.get(&path).filter(|route| route.may_be_audiobook() && route.describes(&book))
        else {
            return;
        };
        let (route, meta) = (route.clone(), book.audio.clone().unwrap_or_default());
        let files = route.audio.as_ref().map(|audio| audio.files.clone()).unwrap_or_default();
        self.links.stale.lock_unpoisoned().retain(|stale| stale.parent() != Some(&path));
        let ids: HashSet<&str> = files.iter().map(|file| file.id.as_str()).collect();
        let mut singles: HashMap<String, PathBuf> = HashMap::new();
        for (path, single) in &directory.routes {
            if single.audio.is_none()
                && single.authority == route.authority
                && ids.contains(single.document.id.as_str())
            {
                singles.insert(single.document.id.clone(), path.clone());
            }
        }
        let links = self.links.clone();
        let is_short = is_short(&book);
        if book.available && !is_short {
            let routes = &mut Arc::make_mut(directory).routes;
            for path in singles.into_values() {
                routes.remove(&path);
                missing.push(path);
            }
            incoming.push((None, book));
            return;
        }
        missing.push(path.clone());
        let no_book = no_books(&meta);
        let mut ignored = Vec::new();
        for file in files {
            if is_short || no_book.contains(file.file_name().as_str()) {
                if let Some(path) = singles.remove(&file.id) {
                    Arc::make_mut(directory).routes.remove(&path);
                    missing.push(path);
                }
                ignored.push(file.id);
            } else if !singles.contains_key(&file.id) {
                let single = Route {
                    authority: route.authority.clone(),
                    size: file.size.unwrap_or_default(),
                    document: file,
                    grants: route.grants.clone(),
                    previous: None,
                    audio: None,
                };
                let Ok(path) = links.new_path(directory, &single, &tree_key(&single.grants[0])) else { continue };
                Arc::make_mut(directory).routes.insert(path.clone(), single);
                self.read_later(path);
            }
        }
        if let Some(audio) = Arc::make_mut(directory).routes.get_mut(&path).and_then(|route| route.audio.as_mut()) {
            (audio.split, audio.ignored) = (true, ignored);
        }
    }
}

/// Whether `book` is one book, but too short for a linked folder.
fn is_short(book: &Book) -> bool {
    let tracks = book.audio.iter().flat_map(|audio| &audio.tracks);
    book.available && is_too_short_to_link(tracks.map(|track| track.duration_ms))
}

/// The names of a split folder's files that aren't books: damaged or too short.
fn no_books(meta: &AudioBookMeta) -> HashSet<&str> {
    let short = meta.tracks.iter().filter(|track| is_too_short_to_link([track.duration_ms])).map(|track| &track.file);
    meta.ignored.iter().chain(short).map(|file| file.name.as_str()).collect()
}

/// Ends [`Links::pending`] with the read, whatever becomes of it.
struct Reading<'a>(&'a Links);
impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.pending.lock_unpoisoned().take();
    }
}
