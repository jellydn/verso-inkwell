use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use verso_core::device::Waker;
use verso_core::library::worker::{CoverPause, Worker};

struct Env {
    _dir: tempfile::TempDir,
    library: PathBuf,
    store: Store,
    worker: Worker,
    _pause: CoverPause,
    free: Arc<AtomicU64>,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library");
        std::fs::create_dir_all(&library).unwrap();
        let store = Store::at(dir.path().join("data"));
        store.save_library_folders(vec![library.clone()]).unwrap();
        let worker = store.library_worker(Waker::new(|| {}));
        let started = Instant::now();
        while !worker.take_status().is_some_and(|status| !status.working) {
            assert!(started.elapsed() < Duration::from_secs(10), "initial scan timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pause = worker.pause_covers();
        let free = Arc::new(AtomicU64::new(500 * 1024 * 1024));
        store.with_space_free(Arc::new({
            let free = free.clone();
            move |_| Ok(free.load(Ordering::SeqCst))
        }));
        let library = collections::normalize(&library);
        Self { _dir: dir, library, store, worker, _pause: pause, free, events: Default::default() }
    }

    fn device(&self) -> LibraryDevice {
        let events = self.events.clone();
        LibraryDevice::new(self.store.clone(), Box::new(move |event| events.lock().unwrap().push(event))).unwrap()
    }

    fn folder(&self) -> PathBuf {
        self.library.join(crate::calibre::DEFAULT_FOLDER)
    }
}

fn epub() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reader.epub")).unwrap()
}

/// Sends `bytes` the way the session does, returning the `lpath` calibre
/// is told.
fn send(device: &mut LibraryDevice, lpath: &str, uuid: &str, may_rename: bool, bytes: &[u8]) -> Result<String, String> {
    let metadata = json!({ "uuid": uuid, "title": "Book", "lpath": lpath });
    let incoming = Incoming { lpath, length: bytes.len() as u64, metadata: &metadata, may_rename };
    let (mut part, lpath) = device.begin(&incoming)?;
    // In small pieces, as calibre's packets arrive.
    for chunk in bytes.chunks(3) {
        part.write_all(chunk).unwrap();
    }
    device.finish(part, &lpath, json!({ "uuid": uuid, "title": "Book", "lpath": lpath }))?;
    Ok(lpath)
}

fn listed(device: &mut LibraryDevice) -> Vec<(String, String)> {
    let books: Vec<_> = device.books().iter().map(|lpath| device.book(lpath).unwrap()).collect();
    books.iter().map(|b| (b["lpath"].as_str().unwrap().to_owned(), b["uuid"].as_str().unwrap().to_owned())).collect()
}

