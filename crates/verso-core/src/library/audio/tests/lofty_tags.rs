//! lofty's formats, the cover, and what reaches [`Metadata`].

use std::io::Cursor;

use super::id3_tags::{frame, mpeg, tag};
use super::*;
use crate::library::Cover;
use crate::library::covers;
use crate::store::Store;

const NARRATOR: &str = "Nia";

pub(super) fn png() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::GrayImage::from_pixel(20, 30, image::Luma([100])).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn be32(n: u32) -> [u8; 4] {
    n.to_be_bytes()
}

/// An M4B of 90 s with iTunes tags, a narrator atom and a PNG cover.
fn m4b() -> Vec<u8> {
    let item = |name: &[u8; 4], kind: u32, value: &[u8]| {
        atom(name, &atom(b"data", &[&be32(kind)[..], &[0; 4], value].concat()))
    };
    let free = |name: &str, value: &str| {
        let part = |kind: &[u8; 4], text: &str| atom(kind, &[&[0; 4][..], text.as_bytes()].concat());
        let data = atom(b"data", &[&be32(1)[..], &[0; 4], value.as_bytes()].concat());
        atom(b"----", &[part(b"mean", "com.apple.iTunes"), part(b"name", name), data].concat())
    };
    let ilst = [
        item(b"\xa9nam", 1, b"Dune"),
        item(b"\xa9ART", 1, b"Frank Herbert"),
        item(b"\xa9wrt", 1, NARRATOR.as_bytes()),
        free("SERIES", "Dune Chronicles"),
        item(b"trkn", 0, &[0, 0, 0, 2, 0, 9, 0, 0]),
        item(b"covr", 14, &png()),
    ]
    .concat();
    let meta = atom(b"meta", &[&[0; 4][..], &hdlr(b"mdir"), &atom(b"ilst", &ilst)].concat());
    let times = |duration: u32| [0, 0, 0, 1000, duration, 0].map(be32).concat();
    let entry = atom(b"mp4a", &[0; 28]);
    let stsd = atom(b"stsd", &[&be32(0)[..], &be32(1), &entry].concat());
    let minf = atom(b"minf", &atom(b"stbl", &stsd));
    let mdia = atom(b"mdia", &[atom(b"mdhd", &times(90_000)), hdlr(b"soun"), minf].concat());
    let moov = [atom(b"mvhd", &times(90_000)), atom(b"trak", &mdia), atom(b"udta", &meta)].concat();
    [atom(b"ftyp", b"M4B \0\0\0\0"), atom(b"moov", &moov)].concat()
}

fn comments(items: &[String]) -> Vec<u8> {
    let le = |n: usize| (n as u32).to_le_bytes();
    let mut out = [&le(0)[..], &le(items.len())].concat();
    for item in items {
        out.extend(le(item.len()));
        out.extend_from_slice(item.as_bytes());
    }
    out
}

/// A FLAC of 10 s with a Vorbis comment block and a front cover.
fn flac(items: &[String]) -> Vec<u8> {
    let block = |kind: u8, body: &[u8]| [&[kind][..], &be32(body.len() as u32)[1..], body].concat();
    // 44.1 kHz, mono, 16 bits, 441,000 samples.
    let packed: u64 = 44_100 << 44 | 15 << 36 | 441_000;
    let info = [&[0x10, 0, 0x10, 0][..], &[0; 6], &packed.to_be_bytes(), &[0; 16]].concat();
    let picture =
        [&be32(3)[..], &be32(9), b"image/png", &be32(0), &[0; 16], &be32(png().len() as u32), &png()].concat();
    [b"fLaC".to_vec(), block(0, &info), block(4, &comments(items)), block(0x86, &picture)].concat()
}

/// An Opus file of 10 s: its two headers and a last page.
fn opus(items: &[String]) -> Vec<u8> {
    let page = |flags: u8, granule: u64, sequence: u32, packet: &[u8], ends: bool| {
        let mut lacing = vec![255; packet.len() / 255];
        // A packet that goes on fills the page's segments.
        if ends {
            lacing.push((packet.len() % 255) as u8);
        }
        let head = [&b"OggS\0"[..], &[flags], &granule.to_le_bytes(), &[1, 0, 0, 0], &sequence.to_le_bytes(), &[0; 4]];
        [&head.concat()[..], &[lacing.len() as u8], &lacing, packet].concat()
    };
    let head = [&b"OpusHead\x01\x02\0\0"[..], &48_000u32.to_le_bytes(), &[0, 0, 0]].concat();
    let tags = [&b"OpusTags"[..], &comments(items)].concat();
    // A packet too long for one page goes on in the next.
    let mut pages = page(2, 0, 0, &head, true);
    let parts = tags.chunks(255 * 254);
    let last = parts.len() - 1;
    for (at, part) in parts.enumerate() {
        pages.extend(page(u8::from(at > 0), 0, 1 + at as u32, part, at == last));
    }
    [pages, page(4, 480_000, 9, &[0; 10], true)].concat()
}

