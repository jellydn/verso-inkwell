use super::*;
use crate::annotations::notes::{ExportFormat, Notes, Query, Sort};
use crate::annotations::{export, worker};
use crate::device::Waker;
use crate::library::audiobook::{AudioBookMeta, AudioTrack, TrackFile};

fn place(track_index: u32, track: &str, position_ms: u64) -> AudioPlace {
    AudioPlace { track_index, track: track.into(), position_ms }
}

/// A folder audiobook of two hours-long tracks on disk under `root`.
fn folder(root: &std::path::Path) -> Book {
    let dir = root.join("Dune");
    std::fs::create_dir_all(&dir).unwrap();
    let tracks = ["1.mp3", "2.mp3"].map(|name| {
        std::fs::write(dir.join(name), name).unwrap();
        let file = TrackFile { name: name.into(), stamp: crate::library::source::stamp(&dir.join(name)).unwrap() };
        AudioTrack { file, duration_ms: 7_200_000, ..Default::default() }
    });
    let mut book = crate::library::selection_tests::book(1);
    let audio = AudioBookMeta { tracks: tracks.into(), ..Default::default() };
    book.stamp = audio.stamp();
    book.path = dir;
    book.audio = Some(Box::new(audio));
    book.annotation_id = "dune".into();
    book.fingerprint = "content".into();
    book.metadata.title = "Dune".into();
    book
}

