use super::*;
use crate::document::Position;

/// An ebook of 100 characters a page: Contents as (title, level, start), and
/// the hidden character ranges.
struct Text {
    toc: Vec<TocEntry>,
    map: TextMap,
    hidden: Hidden,
}
impl Text {
    fn new(length: u64, toc: &[(&str, usize, u64)], hidden: &[(u64, u64)]) -> Self {
        let entry = |(i, &(title, level, start)): (usize, &(&str, usize, u64))| TocEntry {
            title: title.into(),
            level,
            page: (start / 100) as usize,
            position: Position(format!("/{i}")),
            y: None,
        };
        let toc: Vec<TocEntry> = toc.iter().enumerate().map(entry).collect();
        let starts = toc.iter().map(|e| (e.position.0.clone(), e.page as u64 * 100)).collect();
        Self { toc, map: TextMap { length, starts, ..Default::default() }, hidden: Hidden::new(hidden.iter().copied()) }
    }
    fn outline(&self) -> TextOutline<'_> {
        let names = ChapterNames::of_text(&self.toc);
        TextOutline::new(&self.toc, &names, Some(&self.map), &self.hidden, (self.map.length / 100) as usize)
    }
}

/// An audiobook of one file a chapter, (title, length); an empty title is a
/// name made from the place.
struct Audio {
    tracks: Vec<Track<'static>>,
    chapters: Vec<BookChapter>,
}
impl Audio {
    fn new(files: &[(&str, u64)]) -> Self {
        let names = ["1.mp3", "2.mp3", "3.mp3", "4.mp3", "5.mp3", "6.mp3"];
        Self {
            tracks: files.iter().zip(names).map(|(&(_, duration_ms), name)| Track { name, duration_ms }).collect(),
            chapters: files
                .iter()
                .enumerate()
                .map(|(track, &(title, duration_ms))| BookChapter {
                    track,
                    start_ms: 0,
                    duration_ms,
                    title: if title.is_empty() { format!("Ch. {}", track + 1) } else { title.into() },
                    named: !title.is_empty(),
                })
                .collect(),
        }
    }
    fn outline(&self) -> AudioOutline<'_> {
        AudioOutline::new(&self.tracks, &self.chapters, &ChapterNames::of_audio(&self.chapters))
    }
}

/// From a text offset to (track, ms), and from there to an offset.
fn to_audio(text: &Text, audio: &Audio, offset: u64) -> (Matched, u32, u64) {
    let found = audio.outline().find(&text.outline().spot(0, Some(offset), 0)).unwrap();
    (found.matched, found.place.track_index, found.place.position_ms)
}
fn to_text(audio: &Audio, text: &Text, track: usize, ms: u64) -> (Matched, u64) {
    let found = text.outline().find(&audio.outline().spot(track, ms)).unwrap();
    (found.matched, found.place.offset.unwrap())
}

#[test]
fn a_place_goes_as_far_into_the_same_chapter() {
    use Matched::*;
    // Each has something before the first chapter that the other lacks.
    let text = Text::new(
        10_000,
        &[
            ("Copyright", 1, 0),
            ("Preface", 1, 500),
            ("1. The Harbour", 1, 2_000),
            ("Chapter 2: The Siege", 1, 4_000),
            ("Notes", 1, 8_000),
        ],
        &[],
    );
    let audio =
        Audio::new(&[("Opening Credits", 1_000), ("02 - The Harbour", 30_000), ("Chapter Two", 60_000), ("", 9_000)]);
    assert_eq!(to_audio(&text, &audio, 3_000), (Chapter, 1, 15_000), "by title");
    assert_eq!(to_audio(&text, &audio, 5_000), (Chapter, 2, 15_000), "by number");
    assert_eq!(to_text(&audio, &text, 1, 15_000), (Chapter, 3_000));
    assert_eq!(to_text(&audio, &text, 2, 15_000), (Chapter, 5_000));
    // The preface is not read, and "Ch. 4" is only the file's place.
    assert_eq!(to_audio(&text, &audio, 1_000), (Progress, 1, 9_000));
    assert_eq!(to_text(&audio, &text, 3, 0), (Progress, 9_100));

    let found = audio.outline().find(&text.outline().spot(0, Some(5_000), 0)).unwrap();
    assert_eq!(
        (found.chapter, found.place.track.as_str(), found.progress),
        (Some((2, "Chapter Two".into())), "3.mp3", 4_600)
    );
    let found = text.outline().find(&audio.outline().spot(2, 15_000)).unwrap();
    assert_eq!(
        (found.chapter, found.place.page, found.progress),
        (Some((3, "Chapter 2: The Siege".into())), 50, 5_000)
    );
}

