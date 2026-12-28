//! A small bounded walk over MP4 atoms: the tracks (for [`super::check`]), the
//! iTunes tags and cover, and the chapters, from a QuickTime `chap` text track
//! or Nero's `chpl`.
//!
//! Every count and offset comes from the file: each is checked against its
//! atom or the file before anything is allocated or read.

use std::io::{Read, Seek};

use anyhow::Result;

use super::tags::{Fields, picture, wants_picture};
use super::text::{clean, unmarked, utf16};
use super::{Chapter, MAX_ATOMS, MAX_CHAPTERS, MAX_DEPTH, MAX_TEXT_BYTES, Parsed, Refused, read_at};

/// The most tracks looked at for chapters.
const MAX_TRAKS: usize = 64;

/// One MP4 atom: its type, and where its body starts and ends.
#[derive(Clone, Copy)]
pub(super) struct Atom {
    kind: [u8; 4],
    body: u64,
    end: u64,
}

pub(super) struct Mp4<R> {
    reader: R,
    atoms: u32,
    audio: bool,
    video: bool,
}

impl<R: Read + Seek> Mp4<R> {
    pub(super) fn new(reader: R) -> Self {
        Self { reader, atoms: 0, audio: false, video: false }
    }

    /// Reads the header of the atom at `at`, inside a parent ending at `end`.
    fn atom(&mut self, at: u64, end: u64) -> Result<Atom> {
        self.atoms += 1;
        if self.atoms > MAX_ATOMS {
            return Err(Refused::Damaged.into());
        }
        let mut head = [0; 8];
        read_at(&mut self.reader, at, &mut head)?;
        let [a, b, c, d, kind @ ..] = head;
        let (size, header) = match u32::from_be_bytes([a, b, c, d]) {
            // To the end of the parent.
            0 => (end - at, 8),
            // A 64-bit size follows the type.
            1 if end - at >= 16 => {
                let mut large = [0; 8];
                read_at(&mut self.reader, at + 8, &mut large)?;
                (u64::from_be_bytes(large), 16)
            }
            size => (u64::from(size), 8),
        };
        if size < header || size > end - at {
            return Err(Refused::Damaged.into());
        }
        Ok(Atom { kind, body: at + header, end: at + size })
    }

    pub(super) fn check(mut self, len: u64) -> Result<()> {
        let mut at = 0;
        // Only up to `moov`: what follows it can't change the answer.
        while len - at >= 8 {
            let atom = self.atom(at, len)?;
            match &atom.kind {
                b"ftyp" if atom.end - atom.body >= 4 => {
                    let mut brand = [0; 4];
                    read_at(&mut self.reader, atom.body, &mut brand)?;
                    // Audible's own containers.
                    if matches!(&brand, b"aax " | b"aaxc") {
                        return Err(Refused::Drm.into());
                    }
                }
                b"moov" => {
                    self.walk(atom, 1)?;
                    return match (self.audio, self.video) {
                        (true, _) => Ok(()),
                        (false, true) => Err(Refused::Video.into()),
                        (false, false) => Err(Refused::NotAudio.into()),
                    };
                }
                _ => {}
            }
            at = atom.end;
        }
        Err(Refused::NotAudio.into())
    }