#[test]
fn a_record_keeps_its_bytes_and_a_bad_audio_value_costs_only_itself() {
    let mark = Annotation {
        chapter: "Ch. 3".into(),
        ..Annotation::audio_bookmark("dune", "content", &place(1, "2.mp3", 862_000), String::new())
    };
    let json = serde_json::to_string(&mark).unwrap();
    assert!(json.ends_with(r#""audio_ms":862000,"audio_track":1,"audio_file":"2.mp3"}"#), "{json}");
    assert!(mark.is_audio() && !mark.awaits_opening());
    // One without a fingerprint still doesn't wait for opening words.
    assert!(!Annotation { fingerprint: String::new(), ..mark.clone() }.awaits_opening());
    let text = Annotation { audio_ms: None, audio_track: None, audio_file: None, ..mark.clone() };
    assert!(!serde_json::to_string(&text).unwrap().contains("audio"));
    for (from, to, expected) in [
        ("862000", "-1", (Some(0), Some(1), Some("2.mp3"))),
        ("862000", r#""soon""#, (Some(0), Some(1), Some("2.mp3"))),
        (r#""audio_track":1"#, r#""audio_track":5000000000"#, (Some(862_000), None, Some("2.mp3"))),
        (r#""2.mp3""#, "[2]", (Some(862_000), Some(1), None)),
    ] {
        let read: Annotation = serde_json::from_str(&json.replace(from, to)).unwrap();
        assert_eq!((read.audio_ms, read.audio_track, read.audio_file.as_deref()), expected, "{to}");
    }
}

#[test]
fn toggling_a_folder_audiobook_adds_at_another_time_and_removes_at_the_same() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path().join("data"));
    let book = folder(dir.path());
    let flip = |at: AudioPlace, confirmed| toggle(&store, &book, 0, &at, Default::default(), confirmed).unwrap();
    let added = |toggled| match toggled {
        Toggled::Added(id) => id,
        other => panic!("{other:?}"),
    };
    let first = added(flip(place(1, "2.mp3", 5_000), false));
    added(flip(place(1, "2.mp3", 6_000), false));
    added(flip(place(0, "1.mp3", 5_000), false));
    // The same second of the same file, though the folder's indexes moved.
    assert_eq!(flip(place(0, "2.mp3", 5_900), false), Toggled::Removed);
    // Bookmarks of files that are gone stay, also those whose index or start
    // of the last track is where they now play from.
    let gone = [added(flip(place(1, "old.mp3", 6_000), false)), added(flip(place(7, "older.mp3", 9_000), false))];
    let last = added(flip(place(1, "2.mp3", 0), false));
    assert_eq!(flip(place(1, "2.mp3", 0), false), Toggled::Removed);
    let mut c = Collection::load(&store, "dune")?;
    assert!(gone.iter().all(|id| c.records.iter().any(|a| a.id == *id)));
    assert!(!c.records.iter().any(|a| a.id == first || a.id == last));
    gone.iter().for_each(|id| c.remove(id));
    c.commit(&store, "dune")?;
    assert_eq!(c.records.len(), 2);
    assert_eq!(c.manifest.book.as_ref().map(|b| b.title.as_str()), Some("Dune"));

    let id = c.records[0].id.clone();
    let note = crate::annotations::notes::Edit::Note(Some("again".into()));
    crate::annotations::notes::edit(&store, "dune", &id, &note, None)?;
    assert_eq!(flip(place(1, "2.mp3", 6_000), false), Toggled::Confirm);
    let hold = store.annotation_owners().hold("dune");
    assert_eq!(flip(place(1, "2.mp3", 6_000), true), Toggled::Held);
    drop(hold);
    assert_eq!(flip(place(1, "2.mp3", 6_000), true), Toggled::Removed);
    assert_eq!(Collection::load(&store, "dune")?.records.len(), 1);

    // Added and removed by themselves, in playing order.
    let mark = |ms| add(&store, &book, 0, &place(0, "1.mp3", ms), Default::default()).unwrap().unwrap();
    let early = mark(2_000);
    assert_eq!(mark(2_900), early, "already there");
    let listed =
        || list(&store, &book).unwrap().into_iter().map(|(a, track, ms)| (a.id, track, ms)).collect::<Vec<_>>();
    let all = listed();
    assert_eq!(all.iter().map(|m| (m.1, m.2)).collect::<Vec<_>>(), [(0, 2_000), (0, 5_000)]);
    for _ in 0..2 {
        assert_eq!(remove(&store, &book, 0, &early)?, Some(()));
    }
    assert_eq!(listed(), all[1..]);

    // A note replaces the record; not of one that is gone, nor while a reader holds the book.
    let kept = all[1].0.clone();
    let note = |id: &str, text| set_note(&store, &book, 0, id, Some(text)).unwrap();
    let hold = store.annotation_owners().hold("dune");
    assert_eq!(note(&kept, "held"), None);
    drop(hold);
    assert_eq!((note(&early, "gone"), note(&kept, " spice ")), (None, Some(())));
    let noted = list(&store, &book)?.pop().unwrap().0;
    assert_eq!((noted.note.as_deref(), noted.id == kept), (Some("spice"), false));

    // Not once the book was deleted, unless it is there again.
    let since = store.book_saves();
    store.remove_book(&book.id)?;
    let late = |since| add(&store, &book, since, &place(0, "1.mp3", 9_000), Default::default()).unwrap();
    assert_eq!((late(since), listed().len()), (None, 1));
    assert!(late(store.book_saves()).is_some());
    Ok(())
}

#[test]
fn a_folder_audiobooks_worker_reuses_the_fingerprint_until_a_track_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path().join("data"));
    let book = folder(dir.path());
    let fingerprint_of = |book: &Book| -> Result<String> {
        let worker = worker::Worker::new(store.clone(), book.clone(), Waker::new(|| {}), None);
        worker.flush()?;
        Ok(worker
            .drain()
            .find_map(|r| match r {
                worker::Reply::Loaded(Ok((_, fingerprint))) => Some(fingerprint),
                _ => None,
            })
            .expect("Loaded(Ok)"))
    };
    assert_eq!(fingerprint_of(&book)?, "content");
    std::fs::write(book.path.join("2.mp3"), "another take")?;
    assert_eq!(fingerprint_of(&book)?, fingerprint::of_book(&book, [], &|| false)?);
    Ok(())
}

#[test]
fn notes_and_exports_order_audio_bookmarks_by_track_and_time_after_text() -> Result<()> {
    let _audio = crate::library::format::AudioBooks::register();
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path().join("data"));
    let book = folder(dir.path());
    let mark = |at: AudioPlace, chapter: &str| Annotation::audio_bookmark("dune", "content", &at, chapter.into());
    let mut c = Collection::load(&store, "dune")?;
    let spoken = "He who\ncontrols the spice.".into();
    c.add(Annotation { quotation: spoken, ..mark(place(1, "2.mp3", 3_862_000), "Ch. 3") });
    // Saved before a track was added ahead of its file: found by name.
    c.add(mark(place(5, "1.mp3", 862_000), "Arrakis"));
    c.add(mark(place(1, "2.mp3", 5_000), ""));
    let mut highlight = crate::annotations::tests::record("text");
    highlight.book = "dune".into();
    c.add(highlight);
    c.commit(&store, "dune")?;

    let mut notes = Notes::default();
    notes.refresh(&store, std::slice::from_ref(&book));
    let query = Query { book: Some("dune".into()), sort: Sort::Reading, ..Default::default() };
    let found: Vec<_> = notes.find(&query).items.iter().map(|i| i.audio).collect();
    assert_eq!(found, [None, Some((0, 862_000)), Some((1, 5_000)), Some((1, 3_862_000))]);

    let spoken_part = "\n**Bookmark** · 1:04:22 · Ch. 3 — \"He who controls the spice.\"\n";
    let audio_part = "\n## Audio bookmarks\n\n**Bookmark** · 14:22 · Arrakis\n";
    let markdown = notes.export(&query, ExportFormat::Markdown).text;
    assert!(markdown.contains("## Chapter\n") && markdown.contains(audio_part), "{markdown}");
    assert!(markdown.contains("\n**Bookmark** · 0:05\n") && markdown.contains(spoken_part));
    assert!(!markdown.contains("## Arrakis") && !markdown.contains("## Untitled"), "{markdown}");
    let plain = notes.export(&query, ExportFormat::Text).text;
    assert!(plain.contains("Dune\nBookmark · 14:22 · Arrakis\n"), "{plain}");
    assert!(plain.contains("Bookmark · 1:04:22 · Ch. 3 — \"He who controls the spice.\""), "{plain}");

    // The reader's export lists them as they come, under no chapter heading.
    let records = notes.find(&query).items.iter().map(|i| i.entry.record.clone()).collect();
    let export = export::Export {
        title: "Dune".into(),
        author: String::new(),
        records,
        pages: vec![],
        book_pages: vec![],
        total: 0,
    };
    let markdown = export::markdown(&export, "today");
    assert!(markdown.contains("*1 highlight · 3 bookmarks · "), "{markdown}");
    assert!(markdown.contains(audio_part) && markdown.contains(spoken_part), "{markdown}");
    assert_eq!(markdown.matches("\n## ").count(), 2, "{markdown}");
    Ok(())
}
