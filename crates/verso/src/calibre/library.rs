//! The library as calibre's device: books arrive through `library::intake`
//! under one folder (`Config::folder`, `Calibre` in the first library folder
//! by default) and become library books without a scan. Calibre's `lpath`
//! (`Author/Title - Author.epub`, or the file name alone when its option to
//! use subfolders is off) is the path below that folder, with names that
//! don't fit changed ([`LibraryDevice::place`]). When calibre accepts a new
//! `lpath`, it's told the path the file got, otherwise calibre's own is kept
//! in [`Records`].
//!
//! A book calibre sends again under the same `lpath` and `uuid` (it updated
//! its metadata) replaces the file in place, if it's still the one calibre
//! sent, so the library keeps its reading state. Deletes go through
//! `library::files::delete_book`, like the book menu's.
//!
//! Books calibre put in the folder earlier over USB or MTP are adopted from
//! its `metadata.calibre` when a session starts ([`adopt_usb`]), so calibre
//! doesn't send them again as duplicates.

use super::records::{Record, Records};
use super::session::{Device, Event, Incoming, Space};
use crate::app_store::Store;
use crate::screens::format::intake_error_plain;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use verso_core::library::format::BookFormat;
use verso_core::library::intake::{self, Hasher, PartFile, Reservation};
use verso_core::library::{PathChange, collections, files};

pub struct LibraryDevice {
    store: Store,
    folder: PathBuf,
    path: PathBuf,
    records: Records,
    /// Records changed since they were last saved.
    dirty: bool,
    events: Box<dyn FnMut(Event) + Send>,
}

impl LibraryDevice {
    /// Opens the destination folder, making it the first time, and the
    /// records. The error says why books can't be received.
    pub fn new(store: Store, events: Box<dyn FnMut(Event) + Send>) -> Result<Self, String> {
        let roots = store.library_folders();
        let folder = match store.settings().calibre.folder {
            Some(folder) => folder,
            None => roots
                .first()
                .ok_or_else(|| say(&store, "calibre-err-no-library-folder", &[]))?
                .join(super::DEFAULT_FOLDER),
        };
        let folder = destination(&store, &folder, &roots)?;
        let path = Records::path(&store.root());
        let mut records = Records::load(&path).map_err(|e| {
            log::warn!("calibre: reading {}: {e:#}", path.display());
            say(&store, "calibre-err-records-read", &[])
        })?;
        let pruned = records.prune();
        let adopted = adopt_usb(&mut records, &folder);
        let mut device = Self { store, folder, path, records, dirty: pruned || adopted, events };
        if let Err(message) = device.persist() {
            device.dirty = false;
            return Err(message);
        }
        Ok(device)
    }

    /// Saves the records if they changed; why they couldn't be.
    fn persist(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        self.records.save(&self.path).map_err(|e| {
            log::warn!("calibre: saving {}: {e:#}", self.path.display());
            say(&self.store, "calibre-err-records-save", &[("error", e.to_string())])
        })?;
        self.dirty = false;
        Ok(())
    }

    /// [`Self::persist`], telling the screen when it fails.
    fn persist_or_tell(&mut self) {
        if let Err(message) = self.persist() {
            (self.events)(Event::Message(message));
        }
    }

    /// Where a new book calibre calls `lpath` goes: its folder, which may not
    /// exist yet, and its file name.
    fn place(&self, lpath: &str) -> Result<(PathBuf, String), String> {
        let mut parts: Vec<_> = lpath.split(['/', '\\']).filter(|part| !part.trim().is_empty()).collect();
        let name = intake::sanitize_book_name(parts.pop().unwrap_or_default()).map_err(|e| intake_error_plain(&e))?;
        let mut dir = self.folder.clone();
        for part in parts {
            dir = subfolder(&dir, part);
        }
        if files::in_store_books(&dir) {
            return Err(intake_error_plain(&intake::Error::DestinationHidden));
        }
        Ok((dir, name))
    }

