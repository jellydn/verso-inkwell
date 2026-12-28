//! ID3v2 (2.2 to 2.4) and ID3v1 tags, including `CHAP` chapters. Read here and
//! not by lofty, which parses a `CHAP` nested in a `CHAP` by recursion without
//! a depth limit, so a crafted tag overflows its stack.
//!
//! Frames are walked by their sizes and only the wanted ones are read. A
//! `CHAP`'s own frames are searched for its title and no deeper.

use std::io::{Cursor, Read, Seek, SeekFrom};

use anyhow::Result;

use super::text::{self, clean};
use super::{Chapter, IMAGE_LIMIT, MAX_CHAPTERS, MAX_TEXT_BYTES, Parsed, read_at};

/// The most frames read from one file, `CHAP`'s own included.
const MAX_FRAMES: u32 = 20_000;
/// The largest tag read whole, to undo ID3v2.3's tag-wide unsynchronisation,
/// and the largest unsynchronised `CHAP` frame.
const MAX_UNSYNC: u64 = 16 * 1024 * 1024;
/// A picture frame's fields ahead of the picture.
const PICTURE_HEADER: u64 = 4 * 1024;

/// Adds the tag at `at` of a file of `len` bytes to `out`, and returns where it
/// ends; `None` when no tag starts there.
pub(super) fn read<R: Read + Seek>(reader: &mut R, at: u64, len: u64, out: &mut Parsed) -> Result<Option<u64>> {
    if len.saturating_sub(at) < 10 {
        return Ok(None);
    }
    let mut head = [0; 10];
    read_at(reader, at, &mut head)?;
    let [b'I', b'D', b'3', major @ 2..=4, _, flags, size @ ..] = head else { return Ok(None) };
    let size = synchsafe(size);
    let end = at + 10 + size + if major == 4 && flags & 0x10 != 0 { 10 } else { 0 };
    let body = at + 10;
    let body_end = len.min(body + size);
    // ID3v2.2's tag-wide compression was never defined.
    if major == 2 && flags & 0x40 != 0 {
        return Ok(Some(end));
    }
    let mut tag =
        Tag { major, unsync: flags & 0x80 != 0, frames: 0, fallback_author: String::new(), composer: String::new() };
    if tag.unsync && major < 4 {
        if body_end - body <= MAX_UNSYNC {
            let mut bytes = vec![0; (body_end - body) as usize];
            read_at(reader, body, &mut bytes)?;
            resync(&mut bytes);
            let end = bytes.len() as u64;
            tag.walk(&mut Cursor::new(bytes), 0, end, flags, out)?;
        }
    } else {
        tag.walk(reader, body, body_end, flags, out)?;
    }
    if out.info.authors.is_empty() && !tag.fallback_author.is_empty() {
        out.info.authors.push(tag.fallback_author);
    }
    if out.info.narrator.is_empty() {
        out.info.narrator = tag.composer;
    }
    Ok(Some(end))
}

/// Fills what is still empty from the ID3v1 tag in the last 128 bytes.
pub(super) fn read_v1<R: Read + Seek>(reader: &mut R, len: u64, out: &mut Parsed) -> Result<()> {
    if len < 128 {
        return Ok(());
    }
    let mut tag = [0; 128];
    read_at(reader, len - 128, &mut tag)?;
    if !tag.starts_with(b"TAG") {
        return Ok(());
    }
    let field = |at: usize| clean(&text::id3(0, &tag[at..at + 30])[0]);
    let info = &mut out.info;
    if info.title.is_empty() {
        info.title = field(3);
    }
    if info.authors.is_empty() {
        info.authors.extend(Some(field(33)).filter(|a| !a.is_empty()));
    }
    if info.album.is_empty() {
        info.album = field(63);
    }
    // ID3v1.1 ends the comment with a zero and the track number.
    if info.number.is_none() && tag[125] == 0 && tag[126] != 0 {
        info.number = Some(tag[126].into());
    }
    Ok(())
}

fn synchsafe(bytes: [u8; 4]) -> u64 {
    bytes.iter().fold(0, |n, &b| n << 7 | u64::from(b & 0x7f))
}

/// Undoes unsynchronisation: drops the zero stuffed after each `0xFF`.
fn resync(bytes: &mut Vec<u8>) {
    let mut after_ff = false;
    bytes.retain(|&b| {
        let stuffed = after_ff && b == 0;
        after_ff = b == 0xff;
        !stuffed
    });
}

struct Frame {
    id: [u8; 4],
    body: u64,
    size: u64,
    /// The second flag byte of ID3v2.3 and 2.4.
    flags: u8,
}

