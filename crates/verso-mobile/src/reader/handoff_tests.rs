//! The place carried between an ebook and its audiobook, both ways, over the
//! real engine and files.

use verso_core::store::BookState;

use super::tests::{Shelf, closed, present, wait};
use super::types::{ReaderEvent, ReaderHandoff, ReaderPage};
use super::{MutexExt as _, ReaderSession};
use crate::audio::tests as audio;
use crate::audio::{AudioEvent, AudioHandoff, AudioPoint, AudioSession};
use crate::handoff::HandoffMatch;

/// A track of about 60 s.
const FRAMES: usize = 2_300;
const EBOOK: &str = "reader.epub";
const AUDIO: &str = "reader.mp3";

/// The fixture and its audiobook, whose second chapter starts at 20 s.
fn shelf() -> Shelf {
    let shelf = Shelf::with_books(2, |books| {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../verso/tests/fixtures");
        std::fs::copy(fixtures.join(EBOOK), books.join(EBOOK)).unwrap();
        let tags = [("TIT2", "Verso reader test"), ("TPE1", "Verso contributors")];
        let chapters = [("First chapter", 0), ("Second chapter", 20_000)];
        std::fs::write(books.join(AUDIO), audio::mp3_bytes(&tags, &chapters, FRAMES)).unwrap();
    });
    link(&shelf);
    shelf
}

fn link(shelf: &Shelf) {
    let library = shelf.app.library().unwrap();
    let ids = [shelf.id(EBOOK), shelf.id(AUDIO)];
    // The scan's own link may be on its way; either is as good.
    library.link_companion(ids[0].clone(), ids[1].clone()).unwrap();
    crate::library::tests::wait_event(&library, |event| {
        matches!(event, crate::library::LibraryEvent::CompanionEdited { error: None, .. })
    });
}

fn asked(session: &ReaderSession, switching: bool) -> Option<ReaderHandoff> {
    answer(session, session.request_handoff(switching).unwrap())
}

fn answer(session: &ReaderSession, request: u64) -> Option<ReaderHandoff> {
    let mut answer = None;
    wait(session, |event| match event {
        ReaderEvent::Handoff { request_id, offer } if *request_id == request => {
            answer = Some(offer.clone());
            true
        }
        _ => false,
    });
    answer.unwrap()
}

fn asked_audio(session: &AudioSession, switching: bool) -> Option<AudioHandoff> {
    let request = session.request_handoff(switching).unwrap();
    let mut answer = None;
    audio::wait(session, |event| match event {
        AudioEvent::Handoff { request_id, offer } if *request_id == request => {
            answer = Some(offer.clone());
            true
        }
        _ => false,
    });
    answer.unwrap()
}

/// Opens the ebook and puts its page on the screen.
fn read(shelf: &Shelf) -> (std::sync::Arc<ReaderSession>, ReaderPage) {
    let session = shelf.open(EBOOK);
    let (_, page) = super::tests::laid_out(&session);
    assert!(present(&session, &page));
    (session, page)
}

/// The page a jump away from page `from` lands on.
fn moved(session: &ReaderSession, from: u32) -> ReaderPage {
    let mut landed = None;
    wait(session, |event| match event {
        ReaderEvent::Page { page } if page.page != from => {
            landed = Some(page.clone());
            true
        }
        _ => false,
    });
    landed.unwrap()
}

fn close(session: &ReaderSession) {
    session.close_book().unwrap();
    closed(session);
}

/// Listens at `at` and closes.
fn listen(shelf: &Shelf, at: u64) {
    let (session, _) = audio::play(&shelf.app, &shelf.id(AUDIO));
    session.playing(0, at, 0).unwrap();
    audio::close(&session);
}

/// Puts the saved record's last use at `last_opened`: tests take less than
/// the second it counts in.
fn used_at(shelf: &Shelf, book: &str, last_opened: u64) {
    let id = shelf.id(book);
    let mut saved = shelf.app.store.book_state_to_edit(&id).unwrap().unwrap_or_default();
    saved.last_opened = last_opened;
    shelf.app.store.save_book(&id, &saved).unwrap();
}

