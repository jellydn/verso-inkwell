//! Audiobook files (`audio` feature): telling an audio file from what only
//! wears its extension, and reading one's tags, cover, duration and chapters.
//!
//! Files are untrusted. Every length, count and offset read from one is checked
//! before it is allocated or sought, the MP4 atom, ID3 frame, FLAC block, Vorbis
//! comment and Ogg page walks are bounded in depth and count, and lofty, which
//! only gives durations, reads under a byte budget.
//!
//! Only the narrator and duration join [`Metadata`], which the library index
//! and Home hold in memory. Chapters (up to [`MAX_CHAPTERS`] per file) are
//! stored nowhere: [`read_track`] reads them from the file when it is played,
//! so there is no cache to go stale.

mod check;
mod folder;
mod id3;
mod mp4;
mod tags;
mod text;
mod vorbis;

pub use check::{check, extension, magic};
pub use folder::{ReadAhead, read_folder};

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result};

use super::format::{BookFormat, split_name};
use super::{Book, Creator, Metadata};

/// Bumped when reading an audio file learns a field or changes parsing: the
/// scan re-reads older audio records, and no other format's.
pub const VERSION: u32 = 2;
/// [`Metadata::cover`] of an audiobook with embedded art.
pub(crate) const COVER: &str = "embedded";
/// The longest title, name or chapter title kept, in bytes.
const MAX_TEXT: usize = 1024;
/// The most bytes read of one text field: [`MAX_TEXT`] in UTF-16, and more.
const MAX_TEXT_BYTES: usize = 4 * MAX_TEXT;
/// The most chapters read from one file.
pub const MAX_CHAPTERS: usize = 4_000;
/// The most authors kept.
const MAX_AUTHORS: usize = 16;
const IMAGE_LIMIT: u64 = super::epub::IMAGE_LIMIT;
/// The deepest MP4 atom nesting followed.
const MAX_DEPTH: u32 = 16;
/// The most MP4 atoms read from one file.
const MAX_ATOMS: u32 = 10_000;
/// The most Ogg stream-start pages read (one per stream).
const MAX_OGG_STREAMS: u32 = 16;
/// The most ID3 tags stacked before the audio.
const MAX_ID3_TAGS: u32 = 8;

/// One chapter; it lasts until the next one starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chapter {
    /// Empty when the file names none.
    pub title: String,
    pub start_ms: u64,
}

/// The chapter name an audio bookmark saves (`Annotation::chapter`): the
/// title of the chapter playing at `position_ms` of track `track`, or
/// "Ch. 3" when it has none. `chapters` are that file's. A folder's file
/// without chapters is one, named by its tag title; empty for a single file
/// without chapters.
pub fn bookmark_chapter(book: &Book, chapters: &[Chapter], track: usize, position_ms: u64) -> String {
    let playing = chapters.iter().rposition(|c| c.start_ms <= position_ms);
    match (playing, &book.audio) {
        (Some(i), _) => chapter_name(&chapters[i].title, i + 1),
        (None, Some(folder)) if chapters.is_empty() => {
            chapter_name(folder.tracks.get(track).map_or("", |t| &t.title), track + 1)
        }
        (None, _) => String::new(),
    }
}

fn chapter_name(title: &str, number: usize) -> String {
    if title.is_empty() { format!("Ch. {number}") } else { title.to_owned() }
}

/// One entry of a book's chapter list, named as [`bookmark_chapter`] names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookChapter {
    pub track: usize,
    pub start_ms: u64,
    /// Up to the next chapter or the track's end; 0 when unknown.
    pub duration_ms: u64,
    pub title: String,
    /// The file names it; otherwise `title` is made from its place ("Ch. 3").
    pub named: bool,
}