fn items() -> Vec<String> {
    ["TITLE=Emma", "ARTIST=Jane Austen", "COMPOSER=Someone", "NARRATOR=Nia", "TRACKNUMBER=4/8", "LANGUAGE=en"]
        .map(str::to_owned)
        .to_vec()
}

fn read_bytes(bytes: &[u8]) -> TrackInfo {
    read_track_from_reader(Cursor::new(bytes)).unwrap()
}

#[test]
fn every_format_gives_its_tags_and_duration() {
    let id3_flac = [tag(3, 0, &frame(3, "TALB", b"\0Volume")), flac(&items())].concat();
    for (what, bytes, cover) in
        [("flac", flac(&items()), true), ("id3 flac", id3_flac, true), ("opus", opus(&items()), false)]
    {
        let read = read_bytes(&bytes);
        assert_eq!(
            (read.title.as_str(), read.authors.as_slice(), read.narrator.as_str()),
            ("Emma", &["Jane Austen".to_owned()][..], NARRATOR),
            "{what}"
        );
        assert_eq!((read.number, read.language.as_str(), read.duration_ms), (Some(4), "en", 10_000), "{what}");
        assert_eq!(read.has_cover, cover, "{what}");
    }
    let read = read_bytes(&m4b());
    assert_eq!(
        (read.title.as_str(), read.narrator.as_str(), read.series.as_str(), read.number, read.duration_ms),
        ("Dune", NARRATOR, "Dune Chronicles", Some(2), 90_000)
    );
}

#[test]
fn oversized_tags_are_cut_or_dropped_and_the_book_still_reads() {
    let long = read_bytes(&flac(&[format!("TITLE={}", "a".repeat(100_000))]));
    assert_eq!((long.title.len(), long.duration_ms), (MAX_TEXT, 10_000));
    // A comment claiming more than lofty may allocate.
    let mut claim = opus(&["TITLE=x".to_owned()]);
    let at = claim.windows(5).position(|w| w == b"TITLE").unwrap();
    claim[at - 4..at].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(read_bytes(&claim).title, "");
    // More than the read budget, in FLAC pictures ahead of the comments.
    let plain = flac(&["TITLE=x".to_owned()]);
    let info = 4 + 4 + 34;
    let picture = [&[6][..], &be32(12 << 20)[1..], &vec![0; 12 << 20]].concat();
    for (pictures, title) in [(2, "x"), (3, "")] {
        let bytes = [&plain[..info], &picture.repeat(pictures), &plain[info..]].concat();
        assert_eq!(read_bytes(&bytes).title, title, "{pictures}");
    }
    // The same in one Ogg packet over many pages.
    let huge = opus(&[format!("TITLE={}", "a".repeat(64 * 1024))]);
    let at = huge.windows(8).position(|w| w == b"OpusTags").unwrap();
    let first_page = at - 27 - usize::from(huge[at - 1]);
    let mut endless = huge[..first_page].to_vec();
    let full = [&b"OggS\0\0"[..], &[0; 20], &[255], &[255; 255], &[0; 255 * 255]].concat();
    let pages = tags::READ_BUDGET as usize / full.len() + 2;
    let mut first = full.clone();
    first[27 + 255..][..8].copy_from_slice(b"OpusTags");
    endless.extend(first);
    endless.extend(full.repeat(pages));
    assert_eq!(read_bytes(&endless).duration_ms, 0);
}

