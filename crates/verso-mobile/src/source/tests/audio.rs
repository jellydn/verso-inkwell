//! Folder audiobooks and audio files of chosen folders.
use super::*;
use crate::audio::tests::mp3_bytes;
use crate::audio::{AudioEvent, AudioFailure, AudioSource};
use verso_core::library::collections::Collections;

const PHONE: &str = "com.android.externalstorage.documents";
const CLOUD: &str = "cloud";
/// About 10.4 minutes: a book of its own.
const LONG: u32 = 24_000;
/// About 3.5 minutes: a song.
const SONG: u32 = 8_000;

/// An MP3 whose header claims so many frames, about 26 ms each.
fn mp3(tags: &[(&str, &str)], frames: u32) -> Vec<u8> {
    // Another length is another size.
    let held = 2 + frames as usize % 10;
    let mut bytes = mp3_bytes(tags, &[], held);
    let at = bytes.len() - held * 417 + 36;
    let header = [&b"Xing"[..], &3u32.to_be_bytes(), &frames.to_be_bytes(), &(frames * 417).to_be_bytes()];
    bytes[at..at + 16].copy_from_slice(&header.concat());
    bytes
}

impl Files {
    /// Writes `path`, whose folders are the document's, and lists it.
    fn at(&self, path: &str, bytes: &[u8], modified_ms: u64) -> LinkedDocument {
        std::fs::create_dir_all(self.dir.path().join(path).parent().unwrap()).unwrap();
        let mut folders: Vec<String> = path.split('/').map(str::to_owned).collect();
        let name = folders.pop().unwrap();
        LinkedDocument { folders, name, ..self.put(path, bytes, modified_ms) }
    }
    fn track(&self, path: &str) -> LinkedDocument {
        self.at(path, &mp3(&[], LONG), 500)
    }
    fn total_opens(&self) -> usize {
        self.opens.lock_unpoisoned().len()
    }
}

fn from(authority: &str, documents: Vec<LinkedDocument>) -> LinkedListing {
    let mut listing = listing("root", documents);
    listing.folder.uri = listing.folder.uri.replacen("books", authority, 1);
    listing.folder.authority = authority.into();
    listing
}

/// Takes the listings and reads all that is new in them.
fn settle(library: &Library, listings: Vec<LinkedListing>) {
    let request = library.reconcile_links(listings, false).unwrap();
    let mut unread = u64::MAX;
    wait_event(library, |event| {
        match event {
            LibraryEvent::Linked { request_id, unread: left, .. } if *request_id == request => unread = *left,
            LibraryEvent::LinkedRead { remaining, error: None, .. } if unread != u64::MAX => unread = *remaining,
            LibraryEvent::LinkedRead { error: Some(error), .. } | LibraryEvent::ImportFailed { error, .. } => {
                panic!("{error}")
            }
            _ => {}
        }
        unread == 0
    });
}

/// The books shown, by their path in the chosen folder.
fn shown(library: &Library) -> Vec<String> {
    let index = library.worker().current();
    let place = |book: &Book| {
        let (root, folder) = source::folder(&book.path).unwrap();
        let path = folder.join(book.path.file_name().unwrap());
        path.strip_prefix(root).unwrap().display().to_string()
    };
    let mut shown: Vec<String> = index.books.iter().filter(|b| b.available).map(place).collect();
    shown.sort();
    shown
}

fn book(library: &Library, name: &str) -> Book {
    let index = library.worker().current();
    let book = index.books.iter().find(|b| b.available && b.path.file_name().unwrap() == name);
    book.unwrap_or_else(|| panic!("no {name} in {:?}", shown(library))).clone()
}

fn tracks(book: &Book) -> Vec<&str> {
    book.audio.as_ref().unwrap().tracks.iter().map(|track| track.file.name.as_str()).collect()
}

fn reopen(dir: &tempfile::TempDir, files: &Arc<Files>) -> (Arc<App>, Arc<Library>) {
    let path = |name: &str| dir.path().join(name).display().to_string();
    let app = App::new(
        AppConfig {
            default_crash_reports: false,
            build_id: "test".into(),
            files_dir: path("files"),
            cache_dir: path("cache"),
        },
        TestWaker::new(),
    )
    .unwrap();
    app.set_book_source(Some(files.clone())).unwrap();
    let library = app.library().unwrap();
    wait_event(&library, |event| matches!(event, LibraryEvent::Snapshot { snapshot } if !snapshot.partial));
    (app, library)
}

