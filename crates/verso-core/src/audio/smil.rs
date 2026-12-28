//! EPUB Media Overlays in spine order. Only the package uses a tree. Each
//! SMIL file streams through one pending parallel group, then audio entries
//! are inspected once each, without reading or extracting their contents.
//! Times are local to a track. The path in the archive identifies a track
//! across opens and is also the name used for places and bookmarks.

use crate::library::{Book, Stamp, epub, source};
use anyhow::{Context, Result, bail, ensure};
use quick_xml::{Reader, XmlVersion, events::Event};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use zip::CompressionMethod;

mod cache;
mod spoken;
pub(crate) use cache::cached_tracks;
pub use spoken::spoken_text;
#[cfg(test)]
pub(crate) mod tests;

const MAX_FILE: u64 = 16 << 20;
const MAX_FILES: usize = 2000;
const MAX_CUES: usize = 200_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cue {
    pub spine: usize,
    /// Empty for a whole spine item.
    pub id: String,
    pub track: usize,
    pub begin_ms: u64,
    /// None plays through to the end of the file.
    pub end_ms: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ZipTrack {
    pub path: String,
    pub offset: u64,
    pub compressed_size: u64,
    pub size: u64,
    pub deflated: bool,
    pub crc32: u32,
    /// Last clip end, or zero if the final clip is open-ended.
    pub duration_ms: u64,
}

impl ZipTrack {
    fn valid_range(&self, size: u64) -> bool {
        self.size > 0
            && self.compressed_size > 0
            && (self.deflated || self.compressed_size == self.size)
            && self.offset.checked_add(self.compressed_size).is_some_and(|end| end <= size)
    }
}

// Media3 converts milliseconds to signed microseconds.
const MAX_MS: u64 = i64::MAX as u64 / 1000;

fn valid_clip(begin: u64, end: Option<u64>) -> bool {
    begin <= MAX_MS && end.is_none_or(|end| end > begin && end <= MAX_MS)
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SmilTimeline {
    pub tracks: Vec<ZipTrack>,
    pub cues: Vec<Cue>,
    #[serde(skip)]
    by_id: HashMap<usize, HashMap<String, Vec<usize>>>,
}

impl SmilTimeline {
    pub fn indices(&self, spine: usize, id: &str) -> &[usize] {
        self.by_id.get(&spine).and_then(|ids| ids.get(id)).map_or(&[], Vec::as_slice)
    }

    fn index(mut self) -> Self {
        for (i, cue) in self.cues.iter().enumerate() {
            self.by_id.entry(cue.spine).or_default().entry(cue.id.clone()).or_default().push(i);
        }
        self
    }

    /// On a worker, with the same held descriptor as the reader when linked.
    pub fn load(cache: &Path, book: &Book, stop: &AtomicBool) -> Result<Self> {
        let cache = cache::Cache::new(cache, &book.id);
        let stamp = source::stamp(&book.path)?;
        if let Some(timeline) = cache.read(&stamp) {
            return Ok(timeline.index());
        }
        let mut reader = source::open_until(&book.path, stop)?;
        let size = reader.size()?;
        let timeline = compile(&mut reader, size, stop)?;
        if let Err(error) = cache.write(&stamp, &timeline) {
            log::warn!("saving media overlays: {error:#}");
        }
        Ok(timeline.index())
    }
}

/// The tracks of [`SmilTimeline::load`] without reading the cues, from the first
/// line of its cache where that holds.
pub fn load_tracks(cache: &Path, book: &Book, stop: &AtomicBool) -> Result<Vec<ZipTrack>> {
    let stamp = source::stamp(&book.path)?;
    match cache::Cache::new(cache, &book.id).header(&stamp) {
        Some((tracks, _)) => Ok(tracks),
        None => Ok(SmilTimeline::load(cache, book, stop)?.tracks),
    }
}

fn compile(reader: impl Read + Seek, size: u64, stop: &AtomicBool) -> Result<SmilTimeline> {
    let mut zip = epub::open_reader(reader)?;
    let (chapters, files) = epub::overlay_spine(&mut zip)?;
    ensure!(files.len() <= MAX_FILES, "too many SMIL files");
    let mut builder = Builder { chapters, ..Default::default() };
    let mut inflated = 0;
    for file in files {
        ensure!(!stop.load(Ordering::Relaxed), "closed");
        let bytes = epub::entry(&mut zip, &file, MAX_FILE)?;
        inflated += bytes.len();
        ensure!(inflated <= 256 << 20, "too much SMIL data");
        builder.parse(&file, &bytes).with_context(|| format!("reading {file}"))?;
    }
    let mut timeline = builder.timeline;
    ensure!(!timeline.cues.is_empty(), "no playable media overlays");
    for track in &mut timeline.tracks {
        ensure!(!stop.load(Ordering::Relaxed), "closed");
        let file = zip.by_name(&track.path)?;
        track.offset = file.data_start().context("missing ZIP data offset")?;
        track.compressed_size = file.compressed_size();
        track.size = file.size();
        track.crc32 = file.crc32();
        track.deflated = match file.compression() {
            CompressionMethod::Stored => false,
            CompressionMethod::Deflated => true,
            _ => bail!("unsupported audio compression"),
        };
        ensure!(!file.encrypted() && track.valid_range(size), "invalid ZIP audio range");
    }
    Ok(timeline)
}

#[derive(Default)]
struct Builder {
    chapters: HashMap<String, usize>,
    tracks: HashMap<String, usize>,
    timeline: SmilTimeline,
    string_bytes: usize,
}

#[derive(Default)]
struct Par {
    text: Option<(usize, String)>,
    audio: Option<(String, u64, Option<u64>)>,
    seen_audio: bool,
}

impl Builder {
    fn push(&mut self, par: Par) -> Result<()> {
        let (spine, id) = par.text.context("missing text")?;
        // EPUB allows text-only groups, e.g. a silent illustration.
        let Some((path, begin_ms, end_ms)) = par.audio else { return Ok(()) };
        ensure!(self.timeline.cues.len() < MAX_CUES, "too many SMIL cues");
        self.string_bytes += id.len();
        let track = *self.tracks.entry(path).or_insert_with_key(|path| {
            self.string_bytes += path.len();
            let index = self.timeline.tracks.len();
            self.timeline.tracks.push(ZipTrack { path: path.clone(), ..Default::default() });
            index
        });
        ensure!(self.string_bytes <= 32 << 20, "SMIL identifiers too large");
        self.timeline.tracks[track].duration_ms = end_ms.unwrap_or_default();
        self.timeline.cues.push(Cue { spine, id, track, begin_ms, end_ms });
        Ok(())
    }

    fn parse(&mut self, base: &str, bytes: &[u8]) -> Result<()> {
        // quick-xml reads declared ASCII-compatible encodings directly.
        // UTF-16 needs decoding before the reader searches for delimiters.
        let decoded;
        let mut xml = if let Some((encoding, _)) =
            encoding_rs::Encoding::for_bom(bytes).filter(|(e, _)| !e.is_ascii_compatible())
        {
            let (value, _, errors) = encoding.decode(bytes);
            ensure!(!errors, "invalid UTF-16");
            decoded = value;
            Reader::from_str(&decoded)
        } else {
            Reader::from_reader(bytes)
        };
        xml.config_mut().expand_empty_elements = true;
        let (mut depth, mut seq, mut root, mut body) = (0, 0, false, false);
        let mut par: Option<Par> = None;
        let mut seen_body = false;
        let mut head = false;
        let mut seen_head = false;
        let mut first_event = true;
        loop {
            match xml.read_event()? {
                Event::Start(e) => {
                    let name = e.local_name();
                    if depth == 0 {
                        ensure!(!root && name.as_ref() == b"smil", "expected one SMIL root");
                        root = true;
                    }
                    depth += 1;
                    ensure!(depth <= 64, "SMIL too deep");
                    let mut src = None;
                    let (mut begin, mut end) = (0, None);
                    for attr in e.attributes() {
                        let attr = attr?;
                        let value = attr.decoded_and_normalized_value(XmlVersion::Implicit1_0, xml.decoder())?;
                        match attr.key.local_name().as_ref() {
                            b"src" => src = Some((epub::resolve(base, &value)?, value)),
                            b"href" | b"textref" | b"base" => {
                                epub::resolve(base, &value)?;
                            }
                            b"clipBegin" => begin = epub::clock_ms(&value).context("bad clip begin")?,
                            b"clipEnd" => end = Some(epub::clock_ms(&value).context("bad clip end")?),
                            _ => {}
                        }
                    }
                    match name.as_ref() {
                        b"head" => {
                            ensure!(depth == 2 && !seen_body && !seen_head, "bad head");
                            seen_head = true;
                            head = true;
                        }
                        b"body" => {
                            ensure!(depth == 2 && !seen_body, "bad body");
                            body = true;
                            seen_body = true;
                        }
                        b"seq" => {
                            seq += 1;
                            ensure!(body && seq <= 32 && par.is_none() && depth == seq + 2, "invalid SMIL sequence");
                        }
                        b"par" => {
                            ensure!(body && par.is_none() && depth == seq + 3, "unexpected par");
                            par = Some(Par::default());
                        }
                        b"text" => {
                            ensure!(depth == seq + 4, "invalid par child");
                            let p = par.as_mut().context("text outside par")?;
                            let (path, raw) = src.context("missing text src")?;
                            let spine = *self.chapters.get(&path).context("text outside spine")?;
                            let fragment = raw.split_once('#').map_or("", |(_, id)| id);
                            let id = percent_encoding::percent_decode_str(fragment).decode_utf8()?.into_owned();
                            ensure!(!id.contains('\0') && p.text.is_none(), "bad text target");
                            p.text = Some((spine, id));
                        }
                        b"audio" => {
                            ensure!(depth == seq + 4, "invalid par child");
                            let p = par.as_mut().context("audio outside par")?;
                            let path = src.context("missing audio src")?.0;
                            ensure!(!p.seen_audio, "bad audio clip");
                            p.seen_audio = true;
                            // Aligners such as Storyteller emit zero-length clips for dropped sentences.
                            if end != Some(begin) || begin > MAX_MS {
                                ensure!(valid_clip(begin, end), "bad audio clip");
                                p.audio = Some((path, begin, end));
                            }
                        }
                        b"smil" => ensure!(depth == 1, "nested SMIL"),
                        _ => ensure!(head, "unexpected SMIL element"),
                    }
                }
                Event::End(e) => {
                    match e.local_name().as_ref() {
                        b"seq" => seq -= 1,
                        b"par" => self.push(par.take().context("unexpected par end")?)?,
                        b"body" => body = false,
                        b"head" => head = false,
                        _ => {}
                    }
                    depth -= 1;
                }
                Event::DocType(_) => bail!("SMIL doctype"),
                Event::GeneralRef(e) => {
                    ensure!(head, "unexpected SMIL reference");
                    quick_xml::escape::unescape(&format!("&{};", e.decode()?))?;
                }
                Event::Decl(e) => {
                    ensure!(
                        first_event && e.version().is_ok() && (e.encoding().is_none() || e.encoder().is_some()),
                        "bad XML declaration"
                    )
                }
                Event::CData(e) => {
                    ensure!(head || (depth > 0 && e.decode()?.trim().is_empty()), "unexpected SMIL data")
                }
                Event::Text(e) => {
                    ensure!(head || e.xml_content(XmlVersion::Implicit1_0)?.trim().is_empty(), "unexpected SMIL text")
                }
                Event::Eof => break,
                _ => {}
            }
            first_event = false;
        }
        ensure!(root && seen_body && depth == 0, "incomplete SMIL");
        Ok(())
    }
}