#[test]
fn tags_past_the_item_cap_are_not_built() {
    // A title, then more items than are looked at, then an artist.
    let many = |items: usize| {
        let mut all = vec!["TITLE=Emma".to_owned()];
        all.resize(items, "a=".to_owned());
        all.push("ARTIST=Jane Austen".to_owned());
        all
    };
    let name = atom(b"\xa9nam", &atom(b"data", &[&be32(1)[..], &[0; 4], b"Emma"].concat()));
    let artist = atom(b"\xa9ART", &atom(b"data", &[&be32(1)[..], &[0; 4], b"Jane Austen"].concat()));
    let ilst = [name, atom(b"free", &[]).repeat(MAX_ATOMS as usize), artist].concat();
    let meta = atom(b"meta", &[&[0; 4][..], &atom(b"ilst", &ilst)].concat());
    let moov = [sound(), atom(b"udta", &meta)].concat();
    let m4b = [atom(b"ftyp", b"M4B \0\0\0\0"), atom(b"moov", &moov)].concat();
    for (what, bytes) in [("flac", flac(&many(20_000))), ("opus", opus(&many(20_000))), ("m4b", m4b)] {
        let read = read_bytes(&bytes);
        assert_eq!((read.title.as_str(), read.authors.len()), ("Emma", 0), "{what}");
    }
}

#[test]
fn truncated_and_flipped_files_never_panic() {
    let chapters = frame(3, "CHAP", &[&b"c\0"[..], &[0; 16], &frame(3, "TIT2", b"\x01\xff\xfea\0")].concat());
    let mp3 = [tag(3, 0, &[frame(3, "APIC", b"\0image/png\0\x03d\0data"), chapters].concat()), mpeg(3)].concat();
    for bytes in [m4b(), flac(&items()), opus(&items()), mp3] {
        for at in 0..bytes.len().min(400) {
            let _ = read_track_from_reader(Cursor::new(&bytes[..at]));
            for value in [0, 1, 0x7f, 0xff] {
                let mut flipped = bytes.clone();
                flipped[at] = value;
                let _ = read_track_from_reader(Cursor::new(flipped));
            }
        }
    }
}

#[test]
fn the_library_gets_the_tags_and_the_embedded_cover() {
    let dir = tempfile::tempdir().unwrap();
    let _audio = AudioBooks::register();
    let books = dir.path().join("books");
    std::fs::create_dir(&books).unwrap();
    std::fs::write(books.join("a.m4b"), m4b()).unwrap();
    let front = frame(3, "APIC", &[&b"\x01image/png\0\x03\xff\xfed\0\0\0"[..], &png()].concat());
    std::fs::write(books.join("b.mp3"), [tag(3, 0, &front), mpeg(3)].concat()).unwrap();
    let scan = |previous: &crate::library::LibraryIndex| {
        crate::library::worker::scan::scan(&books, previous, false, &|| false, |_| {}).unwrap()
    };
    let mut index = scan(&Default::default()).index;
    let store = Store::at(dir.path().join("data"));
    let listed = covers::Listing::of(&store);
    for book in &index.books {
        let cover = covers::generate(book, &store, &[], &listed, false).unwrap();
        assert!(matches!(cover, Cover::Ready(_)), "{:?}", book.path);
    }
    let dune = index.books.iter().find(|b| b.path.ends_with("a.m4b")).unwrap();
    let metadata = &dune.metadata;
    assert_eq!(
        (dune.title().as_str(), metadata.narrator.as_str(), metadata.duration_ms, metadata.audio_version),
        ("Dune", NARRATOR, 90_000, VERSION)
    );
    // The untagged title falls back to the file name.
    assert!(index.books.iter().any(|b| b.title() == "b"));
    // A record from before tags were read is read again, and its cover looked for.
    for book in &mut index.books {
        book.metadata.audio_version = 0;
        book.cover = Cover::Unavailable("old".into());
    }
    let rescan = scan(&index);
    assert_eq!(rescan.metadata_reads, 2);
    assert!(rescan.index.books.iter().all(|b| b.metadata.audio_version == VERSION && b.cover == Cover::Pending));
    assert_eq!(scan(&rescan.index).metadata_reads, 0);
    // Other formats' records keep their shape.
    let json = serde_json::to_string(&Metadata::default()).unwrap();
    assert!(["narrator", "duration_ms", "audio_version"].iter().all(|k| !json.contains(k)), "{json}");
}

/// A file whose storage fails after `good` bytes read, counting them.
struct Storage {
    file: Cursor<Vec<u8>>,
    read: u64,
    good: u64,
    error: fn() -> std::io::Error,
}

impl Read for Storage {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.read >= self.good {
            return Err((self.error)());
        }
        let read = self.file.read(buf)?;
        self.read += read as u64;
        Ok(read)
    }
}