    /// Whether `candidate` is free for a new book: no file or sidecar takes
    /// it, and no record (in any destination) is kept under its `lpath`.
    fn name_free(&self, candidate: &Path) -> anyhow::Result<bool> {
        Ok(!self.records.books.contains_key(&lpath_in(&self.folder, candidate)) && files::target_free(candidate, true)?)
    }

    /// `name` in `dir`, or `Name (2).<ext>` and so on when it's taken.
    fn free_name(&self, dir: &Path, name: &str) -> Result<String, String> {
        let error = |e: anyhow::Error| say(&self.store, "calibre-err-file-name", &[("error", format!("{e:#}"))]);
        if self.name_free(&dir.join(name)).map_err(error)? {
            return Ok(name.to_owned());
        }
        let next = files::next_free_name_where(dir, name.as_ref(), true, |c| self.name_free(c)).map_err(error)?;
        Ok(next.file_name().unwrap_or_default().to_string_lossy().into_owned())
    }

    /// Removes the subfolders that deleting `file` left empty, as calibre does
    /// over USB: it made them for its books.
    fn remove_emptied(&self, file: &Path) {
        let mut changes = Vec::new();
        let mut dir = file.parent();
        while let Some(emptied) = dir.filter(|dir| *dir != self.folder && dir.starts_with(&self.folder)) {
            if std::fs::remove_dir(emptied).is_err() {
                break;
            }
            changes.push(PathChange::Remove(emptied.to_owned()));
            dir = emptied.parent();
        }
        if let Some(kept) = dir.filter(|dir| !changes.is_empty() && files::is_empty(dir)) {
            changes.push(PathChange::AddEmpty(kept.to_owned()));
        }
        if !changes.is_empty()
            && let Some(worker) = self.store.running_library_worker()
        {
            worker.apply_sync(changes);
        }
    }

    /// The record under `lpath`, unless another file took its book's path
    /// since: that record is dropped, so calibre no longer lists the book
    /// and nothing it asks for touches the other file.
    fn record(&mut self, lpath: &str) -> Option<&Record> {
        let record = self.records.books.get(lpath)?;
        if record.replaced() {
            log::info!("calibre: {} was replaced by another file; forgetting its record", record.file.display());
            self.records.books.remove(lpath);
            self.dirty = true;
            return None;
        }
        self.records.books.get(lpath)
    }

    /// The `lpath` and file of a book calibre sends again: recorded under
    /// this `lpath`, with the same `uuid`, and its file still there as sent.
    fn resent(&mut self, lpath: &str, metadata: &Value) -> Option<PathBuf> {
        let record = self.record(lpath)?;
        let uuid = metadata.get("uuid").and_then(Value::as_str)?;
        let same = record.metadata.get("uuid").and_then(Value::as_str) == Some(uuid);
        (same && record.file.is_file()).then(|| record.file.clone())
    }
}

/// The path of `file` below the destination `folder`, as an `lpath`.
fn lpath_in(folder: &Path, file: &Path) -> String {
    file.strip_prefix(folder).unwrap_or(file).to_string_lossy().into_owned()
}

/// The folder in `dir` for calibre's folder `name`: one already there, as it
/// is spelled there (storage that ignores case would open it under calibre's
/// spelling too, and the library would then know its books by two paths), or
/// a name nothing takes. Symlinks and FAT short names count as taken, since
/// the library doesn't look into them.
fn subfolder(dir: &Path, name: &str) -> PathBuf {
    let mut name = intake::fit_folder_name(name);
    let entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    loop {
        let key = files::name_key(&name);
        let same = |e: &&std::fs::DirEntry| files::name_key(&e.file_name().to_string_lossy()) == key;
        let is_dir = |e: &&std::fs::DirEntry| e.file_type().is_ok_and(|kind| kind.is_dir());
        let exact = entries.iter().filter(is_dir).find(|e| e.file_name() == name.as_str());
        if let Some(found) = exact.or_else(|| entries.iter().filter(is_dir).find(same)) {
            return found.path();
        }
        let path = dir.join(&name);
        if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) || name.len() >= 250 {
            return path;
        }
        name.push('_');
    }
}