fn start() -> (tempfile::TempDir, Arc<App>, Arc<Files>, Arc<Library>) {
    let (dir, app) = test_app(TestWaker::new());
    let files = Files::new();
    app.set_book_source(Some(files.clone())).unwrap();
    let library = app.library().unwrap();
    (dir, app, files, library)
}

#[test]
fn a_complete_listing_shows_folders_of_tracks_as_one_book_each() {
    let (dir, app, files, library) = start();
    let mut documents = vec![
        files.track("Dune/10.mp3"),
        files.track("Dune/2.mp3"),
        files.at("Dune/cover.jpg", b"picture", 500),
        files.at("Dune/Text.epub", &std::fs::read(fixture("reader.epub")).unwrap(), 500),
        files.track("Box/a.mp3"),
        files.track("Box/b.mp3"),
        files.track("Box/CD1/1.mp3"),
        files.track("Box/CD1/2.mp3"),
        files.track("One/only.mp3"),
        files.at("One/ding.mp3", &mp3(&[], 10), 500),
    ];
    settle(&library, vec![LinkedListing { complete: false, directories: vec![], ..from(PHONE, documents.clone()) }]);
    assert_eq!(shown(&library), ["Dune/Text.epub"], "part of a listing groups nothing");
    let file = dir.path().join("files/linked.json");
    let file = if file.exists() { file } else { app.paths.data.join("linked.json") };
    assert!(!std::fs::read_to_string(&file).unwrap().contains("\"audio\""), "as before folder audiobooks");

    settle(&library, vec![from(PHONE, documents.clone())]);
    let all = ["Box/CD1", "Box/a.mp3", "Box/b.mp3", "Dune", "Dune/Text.epub", "One/only.mp3"];
    assert_eq!(shown(&library), all);
    let dune = book(&library, "Dune");
    assert_eq!((dune.title(), tracks(&dune)), ("Dune".into(), vec!["2.mp3", "10.mp3"]));
    assert_eq!(dune.audio.as_ref().unwrap().cover.as_ref().unwrap().name, "cover.jpg");
    assert_eq!(library.linked_folders_of(dune.id.clone()).unwrap().len(), 1);
    assert_eq!(linked_book(&library, PHONE, "Dune/10.mp3").unwrap().id, dune.id);
    // The book is with the text beside its tracks; the others are in their parent.
    let index = library.worker().current();
    let tree = Collections::from_index(&index, &[], None);
    let folder = |name: &str| {
        let folder = tree.folder_of(&book(&library, name)).unwrap();
        assert!(tree.folders[&folder].indices.iter().any(|&i| index.books[i].path == book(&library, name).path));
        folder.file_name().unwrap().to_owned()
    };
    assert_eq!((folder("Dune"), folder("CD1")), ("Dune".into(), "Box".into()));

    // The same again, also after a restart, reads nothing.
    let ids: Vec<String> = index.books.iter().filter(|b| b.available).map(|b| b.id.clone()).collect();
    drop(library);
    drop(app);
    let (_app, library) = reopen(&dir, &files);
    let before = files.total_opens();
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(files.total_opens(), before, "not even the sound that is no book");
    assert_eq!(shown(&library), all);
    let index = library.worker().current();
    assert!(index.books.iter().filter(|b| b.available).all(|b| ids.contains(&b.id)));

    // Nor does the sound hide what takes its place.
    let ding = documents.iter_mut().find(|document| document.name == "ding.mp3").unwrap();
    *ding = files.at("One/ding.mp3", &mp3(&[], LONG), 900);
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert!(shown(&library).contains(&"One".into()), "{:?}", shown(&library));
    documents.retain(|document| document.name != "ding.mp3");
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(shown(&library), all);

    // Audio below it makes its tracks books of their own, and back.
    documents.push(files.track("Dune/Extra/1.mp3"));
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert!(shown(&library).contains(&"Dune/2.mp3".into()) && !shown(&library).contains(&"Dune".into()));
    documents.pop();
    settle(&library, vec![from(PHONE, documents)]);
    assert_eq!(shown(&library), all);
    assert_eq!(book(&library, "Dune").id, dune.id);
}