#[test]
fn received_books_join_the_library_and_are_listed_back_under_their_lpath() {
    let env = Env::new();
    let mut device = env.device();
    let folder = env.folder();
    assert!(env.worker.current().empty_folders.contains(&folder), "the new folder shows in the library");

    // Calibre's option to use subfolders is off: the file name alone.
    assert_eq!(send(&mut device, "Book.epub", "u1", true, &epub()).unwrap(), "Book.epub");
    let book = env.worker.current().books.iter().find(|b| b.path == folder.join("Book.epub")).cloned().unwrap();
    // Calibre sends a book again after updating its metadata: same lpath
    // and uuid, so it replaces the file and keeps the book.
    assert_eq!(send(&mut device, "Book.epub", "u1", true, &epub()).unwrap(), "Book.epub");
    // Another book of the same name gets a free one.
    assert_eq!(send(&mut device, "Book.epub", "u2", true, &epub()).unwrap(), "Book (2).epub");
    // A calibre that can't take another lpath keeps its own.
    assert_eq!(send(&mut device, "Third/Book.epub", "u3", false, &epub()).unwrap(), "Third/Book.epub");
    // ...but not one another book holds.
    assert!(send(&mut device, "Third/Book.epub", "u4", false, &epub()).is_err());

    let index = env.worker.current();
    let in_folder: Vec<_> = index.books.iter().filter(|b| b.path.starts_with(&folder)).collect();
    assert_eq!(in_folder.len(), 3, "{in_folder:?}");
    assert_eq!(index.books.iter().find(|b| b.path == book.path).unwrap().id, book.id);
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["Book (2).epub", "Book.epub", "Third"]);
    assert!(folder.join("Third/Book.epub").is_file());
    // Streamed metadata is saved after calibre's last record, or when the
    // session ends.
    device.update(json!({ "uuid": "u1", "title": "Renamed", "lpath": "Book.epub" }), false);
    let saved =
        || Records::load(&Records::path(&env.store.root())).unwrap().books["Book.epub"].metadata["title"].clone();
    assert_eq!(saved(), "Book");
    drop(device);
    assert_eq!(saved(), "Renamed");

    // Listed back from calibre.json by a new session, also from one saved
    // before records kept their file's identity, which they then gain.
    let records = Records::path(&env.store.root());
    let mut old: Value = serde_json::from_slice(&std::fs::read(&records).unwrap()).unwrap();
    for record in old["books"].as_object_mut().unwrap().values_mut() {
        record.as_object_mut().unwrap().remove("identity").unwrap();
    }
    std::fs::write(&records, old.to_string()).unwrap();
    let mut device = env.device();
    assert_eq!(
        listed(&mut device),
        [
            ("Book (2).epub".into(), "u2".into()),
            ("Book.epub".into(), "u1".into()),
            ("Third/Book.epub".into(), "u3".into())
        ]
    );
    drop(device);
    let upgraded = Records::load(&records).unwrap();
    assert!(upgraded.books.values().all(|r| r.identity.is_some()), "{upgraded:?}");

    // A book of the same name sent to another folder gets a name no record
    // holds, so the first stays listed.
    env.store.update_settings(|s| s.calibre.folder = Some(env.library.join("Elsewhere"))).unwrap();
    let mut device = env.device();
    assert_eq!(send(&mut device, "Book.epub", "u5", true, &epub()).unwrap(), "Book (3).epub");
    assert_eq!(listed(&mut device).len(), 4);
    assert!(env.events.lock().unwrap().is_empty(), "begin and finish leave events to the session");
}

#[test]
fn calibres_subfolders_are_kept() {
    let env = Env::new();
    let mut device = env.device();
    let folder = env.folder();
    let mut sent = |lpath: &str, uuid: &str| send(&mut device, lpath, uuid, true, &epub()).unwrap();

    assert_eq!(sent("Author/Series/One.epub", "u1"), "Author/Series/One.epub");
    assert_eq!(sent("Author/Series/One.epub", "u1"), "Author/Series/One.epub", "replaced");
    assert_eq!(sent("Author/Series/One.epub", "u2"), "Author/Series/One (2).epub", "another book");
    assert_eq!(sent("Other/One.epub", "u3"), "Other/One.epub");
    // A folder already there keeps its spelling, whatever calibre's case.
    assert_eq!(sent("AUTHOR/Two.epub", "u4"), "Author/Two.epub");
    // Names that don't fit are changed, and still found by calibre's own.
    assert_eq!(sent("J. R. R./.x/Three.epub", "u5"), "J. R. R/_x/Three.epub");
    assert_eq!(sent("J. R. R./.x/Three.epub", "u5"), "J. R. R/_x/Three.epub");
    // Never outside the folder.
    assert_eq!(sent("/../../Four.epub", "u6"), "_/_/Four.epub");
    // The library wouldn't look into a linked folder.
    std::os::unix::fs::symlink(env.library.parent().unwrap(), folder.join("Linked")).unwrap();
    assert_eq!(sent("Linked/Five.epub", "u7"), "Linked_/Five.epub");

    let index = env.worker.current();
    for lpath in device.books() {
        assert!(index.books.iter().any(|b| b.path == folder.join(&lpath)), "{lpath}");
    }
    assert_eq!(index.books.len(), 7);

    // Folders go with their last book, up to the one books are sent to.
    device.delete("Author/Series/One.epub").unwrap();
    assert!(folder.join("Author/Series").is_dir());
    device.delete("Author/Series/One (2).epub").unwrap();
    assert!(!folder.join("Author/Series").exists() && folder.join("Author").is_dir());
    assert!(!env.worker.current().empty_folders.contains(&folder.join("Author/Series")));
    for lpath in device.books() {
        device.delete(&lpath).unwrap();
    }
    std::fs::remove_file(folder.join("Linked")).unwrap();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}