/// Adds the book files in `dir` and its subfolders to `found`, looking where
/// a library scan does.
fn books_under(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if intake::is_book_folder(&entry.file_name().to_string_lossy()) && !files::is_store_books_folder(&path)
                {
                    books_under(&path, found);
                }
            }
            Ok(kind) if kind.is_file() && BookFormat::from_path(&path).is_some() => found.push(path),
            _ => {}
        }
    }
}

/// Interface text for why a book can't come or go: the screen shows it,
/// and calibre is told it too.
fn say(store: &Store, id: &str, args: &[(&str, String)]) -> String {
    let pairs: Vec<_> = args.iter().map(|(key, value)| (*key, value.as_str().into())).collect();
    store.l10n().fmt(id, &pairs)
}

/// `folder` checked as a library folder, made (and shown in the library)
/// when it's missing.
fn destination(store: &Store, folder: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let inside = roots.iter().any(|root| folder.starts_with(root));
    // Never inside the device store's own folder, which is read-only.
    let made = inside && !folder.exists() && !verso_core::library::files::in_store_books(folder);
    if made {
        std::fs::create_dir_all(folder).map_err(|e| {
            log::warn!("calibre: making {}: {e}", folder.display());
            say(store, "calibre-err-make-folder", &[("folder", collections::name(folder).to_string())])
        })?;
    }
    let checked = intake::validate_destination(&folder.to_string_lossy(), roots, intake::list_names).map_err(|e| {
        say(
            store,
            "calibre-err-folder",
            &[("folder", collections::name(folder).to_string()), ("error", intake_error_plain(&e))],
        )
    })?;
    if made && let Some(worker) = store.running_library_worker() {
        worker.apply_sync(vec![PathChange::AddEmpty(checked.clone())]);
    }
    Ok(checked)
}

/// The file calibre's USB and MTP drivers keep their book list in, at the
/// root of the device's storage, with each book's `lpath` relative to it.
const USB_METADATA: &str = "metadata.calibre";

/// Adopts the books calibre sent to `folder` over USB or MTP, listed in its
/// `metadata.calibre`, so calibre sees them on the device rather than
/// sending them again. Only books in `folder` and its subfolders that no
/// record holds yet; the MTP driver lowercases `lpath`s, so they match
/// regardless of case. The file is only read, and again only once it
/// changed. Whether any record changed.
fn adopt_usb(records: &mut Records, folder: &Path) -> bool {
    let Some(root) = folder.ancestors().find(|dir| dir.join(USB_METADATA).is_file()) else {
        return false;
    };
    let path = root.join(USB_METADATA);
    // The folder too: books already there count once it becomes the
    // destination.
    let stamp = std::fs::metadata(&path).ok().map(|m| {
        let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        // "tree": 0.6.8 and earlier adopted only books directly in the folder,
        // so what they noted must not match.
        format!("tree:{}:{}:{}", folder.display(), m.len(), modified.map_or(0, |d| d.as_secs()))
    });
    if stamp.is_none() || records.usb_adopted == stamp {
        return false;
    }
    let held: std::collections::HashSet<_> = records.books.values().map(|r| r.file.clone()).collect();
    let mut wanted = std::collections::HashMap::new();
    let mut books = Vec::new();
    books_under(folder, &mut books);
    for found in books {
        let file = collections::normalize(&found);
        if held.contains(&file) {
            continue;
        }
        if let Ok(relative) = found.strip_prefix(root) {
            let lpath = relative.to_string_lossy().replace('\\', "/").to_lowercase();
            wanted.insert(lpath, file);
        }
    }
    // Nothing to look up, so the file (hundreds of megabytes for a big
    // library) isn't read.
    if wanted.is_empty() {
        return false;
    }
    let mut adopted = 0;
    let read = each_book(&path, |mut metadata| {
        let lpath = metadata.get("lpath").and_then(Value::as_str).unwrap_or_default().to_lowercase();
        let has_uuid = metadata.get("uuid").and_then(Value::as_str).is_some_and(|u| !u.is_empty());
        let Some(file) = wanted.remove(&lpath).filter(|_| has_uuid) else { return };
        let name = lpath_in(folder, &file);
        if records.books.contains_key(&name) {
            return;
        }
        if let Some(map) = metadata.as_object_mut() {
            // The driver's own cover path and stale size mean nothing here.
            map.remove("cover");
            if let Ok(m) = file.metadata() {
                map.insert("size".into(), m.len().into());
            }
            map.insert("lpath".into(), name.clone().into());
        }
        records.books.insert(name, Record::new(file, super::session::strip(metadata)));
        adopted += 1;
    });
    log::info!("calibre: adopted {adopted} book(s) from {}", path.display());
    if let Err(e) = read {
        log::warn!("calibre: reading {}: {e:#}", path.display());
        return adopted > 0;
    }
    records.usb_adopted = stamp;
    true
}

