//! The tags and cover of MP4, Ogg and FLAC files, and every format's
//! duration.
//!
//! lofty reads durations alone. Its tag readers build every item before any
//! can be counted, so a 32 MiB file of tiny comments or `ilst` atoms took
//! 400 MB; `vorbis` and `mp4` read the tags instead and keep only what is
//! wanted.
//!
//! lofty's own limits don't bound a hostile file: its allocation limit is per
//! buffer and several readers grow theirs past it (Ogg packets over many
//! pages, `read_to_end`). So it reads through a [`View`] with a byte budget,
//! which bounds everything built from what was read; ID3v2, where its parser
//! recurses, never reaches it (see `id3`); and a panic is caught.

use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use anyhow::Result;
use lofty::config::{GlobalOptions, ParseOptions, apply_global_options};
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::mp4::Mp4File;
use lofty::mpeg::MpegFile;
use lofty::ogg::{OpusFile, SpeexFile, VorbisFile};

use super::check::Codec;
use super::text::clean;
use super::{IMAGE_LIMIT, MAX_AUTHORS, Parsed, folder, mp4, number, vorbis};

/// The most bytes lofty may read from one file: room for a 12 MiB cover in
/// base64 and the sample tables of a long book.
pub(super) const READ_BUDGET: u64 = 32 * 1024 * 1024;
/// lofty's largest single buffer: the cover in base64, with its field name.
const ALLOCATION_LIMIT: usize = 20 * 1024 * 1024;

/// The fields wanted of a tag, under their Vorbis comment names; `NRT` is
/// MP4's narrator atom.
const KEYS: [&str; 14] = [
    "TITLE",
    "ALBUM",
    "ARTIST",
    "ALBUMARTIST",
    "NRT",
    "NARRATOR",
    "COMPOSER",
    "LANGUAGE",
    "SERIES",
    "MVNM",
    "SERIES-PART",
    "MVIN",
    "TRACKNUMBER",
    "DISCNUMBER",
];

/// The first value of each wanted field, and every artist.
#[derive(Default)]
pub(super) struct Fields {
    first: [String; KEYS.len()],
    artists: Vec<String>,
}

impl Fields {
    fn index(key: &[u8]) -> Option<usize> {
        KEYS.iter().position(|k| key.eq_ignore_ascii_case(k.as_bytes()))
    }

    pub(super) fn wants(key: &[u8]) -> bool {
        Self::index(key).is_some()
    }

    pub(super) fn add(&mut self, key: &[u8], value: &str) {
        let Some(at) = Self::index(key) else { return };
        let value = clean(value);
        if value.is_empty() {
            return;
        }
        if KEYS[at] == "ARTIST" && self.artists.len() < MAX_AUTHORS {
            self.artists.push(value.clone());
        }
        if self.first[at].is_empty() {
            self.first[at] = value;
        }
    }

    /// The first of `keys` with a value.
    fn first(&self, keys: &[&str]) -> Option<&str> {
        let mut values = keys.iter().filter_map(|key| Self::index(key.as_bytes())).map(|at| self.first[at].as_str());
        values.find(|value| !value.is_empty())
    }

    /// Fills what `out` still lacks.
    fn apply(mut self, out: &mut Parsed) {
        let artists = std::mem::take(&mut self.artists);
        let info = &mut out.info;
        for (field, keys) in [
            (&mut info.title, &["TITLE"][..]),
            (&mut info.album, &["ALBUM"]),
            (&mut info.narrator, &["NRT", "NARRATOR", "COMPOSER"]),
            (&mut info.language, &["LANGUAGE"]),
            (&mut info.series, &["SERIES", "MVNM"]),
            (&mut info.series_index, &["SERIES-PART", "MVIN"]),
        ] {
            if field.is_empty()
                && let Some(value) = self.first(keys)
            {
                value.clone_into(field);
            }
        }
        if info.authors.is_empty() {
            info.authors = artists;
        }
        if info.authors.is_empty() {
            info.authors.extend(self.first(&["ALBUMARTIST"]).map(str::to_owned));
        }
        info.number = info.number.or_else(|| self.first(&["TRACKNUMBER"]).and_then(number));
        info.disc = info.disc.or_else(|| self.first(&["DISCNUMBER"]).and_then(number));
    }
}

/// Notes an embedded picture of `len` bytes, and says whether to read it: a
/// scan only asks that there is one.
pub(super) fn wants_picture(out: &mut Parsed, len: u64, front: bool) -> bool {
    if len == 0 || len > IMAGE_LIMIT {
        return false;
    }
    out.info.has_cover = true;
    out.wants_cover && (out.picture.is_none() || (front && !out.front))
}