    /// The tracks under `parent`: their handler types and sample entries.
    fn walk(&mut self, parent: Atom, depth: u32) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Refused::Damaged.into());
        }
        let mut at = parent.body;
        while parent.end - at >= 8 {
            let atom = self.atom(at, parent.end)?;
            match &atom.kind {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => self.walk(atom, depth + 1)?,
                b"hdlr" if atom.end - atom.body >= 12 => {
                    let mut handler = [0; 4];
                    read_at(&mut self.reader, atom.body + 8, &mut handler)?;
                    self.audio |= &handler == b"soun";
                    self.video |= &handler == b"vide";
                }
                // Version, flags and the entry count, then the entries.
                b"stsd" if atom.end - atom.body >= 8 => self.sample_entries(atom)?,
                _ => {}
            }
            at = atom.end;
        }
        Ok(())
    }

    fn sample_entries(&mut self, stsd: Atom) -> Result<()> {
        let mut at = stsd.body + 8;
        while stsd.end - at >= 8 {
            let entry = self.atom(at, stsd.end)?;
            match &entry.kind {
                b"enca" | b"aavd" | b"drms" | b"drmi" => return Err(Refused::Drm.into()),
                b"mp4a" | b"alac" if entry.end - entry.body >= 28 => self.protection(entry)?,
                _ => {}
            }
            at = entry.end;
        }
        Ok(())
    }

    /// Protection boxes inside an audio entry that doesn't name itself
    /// encrypted. They follow its fixed fields, longer in QuickTime's
    /// versions 1 and 2.
    fn protection(&mut self, entry: Atom) -> Result<()> {
        let mut version = [0; 2];
        read_at(&mut self.reader, entry.body + 8, &mut version)?;
        let fixed = match u16::from_be_bytes(version) {
            1 => 44,
            2 => 64,
            _ => 28,
        };
        let mut at = entry.body + fixed;
        while at <= entry.end && entry.end - at >= 8 {
            // Padding or a layout this doesn't know ends the look, not the book.
            let Ok(child) = self.atom(at, entry.end) else { break };
            if matches!(&child.kind, b"sinf" | b"adrm") {
                return Err(Refused::Drm.into());
            }
            at = child.end;
        }
        Ok(())
    }
}

/// What chapters need to know of one track.
#[derive(Default)]
struct Trak {
    id: u32,
    handler: [u8; 4],
    /// The tracks this one's `tref`/`chap` names.
    chapters: Vec<u32>,
    timescale: u32,
    stts: Option<Atom>,
    stsz: Option<Atom>,
    stsc: Option<Atom>,
    /// `stco`, or `co64` when the flag is set.
    offsets: Option<(Atom, bool)>,
}

/// The chapters of the file of `len` bytes: the QuickTime text track's, which
/// has no count limit of its own, else Nero's.
pub(super) fn chapters<R: Read + Seek>(reader: R, len: u64) -> Result<Vec<Chapter>> {
    let mut mp4 = Mp4::new(reader);
    let mut at = 0;
    while len - at >= 8 {
        let atom = mp4.atom(at, len)?;
        if &atom.kind == b"moov" {
            let (mut traks, mut chpl) = (Vec::new(), None);
            mp4.movie(atom, 1, &mut traks, &mut chpl)?;
            let named: Vec<u32> = traks.iter().flat_map(|t| &t.chapters).copied().collect();
            // Chapter pictures are a referenced video track: only text counts.
            for trak in traks.iter().filter(|t| named.contains(&t.id) && matches!(&t.handler, b"text" | b"sbtl")) {
                match mp4.text_track(trak, len) {
                    Ok(found) if !found.is_empty() => return Ok(found),
                    Err(e) if e.is::<std::io::Error>() => return Err(e),
                    // A damaged text track still leaves Nero's list.
                    _ => {}
                }
            }
            return chpl.map_or_else(|| Ok(Vec::new()), |chpl| mp4.nero(chpl));
        }
        at = atom.end;
    }
    Ok(Vec::new())
}