#[test]
fn a_folder_book_follows_its_tracks_and_keeps_its_identity() {
    let (_dir, _app, files, library) = start();
    let mut documents = vec![files.track("Dune/1.mp3"), files.track("Dune/2.mp3")];
    settle(&library, vec![from(PHONE, documents.clone())]);
    let first = book(&library, "Dune");

    // One changed and one new: only they are read, with the first to ask by.
    let opens = files.opens("Dune/1.mp3");
    documents[1] = files.at("Dune/2.mp3", &mp3(&[("TIT2", "Arrakis")], LONG), 900);
    documents.push(files.track("Dune/3.mp3"));
    settle(&library, vec![from(PHONE, documents.clone())]);
    let second = book(&library, "Dune");
    assert_eq!((&second.id, &second.path), (&first.id, &first.path));
    assert_eq!(second.audio.as_ref().unwrap().tracks[1].title, "Arrakis");
    assert_eq!(tracks(&second), ["1.mp3", "2.mp3", "3.mp3"]);
    // Asking and the fingerprint, but no tags.
    assert_eq!(files.opens("Dune/1.mp3") - opens, 2);

    // A track found changed under its old date is read again.
    files.at("Dune/3.mp3", &mp3(&[], LONG + 1), 500);
    let path = second.path.join("3.mp3");
    assert!(source::is_stale(&source::open(&path).err().unwrap().into()));
    documents[2].size = Some(std::fs::metadata(files.dir.path().join("Dune/3.mp3")).unwrap().len());
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert!(source::open(&path).is_ok());

    // It moves with its folder, as path-like document IDs show it.
    let moved = ["1", "2", "3"].map(|n| {
        let bytes = std::fs::read(files.dir.path().join(format!("Dune/{n}.mp3"))).unwrap();
        files.at(&format!("Herbert/Dune I/{n}.mp3"), &bytes, 500)
    });
    settle(&library, vec![from(PHONE, moved.to_vec())]);
    assert_eq!(shown(&library), ["Herbert/Dune I"]);
    let there = book(&library, "Dune I");
    assert_eq!((there.id, there.metadata.title), (first.id.clone(), "Dune I".into()));

    // A failure keeps it, and one track left is a file.
    files.errors.lock_unpoisoned().insert("Herbert/Dune I/1.mp3".into(), [libc::EIO].into());
    let mut touched = moved.to_vec();
    touched[0].modified_ms = Some(900);
    settle(&library, vec![from(PHONE, touched)]);
    assert_eq!(tracks(&book(&library, "Dune I")).len(), 3);
    settle(&library, vec![from(PHONE, moved[..1].to_vec())]);
    assert_eq!(shown(&library), ["Herbert/Dune I/1.mp3"]);
    assert_ne!(book(&library, "1.mp3").id, first.id);
}

#[test]
fn a_folder_that_cant_be_listed_holds_back_only_what_it_may_be_part_of() {
    let (_dir, _app, files, library) = start();
    let mut documents = vec![
        files.track("Dune/1.mp3"),
        files.track("Dune/2.mp3"),
        files.track("One/only.mp3"),
        files.track("Box/a.mp3"),
        files.track("Box/b.mp3"),
    ];
    // Box/closed didn't answer.
    let partly = |documents: &[LinkedDocument], folders: &[&str]| LinkedListing {
        complete: false,
        directories: folders.iter().map(|folder| vec![(*folder).to_owned()]).collect(),
        ..from(PHONE, documents.to_vec())
    };
    settle(&library, vec![partly(&documents, &["Dune", "One"])]);
    assert_eq!(shown(&library), ["Dune", "One/only.mp3"]);
    let dune = book(&library, "Dune").id;

    // A folder that may be a known one, moved, waits for a listing that tells.
    let moved = ["1", "2"].map(|n| files.track(&format!("Herbert/{n}.mp3")));
    documents.splice(..2, moved);
    let batch = join(&library, vec![partly(&documents, &["Herbert", "One"])], false);
    assert_eq!((batch.waiting, shown(&library)), (1, vec!["Dune".into(), "One/only.mp3".into()]));
    settle(&library, vec![from(PHONE, documents)]);
    assert_eq!(shown(&library), ["Box", "Herbert", "One/only.mp3"]);
    assert_eq!(book(&library, "Herbert").id, dune);
}

