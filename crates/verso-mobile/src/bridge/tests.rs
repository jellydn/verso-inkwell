//! Which subsystems a wake names. Those of workers over a real book or server
//! are checked with them: `reader/narration_tests.rs` (the position writer),
//! `reader/annotations_tests.rs`, `sync/tests.rs`, `storyteller/tests.rs` and
//! `tests/fonts.rs`.

use super::*;
use crate::app::NetworkLink;
use crate::library::LibraryEvent;
use crate::library::tests::{TestWaker, fixture, import_file, test_app, wait_event};

#[test]
fn a_wake_names_one_subsystem_or_all_that_would_notice() {
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    // An object made late: something may have been left for it already.
    let online = app.online().unwrap();
    assert_eq!(waker.take(), [dirty::ALL]);
    assert!(Arc::ptr_eq(&online, &app.online().unwrap()));
    online.wikipedia(String::new(), "en".into()).unwrap();
    assert_eq!(waker.take(), [dirty::ONLINE], "refused, and nothing else is told");

    // Losing the network shows in what sync and Storyteller say.
    app.set_network_link(NetworkLink::Off).unwrap();
    assert_eq!(waker.take(), [dirty::NETWORK]);

    let library = app.library().unwrap();
    let (_, events) = import_file(&library, fixture("reader.epub"), "reader.epub", None);
    let id = events
        .iter()
        .find_map(|event| match event {
            LibraryEvent::Imported { book, .. } => Some(book.id.clone()),
            _ => None,
        })
        .unwrap();
    while library.snapshot().unwrap().is_none_or(|snapshot| snapshot.books.is_empty()) {
        library.drain().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let wakes = waker.take();
    assert!(wakes.contains(&dirty::LIBRARY) && wakes.contains(&dirty::BOOKS_CHANGED), "{wakes:?}");
    let request = library.delete(vec![id]).unwrap();
    wait_event(&library, |event| matches!(event, LibraryEvent::Deleted { request_id, .. } if *request_id == request));
    waker.wait_for(dirty::ALL);
}
