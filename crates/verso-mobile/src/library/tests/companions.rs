//! Pairs found by a scan, told, asked about and edited.

use std::path::Path;

use super::super::companions::*;
use super::*;
use crate::audio::tests::mp3_bytes;

const FRAMES: usize = 230;

/// The reader fixture, its audiobook, one that isn't, and a book of no pair.
fn books(dir: &Path) {
    let books = dir.join("files/books");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../verso/tests/fixtures");
    for name in ["reader.epub", "library2.epub"] {
        std::fs::copy(fixtures.join(name), books.join(name)).unwrap();
    }
    let tags = [("TIT2", "Verso reader test"), ("TPE1", "Verso contributors")];
    std::fs::write(books.join("reader.mp3"), mp3_bytes(&tags, &[], FRAMES)).unwrap();
    std::fs::write(books.join("other.mp3"), mp3_bytes(&[("TIT2", "Another")], &[], FRAMES)).unwrap();
}

fn id(library: &Library, file: &str) -> String {
    let index = library.worker().current();
    index.books.iter().find(|book| book.path.ends_with(file)).unwrap().id.clone()
}

fn pairs(library: &Library, mut seen: Vec<LibraryEvent>, matches: impl Fn(&[CompanionPair]) -> bool) {
    let told = |event: &LibraryEvent| matches!(event, LibraryEvent::Companions { pairs } if matches(pairs));
    if !seen.iter().any(told) {
        seen = wait_event(library, told);
    }
    let last = seen.iter().rfind(|event| matches!(event, LibraryEvent::Companions { .. }));
    assert!(last.is_some_and(told), "{last:?}");
}

fn info(library: &Library, id: &str) -> CompanionInfo {
    let request = library.request_companion(id.to_owned()).unwrap();
    let mut answer = None;
    wait_event(library, |event| match event {
        LibraryEvent::CompanionRead { request_id, info } if *request_id == request => {
            answer = Some(info.clone());
            true
        }
        _ => false,
    });
    answer.unwrap()
}

fn candidates(library: &Library, id: &str, query: &str) -> CompanionCandidates {
    let request = library.request_companion_candidates(id.to_owned(), query.to_owned()).unwrap();
    let mut answer = None;
    wait_event(library, |event| match event {
        LibraryEvent::CompanionCandidates { request_id, candidates } if *request_id == request => {
            answer = Some(candidates.clone());
            true
        }
        _ => false,
    });
    answer.unwrap()
}

type Edited = (Vec<LibraryEvent>, Vec<CompanionPair>, Option<CompanionError>);

fn edited(library: &Library, request: Result<u64, MobileError>) -> Edited {
    let request = request.unwrap();
    let mut answer = None;
    let events = wait_event(library, |event| match event {
        LibraryEvent::CompanionEdited { request_id, removed, error } if *request_id == request => {
            answer = Some((removed.clone(), error.clone()));
            true
        }
        _ => false,
    });
    let (removed, error) = answer.unwrap();
    (events, removed, error)
}