/// Every chapter of `book` in playing order. `files` are each track's own;
/// a folder's file without any, or not read yet, is one chapter. Empty for a
/// single file without chapters. Past [`MAX_CHAPTERS`], files count as one each.
pub fn book_chapters(book: &Book, files: &[Option<Vec<Chapter>>]) -> Vec<BookChapter> {
    let mut all = Vec::new();
    let mut room = MAX_CHAPTERS;
    for (track, length) in crate::store::audio::tracks(book).iter().map(|t| t.duration_ms).enumerate() {
        let own = files.get(track).and_then(Option::as_deref).filter(|own| own.len() <= room).unwrap_or_default();
        room -= own.len();
        if own.is_empty() && book.audio.is_some() {
            let title = bookmark_chapter(book, &[], track, 0);
            let named = book.audio.as_ref().and_then(|a| a.tracks.get(track)).is_some_and(|t| !t.title.is_empty());
            all.push(BookChapter { track, start_ms: 0, duration_ms: length, title, named });
        }
        for (i, chapter) in own.iter().enumerate() {
            let end = own.get(i + 1).map_or(length, |next| next.start_ms);
            all.push(BookChapter {
                track,
                start_ms: chapter.start_ms,
                duration_ms: end.saturating_sub(chapter.start_ms),
                title: chapter_name(&chapter.title, i + 1),
                named: !chapter.title.is_empty(),
            });
        }
    }
    all
}

/// What one audio file says about itself. Text is on one line and capped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackInfo {
    pub title: String,
    pub album: String,
    pub authors: Vec<String>,
    /// The narrator tag, else the composer.
    pub narrator: String,
    pub language: String,
    pub series: String,
    pub series_index: String,
    pub disc: Option<u32>,
    pub number: Option<u32>,
    /// 0 when unknown.
    pub duration_ms: u64,
    /// In order of their starts. MP4 and ID3 chapters only.
    pub chapters: Vec<Chapter>,
    pub has_cover: bool,
}

/// What a read collects, and what it was asked for.
#[derive(Default)]
struct Parsed {
    info: TrackInfo,
    wants_chapters: bool,
    wants_cover: bool,
    picture: Option<Vec<u8>>,
    /// Whether `picture` says it is the front cover.
    front: bool,
}

/// Why an audio file is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Drm,
    Video,
    /// Not the audio its name claims, or no audio track in it.
    NotAudio,
    Damaged,
    /// Over [`MAX_BYTES`](super::audiobook::MAX_BYTES).
    TooLarge,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Drm => "DRM-protected audio can't be played",
            Self::Video => "this file holds video, not audio",
            Self::NotAudio => "not an audio file",
            Self::Damaged => "damaged audio file",
            Self::TooLarge => "audio file is too large",
        })
    }
}

impl std::error::Error for Refused {}

/// [`read_metadata`] with an empty title filled from the file name.
pub fn read(path: &Path) -> Result<Metadata> {
    let mut metadata = read_metadata(path)?;
    if metadata.title.is_empty() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        metadata.title = split_name(&name).0.to_owned();
    }
    Ok(metadata)
}

/// An audiobook's metadata, once [`check`] accepts it. The title is the
/// title tag, else the album, and empty when there is neither.
pub fn read_metadata(path: &Path) -> Result<Metadata> {
    read_metadata_from_reader(super::source::open(path)?)
}

pub fn read_metadata_from_reader<R: Read + Seek>(reader: R) -> Result<Metadata> {
    let info = parse(reader, Parsed::default())?.info;
    let title = if info.title.is_empty() { info.album } else { info.title };
    Ok(Metadata {
        title,
        authors: info.authors.join(", "),
        creators: info.authors.into_iter().map(|name| Creator { name, sort: String::new() }).collect(),
        language: info.language,
        cover: info.has_cover.then(|| COVER.to_owned()),
        synopsis: Some(false),
        series: info.series,
        series_index: info.series_index,
        narrator: info.narrator,
        duration_ms: info.duration_ms,
        audio_version: VERSION,
        version: Metadata::VERSION,
        ..Metadata::default()
    })
}

/// Whether `path` is an audiobook whose record an older reader made.
pub fn outdated(path: &Path, metadata: &Metadata) -> bool {
    BookFormat::from_path(path) == Some(BookFormat::Audio) && metadata.audio_version < VERSION
}

