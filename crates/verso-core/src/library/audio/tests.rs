use std::io::Cursor;
use std::path::Path;

use super::*;
use crate::library::format::{AudioBooks, BookFormat, TextFiles};
use crate::library::intake;

mod chapters;
mod folders;
mod id3_tags;
mod lofty_tags;

fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn hdlr(handler: &[u8; 4]) -> Vec<u8> {
    atom(b"hdlr", &[&[0; 8][..], handler, &[0; 12]].concat())
}

/// A track of `handler` whose one sample entry is `kind` with `children`
/// after the audio fields.
fn trak(handler: &[u8; 4], kind: &[u8; 4], children: &[u8]) -> Vec<u8> {
    let entry = atom(kind, &[&[0; 28][..], children].concat());
    let stsd = atom(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1][..], &entry].concat());
    let minf = atom(b"minf", &atom(b"stbl", &stsd));
    atom(b"trak", &atom(b"mdia", &[hdlr(handler), minf].concat()))
}

fn mp4(brand: &[u8; 4], traks: &[Vec<u8>]) -> Vec<u8> {
    [atom(b"ftyp", brand), atom(b"mdat", &[0; 32]), atom(b"moov", &traks.concat())].concat()
}

fn sound() -> Vec<u8> {
    trak(b"soun", b"mp4a", &atom(b"esds", &[0; 4]))
}

fn refused(bytes: &[u8]) -> Option<Refused> {
    check(Cursor::new(bytes)).err().map(|e| e.downcast::<Refused>().expect("a refusal"))
}

fn ogg_page(flags: u8, id: &[u8]) -> Vec<u8> {
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend_from_slice(&[0; 20]);
    page.extend_from_slice(&[1, id.len() as u8]);
    page.extend_from_slice(id);
    page
}

#[test]
fn audio_files_are_books_by_extension_and_magic() {
    let _audio = AudioBooks::register();
    for (name, label, first) in [
        ("a.m4b", "M4B", &b"\0\0\0\x20ftypM4B "[..]),
        ("A.M4A", "M4A", b"\0\0\0\x20ftypM4A "),
        ("a.mp3", "MP3", b"ID3\x04\0\0\0\0\0\0\0\0"),
        ("b.Mp3", "MP3", b"\xff\xfb\x90\0\0\0\0\0\0\0\0\0"),
        ("a.opus", "OPUS", b"OggS\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\x13OpusHead"),
        ("a.ogg", "OGG", b"OggS\0\x02\0\0\0\0\0\0"),
        ("a.flac", "FLAC", b"fLaC\0\0\0\x22\0\0\0\0"),
    ] {
        let path = Path::new(name);
        assert_eq!(BookFormat::from_path(path), Some(BookFormat::Audio), "{name}");
        assert_eq!(BookFormat::label(path), Some(label));
        assert!(BookFormat::listed(path, &TextFiles::default(), || unreachable!()));
        assert!(intake::sanitize_book_name(name).is_ok(), "{name}");
        assert!(intake::sniff(BookFormat::Audio, name, first).is_ok(), "{name}");
        // A file without a name gets the same extension back from its bytes.
        let own = name.rsplit_once('.').unwrap().1.to_ascii_lowercase();
        assert_eq!(super::extension(first), Some(own.as_str()), "{name}");
        for wrong in [&b"PK\x03\x04\0\0\0\0\0\0\0\0"[..], b"\xff\xff\xff\xff\0\0\0\0\0\0\0\0", b""] {
            assert!(intake::sniff(BookFormat::Audio, name, wrong).is_err(), "{name}");
        }
    }
    // Neither other files nor a UTF-16 text's mark.
    for first in [&b"PK\x03\x04\0\0\0\0\0\0\0\0"[..], b"\xff\xfeH\0i\0\0\0\0\0\0\0", b""] {
        assert_eq!(super::extension(first), None);
    }
    for name in ["a.aax", "a.mp4", "a.wav", ".mp3", "mp3"] {
        assert_eq!(BookFormat::from_path(Path::new(name)), None, "{name}");
    }
}

#[test]
fn drm_and_video_are_refused() {
    let video = trak(b"vide", b"avc1", &[]);
    let sinf = atom(b"sinf", &[0; 8]);
    for (what, bytes, expected) in [
        ("audio", mp4(b"M4B ", &[sound()]), None),
        ("audio with chapter pictures", mp4(b"M4B ", &[video.clone(), sound()]), None),
        ("video only", mp4(b"isom", std::slice::from_ref(&video)), Some(Refused::Video)),
        ("no tracks", mp4(b"isom", &[]), Some(Refused::NotAudio)),
        ("Audible brand", mp4(b"aax ", &[sound()]), Some(Refused::Drm)),
        ("enca", mp4(b"M4A ", &[trak(b"soun", b"enca", &sinf)]), Some(Refused::Drm)),
        ("aavd", mp4(b"M4A ", &[trak(b"soun", b"aavd", &atom(b"adrm", &[0; 8]))]), Some(Refused::Drm)),
        ("drms", mp4(b"M4A ", &[trak(b"soun", b"drms", &[])]), Some(Refused::Drm)),
        ("sinf", mp4(b"M4A ", &[trak(b"soun", b"mp4a", &sinf)]), Some(Refused::Drm)),
        ("adrm", mp4(b"M4A ", &[trak(b"soun", b"mp4a", &atom(b"adrm", &[0; 8]))]), Some(Refused::Drm)),
    ] {
        assert_eq!(refused(&bytes), expected, "{what}");
    }
    for (what, pages, expected) in [
        ("opus", ogg_page(2, b"OpusHead"), None),
        ("vorbis beside video", [ogg_page(2, b"\x80theora"), ogg_page(2, b"\x01vorbis")].concat(), None),
        ("theora", [ogg_page(2, b"\x80theora"), ogg_page(0, b"data")].concat(), Some(Refused::Video)),
        ("unknown codec", ogg_page(2, b"fishead\0"), Some(Refused::NotAudio)),
    ] {
        assert_eq!(refused(&pages), expected, "{what}");
    }
}