impl Seek for Storage {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

#[test]
fn failing_storage_is_no_damaged_file_and_short_steps_read_once() {
    use std::io::ErrorKind;
    // `moov` far from the start, so the walks and lofty each read it anew.
    let (ftyp, moov) = (&m4b()[..16], &m4b()[16..]);
    let bytes = [ftyp, &atom(b"free", &[0; 64 * 1024]), moov].concat();
    let storage = |bytes: &[u8], good, error| Storage { file: Cursor::new(bytes.to_vec()), read: 0, good, error };
    let errors: [fn() -> std::io::Error; 2] =
        [|| std::io::Error::from_raw_os_error(5), || std::io::Error::new(ErrorKind::TimedOut, "no answer")];
    let mut whole = storage(&bytes, u64::MAX, errors[0]);
    read_track_from_reader(&mut whole).unwrap();
    for error in errors {
        for good in (0..whole.read).step_by(4096) {
            let failed = read_track_from_reader(storage(&bytes, good, error)).unwrap_err();
            assert_eq!(folder::failed_io(&failed), Some(error().kind()), "after {good} bytes: {failed}");
        }
    }
    let cut = read_track_from_reader(Cursor::new(&ogg_page(2, b"x")[..27])).unwrap_err();
    assert_eq!(folder::failed_io(&cut), None, "{cut}");
    // Nothing but false frame starts, each looked at on its own.
    let noise = [tag(4, 0, &[]), vec![0xff; 256 * 1024]].concat();
    let len = noise.len() as u64;
    let mut noise = storage(&noise, u64::MAX, errors[0]);
    read_track_from_reader(&mut noise).unwrap();
    assert!(noise.read < 8 * len, "{} of {len} bytes", noise.read);
}

/// A scan notes that there is art, and leaves it on the disk. In Ogg that is
/// so of the tags alone: lofty reads the whole comment packet for a duration.
#[test]
fn a_scan_reads_little_of_a_large_cover() {
    use base64::Engine;
    let art = vec![7; 4 << 20];
    let block = [&be32(3)[..], &be32(9), b"image/png", &be32(0), &[0; 16], &be32(art.len() as u32), &art].concat();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&block);
    let plain = base64::engine::general_purpose::STANDARD.encode(&art);
    let plain_flac = flac(&[]);
    // The same files as above, with the large picture first among their tags.
    let info = 4 + 4 + 34;
    let flac_block = [&[6][..], &be32(block.len() as u32)[1..], &block].concat();
    let covr = atom(b"covr", &atom(b"data", &[&be32(13)[..], &[0; 4], &art].concat()));
    let meta = atom(b"meta", &[&[0; 4][..], &atom(b"ilst", &covr)].concat());
    let moov = [sound(), atom(b"udta", &meta)].concat();
    for (what, bytes) in [
        ("m4b", [atom(b"ftyp", b"M4B \0\0\0\0"), atom(b"moov", &moov)].concat()),
        ("flac", [&plain_flac[..info], &flac_block, &plain_flac[info..]].concat()),
        ("opus block", opus(&[format!("METADATA_BLOCK_PICTURE={encoded}"), "TITLE=Emma".to_owned()])),
        ("opus coverart", opus(&[format!("COVERART={plain}"), "TITLE=Emma".to_owned()])),
    ] {
        let len = bytes.len() as u64;
        let mut storage =
            Storage { file: Cursor::new(bytes.clone()), read: 0, good: u64::MAX, error: || unreachable!() };
        let has_cover = if what.starts_with("opus") {
            let mut out = Parsed::default();
            let mut fields = tags::Fields::default();
            let mut reader = std::io::BufReader::new(&mut storage);
            vorbis::ogg(&mut reader, check::Codec::Opus, &mut fields, &mut out).unwrap();
            out.info.has_cover
        } else {
            read_track_from_reader(&mut storage).unwrap().has_cover
        };
        assert!(has_cover, "{what}");
        assert!(storage.read < len / 4, "{what}: {} of {len} bytes", storage.read);
        // Asked for, it is read.
        let asked = parse(Cursor::new(bytes), Parsed { wants_cover: true, ..Parsed::default() }).unwrap();
        assert!(asked.picture.is_some_and(|picture| picture == art), "{what}");
        // What follows the picture is found where it was stepped to.
        if what.starts_with("opus") {
            assert_eq!(read_bytes(&storage.file.into_inner()).title, "Emma", "{what}");
        }
    }
}