/// Calls `book` with each book of a `metadata.calibre`, one at a time: each
/// carries its cover thumbnail, and calibre makes those 500 pixels high for
/// a Kindle, so a few thousand books at once don't fit in memory.
fn each_book(path: &Path, book: impl FnMut(Value)) -> anyhow::Result<()> {
    struct Each<F>(F);
    impl<'de, F: FnMut(Value)> serde::de::Visitor<'de> for Each<F> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("calibre's list of books")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(mut self, mut books: A) -> Result<(), A::Error> {
            while let Some(book) = books.next_element()? {
                (self.0)(book);
            }
            Ok(())
        }
    }
    let file = io::BufReader::with_capacity(64 * 1024, File::open(path)?);
    let mut json = serde_json::Deserializer::from_reader(file);
    serde::Deserializer::deserialize_seq(&mut json, Each(book))?;
    Ok(json.end()?)
}

/// A book being received. A write that fails is remembered rather than
/// returned, so the session still reads the book's bytes off the stream
/// and stays in step; [`Device::finish`] reports it.
pub struct Part {
    file: PartFile,
    /// Where a new book goes; made only once the book is in.
    dir: PathBuf,
    name: String,
    format: BookFormat,
    /// The file it replaces.
    replaces: Option<PathBuf>,
    hasher: Hasher,
    reserved: Reservation,
    /// The first bytes, for `intake::sniff`.
    head: Vec<u8>,
    head_len: usize,
    error: Option<io::Error>,
}