#[test]
fn mp4_sizes_nesting_and_counts_are_bounded() {
    let ftyp = atom(b"ftyp", b"M4B ");
    let moov = atom(b"moov", &sound());
    // A 64-bit size, and a size of 0 for "to the end".
    let large = |size: u64| [&1u32.to_be_bytes()[..], b"mdat", &size.to_be_bytes(), &[0; 8]].concat();
    let open = [&[0; 4][..], b"moov", &sound()].concat();
    for good in [[ftyp.clone(), large(24), moov.clone()].concat(), [ftyp.clone(), open].concat()] {
        assert_eq!(refused(&good), None);
    }
    let mut nested = sound();
    for _ in 0..MAX_DEPTH {
        nested = atom(b"trak", &nested);
    }
    let crowd = atom(b"free", &[]).repeat(MAX_ATOMS as usize);
    for (what, rest) in [
        ("size under the header", [&4u32.to_be_bytes()[..], b"free"].concat()),
        ("64-bit size under the header", large(0)),
        ("64-bit size past the end", large(u64::MAX)),
        ("size past the end", [&99u32.to_be_bytes()[..], b"free"].concat()),
        ("too deep", atom(b"moov", &nested)),
        ("too many", [crowd, moov].concat()),
    ] {
        assert_eq!(refused(&[ftyp.clone(), rest].concat()), Some(Refused::Damaged), "{what}");
    }
}

#[test]
fn audiobooks_are_titled_by_their_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let _audio = AudioBooks::register();
    let path = dir.path().join("Book 1.5 - Dune.m4b");
    std::fs::write(&path, mp4(b"M4B ", &[sound()])).unwrap();
    let metadata = crate::library::read_metadata(&path).unwrap();
    assert_eq!((metadata.title.as_str(), metadata.version), ("Book 1.5 - Dune", Metadata::VERSION));
    std::fs::write(&path, mp4(b"aax ", &[sound()])).unwrap();
    assert!(intake::read_book_metadata(&path, BookFormat::Audio).is_err());
}

#[test]
fn an_audio_bookmark_saves_the_chapter_playing_or_its_number() {
    use crate::library::audiobook::{AudioBookMeta, AudioTrack};
    let chapters = [("", 1_000), ("Arrakis", 2_000)].map(|(t, start_ms)| Chapter { title: t.into(), start_ms });
    let mut book = crate::library::selection_tests::book(1);
    let file = |book: &Book, chapters: &[Chapter], track, ms| bookmark_chapter(book, chapters, track, ms);
    assert_eq!(file(&book, &chapters, 0, 500), "");
    assert_eq!(file(&book, &chapters, 0, 1_500), "Ch. 1");
    assert_eq!(file(&book, &chapters, 0, 2_000), "Arrakis");
    assert_eq!(file(&book, &[], 0, 2_000), "");
    let tracks = ["One", ""].map(|title| AudioTrack { title: title.into(), ..Default::default() });
    book.audio = Some(Box::new(AudioBookMeta { tracks: tracks.into(), ..Default::default() }));
    assert_eq!(file(&book, &[], 0, 0), "One");
    assert_eq!(file(&book, &[], 1, 0), "Ch. 2");
    assert_eq!(file(&book, &chapters, 1, 2_000), "Arrakis");
}

#[test]
fn a_books_chapters_run_through_its_files() {
    use crate::library::audiobook::{AudioBookMeta, AudioTrack};
    let own = |title: &str, start_ms| Chapter { title: title.into(), start_ms };
    let list = |book: &Book, files: &[Option<Vec<Chapter>>]| -> Vec<(usize, u64, u64, String)> {
        book_chapters(book, files).into_iter().map(|c| (c.track, c.start_ms, c.duration_ms, c.title)).collect()
    };
    let mut book = crate::library::selection_tests::book(1);
    book.metadata.duration_ms = 9_000;
    assert_eq!(list(&book, &[Some(vec![])]), []);
    let named = Some(vec![own("", 0), own("Arrakis", 2_000)]);
    let single = [(0, 0, 2_000, "Ch. 1".into()), (0, 2_000, 7_000, "Arrakis".into())];
    assert_eq!(list(&book, std::slice::from_ref(&named)), single);
    let tracks = ["One", "", "Three"].map(|title| AudioTrack { title: title.into(), ..Default::default() });
    book.audio = Some(Box::new(AudioBookMeta { tracks: tracks.into(), ..Default::default() }));
    let folder = [
        (0, 0, 0, "One".into()),
        (1, 0, 2_000, "Ch. 1".into()),
        (1, 2_000, 0, "Arrakis".into()),
        (2, 0, 0, "Three".into()),
    ];
    assert_eq!(list(&book, &[None, named.clone()]), folder);
    let full = Some(vec![own("x", 0); MAX_CHAPTERS]);
    assert_eq!(list(&book, &[full, named]).len(), MAX_CHAPTERS + 2);
}