/// [`TrackInfo`] without the chapters.
fn read_tags(path: &Path) -> Result<TrackInfo> {
    Ok(parse(super::source::open(path)?, Parsed::default())?.info)
}

/// Everything [`TrackInfo`] holds, chapters included.
pub fn read_track(path: &Path) -> Result<TrackInfo> {
    read_track_from_reader(super::source::open(path)?)
}

pub fn read_track_from_reader<R: Read + Seek>(reader: R) -> Result<TrackInfo> {
    Ok(parse(reader, Parsed { wants_chapters: true, ..Parsed::default() })?.info)
}

/// The embedded cover picture's bytes, not yet decoded.
pub fn cover(path: &Path) -> Result<Vec<u8>> {
    let reader = super::source::open(path)?;
    parse(reader, Parsed { wants_cover: true, ..Parsed::default() })?.picture.context("no embedded cover")
}

fn parse<R: Read + Seek>(reader: R, mut out: Parsed) -> Result<Parsed> {
    // The ID3 and MP4 walks read a few bytes at a time.
    let mut reader = BufReader::new(reader);
    let len = reader.seek(SeekFrom::End(0))?;
    if len > super::audiobook::MAX_BYTES {
        return Err(Refused::TooLarge.into());
    }
    check(&mut reader)?;
    let mut head = [0; 8];
    let head = &mut head[..len.min(8) as usize];
    read_at(&mut reader, 0, head)?;
    if head.get(4..8) == Some(b"ftyp") {
        tags::read(&mut reader, 0, len, tags::Container::Mp4, &mut out)?;
        if out.wants_chapters {
            match mp4::chapters(&mut reader, len) {
                Ok(chapters) => out.info.chapters = chapters,
                Err(e) if e.is::<std::io::Error>() => return Err(e),
                Err(e) => log::warn!("audio chapters not read: {e}"),
            }
        }
    } else if head.starts_with(b"OggS") {
        let codec = check::codec(&mut reader)?;
        tags::read(&mut reader, 0, len, tags::Container::Ogg(codec), &mut out)?;
    } else {
        let mut at = 0;
        for _ in 0..MAX_ID3_TAGS {
            let Some(end) = id3::read(&mut reader, at, len, &mut out)? else { break };
            at = end.min(len);
        }
        let mut marker = [0; 4];
        if len - at >= 4 {
            read_at(&mut reader, at, &mut marker)?;
        }
        let container = if &marker == b"fLaC" { tags::Container::Flac } else { tags::Container::Mpeg };
        // lofty starts past the ID3 tags, so it never parses one.
        if &marker[..3] != b"ID3" {
            tags::read(&mut reader, at, len, container, &mut out)?;
        }
        id3::read_v1(&mut reader, len, &mut out)?;
    }
    out.info.authors.truncate(MAX_AUTHORS);
    out.info.chapters.sort_by_key(|c| c.start_ms);
    out.info.chapters.truncate(MAX_CHAPTERS);
    Ok(out)
}

/// The leading number of a track or disc field (`3`, `3/12`).
fn number(value: &str) -> Option<u32> {
    value.split('/').next()?.trim().parse().ok()
}

fn read_at<R: Read + Seek>(reader: &mut R, at: u64, buf: &mut [u8]) -> Result<()> {
    seek_to(reader, at)?;
    reader.read_exact(buf)?;
    Ok(())
}

/// Seeks to `at`, keeping what a `BufReader` has read: its plain `seek` drops
/// it, and a walk of short steps would read each block thousands of times.
fn seek_to<R: Seek>(reader: &mut R, at: u64) -> std::io::Result<u64> {
    let now = reader.stream_position()?;
    match i64::try_from(i128::from(at) - i128::from(now)) {
        Ok(by) => reader.seek_relative(by).map(|()| at),
        Err(_) => reader.seek(SeekFrom::Start(at)),
    }
}

#[cfg(test)]
mod tests;