#[test]
fn calibre_deletes_books_and_books_deleted_in_verso_leave_its_list() {
    let env = Env::new();
    let mut device = env.device();
    send(&mut device, "One.epub", "u1", true, &epub()).unwrap();
    send(&mut device, "Two.epub", "u2", true, &epub()).unwrap();

    assert_eq!(device.delete("One.epub"), Ok("u1".into()));
    assert!(!env.folder().join("One.epub").exists());
    assert!(!env.worker.current().books.iter().any(|b| b.path == env.folder().join("One.epub")));
    assert_eq!(device.delete("One.epub"), Ok(String::new()), "unknown now");

    // A book that couldn't be deleted stays recorded, for calibre to list
    // again.
    let stuck = env.folder().join("Stuck.epub");
    std::fs::create_dir(&stuck).unwrap();
    device.records.books.insert("Stuck.epub".into(), Record::new(stuck.clone(), json!({ "uuid": "u3" })));
    assert!(device.delete("Stuck.epub").unwrap_err().starts_with("Couldn’t delete Stuck.epub"));
    assert!(device.records.books.contains_key("Stuck.epub"));
    std::fs::remove_dir(&stuck).unwrap();

    std::fs::remove_file(env.folder().join("Two.epub")).unwrap();
    assert_eq!(listed(&mut device), []);
    let saved = Records::load(&Records::path(&env.store.root())).unwrap();
    assert!(saved.books.is_empty(), "{saved:?}");

    // Not while data edited by hand waits for a restart: deleting would
    // save the library over it.
    let kept = env.folder().join("Kept.epub");
    std::fs::write(&kept, epub()).unwrap();
    device.records.books.insert("Kept.epub".into(), Record::new(kept.clone(), json!({ "uuid": "u4" })));
    env.store.note_live_data_edit();
    assert!(device.delete("Kept.epub").unwrap_err().starts_with("Restart Verso"));
    assert!(kept.exists());
}

#[test]
fn another_file_at_a_recorded_path_is_never_taken_for_calibres_book() {
    let env = Env::new();
    let mut device = env.device();
    send(&mut device, "One.epub", "u1", true, &epub()).unwrap();
    let path = env.folder().join("One.epub");
    // FAT keeps times to 2 s, so after a restart one can read a second
    // earlier: still calibre's book.
    let recorded = std::fs::metadata(&path).unwrap().modified().unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(recorded - std::time::Duration::from_secs(1)).unwrap();
    assert_eq!(listed(&mut device).len(), 1, "a second off");
    // Moved away outside calibre, and another book put at its path since.
    std::fs::write(&path, b"another book").unwrap();
    let record = device.records.books["One.epub"].clone();

    assert_eq!(listed(&mut device), [], "not listed");
    device.records.books.insert("One.epub".into(), record.clone());
    assert_eq!(device.delete("One.epub"), Ok(String::new()), "not deleted: unknown");
    assert!(!device.records.books.contains_key("One.epub"));
    device.records.books.insert("One.epub".into(), record);
    assert_eq!(send(&mut device, "One.epub", "u1", true, &epub()).unwrap(), "One (2).epub", "a new book, not a resend");
    assert_eq!(std::fs::read(&path).unwrap(), b"another book");
}