#[test]
fn a_folder_in_two_chosen_ones_is_one_book_until_both_are_without_it() {
    let (_dir, _app, files, library) = start();
    let documents = vec![files.track("Books/Dune/1.mp3"), files.track("Books/Dune/2.mp3")];
    let outer = from(PHONE, documents.clone());
    let mut inner = from(PHONE, documents);
    inner.folder.uri = format!("content://{PHONE}/tree/inner");
    inner.documents.iter_mut().for_each(|document| document.folders = vec!["Dune".into()]);
    settle(&library, vec![inner.clone(), outer.clone()]);
    assert_eq!(shown(&library).len(), 1);
    let dune = book(&library, "Dune");
    assert_eq!(library.linked_folders_of(dune.id.clone()).unwrap().len(), 2);
    // Either alone neither copies nor moves it.
    for listing in [&outer, &inner] {
        settle(&library, vec![listing.clone()]);
        assert_eq!(book(&library, "Dune").path, dune.path);
    }
    let empty = |listing: &LinkedListing| LinkedListing { documents: Vec::new(), ..listing.clone() };
    settle(&library, vec![empty(&inner)]);
    let left = book(&library, "Dune").id;
    assert_eq!((left.clone(), shown(&library).len()), (dune.id, 1));
    assert_eq!(library.linked_folders_of(left).unwrap(), std::slice::from_ref(&outer.folder));
    settle(&library, vec![empty(&outer)]);
    assert!(shown(&library).is_empty());
}

#[test]
fn audio_past_the_limits_is_left_out_and_told_once() {
    let (_dir, _app, files, library) = start();
    // Never opened, so no files are needed.
    let document = |folder: &str, name: &str| LinkedDocument {
        id: format!("{folder}/{name}"),
        folders: vec![folder.into()],
        name: name.into(),
        size: Some(100),
        modified_ms: Some(500),
        mime_type: None,
    };
    // 19,999 in all.
    let mut documents: Vec<_> =
        (0..19_999).map(|n| document(&format!("Book {:02}", n / 1_000), &format!("{:03}.mp3", n % 1_000))).collect();
    documents.push(document("Next", "1.mp3"));
    documents.push(document("Next", "2.mp3"));
    documents.extend((0..3).map(|n| document("Singles", &format!("{n}.m4b"))));
    documents.extend((0..3).map(|n| document("Long", &format!("{n}{}.m4b", "x".repeat(2_000)))));
    let batch = join(&library, vec![from(CLOUD, documents)], false);
    let told: Vec<_> = batch.failures.iter().map(|failure| (failure.name.len(), failure.error.clone())).collect();
    let left_out = |limit| ImportError::AudioLeftOut { limit };
    assert_eq!(told, [(2_005, left_out(AudioLimit::Names)), (4, left_out(AudioLimit::Files))]);
    assert!(batch.read(&library).len() == 2 && files.total_opens() == 0);
    let shown = shown(&library);
    assert_eq!((shown.len(), shown[20].as_str()), (21, "Singles/0.m4b"), "not the tracks of the folder left out");
}

#[test]
fn a_large_folder_lets_other_work_go_first_and_goes_on_after_a_stop() {
    let (_dir, _app, files, library) = start();
    let bytes = mp3(&[], LONG);
    let documents: Vec<_> = (0..80).map(|n| files.at(&format!("Dune/{n:02}.mp3"), &bytes, 500)).collect();
    let hang = |id: &str| *files.hung.lock_unpoisoned() = id.into();
    hang("Dune/05.mp3");
    let request = library.reconcile_links(vec![from(PHONE, documents.clone())], false).unwrap();
    until("the first part", || files.opens("Dune/05.mp3") == 1);
    let other = File::open(fixture("reader.epub")).unwrap().into_raw_fd();
    let import = library.import(other, "Other.epub".into(), None).unwrap();
    hang("Dune/70.mp3");
    let events = wait_event(&library, |event| matches!(event, LibraryEvent::Imported { .. }));
    assert!(events.iter().any(|e| matches!(e, LibraryEvent::Imported { request_id, .. } if *request_id == import)));
    assert!(events.iter().any(|e| matches!(e, LibraryEvent::Linked { request_id, .. } if *request_id == request)));
    until("a later part", || files.opens("Dune/70.mp3") == 1);
    assert_eq!(files.opens("Dune/79.mp3"), 0);

    library.stop_linking().unwrap();
    hang("");
    wait_event(&library, |event| matches!(event, LibraryEvent::LinkedRead { remaining: 0, .. }));
    settle(&library, vec![from(PHONE, documents)]);
    assert_eq!(tracks(&book(&library, "Dune")).len(), 80);
    // Asked once, then its tags and the fingerprint.
    assert_eq!((files.opens("Dune/00.mp3"), files.opens("Dune/20.mp3"), files.opens("Dune/79.mp3")), (3, 2, 2));
}