#[test]
fn chapters_of_one_name_are_told_apart_by_part_or_order_or_not_at_all() {
    use Matched::*;
    let text = Text::new(
        8_000,
        &[
            ("Part One", 1, 0),
            ("Chapter 1", 2, 0),
            ("Chapter 2", 2, 2_000),
            ("Part Two", 1, 4_000),
            ("Chapter 1", 2, 4_000),
            ("Chapter 2", 2, 6_000),
        ],
        &[],
    );
    let name = |titles: [&'static str; 4]| Audio::new(&titles.map(|title| (title, 10_000)));
    let by_part = name(["Part 1, Chapter 1", "Part 1, Chapter 2", "Part 2, Chapter 1", "Part 2, Chapter 2"]);
    let by_order = name(["Chapter 1", "Chapter 2", "Chapter 1", "Chapter 2"]);
    for audio in [&by_part, &by_order] {
        assert_eq!(to_audio(&text, audio, 5_000), (Chapter, 2, 5_000));
        assert_eq!(to_text(audio, &text, 2, 5_000), (Chapter, 5_000));
    }
    // Counted on through the book, "Chapter 1" isn't the second part's.
    let through = name(["Chapter 1", "Chapter 2", "Chapter 3", "Chapter 4"]);
    assert_eq!(to_audio(&text, &through, 4_400), (Progress, 2, 2_000));
    // One chapter cut into files of one title.
    let cut = name(["Prologue", "The Siege", "The Siege", "Epilogue"]);
    let siege = Text::new(8_000, &[("Prologue", 1, 0), ("The Siege", 1, 1_000), ("Epilogue", 1, 5_000)], &[]);
    assert_eq!(to_audio(&siege, &cut, 4_000), (Chapter, 2, 5_000));
    assert_eq!(to_text(&cut, &siege, 2, 5_000), (Chapter, 4_000));
}

#[test]
fn a_file_number_or_a_far_chapter_of_the_same_number_is_no_match() {
    use Matched::*;
    let names: Vec<String> = (1..=45).map(|n| format!("{n:02}")).collect();
    let text = |count: usize| {
        let toc: Vec<_> = (0..count).map(|i| (names[i].as_str(), 1, i as u64 * 1_000)).collect();
        Text::new(count as u64 * 1_000, &toc, &[])
    };
    let chapters = |count: usize, a_file_each: bool| -> Vec<BookChapter> {
        let chapter = |i: usize| BookChapter {
            track: if a_file_each { i } else { 0 },
            start_ms: if a_file_each { 0 } else { i as u64 * 1_000 },
            duration_ms: 1_000,
            title: names[i].clone(),
            named: true,
        };
        (0..count).map(chapter).collect()
    };
    let folder = |count: usize| Audio {
        tracks: names[..count].iter().map(|n| Track { name: n.clone().leak(), duration_ms: 1_000 }).collect(),
        chapters: chapters(count, true),
    };
    let single = |count: usize| Audio {
        tracks: vec![Track { name: "", duration_ms: count as u64 * 1_000 }],
        chapters: chapters(count, false),
    };
    // The tenth of 45 files isn't the tenth of 20 chapters, wherever it is.
    assert_eq!(to_text(&folder(45), &text(20), 9, 500), (Progress, 4_222));
    assert_eq!(to_text(&folder(22), &text(20), 9, 500).0, Progress);
    assert_eq!(to_audio(&text(20), &folder(22), 9_500).0, Progress);
    assert_eq!(to_text(&folder(20), &text(20), 9, 500), (Chapter, 9_500));
    // One file's own chapters are chapters, unless the place says otherwise.
    assert_eq!(to_text(&single(22), &text(20), 0, 9_500), (Chapter, 9_500));
    assert_eq!(to_text(&single(45), &text(20), 0, 9_500).0, Progress);
    assert_eq!(to_audio(&text(20), &single(45), 9_500).0, Progress);
}

#[test]
fn a_deeper_entry_falls_back_to_the_chapter_around_it() {
    // The book's own title and a spoken "Part One" aren't the chapter.
    let text = Text::new(
        8_000,
        &[("Dune", 1, 0), ("Part One", 2, 0), ("Chapter 1", 3, 0), ("Scene", 4, 1_000), ("Chapter 2", 3, 4_000)],
        &[],
    );
    let audio = Audio::new(&[("Part One", 10), ("Chapter 1", 40_000), ("Chapter 2", 40_000)]);
    assert_eq!(to_audio(&text, &audio, 2_000), (Matched::Chapter, 1, 20_000));
    let whole = Audio::new(&[("Part One", 100), ("Dune", 80_000)]);
    assert_eq!(to_audio(&text, &whole, 2_000).0, Matched::Progress);
}

#[test]
fn progress_skips_hidden_sections() {
    // A foreword and the notes are left out: 1000..9000 is the main text.
    let text = Text::new(
        10_000,
        &[("Foreword", 1, 0), ("Book", 1, 1_000), ("Notes", 1, 9_000)],
        &[(0, 1_000), (9_000, 10_000)],
    );
    let audio = Audio::new(&[("", 20_000), ("", 60_000)]);
    assert_eq!(to_audio(&text, &audio, 5_000), (Matched::Progress, 1, 20_000));
    assert_eq!(to_text(&audio, &text, 1, 20_000), (Matched::Progress, 5_000));
    // The end of the audio is the end of the main text, not of the notes.
    assert_eq!(to_text(&audio, &text, 1, 60_000).1, 8_999);
    assert_eq!(to_text(&audio, &text, 0, 0).1, 1_000);
    // A chapter with a hidden section in it.
    let text = Text::new(10_000, &[("One", 1, 0), ("Two", 1, 4_000)], &[(1_000, 2_000)]);
    let audio = Audio::new(&[("One", 30_000), ("Two", 60_000)]);
    assert_eq!(to_audio(&text, &audio, 2_500), (Matched::Chapter, 0, 15_000));
    assert_eq!(to_text(&audio, &text, 0, 15_000), (Matched::Chapter, 2_500));
    // Known only by its saved progress, of the main text.
    let found = audio.outline().find(&Spot::at_progress(5_000)).unwrap();
    assert_eq!((found.place.track_index, found.place.position_ms), (1, 15_000));
}

#[test]
fn unknown_lengths_and_missing_chapters_still_give_a_place() {
    let text = Text::new(10_000, &[("One", 1, 0), ("Two", 1, 4_000)], &[]);
    let unknown = Audio::new(&[("One", 0), ("Two", 0)]);
    assert_eq!(to_audio(&text, &unknown, 7_000), (Matched::ChapterStart, 1, 0));
    assert_eq!(to_text(&unknown, &text, 1, 9_000), (Matched::ChapterStart, 4_000));
    let spot = Spot::at_progress(7_000);
    // Tracks count the same then; a single file has no answer.
    assert_eq!(unknown.outline().find(&spot).unwrap().place.track_index, 1);
    let single = [Track { name: "", duration_ms: 0 }];
    let none = ChapterNames::default();
    assert_eq!(AudioOutline::new(&single, &[], &none).find(&spot), None);
    assert_eq!(AudioOutline::new(&[], &[], &none).find(&spot), None);
    let single = [Track { name: "", duration_ms: 1_000 }];
    let found = AudioOutline::new(&single, &[], &none).find(&spot).unwrap();
    assert_eq!((found.place.position_ms, found.chapter, found.progress), (700, None, 7_000));
    // A PDF goes by its pages, also over its hidden ones.
    let hidden = Hidden::new([]).with_pages(12, std::iter::once(0..2));
    let pdf = TextOutline::new(&[], &none, Some(&TextMap::default()), &hidden, 12);
    let found = pdf.find(&spot).unwrap();
    assert_eq!((found.place, found.progress), (TextPlace { page: 9, offset: None }, 7_000));
    assert_eq!(pdf.spot(9, None, 0), spot);
    assert_eq!(TextOutline::new(&[], &none, None, Hidden::none(), 0).find(&spot), None);
    // Places come from saved files.
    unknown.outline().spot(1, u64::MAX);
    let endless = Audio::new(&[("One", u64::MAX), ("One", u64::MAX)]);
    let spot = endless.outline().spot(1, u64::MAX);
    assert_eq!(endless.outline().find(&spot).unwrap().place.track_index, 1);
}

/// `cargo test -p verso-core --features audio --release outlines_of_a_long -- --ignored --nocapture`
#[test]
#[ignore]
fn outlines_of_a_long_book() {
    let titles: Vec<String> = (0..4_000).map(|i| format!("Chapter {i}: The Siege of the {i}th Harbour")).collect();
    let toc: Vec<(&str, usize, u64)> =
        titles.iter().enumerate().map(|(i, t)| (t.as_str(), 1, i as u64 * 100)).collect();
    let text = Text::new(400_000, &toc, &[]);
    let chapters: Vec<BookChapter> = (0..4_000)
        .map(|i| BookChapter {
            track: 0,
            start_ms: i as u64 * 1_000,
            duration_ms: 1_000,
            title: titles[i].clone(),
            named: true,
        })
        .collect();
    let tracks = [Track { name: "", duration_ms: 4_000_000 }];
    let timed = |what: &str, run: &dyn Fn()| {
        run();
        let started = std::time::Instant::now();
        (0..10).for_each(|_| run());
        println!("{what}: {:?}", started.elapsed() / 10);
    };
    timed("cutting the text's titles", &|| drop(ChapterNames::of_text(&text.toc)));
    timed("cutting the audio's", &|| drop(ChapterNames::of_audio(&chapters)));
    let (in_text, in_audio) = (ChapterNames::of_text(&text.toc), ChapterNames::of_audio(&chapters));
    let outline = || TextOutline::new(&text.toc, &in_text, Some(&text.map), &text.hidden, 4_000);
    timed("the text's outline and spot", &|| drop(outline().spot(0, Some(200_050), 0)));
    timed("the audio's", &|| drop(AudioOutline::new(&tracks, &chapters, &in_audio).spot(0, 2_000_500)));
}