/// Takes an embedded picture: the front cover, else the first.
pub(super) fn picture(out: &mut Parsed, data: Vec<u8>, front: bool) {
    if wants_picture(out, data.len() as u64, front) {
        out.picture = Some(data);
        out.front = front;
    }
}

/// The file from `start`, readable for [`READ_BUDGET`] bytes.
struct View<R> {
    inner: R,
    start: u64,
    left: u64,
    /// The file's own read or seek failed: not the same as a damaged file.
    failed: Option<io::Error>,
}

impl<R> View<R> {
    fn note<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &result
            && !matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::InvalidInput)
        {
            // The code too: callers tell a failing disk from a damaged file by it.
            self.failed = Some(match e.raw_os_error() {
                Some(code) => io::Error::from_raw_os_error(code),
                None => io::Error::new(e.kind(), e.to_string()),
            });
        }
        result
    }
}

impl<R: Read> Read for View<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && !buf.is_empty() {
            return Err(io::Error::other("audio tags are too large"));
        }
        let len = (buf.len() as u64).min(self.left) as usize;
        let read = self.inner.read(&mut buf[..len]);
        let read = self.note(read)?;
        self.left -= read as u64;
        Ok(read)
    }
}

impl<R: Seek> Seek for View<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => super::seek_to(&mut self.inner, at.saturating_add(self.start)),
            SeekFrom::Current(by) => self.inner.seek_relative(by).and_then(|()| self.inner.stream_position()),
            SeekFrom::End(_) => self.inner.seek(to),
        };
        let at = self.note(at)?;
        at.checked_sub(self.start).ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Container {
    Mp4,
    Ogg(Codec),
    Flac,
    Mpeg,
}

/// Adds the tags and duration of the file of `len` bytes, whose audio starts
/// at `start`, to `out`. A damaged file keeps what was read: it plays all the
/// same.
pub(super) fn read<R: Read + Seek>(
    mut reader: R,
    start: u64,
    len: u64,
    container: Container,
    out: &mut Parsed,
) -> Result<()> {
    let mut fields = Fields::default();
    let tags = match container {
        Container::Mp4 => mp4::tags(&mut reader, len, &mut fields, out),
        Container::Ogg(codec) => vorbis::ogg(&mut reader, codec, &mut fields, out),
        Container::Flac => vorbis::flac(&mut reader, start, len, &mut fields, out),
        // MP3's tags are read by `id3`.
        Container::Mpeg => Ok(()),
    };
    if let Err(e) = tags {
        if folder::failed_io(&e).is_some() {
            return Err(e);
        }
        log::warn!("audio tags not read: {e}");
    }
    fields.apply(out);
    duration(reader, start, container, out)
}

fn duration<R: Read + Seek>(reader: R, start: u64, container: Container, out: &mut Parsed) -> Result<()> {
    let mut view = View { inner: reader, start, left: READ_BUDGET, failed: None };
    view.seek(SeekFrom::Start(0))?;
    // Per thread, so set on whichever one reads.
    let mut global = GlobalOptions::new();
    global.allocation_limit(ALLOCATION_LIMIT).use_custom_resolvers(false);
    apply_global_options(global);
    let parsed = catch_unwind(AssertUnwindSafe(|| parse(&mut view, container, out)));
    if let Some(e) = view.failed {
        return Err(e.into());
    }
    match parsed {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!("audio duration not read: {e}"),
        Err(_) => log::warn!("audio duration not read: the reader panicked"),
    }
    Ok(())
}

fn parse<R: Read + Seek>(
    view: &mut View<R>,
    container: Container,
    out: &mut Parsed,
) -> Result<(), lofty::error::FileParseError> {
    let options = ParseOptions::new().read_tags(false).read_cover_art(false);
    let duration = match container {
        Container::Mp4 => Mp4File::read_from(view, options)?.properties().duration(),
        Container::Ogg(Codec::Vorbis) => VorbisFile::read_from(view, options)?.properties().duration(),
        Container::Ogg(Codec::Opus) => OpusFile::read_from(view, options)?.properties().duration(),
        Container::Ogg(Codec::Speex) => SpeexFile::read_from(view, options)?.properties().duration(),
        // lofty has no reader for FLAC in Ogg.
        Container::Ogg(Codec::Flac) => return Ok(()),
        Container::Flac => FlacFile::read_from(view, options)?.properties().duration(),
        Container::Mpeg => MpegFile::read_from(view, options)?.properties().duration(),
    };
    out.info.duration_ms = duration.as_millis().try_into().unwrap_or(0);
    Ok(())
}