#[test]
fn linked_audio_shorter_than_ten_minutes_is_remembered_and_no_book() {
    let (dir, app, files, library) = start();
    let song = |name: &str| files.at(name, &mp3(&[], SONG), 500);
    let mut documents = vec![song("Album/1.mp3"), song("Album/2.mp3"), song("Note.mp3"), files.track("Whole.mp3")];
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(shown(&library), ["Whole.mp3"], "nor the album's songs by themselves");
    // A known book can become too short.
    documents[3] = files.at("Whole.mp3", &mp3(&[], SONG + 1), 900);
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert!(shown(&library).is_empty());
    drop(library);
    drop(app);
    let (_app, library) = reopen(&dir, &files);
    let before = files.total_opens();
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(files.total_opens(), before);

    // Longer ones show, also when another folder can't be listed.
    documents.push(song("Album/3.mp3"));
    documents.push(files.at("More/only.mp3", &mp3(&[], LONG + 2), 500));
    documents[2] = files.at("Note.mp3", &mp3(&[], LONG + 1), 900);
    let folders = [vec!["Album".to_owned()], vec!["More".to_owned()]];
    let partly = LinkedListing { complete: false, directories: folders.to_vec(), ..from(PHONE, documents.clone()) };
    settle(&library, vec![partly]);
    assert_eq!(shown(&library), ["Album", "More/only.mp3"]);
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(shown(&library), ["Album", "More/only.mp3", "Note.mp3"]);
    documents.retain(|document| document.name != "3.mp3");
    settle(&library, vec![from(PHONE, documents)]);
    assert_eq!(shown(&library), ["More/only.mp3", "Note.mp3"]);
}

#[test]
fn tracks_of_different_albums_stay_files_and_are_not_read_again() {
    let (dir, app, files, library) = start();
    let track = |name: &str, album: &str| files.at(name, &mp3(&[("TALB", album)], LONG), 500);
    let mut documents = vec![track("Author/a.mp3", "Emma"), track("Author/b.mp3", "Persuasion")];
    documents.push(files.at("Author/ding.mp3", &mp3(&[], SONG), 500));
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(shown(&library), ["Author/a.mp3", "Author/b.mp3"]);
    drop(library);
    drop(app);
    let (_app, library) = reopen(&dir, &files);
    let before = files.total_opens();
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(files.total_opens(), before, "remembered, with the song that is no book");

    // One that became a song is no book any more.
    documents[1] = files.at("Author/b.mp3", &mp3(&[("TALB", "Persuasion")], SONG), 700);
    settle(&library, vec![from(PHONE, documents.clone())]);
    assert_eq!(shown(&library), ["Author/a.mp3"]);

    // Most of one album now: one book in place of the files.
    documents[1] = files.at("Author/b.mp3", &mp3(&[("TALB", "Emma")], LONG), 900);
    settle(&library, vec![from(PHONE, documents)]);
    assert_eq!(shown(&library), ["Author"]);
}

