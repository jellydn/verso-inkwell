//! A readaloud's narration over the real engine: it follows the open book.

use super::open::Note;
use super::tests::{Shelf, closed, laid_out, page_shown, present, wait};
use super::*;
use crate::audio::tests::readaloud;
use crate::bridge::dirty;

fn narration(event: &ReaderEvent) -> bool {
    matches!(event, ReaderEvent::Narration { .. })
}

/// The sentences `PageCues` brought for `page`.
fn sentences(events: &[ReaderEvent], page: &ReaderPage) -> Option<Vec<CueGeometry>> {
    events.iter().find_map(|event| match event {
        ReaderEvent::PageCues { generation, page: number, cue_rects }
            if (*generation, *number) == (page.generation, page.page) =>
        {
            Some(cue_rects.clone())
        }
        _ => None,
    })
}

#[test]
fn narration_joins_the_open_book_whether_it_is_wanted_before_or_after_it_is_read() {
    let shelf = Shelf::with_books(1, readaloud);
    for early in [false, true] {
        let session = shelf.open("aloud.epub");
        // Before the first layout, so the volume buttons and Play are right
        // from the first page on.
        let mut events = wait(&session, |event| matches!(event, ReaderEvent::NarrationAvailable { listened: false }));
        assert!(!events.iter().any(|event| matches!(event, ReaderEvent::Layout { .. })));
        if early {
            assert!(session.attach_narration().unwrap());
        }
        // The page announced may be drawn with the timeline when it was wanted early.
        events.extend(wait(&session, |event| matches!(event, ReaderEvent::Page { .. })));
        let page = events.iter().find_map(|event| match event {
            ReaderEvent::Page { page } => Some(page.clone()),
            _ => None,
        });
        let page = page.unwrap();
        if !early {
            // Read, and kept until it is wanted.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while session.state.lock_unpoisoned().narration.timeline.is_none() {
                assert!(std::time::Instant::now() < deadline, "the timeline was never read");
                events.extend(session.drain().unwrap());
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(page.cue_rects.is_none(), "who only reads doesn't wait for the sentences");
            assert!(!session.locate_cue(page.generation, 1, Some(0), None, None).unwrap());
            assert!(!events.iter().any(narration));
            assert!(session.attach_narration().unwrap());
        }
        if !events.iter().any(narration) {
            events.extend(wait(&session, narration));
        }
        if page.cue_rects.is_none() && sentences(&events, &page).is_none() {
            events.extend(wait(
                &session,
                |event| matches!(event, ReaderEvent::PageCues { page: number, .. } if *number == page.page),
            ));
        }
        let shapes = page.cue_rects.clone().or_else(|| sentences(&events, &page)).unwrap();
        assert!(shapes.iter().any(|shape| shape.cues == [0] && !shape.rects.is_empty()), "{early}");
        let redrawn =
            events.iter().filter(|event| matches!(event, ReaderEvent::Page { page: p } if p.revision > page.revision));
        assert_eq!(redrawn.count(), 0, "the page isn't drawn again");
        // Announced once, however often it is wanted.
        assert!(session.attach_narration().unwrap());
        assert!(session.locate_cue(page.generation, 2, Some(0), None, None).unwrap());
        let events = wait(&session, |event| matches!(event, ReaderEvent::CueLocated { request_id: 2, .. }));
        assert!(!events.iter().any(narration));
        // Pages drawn from now on carry their sentences, in this layout and the next.
        assert!(session.go_to_page(6).unwrap());
        assert!(page_shown(&session, 6).cue_rects.is_some());
        session.resize(ReaderScreen { width: 420, ..super::tests::SCREEN }).unwrap();
        let (_, page) = laid_out(&session);
        assert!(page.cue_rects.is_some());
        // On a small screen, the sentence is found on the page its clip has reached.
        session.resize(ReaderScreen { width: 420, height: 200, ..super::tests::SCREEN }).unwrap();
        let (_, page) = laid_out(&session);
        let located = |request, progress| {
            assert!(session.locate_cue(page.generation, request, Some(0), progress, None).unwrap());
            let events = wait(
                &session,
                |event| matches!(event, ReaderEvent::CueLocated { request_id, .. } if *request_id == request),
            );
            events.iter().find_map(|event| match event {
                ReaderEvent::CueLocated { page, .. } => *page,
                _ => None,
            })
        };
        let start = located(3, None).unwrap();
        assert!(located(4, Some(verso_core::document::readaloud::WHOLE)).unwrap() > start);
        session.close_book().unwrap();
        closed(&session);
    }
}

