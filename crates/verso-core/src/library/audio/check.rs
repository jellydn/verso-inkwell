//! Telling audio from what only wears its extension, by its first bytes, and
//! refusing DRM and video.

use std::io::{Read, Seek, SeekFrom};

use anyhow::Result;

use super::super::format::split_name;
use super::mp4::Mp4;
use super::{MAX_OGG_STREAMS, Refused, read_at};

/// Whether `first` (12 bytes or more) can start the audio file called `name`.
pub fn magic(name: &str, first: &[u8]) -> bool {
    let ext = split_name(name).1.unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "m4b" | "m4a" => first.get(4..8) == Some(b"ftyp"),
        "mp3" => first.starts_with(b"ID3") || mpeg_frame(first),
        // Some taggers put ID3 before FLAC's own marker.
        "flac" => first.starts_with(b"fLaC") || first.starts_with(b"ID3"),
        "ogg" | "opus" => first.starts_with(b"OggS"),
        _ => false,
    }
}

/// The extension a file's first bytes call for, for one whose name doesn't
/// say. Telling Opus from other Ogg takes 36 bytes, the rest 12. [`check`]
/// still decides whether the file is playable.
pub fn extension(first: &[u8]) -> Option<&'static str> {
    Some(if first.get(4..8) == Some(b"ftyp") {
        if first.get(8..12) == Some(b"M4B ") { "m4b" } else { "m4a" }
    } else if first.starts_with(b"OggS") {
        if first.get(28..36) == Some(b"OpusHead") { "opus" } else { "ogg" }
    } else if first.starts_with(b"fLaC") {
        "flac"
    // Layer III only: other layers' headers also match a UTF-16 text's mark.
    } else if first.starts_with(b"ID3") || (mpeg_frame(first) && first[1] & 0x06 == 0x02) {
        "mp3"
    } else {
        return None;
    })
}

/// An MPEG audio frame header: sync, then a version, layer, bitrate and
/// sample rate that aren't reserved.
fn mpeg_frame(first: &[u8]) -> bool {
    matches!(first, [0xff, b, c, ..]
        if b & 0xe0 == 0xe0 && b & 0x18 != 0x08 && b & 0x06 != 0 && c & 0xf0 != 0xf0 && c & 0x0c != 0x0c)
}

/// What an Ogg file holds.
#[derive(Clone, Copy)]
pub(super) enum Codec {
    Vorbis,
    Opus,
    Flac,
    Speex,
}

/// The codec of an Ogg file's audio stream.
pub(super) fn codec<R: Read + Seek>(reader: &mut R) -> Result<Codec> {
    let len = reader.seek(SeekFrom::End(0))?;
    ogg(reader, len)
}

/// Refuses a file that isn't playable audio: wrong magic, an MP4 that is
/// DRM-protected or has no audio track, or an Ogg without an audio stream.
/// The bytes alone decide, since a book being received has no extension yet.
pub fn check<R: Read + Seek>(mut reader: R) -> Result<()> {
    let len = reader.seek(SeekFrom::End(0))?;
    let mut first = [0; 12];
    let head = &mut first[..len.min(12) as usize];
    read_at(&mut reader, 0, head)?;
    if head.starts_with(b"OggS") {
        ogg(&mut reader, len).map(drop)
    } else if head.get(4..8) == Some(b"ftyp") {
        Mp4::new(reader).check(len)
    } else if head.starts_with(b"ID3") || head.starts_with(b"fLaC") || mpeg_frame(head) {
        Ok(())
    } else {
        Err(Refused::NotAudio.into())
    }
}

/// An Ogg file starts with one stream-start page per stream, each opening
/// with its codec's identification.
/// Returns the identification of the first audio stream.
fn ogg<R: Read + Seek>(reader: &mut R, len: u64) -> Result<Codec> {
    let (mut at, mut video) = (0, false);
    for _ in 0..MAX_OGG_STREAMS {
        let mut head = [0; 27];
        if len - at < 27 {
            break;
        }
        read_at(reader, at, &mut head)?;
        // Flag 2 marks a stream's first page.
        if !head.starts_with(b"OggS") || head[5] & 2 == 0 {
            break;
        }
        let mut lacing = [0; 255];
        let lacing = &mut lacing[..usize::from(head[26])];
        read_at(reader, at + 27, lacing)?;
        let body = at + 27 + lacing.len() as u64;
        let size: u64 = lacing.iter().map(|&n| u64::from(n)).sum();
        if size > len.saturating_sub(body) {
            return Err(Refused::Damaged.into());
        }
        let mut id = [0; 8];
        let id = &mut id[..size.min(8) as usize];
        read_at(reader, body, id)?;
        for (magic, codec) in [
            (&b"\x01vorbis"[..], Codec::Vorbis),
            (b"OpusHead", Codec::Opus),
            (b"\x7fFLAC", Codec::Flac),
            (b"Speex   ", Codec::Speex),
        ] {
            if id.starts_with(magic) {
                return Ok(codec);
            }
        }
        video |= id.starts_with(b"\x80theora");
        at = body + size;
    }
    Err(if video { Refused::Video } else { Refused::NotAudio }.into())
}