#[test]
fn the_reader_is_offered_the_chapter_and_place_listened_to_and_goes_there_when_asked() {
    let shelf = shelf();
    listen(&shelf, 40_000);
    let (session, first) = read(&shelf);
    let offer = asked(&session, false).unwrap();
    assert_eq!(
        (offer.from, offer.matched, offer.chapter),
        (shelf.id(AUDIO), HandoffMatch::Chapter, "Second chapter".into())
    );
    // Halfway into the second of two chapters of one length.
    assert!((7_300..7_700).contains(&offer.progress), "{}", offer.progress);
    let label: u32 = offer.label.unwrap().parse().unwrap();
    assert_eq!(offer.from_label, Some((first.page + 1).to_string()));

    // Nothing moved until now.
    assert_eq!(session.state.lock_unpoisoned().target.0, first.page as usize);
    assert!(session.accept_handoff().unwrap());
    let page = moved(&session, first.page);
    assert!((page.page + 1).abs_diff(label) <= 1, "{} for {label}", page.page + 1);
    assert!(present(&session, &page));
    assert!(session.can_go_back().unwrap());
    assert!(!session.accept_handoff().unwrap(), "taken already");
    // Both are at the same place now.
    assert_eq!(asked(&session, true), None);

    // On the way to another page, that one counts.
    assert!(session.go_to_progress(0).unwrap());
    let request = session.request_handoff(false).unwrap();
    let start = moved(&session, page.page);
    assert!(present(&session, &start));
    assert!(answer(&session, request).is_some());

    // From further on, only a switch goes back to it.
    assert!(session.go_to_progress(10_000).unwrap());
    assert!(present(&session, &moved(&session, start.page)));
    assert_eq!(asked(&session, false), None);
    assert!(asked(&session, true).is_some());
    shelf.app.store.unlink_book(&shelf.id(EBOOK)).unwrap();
    assert_eq!(asked(&session, true), None);
    assert!(!session.accept_handoff().unwrap(), "a newer answer takes the offer back");
    close(&session);
}

#[test]
fn the_player_is_offered_the_page_read_live_or_as_it_was_left() {
    let shelf = shelf();
    let (reader, first) = read(&shelf);
    assert!(reader.go_to_progress(7_500).unwrap());
    assert!(present(&reader, &moved(&reader, first.page)));

    let (session, _) = audio::play(&shelf.app, &shelf.id(AUDIO));
    let offer = asked_audio(&session, true).unwrap();
    assert_eq!(
        (offer.from, offer.matched, offer.chapter),
        (shelf.id(EBOOK), HandoffMatch::Chapter, "Second chapter".into())
    );
    let AudioPoint { track: 0, position_ms: live } = offer.at else { panic!("{:?}", offer.at) };
    assert!((36_000..44_000).contains(&live), "{live}");

    // Closed, the reader still knows its chapter; a record synced since doesn't.
    close(&reader);
    assert_eq!(asked_audio(&session, true).unwrap().at.position_ms, live);
    used_at(&shelf, EBOOK, u64::MAX / 2);
    let synced = asked_audio(&session, true).unwrap();
    assert_eq!(synced.matched, HandoffMatch::Progress);
    let id = shelf.id(EBOOK);
    let mut at_end = shelf.app.store.book_state_to_edit(&id).unwrap().unwrap();
    at_end.progress = 10_000;
    shelf.app.store.save_book(&id, &at_end).unwrap();
    assert_eq!(asked_audio(&session, true), None, "at its end, though not finished");
    // Deleted and added again, it is a book never read.
    shelf.app.store.remove_book(&id).unwrap();
    link(&shelf);
    assert_eq!(asked_audio(&session, true), None);
    audio::close(&session);
}

#[test]
fn a_book_used_since_its_companion_offers_nothing_by_itself() {
    let shelf = shelf();
    let (id, other) = (shelf.id(EBOOK), shelf.id(AUDIO));
    listen(&shelf, 40_000);
    let cases = [
        // The ebook, never opened, or read before and after the listening.
        (0, false, true),
        (100, false, true),
        (300, false, false),
        // The audiobook was finished.
        (0, true, false),
    ];
    for (read_at, finished, offered) in cases {
        let ebook = BookState { last_opened: read_at, ..Default::default() };
        shelf.app.store.save_book(&id, &ebook).unwrap();
        let mut heard = shelf.app.store.book_state_to_edit(&other).unwrap().unwrap();
        (heard.last_opened, heard.finished) = (200, finished);
        shelf.app.store.save_book(&other, &heard).unwrap();
        let (session, _) = read(&shelf);
        assert_eq!(asked(&session, false).is_some(), offered, "{read_at} {finished}");
        close(&session);
    }
}

#[test]
fn a_request_is_answered_when_the_book_closes_or_has_no_companion() {
    let shelf = shelf();
    let session = shelf.open(EBOOK);
    let (replaced, last) = (session.request_handoff(true).unwrap(), session.request_handoff(true).unwrap());
    session.close_book().unwrap();
    let events = closed(&session);
    for request_id in [replaced, last] {
        assert!(events.contains(&ReaderEvent::Handoff { request_id, offer: None }), "{events:?}");
    }
    drop(session);

    shelf.app.store.unlink_book(&shelf.id(EBOOK)).unwrap();
    listen(&shelf, 40_000);
    let (session, _) = read(&shelf);
    assert_eq!(asked(&session, true), None);
    close(&session);
}