#[test]
fn another_apps_audio_is_known_by_name_and_never_opened() {
    let (_dir, _app, files, library) = start();
    let documents = |folder: &str| {
        let mut documents = vec![files.track("1.mp3"), files.track("2.mp3"), files.track("Whole.m4b")];
        for (i, document) in documents.iter_mut().enumerate() {
            document.folders = if i < 2 { vec![folder.into()] } else { Vec::new() };
        }
        documents
    };
    settle(&library, vec![from(CLOUD, documents("Dune"))]);
    assert_eq!(shown(&library), ["Dune", "Whole.m4b"]);
    let (dune, whole) = (book(&library, "Dune"), book(&library, "Whole.m4b"));
    assert_eq!((tracks(&dune), dune.metadata.duration_ms), (vec!["1.mp3", "2.mp3"], 0));
    assert_eq!((whole.title(), whole.metadata_pending), ("Whole".into(), false));

    // The provider's IDs are new ones in another place.
    let mut moved = documents("Dune II");
    moved.iter_mut().for_each(|document| document.id.push('x'));
    settle(&library, vec![from(CLOUD, moved)]);
    assert_eq!(shown(&library), ["Dune II", "Whole.m4b"]);
    assert_eq!((book(&library, "Dune II").id, book(&library, "Whole.m4b").id), (dune.id, whole.id));
    assert_eq!(files.total_opens(), 0);
}

#[test]
fn a_folder_of_streams_is_known_by_name() {
    let (_dir, _app, files, library) = start();
    let documents = vec![files.track("Dune/1.mp3"), files.track("Dune/2.mp3")];
    // A pipe can't seek.
    std::fs::remove_file(files.dir.path().join("Dune/1.mp3")).unwrap();
    let pipe = std::ffi::CString::new(files.dir.path().join("Dune/1.mp3").to_str().unwrap()).unwrap();
    // SAFETY: a valid path.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let _writer = File::options().read(true).write(true).open(files.dir.path().join("Dune/1.mp3")).unwrap();
    settle(&library, vec![from(PHONE, documents)]);
    let dune = book(&library, "Dune");
    assert_eq!((tracks(&dune).len(), dune.metadata.duration_ms), (2, 0));
}

#[test]
fn a_linked_audiobook_plays_from_its_documents_and_says_why_it_cant() {
    let (_dir, app, files, library) = start();
    let documents = vec![files.track("Dune/1.mp3"), files.track("Dune/2.mp3")];
    let root = from(PHONE, documents);
    settle(&library, vec![root.clone()]);
    let dune = book(&library, "Dune");
    let open = || {
        let session = app.open_audio(dune.id.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = Vec::new();
        loop {
            events.extend(session.drain().unwrap());
            let done = |event: &AudioEvent| {
                matches!(event, AudioEvent::Chapters { complete: true, .. } | AudioEvent::Closed { .. })
            };
            if events.iter().any(done) {
                return events;
            }
            assert!(Instant::now() < deadline, "{events:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let events = open();
    let Some(AudioEvent::Opened { book }) = events.first() else { panic!("{events:?}") };
    let second = AudioSource::Document { tree_uris: vec![root.folder.uri.clone()], document_id: "Dune/2.mp3".into() };
    assert_eq!((book.tracks[1].source.clone(), book.tracks[1].name.as_str()), (second, "2.mp3"));
    assert!(matches!(events.last(), Some(AudioEvent::Chapters { chapters, .. }) if chapters.len() == 2));

    let failure = || match open().first() {
        Some(AudioEvent::OpenFailed { reason, .. }) => *reason,
        other => panic!("{other:?}"),
    };
    let error = |errno| files.errors.lock_unpoisoned().insert("Dune/1.mp3".into(), [errno].into());
    error(libc::EACCES);
    assert_eq!(failure(), AudioFailure::Access);
    error(libc::ENOENT);
    assert_eq!(failure(), AudioFailure::Changed);
    error(libc::EIO);
    assert_eq!(failure(), AudioFailure::Unavailable);

    // A hanging read of the chapters doesn't hold up the close.
    *files.hung.lock_unpoisoned() = "Dune/2.mp3".into();
    let before = files.opens("Dune/2.mp3");
    let session = app.open_audio(dune.id.clone()).unwrap();
    until("the second file's chapters", || files.opens("Dune/2.mp3") > before);
    session.close_book().unwrap();
    until("the close", || session.drain().unwrap().contains(&AudioEvent::Closed { saved: true }));
    files.hung.lock_unpoisoned().clear();

    files.at("Dune/1.mp3", b"other bytes", 500);
    assert_eq!(failure(), AudioFailure::Changed);
}