#[test]
fn a_sentence_has_free_ends_where_no_other_is_beside_it_on_the_line() {
    use verso_core::document::readaloud::ReadaloudCueGeometry;
    use verso_core::geom::Rect;
    let shape = |cue, rects: &[Rect]| ReadaloudCueGeometry {
        cues: vec![cue],
        rects: rects.to_vec(),
        lines: vec![None; rects.len()],
        from: 0,
        to: verso_core::document::readaloud::WHOLE,
    };
    let shapes = narration::shapes(
        &[
            // The paragraph around the first two sentences.
            shape(0, &[Rect::new(40, 0, 400, 30), Rect::new(40, 30, 400, 30)]),
            shape(1, &[Rect::new(40, 0, 300, 30)]),
            shape(2, &[Rect::new(345, 0, 95, 30), Rect::new(40, 30, 400, 30)]),
            // The next column.
            shape(3, &[Rect::new(500, 0, 400, 30)]),
        ],
        1,
    );
    let ends: Vec<Vec<_>> = shapes.iter().map(|s| s.ends.iter().map(|e| (e.left, e.right)).collect()).collect();
    let free = (true, true);
    assert_eq!(ends, [vec![free, free], vec![(true, false)], vec![(false, true), free], vec![free]]);
}

#[test]
fn a_failed_save_its_recovery_and_the_readers_end_wake_the_player_too() {
    use crate::AudioEvent;
    let shelf = Shelf::with_books(1, readaloud);
    let id = shelf.id("aloud.epub");
    // Either may have made the writer they share.
    for reader_first in [true, false] {
        let (session, audio) = if reader_first {
            let session = shelf.open("aloud.epub");
            wait(&session, |event| matches!(event, ReaderEvent::Layout { .. }));
            (session, crate::audio::tests::play(&shelf.app, &id).0)
        } else {
            let audio = crate::audio::tests::play(&shelf.app, &id).0;
            let session = shelf.open("aloud.epub");
            wait(&session, |event| matches!(event, ReaderEvent::Layout { .. }));
            (session, audio)
        };
        // A folder in the record's place can't be written over.
        let record = shelf.app.paths.data.join("books").join(format!("{id}.json"));
        let kept = record.with_extension("kept");
        if record.exists() {
            std::fs::rename(&record, &kept).unwrap();
        }
        std::fs::create_dir_all(&record).unwrap();
        shelf.waker.take();
        audio.playing(0, 1_000, 0).unwrap();
        audio.flush().unwrap();
        shelf.waker.wait_for(dirty::POSITION_WRITER);
        wait(&session, |event| matches!(event, ReaderEvent::SaveFailed { .. }));
        crate::audio::tests::wait(&audio, |event| matches!(event, AudioEvent::SaveFailed { .. }));

        std::fs::remove_dir(&record).unwrap();
        if kept.exists() {
            std::fs::rename(&kept, &record).unwrap();
        }
        shelf.waker.take();
        audio.playing(0, 2_000, 0).unwrap();
        audio.flush().unwrap();
        shelf.waker.wait_for(dirty::POSITION_WRITER);
        crate::audio::tests::wait(&audio, |event| matches!(event, AudioEvent::SaveRecovered));
        wait(&session, |event| matches!(event, ReaderEvent::SaveRecovered));

        shelf.waker.take();
        session.close_book().unwrap();
        shelf.waker.wait_for(dirty::ALL);
        closed(&session);
        crate::audio::tests::close(&audio);
    }
}