#[test]
fn refusals_name_the_reason_and_leave_nothing_behind() {
    let env = Env::new();
    let mut device = env.device();
    assert_eq!(
        send(&mut device, "A/Book.exe", "u1", true, b"MZ").unwrap_err(),
        crate::screens::format::intake_error_plain(&intake::sanitize_book_name("Book.exe").unwrap_err())
    );
    assert_eq!(
        send(&mut device, "A/Book.epub", "u1", true, b"not a zip").unwrap_err(),
        crate::screens::format::intake_error_plain(
            &intake::sniff(BookFormat::Epub, "Book.epub", b"not a zip").unwrap_err()
        )
    );
    env.free.store(10 * 1024 * 1024, Ordering::SeqCst);
    assert_eq!(send(&mut device, "A/Book.epub", "u1", true, &epub()).unwrap_err(), "not enough free space");

    assert_eq!(std::fs::read_dir(env.folder()).unwrap().count(), 0, "no book or part file is left");
    assert_eq!(listed(&mut device), []);
}

#[test]
fn a_book_calibre_couldnt_record_isnt_reported_received() {
    let env = Env::new();
    let mut device = env.device();
    std::fs::create_dir_all(Records::path(&env.store.root()).join("in the way")).unwrap();
    let error = send(&mut device, "A/Book.epub", "u1", true, &epub()).unwrap_err();
    assert!(error.starts_with("Couldn’t save the list of books calibre sent"), "{error}");
}

#[test]
fn books_calibre_sent_over_usb_are_adopted_rather_than_sent_again() {
    let env = Env::new();
    std::fs::create_dir_all(env.folder()).unwrap();
    std::fs::write(env.folder().join("Old Book.epub"), epub()).unwrap();
    let author = env.folder().join("Author");
    std::fs::create_dir_all(&author).unwrap();
    std::fs::write(author.join("Deep Book.epub"), epub()).unwrap();
    let shelf = env.library.join("Shelf");
    std::fs::create_dir_all(&shelf).unwrap();
    std::fs::write(shelf.join("Shelf Book.epub"), epub()).unwrap();
    // The USB and MTP drivers' list at the storage root, lowercased by MTP.
    let root = env.library.parent().unwrap();
    let listed_over_usb = json!([
        { "lpath": "library/calibre/old book.epub", "uuid": "u0", "title": "Old", "size": 1, "cover": "x", "thumbnail": [1] },
        { "lpath": "library/calibre/author/deep book.epub", "uuid": "u1", "title": "Deep" },
        { "lpath": "library/calibre/gone.epub", "uuid": "u9", "title": "Gone" },
        { "lpath": "library/shelf/shelf book.epub", "uuid": "u5", "title": "Shelf" },
    ]);
    std::fs::write(root.join("metadata.calibre"), listed_over_usb.to_string()).unwrap();

    let mut device = env.device();
    let deep = ("Author/Deep Book.epub".to_owned(), "u1".to_owned());
    assert_eq!(listed(&mut device), [deep.clone(), ("Old Book.epub".into(), "u0".into())]);
    let book = device.book("Old Book.epub").unwrap();
    assert_eq!(book["size"], epub().len());
    assert!(book.get("cover").is_none() && book.get("thumbnail").is_none(), "{book}");
    // Sent again after all (calibre updated it): replaced in place.
    assert_eq!(send(&mut device, "Old Book.epub", "u0", true, &epub()).unwrap(), "Old Book.epub");
    drop(device);

    // Deleted in Verso, it stays gone while metadata.calibre is unchanged.
    std::fs::remove_file(env.folder().join("Old Book.epub")).unwrap();
    assert_eq!(listed(&mut env.device()), std::slice::from_ref(&deep));

    // Books in another folder count once books go there.
    env.store.update_settings(|s| s.calibre.folder = Some(shelf.clone())).unwrap();
    assert_eq!(listed(&mut env.device()), [deep, ("Shelf Book.epub".into(), "u5".into())]);
}