struct Tag {
    major: u8,
    unsync: bool,
    frames: u32,
    fallback_author: String,
    composer: String,
}

impl Tag {
    /// The frame at `at`, or `None` at the padding, the end or a damaged one.
    fn frame<R: Read + Seek>(&mut self, reader: &mut R, at: u64, end: u64) -> Result<Option<Frame>> {
        let header = if self.major == 2 { 6 } else { 10 };
        self.frames += 1;
        if self.frames > MAX_FRAMES || end.saturating_sub(at) < header {
            return Ok(None);
        }
        let mut head = [0; 10];
        read_at(reader, at, &mut head[..header as usize])?;
        let named = if self.major == 2 { 3 } else { 4 };
        if !head[..named].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return Ok(None);
        }
        let mut id = [0; 4];
        id[..named].copy_from_slice(&head[..named]);
        let (size, flags) = match self.major {
            2 => (u64::from(u32::from_be_bytes([0, head[3], head[4], head[5]])), 0),
            major => {
                let bytes = [head[4], head[5], head[6], head[7]];
                // Some writers put a plain number in ID3v2.4's synchsafe size.
                let plain = major == 3 || bytes.iter().any(|b| b & 0x80 != 0);
                (if plain { u64::from(u32::from_be_bytes(bytes)) } else { synchsafe(bytes) }, head[9])
            }
        };
        let body = at + header;
        Ok((size <= end - body).then_some(Frame { id, body, size, flags }))
    }

    /// Where `frame`'s content lies and whether it is unsynchronised; `None`
    /// for a compressed or encrypted one.
    fn content(&self, frame: &Frame) -> Option<(u64, u64, bool)> {
        let (skip, unsync) = match self.major {
            3 if frame.flags & 0xc0 != 0 => return None,
            3 => (u64::from(frame.flags & 0x20 != 0), false),
            4 if frame.flags & 0x0c != 0 => return None,
            // A group byte, then a data length.
            4 => (
                u64::from(frame.flags & 0x40 != 0) + 4 * u64::from(frame.flags & 0x01 != 0),
                self.unsync || frame.flags & 0x02 != 0,
            ),
            _ => (0, false),
        };
        Some((frame.body + skip, frame.size.checked_sub(skip)?, unsync))
    }

    /// Up to `limit` bytes of `frame`'s content; empty when it can't be read.
    fn bytes<R: Read + Seek>(&self, reader: &mut R, frame: &Frame, limit: u64) -> Result<Vec<u8>> {
        let Some((at, size, unsync)) = self.content(frame) else { return Ok(Vec::new()) };
        let mut bytes = vec![0; size.min(limit) as usize];
        read_at(reader, at, &mut bytes)?;
        if unsync {
            resync(&mut bytes);
        }
        Ok(bytes)
    }

    /// The values of a text frame.
    fn text<R: Read + Seek>(&self, reader: &mut R, frame: &Frame) -> Result<Vec<String>> {
        let bytes = self.bytes(reader, frame, MAX_TEXT_BYTES as u64)?;
        let Some((&encoding, rest)) = bytes.split_first() else { return Ok(Vec::new()) };
        Ok(text::id3(encoding, rest).iter().map(|v| clean(v)).collect())
    }

    fn walk<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        mut at: u64,
        end: u64,
        flags: u8,
        out: &mut Parsed,
    ) -> Result<()> {
        // The extended header: ID3v2.4 counts its own size field, 2.3 doesn't.
        if self.major > 2 && flags & 0x40 != 0 && end.saturating_sub(at) >= 4 {
            let mut size = [0; 4];
            read_at(reader, at, &mut size)?;
            at += if self.major == 4 { synchsafe(size) } else { 4 + u64::from(u32::from_be_bytes(size)) };
        }
        while let Some(frame) = self.frame(reader, at, end)? {
            at = frame.body + frame.size;
            match &frame.id {
                b"APIC" | b"PIC\0" => self.picture(reader, &frame, out)?,
                b"CHAP" if out.wants_chapters && out.info.chapters.len() < MAX_CHAPTERS => {
                    self.chapter(reader, &frame, out)?;
                }
                [b'T', ..] | b"MVNM" | b"MVIN" => self.field(reader, &frame, out)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn field<R: Read + Seek>(&mut self, reader: &mut R, frame: &Frame, out: &mut Parsed) -> Result<()> {
        let values = self.text(reader, frame)?;
        let mut filled = values.iter().filter(|v| !v.is_empty());
        let Some(first) = filled.next().cloned() else { return Ok(()) };
        let info = &mut out.info;
        let set = |field: &mut String| {
            if field.is_empty() {
                field.clone_from(&first);
            }
        };
        match &frame.id {
            b"TIT2" | b"TT2\0" => set(&mut info.title),
            b"TALB" | b"TAL\0" => set(&mut info.album),
            b"TPE1" | b"TP1\0" if info.authors.is_empty() => {
                info.authors = std::iter::once(first.clone()).chain(filled.cloned()).collect();
            }
            b"TPE2" | b"TP2\0" => set(&mut self.fallback_author),
            b"TCOM" | b"TCM\0" => set(&mut self.composer),
            b"TLAN" | b"TLA\0" => set(&mut info.language),
            b"TRCK" | b"TRK\0" => info.number = info.number.or(super::number(&first)),
            b"TPOS" | b"TPA\0" => info.disc = info.disc.or(super::number(&first)),
            b"MVNM" => set(&mut info.series),
            b"MVIN" => set(&mut info.series_index),
            // A description, then its value.
            b"TXXX" | b"TXX\0" => {
                let Some(value) = values.get(1).filter(|v| !v.is_empty()) else { return Ok(()) };
                let field = match values[0].to_ascii_uppercase().as_str() {
                    "NARRATOR" => &mut info.narrator,
                    "SERIES" => &mut info.series,
                    "SERIES-PART" => &mut info.series_index,
                    _ => return Ok(()),
                };
                if field.is_empty() {
                    field.clone_from(value);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The front cover, else the first picture.
    fn picture<R: Read + Seek>(&self, reader: &mut R, frame: &Frame, out: &mut Parsed) -> Result<()> {
        if frame.size > IMAGE_LIMIT + PICTURE_HEADER || self.content(frame).is_none() {
            return Ok(());
        }
        // The encoding, a MIME type (or 2.2's three letters), then the type.
        let head = self.bytes(reader, frame, PICTURE_HEADER)?;
        let Some((&encoding, rest)) = head.split_first() else { return Ok(()) };
        let kind_at = if self.major == 2 {
            4
        } else {
            let Some(mime) = rest.iter().position(|&b| b == 0) else { return Ok(()) };
            mime + 2
        };
        let Some(&kind) = head.get(kind_at) else { return Ok(()) };
        out.info.has_cover = true;
        let front = kind == 3;
        if !out.wants_cover || (out.picture.is_some() && (out.front || !front)) {
            return Ok(());
        }
        let bytes = self.bytes(reader, frame, frame.size)?;
        // The description ends at its terminator, two zeros in UTF-16.
        let description = bytes.get(kind_at + 1..).unwrap_or_default();
        let data = if matches!(encoding, 1 | 2) {
            description.as_chunks::<2>().0.iter().position(|c| *c == [0, 0]).map(|i| (i + 1) * 2)
        } else {
            description.iter().position(|&b| b == 0).map(|i| i + 1)
        };
        if let Some(picture) = data.and_then(|at| description.get(at..)).filter(|p| !p.is_empty()) {
            out.picture = Some(picture.to_vec());
            out.front = front;
        }
        Ok(())
    }

    /// An element ID, the start and end times and byte offsets, then frames.
    fn chapter<R: Read + Seek>(&mut self, reader: &mut R, frame: &Frame, out: &mut Parsed) -> Result<()> {
        let Some((at, size, unsync)) = self.content(frame) else { return Ok(()) };
        if !unsync {
            return self.chapter_at(reader, at, at + size, out);
        }
        if size > MAX_UNSYNC {
            return Ok(());
        }
        let bytes = self.bytes(reader, frame, size)?;
        let end = bytes.len() as u64;
        self.chapter_at(&mut Cursor::new(bytes), 0, end, out)
    }

    fn chapter_at<R: Read + Seek>(&mut self, reader: &mut R, at: u64, end: u64, out: &mut Parsed) -> Result<()> {
        let mut head = vec![0; (end - at).min(MAX_TEXT_BYTES as u64) as usize];
        reader.seek(SeekFrom::Start(at))?;
        reader.read_exact(&mut head)?;
        let Some(id) = head.iter().position(|&b| b == 0) else { return Ok(()) };
        let Some(start) = head.get(id + 1..id + 5) else { return Ok(()) };
        let start_ms = u32::from_be_bytes([start[0], start[1], start[2], start[3]]).into();
        let mut title = String::new();
        let mut next = at + id as u64 + 17;
        while let Some(frame) = self.frame(reader, next, end)? {
            next = frame.body + frame.size;
            if matches!(&frame.id, b"TIT2" | b"TT2\0") {
                title = self.text(reader, &frame)?.into_iter().next().unwrap_or_default();
                break;
            }
        }
        out.info.chapters.push(Chapter { title, start_ms });
        Ok(())
    }
}