impl Write for Part {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.error.is_none() {
            match self.file.write_all(buf) {
                Ok(()) => {
                    self.hasher.update(buf);
                    self.reserved.wrote(buf.len() as u64);
                    let want = self.head_len.saturating_sub(self.head.len()).min(buf.len());
                    self.head.extend_from_slice(&buf[..want]);
                }
                Err(e) => self.error = Some(e),
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Device for LibraryDevice {
    type Part = Part;
    type File = File;

    fn name(&self) -> String {
        crate::platform::device_name().to_owned()
    }

    fn password(&self) -> String {
        self.store.settings().calibre.password
    }

    fn extensions(&self) -> Vec<String> {
        let text = self.store.settings().text_files().show;
        let formats = BookFormat::ALL_EXTENSIONS.iter().filter(|ext| text || **ext != "txt");
        formats.map(|ext| (*ext).to_owned()).collect()
    }

    fn space(&mut self) -> Space {
        match crate::update::download::storage_space(&self.folder) {
            Ok((free, total)) => Space { free: free.saturating_sub(intake::FREE_SPACE_RESERVE), total },
            Err(e) => {
                log::warn!("calibre: reading free space: {e}");
                Space::default()
            }
        }
    }

    fn device_info(&self) -> Value {
        if self.records.device_info.is_object() { self.records.device_info.clone() } else { json!({}) }
    }

    fn set_device_info(&mut self, info: Value) {
        self.records.device_info = info;
        self.dirty = true;
        self.persist_or_tell();
    }

    fn books(&mut self) -> Vec<String> {
        if self.records.prune() {
            self.dirty = true;
            self.persist_or_tell();
        }
        self.records.books.keys().cloned().collect()
    }

    fn book(&self, lpath: &str) -> Option<Value> {
        let mut metadata = self.records.books.get(lpath)?.metadata.clone();
        if let Some(map) = metadata.as_object_mut() {
            map.insert("lpath".into(), lpath.into());
        }
        Some(metadata)
    }

    fn begin(&mut self, book: &Incoming) -> Result<(Part, String), String> {
        if self.store.live_data_edited() {
            return Err(say(
                &self.store,
                "calibre-err-restart-first",
                &[("device", crate::platform::device_name().to_owned())],
            ));
        }
        let mut lpath = book.lpath.to_owned();
        let mut replaces = self.resent(&lpath, book.metadata);
        let mut new = None;
        if replaces.is_none() {
            let (dir, name) = self.place(book.lpath)?;
            // Calibre asks for its own path again, also when names in it
            // were changed to fit.
            let fitted = lpath_in(&self.folder, &dir.join(&name));
            if book.may_rename
                && let Some(file) = self.resent(&fitted, book.metadata)
            {
                (replaces, lpath) = (Some(file), fitted);
            }
            new = Some((dir, name));
        }
        let (dir, name) = match (&replaces, new) {
            (None, Some((dir, name))) => {
                let name = self.free_name(&dir, &name)?;
                if !book.may_rename && self.records.books.contains_key(book.lpath) {
                    return Err(say(
                        &self.store,
                        "calibre-err-name-taken",
                        &[("device", crate::platform::device_name().to_owned())],
                    ));
                }
                if book.may_rename {
                    lpath = lpath_in(&self.folder, &dir.join(&name));
                }
                (dir, name)
            }
            (file, _) => {
                let file = file.as_deref().unwrap_or(&self.folder);
                let dir = file.parent().unwrap_or(&self.folder).to_path_buf();
                (dir, file.file_name().unwrap_or_default().to_string_lossy().into_owned())
            }
        };
        let format =
            BookFormat::from_path(Path::new(&name)).ok_or_else(|| say(&self.store, "calibre-err-format", &[]))?;
        intake::size_limit(format, &name, book.length).map_err(|e| intake_error_plain(&e))?;
        if format == BookFormat::Text {
            intake::text_shown(&self.store.settings().text_files(), &name, book.length)
                .map_err(|e| intake_error_plain(&e))?;
        }
        // A book sent again is written beside its file, which may be in an
        // earlier destination on another volume: a rename can't cross one.
        let folder = replaces.as_deref().and_then(Path::parent).unwrap_or(&self.folder).to_path_buf();
        let reserved = self.store.space().reserve(&folder, book.length).map_err(|e| intake_error_plain(&e))?;
        intake::sweep_stale_parts(&folder);
        let file = intake::create_part(&folder, intake::UPLOAD_PART).map_err(|e| {
            log::warn!("calibre: starting {}: {e}", folder.join(&name).display());
            say(&self.store, "calibre-err-write", &[("error", e.to_string())])
        })?;
        let head_len = intake::header_bytes(format, &name);
        let part = Part {
            file,
            dir,
            name,
            format,
            replaces,
            hasher: Hasher::new(),
            reserved,
            head: Vec::with_capacity(head_len),
            head_len,
            error: None,
        };
        Ok((part, lpath))
    }

    fn finish(&mut self, part: Part, lpath: &str, metadata: Value) -> Result<(), String> {
        let Part { mut file, dir, name, format, replaces, hasher, head, error, .. } = part;
        // Logged rooted, so problem reports hide the book's name.
        let shown = replaces.clone().unwrap_or_else(|| dir.join(&name));
        if let Some(e) = error {
            log::warn!("calibre: writing {}: {e}", shown.display());
            return Err(say(&self.store, "calibre-err-write", &[("error", e.to_string())]));
        }
        intake::sniff(format, &name, &head).map_err(|e| intake_error_plain(&e))?;
        file.sync().map_err(|e| say(&self.store, "calibre-err-write", &[("error", e.to_string())]))?;
        let book_metadata = intake::read_book_metadata(file.path(), format).map_err(|e| intake_error_plain(&e))?;
        // Data edited while the book came in would be saved over by adding
        // it; the scan after a restart finds the file instead.
        if self.store.live_data_edited() {
            return Err(say(
                &self.store,
                "calibre-err-restart-first",
                &[("device", crate::platform::device_name().to_owned())],
            ));
        }
        let placed = match replaces {
            Some(old) => file.finish(&old).map(|()| old),
            None => std::fs::create_dir_all(&dir).and_then(|()| intake::finish_book_part(&mut file, &dir, &name)),
        };
        let target = placed.map_err(|e| {
            log::warn!("calibre: saving {}: {e}", shown.display());
            say(&self.store, "calibre-err-save-book", &[("error", e.to_string())])
        })?;
        self.records.books.insert(lpath.to_owned(), Record::new(collections::normalize(&target), metadata));
        self.dirty = true;
        log::info!("calibre: received {}", target.display());
        let book = intake::library_book(&target, book_metadata, hasher.finish()).map_err(|e| intake_error_plain(&e))?;
        intake::add_book(&self.store, book).map_err(|e| intake_error_plain(&e))?;
        // Unsaved, calibre wouldn't list the book at the next connection.
        self.persist()
    }

    fn update(&mut self, metadata: Value, last: bool) {
        let lpath = metadata.get("lpath").and_then(Value::as_str).unwrap_or_default();
        if let Some(record) = self.records.books.get_mut(lpath) {
            record.metadata = metadata;
            self.dirty = true;
        }
        if last {
            self.persist_or_tell();
        }
    }

    fn delete(&mut self, lpath: &str) -> Result<String, String> {
        let Some(record) = self.record(lpath) else {
            self.persist_or_tell();
            return Ok(String::new());
        };
        let file = record.file.clone();
        let uuid = record.metadata.get("uuid").and_then(Value::as_str).unwrap_or_default().to_owned();
        // Deleting saves the library over data edited by hand, as adding does.
        if self.store.live_data_edited() {
            return Err(say(
                &self.store,
                "calibre-err-restart-first",
                &[("device", crate::platform::device_name().to_owned())],
            ));
        }
        let failed = |e: String| {
            log::warn!("calibre: deleting {}: {e}", file.display());
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            say(&self.store, "calibre-err-delete", &[("name", name), ("error", e)])
        };
        let worker = self.store.running_library_worker();
        let book = worker.as_ref().and_then(|worker| worker.current().books.iter().find(|b| b.path == file).cloned());
        match (&worker, book) {
            (Some(worker), Some(book)) => {
                let deletion = files::delete_book(&book, &self.store).map_err(|e| failed(format!("{e:#}")))?;
                worker.apply_sync(deletion.changes);
            }
            // Not in the library yet: the file alone, which the next scan
            // would otherwise find.
            _ => match std::fs::remove_file(&file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(e.to_string())),
                _ => {}
            },
        }
        self.remove_emptied(&file);
        self.records.books.remove(lpath);
        self.dirty = true;
        self.persist_or_tell();
        Ok(uuid)
    }

    fn open(&mut self, lpath: &str) -> Option<(File, u64)> {
        let file = File::open(&self.record(lpath)?.file).ok()?;
        let len = file.metadata().ok()?.len();
        Some((file, len))
    }

    fn event(&mut self, event: Event) {
        (self.events)(event);
    }
}

impl Drop for LibraryDevice {
    /// Metadata calibre streamed without its last record still gets saved.
    fn drop(&mut self) {
        self.persist_or_tell();
    }
}

#[cfg(test)]
mod tests;