#[test]
fn a_scan_links_a_pair_and_every_change_of_it_is_told() {
    let (dir, app) = test_app(TestWaker::new());
    books(dir.path());
    let library = app.library().unwrap();
    pairs(&library, Vec::new(), |pairs| pairs.len() == 1 && pairs[0].auto);
    let (ebook, audio) = (id(&library, "reader.epub"), id(&library, "reader.mp3"));
    let auto = CompanionPair { ebook_id: ebook.clone(), audio_id: audio.clone(), auto: true };

    app.store.save_book(&ebook, &test_state("/1", 5, 4_000)).unwrap();
    let from_audio = info(&library, &audio);
    let companion = from_audio.companion.unwrap();
    let book = companion.book.unwrap();
    assert_eq!((companion.pair, from_audio.side), (auto.clone(), Some(CompanionSide::Audio)));
    assert_eq!((book.id, book.available, book.progress), (ebook.clone(), true, 4_000));

    // Taken apart, it isn't linked or suggested again, but can be chosen.
    let (events, removed, error) = edited(&library, library.unlink_companion(audio.clone()));
    assert_eq!((removed, error), (vec![auto], None));
    pairs(&library, events, <[_]>::is_empty);
    let apart = info(&library, &ebook);
    assert_eq!((apart.side, apart.companion, apart.suggestions), (Some(CompanionSide::Ebook), None, Vec::new()));
    let all = candidates(&library, &ebook, "");
    let listed: Vec<_> = all.books.iter().map(|c| (c.book.title.as_str(), c.likely)).collect();
    assert_eq!((listed, all.total), (vec![("Verso reader test", true), ("Another", false)], 2));
    assert_eq!(candidates(&library, &ebook, "anoth").total, 1);

    let (events, _, error) = edited(&library, library.link_companion(audio.clone(), ebook.clone()));
    assert_eq!(error, None);
    pairs(&library, events, |pairs| pairs.len() == 1 && !pairs[0].auto);

    // A file that is gone leaves the pair, with a book that isn't available.
    std::fs::rename(dir.path().join("files/books/reader.mp3"), dir.path().join("away.mp3")).unwrap();
    library.rescan().unwrap();
    wait_event(
        &library,
        |event| matches!(event, LibraryEvent::Snapshot { snapshot } if snapshot.books.iter().any(|b| b.id == audio && !b.available)),
    );
    assert!(!info(&library, &ebook).companion.unwrap().book.unwrap().available);

    library.delete(vec![ebook.clone()]).unwrap();
    pairs(&library, Vec::new(), <[_]>::is_empty);
    assert_eq!(info(&library, &ebook).error, Some(CompanionError::Removed));
}

#[test]
fn the_file_is_read_again_only_after_a_change() {
    let (_dir, app) = test_app(TestWaker::new());
    let bridge = crate::bridge::Bridge::new(TestWaker::new(), dirty::LIBRARY);
    let file = app.paths.data.join("book-links.json");
    let pair = |id: &str| {
        let link = format!(r#"{{"ebook_id":"{id}","audio_id":"b","source":"auto","created_at":5}}"#);
        std::fs::write(&file, format!(r#"{{"version":1,"links":[{link}],"dismissed":[]}}"#)).unwrap();
    };
    let mut companions = Companions::default();
    let mut told = || {
        companions.tell(&app.store, &bridge);
        bridge.drain().len()
    };
    pair("a");
    assert_eq!(told(), 1);
    pair("c");
    assert_eq!(told(), 0);
    app.store.dismiss_link("x", "y").unwrap();
    assert_eq!(told(), 1);
}

#[test]
fn a_companion_edit_that_cannot_be_made_says_why() {
    let (dir, app) = test_app(TestWaker::new());
    books(dir.path());
    // A newer version's file is left alone, so nothing is linked by itself.
    let links = app.paths.data.join("book-links.json");
    std::fs::write(&links, r#"{"version": 99}"#).unwrap();
    let library = app.library().unwrap();
    wait_event(
        &library,
        |event| matches!(event, LibraryEvent::Snapshot { snapshot } if snapshot.books.len() == 4 && !snapshot.partial),
    );
    let (ebook, audio) = (id(&library, "reader.epub"), id(&library, "reader.mp3"));
    let failed = |error: Option<CompanionError>| matches!(error, Some(CompanionError::Failed { .. }));
    assert!(failed(edited(&library, library.link_companion(ebook.clone(), audio.clone())).2));
    assert!(failed(info(&library, &ebook).error));
    assert!(failed(candidates(&library, &ebook, "").error));

    std::fs::remove_file(links).unwrap();
    let other = id(&library, "library2.epub");
    let (_, _, error) = edited(&library, library.dismiss_companion(ebook.clone(), other));
    assert_eq!(error, Some(CompanionError::NotAPair));
    let (_, _, error) = edited(&library, library.link_companion(ebook, "gone".into()));
    assert_eq!(error, Some(CompanionError::Removed));
}