#[test]
fn a_reader_opened_after_listening_gets_the_place_heard_without_asking() {
    let shelf = Shelf::with_books(1, readaloud);
    let (audio, _) = crate::audio::tests::play(&shelf.app, &shelf.id("aloud.epub"));
    audio.playing(0, 100, 0).unwrap();
    audio.playing(0, 45_000, 0).unwrap();
    let request = audio.flush().unwrap();
    crate::audio::tests::wait(
        &audio,
        |event| matches!(event, crate::AudioEvent::Flushed { request_id, .. } if *request_id == request),
    );
    let session = shelf.open("aloud.epub");
    let events = wait(&session, narration);
    assert!(events.contains(&ReaderEvent::NarrationAvailable { listened: true }));
    let heard = Some(crate::AudioPoint { track: 0, position_ms: 45_000 });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ReaderEvent::Narration { place, listened: true, .. } if *place == heard)),
        "{events:?}"
    );
    session.close_book().unwrap();
    closed(&session);

    // A passage chosen to open is read as any page is.
    let session = shelf.open("aloud.epub");
    session.with("a passage", |s| s.reader_moves(true)).unwrap();
    laid_out(&session);
    let audio = shelf.app.store.book_state_to_edit(&shelf.id("aloud.epub")).unwrap().unwrap().audio;
    assert!(!session.with("opened", |s| (s.open_narration(audio), s.narration.awaiting_heard).1).unwrap());
    session.close_book().unwrap();
    closed(&session);

    // Closed before the reader got there, it still opens there next time, also
    // after a new layout of the page, unless the reader turned it meanwhile.
    for (relaid, turned) in [(false, false), (true, false), (false, true)] {
        let session = shelf.open("aloud.epub");
        let (_, page) = laid_out(&session);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while session.state.lock_unpoisoned().narration.timeline.is_none() {
            assert!(std::time::Instant::now() < deadline, "the timeline was never read");
            session.drain().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(present(&session, &page));
        if relaid {
            session.resize(ReaderScreen { width: 420, ..super::tests::SCREEN }).unwrap();
            assert!(present(&session, &laid_out(&session).1));
        }
        if turned {
            assert!(session.go_to_page(6).unwrap());
            let page = page_shown(&session, 6);
            assert!(present(&session, &page));
        }
        session.close_book().unwrap();
        closed(&session);
        let session = shelf.open("aloud.epub");
        let still = !turned;
        wait(&session, |event| matches!(event, ReaderEvent::NarrationAvailable { listened } if *listened == still));
        session.close_book().unwrap();
        closed(&session);
    }
}

#[test]
fn a_timeline_read_after_the_close_is_dropped_and_one_that_cant_be_read_ends_the_narration() {
    let shelf = Shelf::with_books(1, readaloud);
    let session = shelf.open("aloud.epub");
    let (_, page) = laid_out(&session);
    session.with("failed", |s| s.note(Note::Timeline(None))).unwrap();
    assert!(session.drain().unwrap().contains(&ReaderEvent::NarrationFailed));
    assert!(!session.attach_narration().unwrap());
    assert!(present(&session, &page), "reading goes on");
    session.close_book().unwrap();
    closed(&session);
    drop(session);

    let session = shelf.open("aloud.epub");
    laid_out(&session);
    assert!(session.attach_narration().unwrap());
    session.close_book().unwrap();
    closed(&session);
    let timeline = timeline(&shelf);
    let late = Arc::downgrade(&timeline);
    session.with("late", |s| s.note(Note::Timeline(Some(timeline)))).unwrap();
    assert!(session.drain().unwrap().is_empty());
    assert!(late.upgrade().is_none(), "nobody keeps it");
}

/// The book's timeline, as the session's thread reads it.
fn timeline(shelf: &Shelf) -> Arc<verso_core::audio::smil::SmilTimeline> {
    let library = shelf.app.library().unwrap();
    let index = library.worker().current_nowait().unwrap();
    narration::load(&shelf.app.store, &index.books[0], &AtomicBool::new(false)).unwrap()
}
