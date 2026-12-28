//! MP4 chapters: the QuickTime text track, Nero's list and their limits.

use std::io::Cursor;

use super::*;

fn be32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn tkhd(id: u32) -> Vec<u8> {
    atom(b"tkhd", &be32(&[0, 0, 0, id, 0]))
}

/// A sound track naming `chapters` as its chapter tracks.
fn audio_trak(chapters: &[u32]) -> Vec<u8> {
    let tref = atom(b"tref", &atom(b"chap", &be32(chapters)));
    atom(b"trak", &[tkhd(1), tref, atom(b"mdia", &hdlr(b"soun"))].concat())
}

/// A chapter track, id 2, of one chunk at `offset` in milliseconds. `entries`
/// overrides the counts of `stsz` and `stco`.
struct Text {
    handler: [u8; 4],
    sizes: Vec<u32>,
    offset: u64,
    wide: bool,
    entries: Option<(u32, u32)>,
}

impl Text {
    fn atom(&self) -> Vec<u8> {
        let n = self.sizes.len() as u32;
        let (samples, chunks) = self.entries.unwrap_or((n, 1));
        let mdhd = atom(b"mdhd", &be32(&[0, 0, 0, 1000, 0, 0]));
        let stts = atom(b"stts", &be32(&[0, 1, n, 60_000]));
        let stsz = atom(b"stsz", &[be32(&[0, 0, samples]), be32(&self.sizes)].concat());
        let stsc = atom(b"stsc", &be32(&[0, 1, 1, n, 1]));
        let offsets = if self.wide {
            atom(b"co64", &[be32(&[0, chunks]), self.offset.to_be_bytes().to_vec()].concat())
        } else {
            atom(b"stco", &be32(&[0, chunks, self.offset as u32]))
        };
        let minf = atom(b"minf", &atom(b"stbl", &[stts, stsz, stsc, offsets].concat()));
        atom(b"trak", &[tkhd(2), atom(b"mdia", &[mdhd, hdlr(&self.handler), minf].concat())].concat())
    }
}

fn sample(title: &[u8]) -> Vec<u8> {
    [&(title.len() as u16).to_be_bytes()[..], title].concat()
}

fn chpl(chapters: &[(u64, &[u8])]) -> Vec<u8> {
    let mut body = [&[1, 0, 0, 0][..], &[0; 4], &[chapters.len() as u8]].concat();
    for (ms, title) in chapters {
        body.extend((ms * 10_000).to_be_bytes());
        body.push(title.len() as u8);
        body.extend_from_slice(title);
    }
    atom(b"udta", &atom(b"chpl", &body))
}

/// `ftyp`, the text samples in `mdat`, then `moov` of `rest`, which gets the
/// samples' offset.
fn file(samples: &[u8], rest: impl FnOnce(u64) -> Vec<Vec<u8>>) -> Vec<u8> {
    let ftyp = atom(b"ftyp", b"M4B ");
    let offset = ftyp.len() as u64 + 8;
    [ftyp, atom(b"mdat", samples), atom(b"moov", &rest(offset).concat())].concat()
}

fn chapters(bytes: &[u8]) -> Vec<(u64, String)> {
    let track = read_track_from_reader(Cursor::new(bytes)).unwrap();
    track.chapters.into_iter().map(|c| (c.start_ms, c.title)).collect()
}

fn pairs(expected: &[(u64, &str)]) -> Vec<(u64, String)> {
    expected.iter().map(|&(ms, title)| (ms, title.to_owned())).collect()
}

#[test]
fn quicktime_tracks_win_over_nero_lists() {
    // UTF-8, UTF-16 either way round with its mark, and Windows-1252.
    let titles: [&[u8]; 4] = ["Uno é".as_bytes(), b"\xfe\xff\0D\0o", b"\xff\xfeT\0r\0", b"Caf\xe9 \x93x\x94"];
    let samples: Vec<Vec<u8>> = titles.iter().map(|t| sample(t)).collect();
    let expected = pairs(&[(0, "Uno é"), (60_000, "Do"), (120_000, "Tr"), (180_000, "Café “x”")]);
    let nero = chpl(&[(0, b"Nero one"), (1500, b"Caf\xe9")]);
    let listed = pairs(&[(0, "Nero one"), (1500, "Café")]);
    for wide in [false, true] {
        let text = |offset| Text {
            handler: *b"text",
            sizes: samples.iter().map(|s| s.len() as u32).collect(),
            offset,
            wide,
            entries: None,
        };
        let both = file(&samples.concat(), |at| vec![audio_trak(&[2]), text(at).atom(), nero.clone()]);
        assert_eq!(chapters(&both), expected, "wide {wide}");
    }
    // A chapter track of pictures, and a text track nothing names, aren't it.
    for (handler, named) in [(*b"vide", 2), (*b"text", 9)] {
        let other = file(&samples.concat(), |offset| {
            let text = Text { handler, sizes: vec![4], offset, wide: false, entries: None };
            vec![audio_trak(&[named]), text.atom(), nero.clone()]
        });
        assert_eq!(chapters(&other), listed);
    }
}

#[test]
fn bad_tables_give_no_chapters_and_keep_the_book() {
    let ok = sample(b"One");
    let size = ok.len() as u32;
    for (what, sizes, offset, entries) in [
        ("sample count past the atom", vec![size], None, Some((u32::MAX, 1))),
        ("chunk count past the atom", vec![size], None, Some((1, u32::MAX))),
        ("chunk past the file", vec![size], Some(u64::MAX - 1), None),
        ("sample past the file", vec![u32::MAX], None, None),
    ] {
        let bytes = file(&ok, |at| {
            let text = Text { handler: *b"text", sizes, offset: offset.unwrap_or(at), wide: true, entries };
            vec![audio_trak(&[2]), text.atom()]
        });
        assert_eq!(chapters(&bytes), [], "{what}");
    }
    // A list that claims more than it holds ends where it does.
    let cut = atom(b"udta", &atom(b"chpl", &[0, 0, 0, 0, 200, 0, 0, 0, 0, 0, 0, 0, 0, 1, b'a', 0, 0]));
    assert_eq!(chapters(&file(&[], |_| vec![audio_trak(&[]), cut])), pairs(&[(0, "a")]));
}

#[test]
fn chapter_samples_stop_at_the_cap() {
    let count = MAX_CHAPTERS + 1;
    let bytes = file(&vec![0; 2 * count], |offset| {
        let text = Text { handler: *b"text", sizes: vec![2; count], offset, wide: false, entries: None };
        vec![audio_trak(&[2]), text.atom()]
    });
    assert_eq!(chapters(&bytes).len(), MAX_CHAPTERS);
}
