//! ID3v2 and ID3v1 as `id3` reads them.

use std::io::Cursor;

use super::*;

pub(super) fn synchsafe(n: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (n >> shift) as u8 & 0x7f)
}

pub(super) fn frame(major: u8, id: &str, body: &[u8]) -> Vec<u8> {
    let mut out = id.as_bytes().to_vec();
    match major {
        2 => out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]),
        3 => out.extend((body.len() as u32).to_be_bytes().into_iter().chain([0, 0])),
        _ => out.extend(synchsafe(body.len()).into_iter().chain([0, 0])),
    }
    out.extend_from_slice(body);
    out
}

pub(super) fn tag(major: u8, flags: u8, frames: &[u8]) -> Vec<u8> {
    [&b"ID3"[..], &[major, 0, flags], &synchsafe(frames.len()), frames].concat()
}

/// Ten MPEG-1 layer III frames: 128 kbit/s at 44.1 kHz, 417 bytes each.
pub(super) fn mpeg(frames: usize) -> Vec<u8> {
    [&[0xff, 0xfb, 0x90, 0][..], &[0; 413]].concat().repeat(frames)
}

fn latin1(text: &str) -> Vec<u8> {
    [&[0][..], text.as_bytes()].concat()
}

fn chap(major: u8, id: &str, start_ms: u32, children: &[u8]) -> Vec<u8> {
    let times = [start_ms.to_be_bytes(), 0u32.to_be_bytes(), [0xff; 4], [0xff; 4]].concat();
    frame(major, "CHAP", &[id.as_bytes(), &[0], &times, children].concat())
}

fn track(bytes: &[u8]) -> TrackInfo {
    read_track_from_reader(Cursor::new(bytes)).unwrap()
}

#[test]
fn text_encodings_and_frames_of_every_version() {
    // ISO-8859-1, UTF-16 with either mark and without one, UTF-16BE, UTF-8.
    for (encoded, expected) in [
        (&b"\0Caf\xe9\0"[..], "Café"),
        (b"\x01\xff\xfeC\0\xe9\0\0\0", "Cé"),
        (b"\x01\xfe\xff\0C\0\xe9", "Cé"),
        (b"\x01C\0\xe9\0", "Cé"),
        (b"\x02\0C\0\xe9", "Cé"),
        (b"\x03C\xc3\xa9\0", "Cé"),
    ] {
        for major in [3, 4] {
            let title = frame(major, "TIT2", encoded);
            let chapter = chap(major, "c1", 5_000, &title);
            let read = track(&[tag(major, 0, &[title, chapter].concat()), mpeg(10)].concat());
            assert_eq!((read.title.as_str(), read.chapters[0].title.as_str()), (expected, expected), "2.{major}");
        }
    }
    let frames = [
        frame(4, "TALB", &latin1("Album")),
        frame(4, "TPE2", &latin1("Band")),
        frame(4, "TPE1", &latin1("Ann\0Bo")),
        frame(4, "TCOM", &latin1("Composer")),
        frame(4, "TXXX", &latin1("Narrator\0Nia")),
        frame(4, "TXXX", &latin1("SERIES-PART\x001.5")),
        frame(4, "TRCK", &latin1("3/12")),
        frame(4, "TPOS", &latin1("2")),
        frame(4, "TLAN", &latin1("eng")),
        chap(4, "b", 90_000, &[]),
        chap(4, "a", 0, &frame(4, "TIT2", &latin1("First\n chapter"))),
    ]
    .concat();
    let read = track(&[tag(4, 0, &frames), mpeg(100)].concat());
    assert_eq!(
        (read.album.as_str(), read.authors.as_slice(), read.narrator.as_str()),
        ("Album", &["Ann".to_owned(), "Bo".to_owned()][..], "Nia"),
    );
    assert_eq!(
        (read.number, read.disc, read.language.as_str(), read.series_index.as_str()),
        (Some(3), Some(2), "eng", "1.5")
    );
    let chapters: Vec<_> = read.chapters.iter().map(|c| (c.start_ms, c.title.as_str())).collect();
    assert_eq!(chapters, [(0, "First chapter"), (90_000, "")]);
    // 100 frames of 26 ms.
    assert!((2_500..2_700).contains(&read.duration_ms), "{}", read.duration_ms);
    // ID3v2.2's short headers, and ID3v2.3 unsynchronised as a whole, whose
    // stuffed zeros aren't in the frame sizes.
    let old = track(&[tag(2, 0, &frame(2, "TT2", &latin1("Old"))), mpeg(10)].concat());
    assert_eq!(old.title, "Old");
    let mut stuffed = tag(3, 0x80, &frame(3, "TIT2", b"\0\xff\xfe"));
    stuffed.insert(stuffed.len() - 1, 0);
    stuffed[9] += 1;
    assert_eq!(track(&[stuffed, mpeg(10)].concat()).title, "ÿþ");
}

#[test]
fn id3v1_fills_only_what_is_missing() {
    let mut v1 = [0; 128];
    v1[..3].copy_from_slice(b"TAG");
    v1[3..7].copy_from_slice(b"Old\xe9");
    v1[33..36].copy_from_slice(b"Cy ");
    v1[126] = 7;
    let read = track(&[tag(3, 0, &frame(3, "TIT2", &latin1("New"))), mpeg(10), v1.to_vec()].concat());
    assert_eq!((read.title.as_str(), read.authors.as_slice(), read.number), ("New", &["Cy".to_owned()][..], Some(7)));
}

#[test]
fn hostile_tags_are_bounded() {
    // A chapter in a chapter, deep enough to overflow a recursive reader.
    let mut nested = frame(4, "TIT2", &latin1("deep"));
    for _ in 0..10_000 {
        nested = chap(4, "", 0, &nested);
    }
    let read = track(&[tag(4, 0, &nested), mpeg(10)].concat());
    assert_eq!((read.chapters.len(), read.title.as_str()), (1, ""));
    // More chapters than are kept, a huge title and a frame past the tag.
    let many = chap(3, "c", 0, &[]).repeat(MAX_CHAPTERS + 1);
    let long = frame(3, "TIT2", &latin1(&"é".repeat(100_000)));
    let past = [&b"TALB"[..], &u32::MAX.to_be_bytes(), &[0, 0, 0]].concat();
    let read = track(&[tag(3, 0, &[long, many, past].concat()), mpeg(10)].concat());
    assert_eq!(read.chapters.len(), MAX_CHAPTERS);
    assert!(read.title.len() <= MAX_TEXT && read.album.is_empty());
}