impl<R: Read + Seek> Mp4<R> {
    /// Collects the tracks and `chpl` under `parent`. A `trak`'s own atoms are
    /// added to the last of `traks`.
    fn movie(&mut self, parent: Atom, depth: u32, traks: &mut Vec<Trak>, chpl: &mut Option<Atom>) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Refused::Damaged.into());
        }
        let mut at = parent.body;
        while parent.end - at >= 8 {
            let atom = self.atom(at, parent.end)?;
            at = atom.end;
            match &atom.kind {
                b"trak" if traks.len() < MAX_TRAKS => {
                    traks.push(Trak::default());
                    self.movie(atom, depth + 1, traks, chpl)?;
                }
                b"udta" | b"mdia" | b"minf" | b"stbl" | b"tref" => self.movie(atom, depth + 1, traks, chpl)?,
                b"chpl" => *chpl = Some(atom),
                kind => {
                    let Some(trak) = traks.last_mut() else { continue };
                    match kind {
                        b"tkhd" => trak.id = self.versioned(atom, 12, 20)?,
                        b"mdhd" => trak.timescale = self.versioned(atom, 12, 20)?,
                        // The media handler; `minf` may hold a data handler too.
                        b"hdlr" if &parent.kind == b"mdia" && atom.end - atom.body >= 12 => {
                            read_at(&mut self.reader, atom.body + 8, &mut trak.handler)?;
                        }
                        b"chap" if &parent.kind == b"tref" => {
                            let ids = ((atom.end - atom.body) / 4).min(MAX_TRAKS as u64);
                            for i in 0..ids {
                                trak.chapters.push(self.u32_at(atom.body + i * 4)?);
                            }
                        }
                        b"stts" => trak.stts = Some(atom),
                        b"stsz" => trak.stsz = Some(atom),
                        b"stsc" => trak.stsc = Some(atom),
                        b"stco" => trak.offsets = Some((atom, false)),
                        b"co64" => trak.offsets = Some((atom, true)),
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn u32_at(&mut self, at: u64) -> Result<u32> {
        let mut bytes = [0; 4];
        read_at(&mut self.reader, at, &mut bytes)?;
        Ok(u32::from_be_bytes(bytes))
    }

    /// The field after the times in `tkhd` and `mdhd`, which version 1 widens.
    fn versioned(&mut self, atom: Atom, v0: u64, v1: u64) -> Result<u32> {
        if atom.end == atom.body {
            return Ok(0);
        }
        let mut version = [0];
        read_at(&mut self.reader, atom.body, &mut version)?;
        let at = if version[0] == 1 { v1 } else { v0 };
        if atom.end - atom.body < at + 4 {
            return Ok(0);
        }
        self.u32_at(atom.body + at)
    }

    /// The first [`MAX_CHAPTERS`] entries of `width` bytes of a table whose
    /// entry count is at `count_at` in its body, just before them. A count the
    /// atom can't hold is damage.
    fn table(&mut self, atom: Atom, count_at: u64, width: u64) -> Result<Vec<u8>> {
        let first = count_at + 4;
        let size = atom.end - atom.body;
        if size < first {
            return Err(Refused::Damaged.into());
        }
        let count = u64::from(self.u32_at(atom.body + count_at)?);
        if count > (size - first) / width {
            return Err(Refused::Damaged.into());
        }
        // At most 4,000 × 12 bytes.
        let mut entries = vec![0; (count.min(MAX_CHAPTERS as u64) * width) as usize];
        read_at(&mut self.reader, atom.body + first, &mut entries)?;
        Ok(entries)
    }

    /// Each sample of a text track is one chapter's title, led by its length;
    /// the sample durations give the start times.
    fn text_track(&mut self, trak: &Trak, len: u64) -> Result<Vec<Chapter>> {
        let (Some(stts), Some(stsz), Some(stsc), Some((offsets, wide))) =
            (trak.stts, trak.stsz, trak.stsc, trak.offsets)
        else {
            return Ok(Vec::new());
        };
        if trak.timescale == 0 || stsz.end - stsz.body < 12 {
            return Ok(Vec::new());
        }
        let uniform = self.u32_at(stsz.body + 4)?;
        let sizes: Vec<u32> = if uniform == 0 {
            self.table(stsz, 8, 4)?.as_chunks::<4>().0.iter().map(|c| u32::from_be_bytes(*c)).collect()
        } else {
            vec![uniform; (self.u32_at(stsz.body + 8)? as usize).min(MAX_CHAPTERS)]
        };
        let times = self.table(stts, 4, 8)?;
        let mut deltas = times
            .as_chunks::<8>()
            .0
            .iter()
            .flat_map(|e| std::iter::repeat_n(be(&e[4..]), (be(&e[..4]) as usize).min(MAX_CHAPTERS)));
        // (first chunk, samples per chunk)
        let runs: Vec<(u64, u64)> =
            self.table(stsc, 4, 12)?.as_chunks::<12>().0.iter().map(|e| (be(&e[..4]), be(&e[4..8]))).collect();
        let width = if wide { 8 } else { 4 };
        let chunks = self.table(offsets, 4, width)?;
        let (mut chapters, mut ticks, mut run) = (Vec::new(), 0u64, 0);
        let mut sizes = sizes.into_iter();
        for (chunk, offset) in (1u64..).zip(chunks.chunks_exact(width as usize)) {
            while runs.get(run + 1).is_some_and(|&(first, _)| first <= chunk) {
                run += 1;
            }
            let Some(&(_, per_chunk)) = runs.get(run) else { break };
            let mut at = be(offset);
            for _ in 0..per_chunk {
                let Some(size) = sizes.next() else { return Ok(chapters) };
                if at > len || u64::from(size) > len - at {
                    return Ok(chapters);
                }
                let start_ms = (u128::from(ticks) * 1000 / u128::from(trak.timescale)).try_into().unwrap_or(u64::MAX);
                chapters.push(Chapter { title: self.sample_title(at, size)?, start_ms });
                ticks = ticks.saturating_add(deltas.next().unwrap_or(0));
                at += u64::from(size);
            }
        }
        Ok(chapters)
    }

    fn sample_title(&mut self, at: u64, size: u32) -> Result<String> {
        if size < 2 {
            return Ok(String::new());
        }
        let mut length = [0; 2];
        read_at(&mut self.reader, at, &mut length)?;
        let length = usize::from(u16::from_be_bytes(length)).min(size as usize - 2).min(MAX_TEXT_BYTES);
        let mut title = vec![0; length];
        read_at(&mut self.reader, at + 2, &mut title)?;
        Ok(clean(&unmarked(&title)))
    }

    /// Nero's list: version and flags (and 4 more bytes from version 1), a
    /// count, then a start in 100 ns units and a length-led title each.
    fn nero(&mut self, chpl: Atom) -> Result<Vec<Chapter>> {
        let mut chapters = Vec::new();
        let mut version = [0];
        if chpl.end == chpl.body {
            return Ok(chapters);
        }
        read_at(&mut self.reader, chpl.body, &mut version)?;
        let mut at = chpl.body + if version[0] == 0 { 4 } else { 8 };
        if at >= chpl.end {
            return Ok(chapters);
        }
        let mut count = [0];
        read_at(&mut self.reader, at, &mut count)?;
        at += 1;
        for _ in 0..count[0] {
            if chpl.end - at < 9 {
                break;
            }
            let mut head = [0; 9];
            read_at(&mut self.reader, at, &mut head)?;
            at += 9;
            let length = u64::from(head[8]);
            if chpl.end - at < length {
                break;
            }
            let mut title = vec![0; length as usize];
            read_at(&mut self.reader, at, &mut title)?;
            at += length;
            chapters.push(Chapter { title: clean(&unmarked(&title)), start_ms: be(&head[..8]) / 10_000 });
        }
        Ok(chapters)
    }
}

/// The tags of `moov/udta/meta/ilst` in the file of `len` bytes.
pub(super) fn tags<R: Read + Seek>(reader: R, len: u64, fields: &mut Fields, out: &mut Parsed) -> Result<()> {
    let mut mp4 = Mp4::new(reader);
    let file = Atom { kind: *b"    ", body: 0, end: len };
    let Some(moov) = mp4.child(file, b"moov")? else { return Ok(()) };
    let mut at = moov.body;
    while moov.end - at >= 8 {
        let udta = mp4.atom(at, moov.end)?;
        at = udta.end;
        if &udta.kind != b"udta" {
            continue;
        }
        let Some(mut meta) = mp4.child(udta, b"meta")? else { continue };
        // `meta` has a version and flags, except where a child follows at once.
        let mut kind = [0; 4];
        if meta.end - meta.body >= 8 {
            read_at(&mut mp4.reader, meta.body + 4, &mut kind)?;
            if !matches!(&kind, b"hdlr" | b"ilst" | b"mhdr" | b"ctry" | b"lang") {
                meta.body += 4;
            }
        }
        if let Some(ilst) = mp4.child(meta, b"ilst")? {
            mp4.items(ilst, fields, out)?;
        }
    }
    Ok(())
}

impl<R: Read + Seek> Mp4<R> {
    /// The first atom of `kind` directly in `parent`.
    fn child(&mut self, parent: Atom, kind: &[u8; 4]) -> Result<Option<Atom>> {
        let mut at = parent.body;
        while parent.end - at >= 8 {
            let atom = self.atom(at, parent.end)?;
            if &atom.kind == kind {
                return Ok(Some(atom));
            }
            at = atom.end;
        }
        Ok(None)
    }

    /// Each item of `ilst` holds its values in `data` atoms: a type, a locale,
    /// then the value.
    fn items(&mut self, ilst: Atom, fields: &mut Fields, out: &mut Parsed) -> Result<()> {
        let mut at = ilst.body;
        while ilst.end - at >= 8 {
            let item = self.atom(at, ilst.end)?;
            at = item.end;
            let key = match &item.kind {
                b"\xa9nam" => "TITLE",
                b"\xa9alb" => "ALBUM",
                b"\xa9ART" => "ARTIST",
                b"aART" => "ALBUMARTIST",
                b"\xa9nrt" => "NRT",
                b"\xa9wrt" => "COMPOSER",
                b"\xa9mvn" => "MVNM",
                b"\xa9mvi" => "MVIN",
                b"trkn" => "TRACKNUMBER",
                b"disk" => "DISCNUMBER",
                b"covr" => "",
                b"----" => match self.freeform(item)? {
                    Some(key) => key,
                    None => continue,
                },
                _ => continue,
            };
            let mut next = item.body;
            while item.end - next >= 8 {
                let data = self.atom(next, item.end)?;
                next = data.end;
                if &data.kind != b"data" || data.end - data.body <= 8 {
                    continue;
                }
                // A type above 0xFF_FFFF is of no known set.
                let (kind, value, size) = (self.u32_at(data.body)?, data.body + 8, data.end - data.body - 8);
                if &item.kind == b"covr" {
                    // Untyped, GIF, JPEG, PNG or BMP.
                    if matches!(kind, 0 | 12 | 13 | 14 | 27) && wants_picture(out, size, false) {
                        let mut image = vec![0; size as usize];
                        read_at(&mut self.reader, value, &mut image)?;
                        picture(out, image, false);
                    }
                    continue;
                }
                let mut bytes = vec![0; size.min(MAX_TEXT_BYTES as u64) as usize];
                read_at(&mut self.reader, value, &mut bytes)?;
                match (&item.kind, kind) {
                    // Zero, then the number and often the total.
                    (b"trkn" | b"disk", 0) if bytes.len() >= 4 => {
                        fields.add(key.as_bytes(), &be(&bytes[2..4]).to_string());
                    }
                    (b"\xa9mvi", 21 | 22) if size <= 4 => fields.add(key.as_bytes(), &be(&bytes).to_string()),
                    (b"trkn" | b"disk" | b"\xa9mvi", _) => {}
                    (_, 1) => fields.add(key.as_bytes(), &String::from_utf8_lossy(&bytes)),
                    (_, 2) => fields.add(key.as_bytes(), &utf16(&bytes, true)),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// The field a `----` item of iTunes' own names.
    fn freeform(&mut self, item: Atom) -> Result<Option<&'static str>> {
        for (kind, wanted) in
            [(b"mean", &["com.apple.iTunes"][..]), (b"name", &["NARRATOR", "LANGUAGE", "SERIES", "SERIES-PART"])]
        {
            let Some(part) = self.child(item, kind)? else { return Ok(None) };
            // Version and flags, then the text.
            let size = (part.end - part.body).saturating_sub(4);
            if size > 32 {
                return Ok(None);
            }
            let mut text = vec![0; size as usize];
            read_at(&mut self.reader, part.body + 4, &mut text)?;
            let Some(found) = wanted.iter().find(|w| w.as_bytes() == text) else { return Ok(None) };
            if kind == b"name" {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

/// A big-endian number of up to 8 bytes.
fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |n, &b| n << 8 | u64::from(b))
}
