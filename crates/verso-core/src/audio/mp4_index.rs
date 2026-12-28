//! Compact in-memory MP4 audio sample index (`audio` feature).
//!
//! Parses a single-audio-track MP4 `moov` box into compact `stts`, `stsc`,
//! `stco`/`co64`, and `Vec<u16>` `stsz` tables (with a sparse sorted `u32`
//! overflow table for samples `>= 65,535` bytes, or zero sample-size storage
//! when `stsz.sample_size > 0`). For long audiobooks (9–40 hours of AAC/M4B),
//! this replaces a full per-sample index (~32 B/sample) with ~2 B/sample and
//! zero `moov` re-reads during playback.
//!
//! All input slices are untrusted: `moov` size is capped at [`MAX_MOOV_BYTES`],
//! atom count at [`MAX_ATOMS`], nesting at [`MAX_DEPTH`], sample count at
//! [`MAX_SAMPLES`], and every offset/size/timestamp calculation uses checked
//! `u64`/`u128` arithmetic. Unsupported container features (fragmented `mvex`,
//! encryption, zero or multiple `soun` tracks, complex `elst`, unsupported
//! codecs or `stz2`) return [`Mp4IndexError::Unsupported`] so the caller can
//! delegate to a general extractor. Non-audio tracks commonly present in M4B
//! audiobooks (such as QuickTime `text`/`sbtl` chapter tracks or `vide`
//! chapter artwork) are ignored.

use std::fmt;

/// Maximum `moov` slice accepted by [`Mp4AudioIndex::parse_moov`] and
/// [`Mp4AudioIndex::parse_moov_body`] (64 MiB).
pub const MAX_MOOV_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of MP4 atoms walked in one `moov`.
pub const MAX_ATOMS: u32 = 10_000;
/// Maximum MP4 container nesting depth walked inside `moov`.
pub const MAX_DEPTH: u32 = 16;
/// Maximum number of audio samples indexed from one track.
pub const MAX_SAMPLES: usize = 10_000_000;

/// Maximum codec configuration payload kept (`esds` ASC, `dOps`, `dfLa`, `alac`).
const MAX_CODEC_CONFIG_BYTES: usize = 64 * 1024;
/// Maximum ASCII length of an `iTunSMPB` gapless tag payload.
const MAX_ITUNSMPB_BYTES: usize = 256;
/// Maximum frames treated as gapless priming/padding in a simple `elst`
/// (matches Media3's `MAX_GAPLESS_TRIM_SIZE_SAMPLES` floor, plus a 250 ms guard
/// for short-frame codecs).
const MAX_GAPLESS_TRIM_FRAMES: usize = 4;

/// Why a `moov` box could not be indexed by [`Mp4AudioIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mp4IndexError {
    /// Recognizable MP4 feature outside the compact index's scope. Callers
    /// should delegate to a full extractor (`FragmentedMp4Extractor` for
    /// [`UnsupportedReason::Fragmented`], stock `Mp4Extractor` otherwise).
    Unsupported(UnsupportedReason),
    /// Truncated, out-of-bounds, overflowing, or limit-exceeding input.
    Malformed(&'static str),
}

impl Mp4IndexError {
    /// Whether the input is a fragmented MP4 (`mvex` present).
    pub fn is_fragmented(&self) -> bool {
        matches!(self, Self::Unsupported(UnsupportedReason::Fragmented))
    }
}

impl fmt::Display for Mp4IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(reason) => write!(f, "unsupported MP4 audio layout: {reason:?}"),
            Self::Malformed(msg) => write!(f, "malformed MP4 moov: {msg}"),
        }
    }
}

impl std::error::Error for Mp4IndexError {}

/// Specific reason an MP4 is outside [`Mp4AudioIndex`]'s scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedReason {
    /// Contains a `mvex` box (fragmented MP4 / fMP4).
    Fragmented,
    /// Encrypted sample entry (`enca`, `aavd`, `drms`, `drmi`), protection
    /// child box (`sinf`, `adrm`), or sample encryption box (`senc`).
    Encrypted,
    /// Zero or more than one `soun` audio track.
    AudioTrackCount,
    /// Edit list (`elst`) has >2 entries, non-unit media rate, or a layout
    /// other than a single gapless/simple media segment (optionally preceded
    /// by one empty edit).
    ComplexEditList,
    /// Sample entry codec is not AAC, Opus, FLAC, ALAC, or MP3.
    Codec,
    /// Unsupported sample table variant (`stz2`, multiple `stsd` entries,
    /// non-unit `sample_description_index`, non-zero `ctts`, or non-all-sync `stss`).
    SampleTable,
}

/// Audio codec identified from the track's `stsd` sample entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    /// AAC (`mp4a` with `esds` OTI `0x40`, `0x66`, `0x67`, or `0x68`).
    /// `codec_config` holds the raw `AudioSpecificConfig` bytes.
    Aac,
    /// Opus (`Opus` with `dOps`).
    /// `codec_config` holds the raw `dOps` box body.
    Opus,
    /// FLAC (`fLaC` with `dfLa`).
    /// `codec_config` holds the FLAC metadata blocks from `dfLa` (starting
    /// with the 34-byte `STREAMINFO` block, without the 4-byte `dfLa` header
    /// or leading `"fLaC"` marker).
    Flac,
    /// Apple Lossless (`alac` with `alac` magic cookie).
    /// `codec_config` holds the raw ALAC magic cookie (after the 4-byte
    /// FullBox header).
    Alac,
    /// MPEG Audio Layer III (`mp4a` with `esds` OTI `0x6B` or `0x69`, or
    /// `.mp3` sample entry). `codec_config` is empty.
    Mp3,
}

/// Static audio format and gapless metadata for the indexed track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrackInfo {
    pub codec: AudioCodec,
    /// Sample rate in Hz (authoritative codec config value when present, else `stsd` / `mdhd`).
    pub sample_rate: u32,
    /// Media timescale (`mdhd.timescale`) in ticks per second.
    pub timescale: u32,
    /// Channel count (authoritative codec config value when present, else `stsd`).
    pub channels: u16,
    /// Bits per sample when known (`stsd`, `dfLa`, or `alac`), else `0`.
    pub bits_per_sample: u16,
    /// Codec-specific configuration bytes; see [`AudioCodec`] for exact framing.
    pub codec_config: Vec<u8>,
    /// Gapless encoder delay in PCM frames (from `iTunSMPB`, else simple `elst`), or `0`.
    pub encoder_delay: u32,
    /// Gapless encoder padding in PCM frames (from `iTunSMPB`, else simple `elst`), or `0`.
    pub encoder_padding: u32,
    /// Track duration in microseconds (including any leading `elst` empty-edit offset).
    pub duration_us: u64,
    /// Total number of audio samples (`1..=MAX_SAMPLES`).
    pub sample_count: u32,
    /// Largest single sample size in bytes.
    pub max_sample_size: u32,
    /// Average bitrate in bits/sec if reported by `esds`/`alac`, else `0`.
    pub avg_bitrate: u32,
    /// Peak bitrate in bits/sec if reported by `esds`, else `0`.
    pub max_bitrate: u32,
}

/// Location and presentation timestamp of a single audio sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleEntry {
    /// Byte offset from the start of the MP4 file.
    pub offset: u64,
    /// Size of the sample in bytes.
    pub size: u32,
    /// Presentation timestamp in microseconds.
    pub pts_us: u64,
}

/// Result of [`Mp4AudioIndex::seek`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeekTarget {
    pub sample_index: u32,
    pub sample: SampleEntry,
}

/// Stateful playback cursor for O(count) batched reads via [`Mp4AudioIndex::next_batch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleCursor {
    sample_index: u32,
    stts_run: usize,
    stsc_run: usize,
    chunk_idx: u32,
    sample_in_chunk: u32,
    byte_offset: u64,
    dts_ticks: u64,
}

impl SampleCursor {
    /// Next 0-based sample index that will be yielded (equals `sample_count` at EOF).
    pub fn sample_index(&self) -> u32 {
        self.sample_index
    }
}

/// Compact in-memory audio sample index parsed from an MP4 `moov` box.
#[derive(Debug, Clone)]
pub struct Mp4AudioIndex {
    info: AudioTrackInfo,
    /// Leading presentation timestamp shift from a 2-entry `elst` empty edit.
    pts_offset_us: u64,
    /// Highest `offset + size` across all indexed samples.
    max_sample_end_offset: u64,
    stts: Vec<SttsRun>,
    stsc: Vec<StscRun>,
    chunks: ChunkOffsets,
    sizes: SampleSizes,
}

#[derive(Debug, Clone, Copy)]
struct SttsRun {
    start_sample: u32,
    sample_delta: u32,
    start_ticks: u64,
}

#[derive(Debug, Clone, Copy)]
struct StscRun {
    first_sample: u32,
    first_chunk: u32,
    samples_per_chunk: u32,
}

#[derive(Debug, Clone)]
enum ChunkOffsets {
    U32(Vec<u32>),
    U64(Vec<u64>),
}

impl ChunkOffsets {
    fn get(&self, idx: u32) -> u64 {
        match self {
            Self::U32(v) => u64::from(v[idx as usize]),
            Self::U64(v) => v[idx as usize],
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::U32(v) => v.capacity() * std::mem::size_of::<u32>(),
            Self::U64(v) => v.capacity() * std::mem::size_of::<u64>(),
        }
    }
}

#[derive(Debug, Clone)]
enum SampleSizes {
    /// Constant `stsz.sample_size > 0`: zero per-sample allocation.
    Uniform { size: u32 },
    /// Variable sizes stored as `u16`; `u16::MAX` is a sentinel looked up in
    /// `overflow`, which is sorted by `sample_index`.
    Variable { compact: Vec<u16>, overflow: Vec<(u32, u32)> },
}

impl SampleSizes {
    fn get(&self, idx: u32) -> u32 {
        match self {
            Self::Uniform { size } => *size,
            Self::Variable { compact, overflow } => {
                let v = compact[idx as usize];
                if v < u16::MAX {
                    u32::from(v)
                } else {
                    let pos = overflow.binary_search_by_key(&idx, |&(i, _)| i).expect("overflow sentinel present");
                    overflow[pos].1
                }
            }
        }
    }

    fn sum_range(&self, start: u32, end: u32) -> u64 {
        match self {
            Self::Uniform { size } => u64::from(end - start) * u64::from(*size),
            Self::Variable { .. } => {
                let mut total = 0u64;
                for i in start..end {
                    total += u64::from(self.get(i));
                }
                total
            }
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::Uniform { .. } => 0,
            Self::Variable { compact, overflow } => {
                compact.capacity() * std::mem::size_of::<u16>()
                    + overflow.capacity() * std::mem::size_of::<(u32, u32)>()
            }
        }
    }
}

impl Mp4AudioIndex {
    /// Parses a complete `moov` box (including its 8- or 16-byte header,
    /// supporting `size == 0` and 64-bit `largesize`).
    pub fn parse_moov(moov_box: &[u8]) -> Result<Self, Mp4IndexError> {
        if moov_box.len() > MAX_MOOV_BYTES {
            return Err(Mp4IndexError::Malformed("moov exceeds 64 MiB limit"));
        }
        let mut budget = AtomBudget::new();
        let atom = budget.read_atom(moov_box, 0)?;
        if &atom.kind != b"moov" {
            return Err(Mp4IndexError::Malformed("expected moov box"));
        }
        Self::parse_moov_body_with_budget(atom.body(moov_box), &mut budget)
    }

    /// Parses the body bytes inside a `moov` box (capped at [`MAX_MOOV_BYTES`]).
    pub fn parse_moov_body(moov_body: &[u8]) -> Result<Self, Mp4IndexError> {
        if moov_body.len() > MAX_MOOV_BYTES {
            return Err(Mp4IndexError::Malformed("moov exceeds 64 MiB limit"));
        }
        let mut budget = AtomBudget::new();
        Self::parse_moov_body_with_budget(moov_body, &mut budget)
    }

    fn parse_moov_body_with_budget(moov_body: &[u8], budget: &mut AtomBudget) -> Result<Self, Mp4IndexError> {
        let mut mvhd_timescale: Option<u32> = None;
        let mut traks: Vec<&[u8]> = Vec::new();
        let mut udta_boxes: Vec<&[u8]> = Vec::new();
        let mut meta_boxes: Vec<&[u8]> = Vec::new();

        // First scan direct children of `moov` so `mvex` is detected before
        // inspecting any track's (typically empty) sample tables.
        let mut at = 0usize;
        while at < moov_body.len() {
            if moov_body.len() - at < 8 {
                return Err(Mp4IndexError::Malformed("truncated atom in moov"));
            }
            let atom = budget.read_atom(moov_body, at)?;
            at = atom.end;
            match &atom.kind {
                b"mvex" => return Err(Mp4IndexError::Unsupported(UnsupportedReason::Fragmented)),
                b"mvhd" => mvhd_timescale = Some(parse_mvhd_timescale(atom.body(moov_body))?),
                b"trak" => traks.push(atom.body(moov_body)),
                b"udta" => udta_boxes.push(atom.body(moov_body)),
                b"meta" => meta_boxes.push(atom.body(moov_body)),
                _ => {}
            }
        }

        // Identify audio (`soun`) tracks; ignore chapter/text/video tracks.
        let mut audio_trak: Option<RawAudioTrak<'_>> = None;
        for trak_body in traks {
            let parsed = scan_trak(trak_body, budget, 2)?;
            if parsed.handler == *b"soun" {
                if audio_trak.is_some() {
                    return Err(Mp4IndexError::Unsupported(UnsupportedReason::AudioTrackCount));
                }
                audio_trak = Some(parsed);
            }
        }
        let trak = audio_trak.ok_or(Mp4IndexError::Unsupported(UnsupportedReason::AudioTrackCount))?;

        if trak.has_senc {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::Encrypted));
        }

        let mdhd_body = trak.mdhd.ok_or(Mp4IndexError::Malformed("missing or zero mdhd timescale"))?;
        let timescale = match parse_mdhd_timescale(mdhd_body)? {
            0 => return Err(Mp4IndexError::Malformed("missing or zero mdhd timescale")),
            ts => ts,
        };
        let stsd_body = trak.stsd.ok_or(Mp4IndexError::Malformed("missing stsd"))?;
        let stsd = parse_stsd(stsd_body, budget, 5)?;

        if trak.has_stz2 {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::SampleTable));
        }
        if let Some(ctts_body) = trak.ctts
            && has_nonzero_ctts(ctts_body)?
        {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::SampleTable));
        }

        let stsz_body = trak.stsz.ok_or(Mp4IndexError::Malformed("missing stsz"))?;
        let (sizes, sample_count, max_sample_size) = parse_stsz(stsz_body)?;

        if let Some(stss_body) = trak.stss
            && has_non_sync_stss(stss_body, sample_count)?
        {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::SampleTable));
        }

        let stts_body = trak.stts.ok_or(Mp4IndexError::Malformed("missing stts"))?;
        let (stts, total_media_ticks) = parse_stts(stts_body, sample_count)?;

        let (chunks, chunk_count) = match (trak.stco, trak.co64) {
            (_, Some(co64_body)) => parse_chunks(co64_body, true)?,
            (Some(stco_body), None) => parse_chunks(stco_body, false)?,
            (None, None) => return Err(Mp4IndexError::Malformed("missing stco/co64")),
        };

        let stsc_body = trak.stsc.ok_or(Mp4IndexError::Malformed("missing stsc"))?;
        let stsc = parse_stsc(stsc_body, chunk_count, sample_count)?;

        // Validate every sample's byte range fits in `u64` now so playback never overflows.
        let max_sample_end_offset = validate_chunk_offsets(&stsc, &chunks, &sizes, sample_count)?;

        let sample_rate = if stsd.sample_rate > 0 { stsd.sample_rate } else { timescale };
        let channels = stsd.channels;
        if sample_rate == 0 || channels == 0 {
            return Err(Mp4IndexError::Malformed("zero sample rate or channel count"));
        }

        // Parse optional `iTunSMPB` gapless tag from `moov/udta/meta/ilst` or `moov/meta/ilst`.
        let itunsmpb = find_itunsmpb(&udta_boxes, &meta_boxes, budget)?;

        // Parse optional `elst` (1–2 simple entries; reject complex edits).
        let elst = match trak.elst {
            Some(elst_body) => {
                parse_elst(elst_body, mvhd_timescale, timescale, sample_rate, &stts, sample_count, total_media_ticks)?
            }
            None => ElstInfo::default(),
        };

        // Prefer exact PCM sample counts from `iTunSMPB` when present so we never double-trim.
        let (encoder_delay, encoder_padding) = match itunsmpb {
            Some((delay, padding)) => (delay, padding),
            None => (elst.encoder_delay, elst.encoder_padding),
        };

        let media_duration_us = ticks_to_us(total_media_ticks, timescale);
        let duration_us =
            elst.pts_offset_us.checked_add(media_duration_us).ok_or(Mp4IndexError::Malformed("duration overflow"))?;

        let info = AudioTrackInfo {
            codec: stsd.codec,
            sample_rate,
            timescale,
            channels,
            bits_per_sample: stsd.bits_per_sample,
            codec_config: stsd.codec_config,
            encoder_delay,
            encoder_padding,
            duration_us,
            sample_count,
            max_sample_size,
            avg_bitrate: stsd.avg_bitrate,
            max_bitrate: stsd.max_bitrate,
        };

        Ok(Self { info, pts_offset_us: elst.pts_offset_us, max_sample_end_offset, stts, stsc, chunks, sizes })
    }

    /// Track metadata, codec configuration, and gapless delay/padding.
    pub fn info(&self) -> &AudioTrackInfo {
        &self.info
    }

    /// Highest `offset + size` across all indexed samples.
    pub fn max_sample_end_offset(&self) -> u64 {
        self.max_sample_end_offset
    }

    /// Number of audio samples in the track.
    pub fn sample_count(&self) -> u32 {
        self.info.sample_count
    }

    /// Track duration in microseconds.
    pub fn duration_us(&self) -> u64 {
        self.info.duration_us
    }

    /// Approximate heap memory used by the compact sample tables, in bytes.
    pub fn sample_table_bytes(&self) -> usize {
        self.stts.capacity() * std::mem::size_of::<SttsRun>()
            + self.stsc.capacity() * std::mem::size_of::<StscRun>()
            + self.chunks.heap_bytes()
            + self.sizes.heap_bytes()
    }

    /// Random access to sample `index`, or `None` if out of range.
    pub fn sample_at(&self, index: u32) -> Option<SampleEntry> {
        if index >= self.info.sample_count {
            return None;
        }
        let cursor = self.cursor_at(index)?;
        Some(SampleEntry {
            offset: cursor.byte_offset,
            size: self.sizes.get(index),
            pts_us: self.dts_to_pts_us(cursor.dts_ticks),
        })
    }

    /// Finds the sample at or immediately before `time_us`.
    ///
    /// If `time_us` is before the first sample (for example inside a leading
    /// `elst` empty edit), returns sample `0`. If multiple samples share the
    /// exact same presentation timestamp, returns the first of them.
    pub fn seek(&self, time_us: u64) -> SeekTarget {
        let (target, _) = self.seek_cursor(time_us);
        target
    }

    /// Finds the sample at or immediately before `time_us` and returns a
    /// [`SampleCursor`] positioned at that sample for O(count) streaming.
    pub fn seek_cursor(&self, time_us: u64) -> (SeekTarget, SampleCursor) {
        let idx = self.find_sample_index_for_time(time_us);
        let cursor = self.cursor_at(idx).expect("seek sample index in range");
        let sample = SampleEntry {
            offset: cursor.byte_offset,
            size: self.sizes.get(idx),
            pts_us: self.dts_to_pts_us(cursor.dts_ticks),
        };
        (SeekTarget { sample_index: idx, sample }, cursor)
    }

    /// Creates a [`SampleCursor`] positioned at `sample_index`.
    ///
    /// Passing `sample_index == sample_count()` returns an exhausted cursor
    /// (so [`Self::next_batch`] yields `0`). Returns `None` if
    /// `sample_index > sample_count()`.
    pub fn cursor_at(&self, sample_index: u32) -> Option<SampleCursor> {
        if sample_index > self.info.sample_count {
            return None;
        }
        if sample_index == self.info.sample_count {
            return Some(SampleCursor {
                sample_index,
                stts_run: self.stts.len(),
                stsc_run: self.stsc.len(),
                chunk_idx: 0,
                sample_in_chunk: 0,
                byte_offset: 0,
                dts_ticks: 0,
            });
        }

        // Locate `stts` run containing `sample_index`.
        let stts_run = self.stts.partition_point(|r| r.start_sample <= sample_index) - 1;
        let tr = self.stts[stts_run];
        let dts_ticks = tr.start_ticks + u64::from(sample_index - tr.start_sample) * u64::from(tr.sample_delta);

        // Locate `stsc` run and chunk containing `sample_index`.
        let stsc_run = self.stsc.partition_point(|r| r.first_sample <= sample_index) - 1;
        let sr = self.stsc[stsc_run];
        let rel = sample_index - sr.first_sample;
        let chunk_idx = sr.first_chunk + rel / sr.samples_per_chunk;
        let sample_in_chunk = rel % sr.samples_per_chunk;
        let chunk_first_sample = sample_index - sample_in_chunk;
        let byte_offset = self.chunks.get(chunk_idx) + self.sizes.sum_range(chunk_first_sample, sample_index);

        Some(SampleCursor { sample_index, stts_run, stsc_run, chunk_idx, sample_in_chunk, byte_offset, dts_ticks })
    }

    /// Appends up to `max_count` samples starting from `cursor` into `out` in
    /// O(count) time, advancing `cursor`. Returns the number of samples added.
    pub fn next_batch(&self, cursor: &mut SampleCursor, max_count: usize, out: &mut Vec<SampleEntry>) -> usize {
        let remaining = (self.info.sample_count - cursor.sample_index) as usize;
        let count = remaining.min(max_count);
        if count == 0 {
            return 0;
        }
        out.reserve(count);

        for _ in 0..count {
            let idx = cursor.sample_index;
            let size = self.sizes.get(idx);
            let pts_us = self.dts_to_pts_us(cursor.dts_ticks);
            out.push(SampleEntry { offset: cursor.byte_offset, size, pts_us });

            let next_idx = idx + 1;
            cursor.sample_index = next_idx;
            if next_idx == self.info.sample_count {
                break;
            }

            // Advance timestamp.
            let delta = self.stts[cursor.stts_run].sample_delta;
            cursor.dts_ticks += u64::from(delta);
            if let Some(next_tr) = self.stts.get(cursor.stts_run + 1)
                && next_idx >= next_tr.start_sample
            {
                cursor.stts_run += 1;
                cursor.dts_ticks = next_tr.start_ticks;
            }

            // Advance chunk / byte offset.
            let spc = self.stsc[cursor.stsc_run].samples_per_chunk;
            cursor.sample_in_chunk += 1;
            if cursor.sample_in_chunk < spc {
                cursor.byte_offset += u64::from(size);
            } else {
                cursor.sample_in_chunk = 0;
                if let Some(next_sr) = self.stsc.get(cursor.stsc_run + 1)
                    && next_idx >= next_sr.first_sample
                {
                    cursor.stsc_run += 1;
                    cursor.chunk_idx = next_sr.first_chunk;
                } else {
                    cursor.chunk_idx += 1;
                }
                cursor.byte_offset = self.chunks.get(cursor.chunk_idx);
            }
        }
        count
    }

    /// Convenience batch query starting at `start_index`. For repeated
    /// sequential batches on large single-chunk files, prefer [`Self::cursor_at`]
    /// + [`Self::next_batch`].
    pub fn samples(&self, start_index: u32, max_count: usize) -> Vec<SampleEntry> {
        let Some(mut cursor) = self.cursor_at(start_index) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        self.next_batch(&mut cursor, max_count, &mut out);
        out
    }

    fn dts_to_pts_us(&self, dts_ticks: u64) -> u64 {
        self.pts_offset_us.saturating_add(ticks_to_us(dts_ticks, self.info.timescale))
    }

    fn find_sample_index_for_time(&self, time_us: u64) -> u32 {
        if time_us <= self.pts_offset_us {
            return 0;
        }
        let rel_us = time_us - self.pts_offset_us;
        let ts = self.info.timescale;

        // Largest media tick `T` with `floor(T * 1_000_000 / ts) <= rel_us`:
        // `T = ((rel_us + 1) * ts - 1) / 1_000_000`.
        let max_tick = max_tick_for_us(rel_us, ts);
        let idx = self.last_sample_at_or_before_tick(max_tick);

        // If several samples map to the exact same `pts_us` (e.g. `delta == 0`
        // or sub-microsecond ticks), land on the earliest sample of that timestamp.
        let found_dts = self.dts_at(idx);
        let found_us = ticks_to_us(found_dts, ts);
        let min_tick = min_tick_for_us(found_us, ts);
        self.first_sample_at_or_after_tick(min_tick).min(idx)
    }

    fn dts_at(&self, sample_index: u32) -> u64 {
        let r = self.stts.partition_point(|run| run.start_sample <= sample_index) - 1;
        let tr = self.stts[r];
        tr.start_ticks + u64::from(sample_index - tr.start_sample) * u64::from(tr.sample_delta)
    }

    fn last_sample_at_or_before_tick(&self, target_tick: u64) -> u32 {
        let run_idx = self.stts.partition_point(|r| r.start_ticks <= target_tick).saturating_sub(1);
        let run = self.stts[run_idx];
        let run_end = self.stts.get(run_idx + 1).map_or(self.info.sample_count, |next| next.start_sample);
        let run_len = run_end - run.start_sample;
        if run.sample_delta == 0 {
            return run_end - 1;
        }
        let offset =
            (target_tick.saturating_sub(run.start_ticks) / u64::from(run.sample_delta)).min(u64::from(run_len - 1));
        run.start_sample + offset as u32
    }

    fn first_sample_at_or_after_tick(&self, target_tick: u64) -> u32 {
        // First run whose end ticks >= target_tick: equivalently, find the last
        // run starting strictly before target_tick (or 0).
        let first_ge = self.stts.partition_point(|r| r.start_ticks < target_tick);
        if first_ge == 0 {
            return 0;
        }
        let prev = self.stts[first_ge - 1];
        let prev_end = self.stts.get(first_ge).map_or(self.info.sample_count, |next| next.start_sample);
        if prev.sample_delta == 0 {
            // All samples in `prev` have `start_ticks < target_tick`.
            return prev_end.min(self.info.sample_count - 1);
        }
        let diff = target_tick - prev.start_ticks;
        let step = diff.div_ceil(u64::from(prev.sample_delta));
        let prev_len = u64::from(prev_end - prev.start_sample);
        if step < prev_len { prev.start_sample + step as u32 } else { prev_end.min(self.info.sample_count - 1) }
    }
}

// ---------------------------------------------------------------------------
// Bounded atom walking
// ---------------------------------------------------------------------------

struct AtomBudget {
    atoms: u32,
}

#[derive(Clone, Copy)]
struct Atom {
    kind: [u8; 4],
    body_start: usize,
    end: usize,
}

impl Atom {
    fn body<'a>(&self, buf: &'a [u8]) -> &'a [u8] {
        &buf[self.body_start..self.end]
    }
}

impl AtomBudget {
    fn new() -> Self {
        Self { atoms: 0 }
    }

    fn read_atom(&mut self, buf: &[u8], at: usize) -> Result<Atom, Mp4IndexError> {
        self.atoms = self.atoms.checked_add(1).ok_or(Mp4IndexError::Malformed("too many atoms"))?;
        if self.atoms > MAX_ATOMS {
            return Err(Mp4IndexError::Malformed("too many atoms"));
        }
        let avail = (buf.len() - at) as u64;
        if avail < 8 {
            return Err(Mp4IndexError::Malformed("truncated atom header"));
        }
        let size32 = read_u32(buf, at);
        let kind: [u8; 4] = buf[at + 4..at + 8].try_into().unwrap();
        let (size, header): (u64, u64) = match size32 {
            0 => (avail, 8),
            1 => {
                if avail < 16 {
                    return Err(Mp4IndexError::Malformed("truncated largesize header"));
                }
                (read_u64(buf, at + 8), 16)
            }
            n => (u64::from(n), 8),
        };
        if size < header || size > avail {
            return Err(Mp4IndexError::Malformed("atom size out of bounds"));
        }
        let body_start = at + header as usize;
        let end = at + size as usize;
        Ok(Atom { kind, body_start, end })
    }
}

// ---------------------------------------------------------------------------
// Movie & track structure
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RawAudioTrak<'a> {
    handler: [u8; 4],
    mdhd: Option<&'a [u8]>,
    elst: Option<&'a [u8]>,
    stsd: Option<&'a [u8]>,
    stts: Option<&'a [u8]>,
    ctts: Option<&'a [u8]>,
    stss: Option<&'a [u8]>,
    stsc: Option<&'a [u8]>,
    stsz: Option<&'a [u8]>,
    has_stz2: bool,
    has_senc: bool,
    stco: Option<&'a [u8]>,
    co64: Option<&'a [u8]>,
}

fn parse_mvhd_timescale(body: &[u8]) -> Result<u32, Mp4IndexError> {
    if body.len() < 4 {
        return Err(Mp4IndexError::Malformed("truncated mvhd"));
    }
    match body[0] {
        0 => {
            if body.len() < 20 {
                return Err(Mp4IndexError::Malformed("truncated mvhd v0"));
            }
            Ok(read_u32(body, 12))
        }
        1 => {
            if body.len() < 32 {
                return Err(Mp4IndexError::Malformed("truncated mvhd v1"));
            }
            Ok(read_u32(body, 20))
        }
        _ => Err(Mp4IndexError::Malformed("unsupported mvhd version")),
    }
}

fn parse_mdhd_timescale(body: &[u8]) -> Result<u32, Mp4IndexError> {
    if body.len() < 4 {
        return Err(Mp4IndexError::Malformed("truncated mdhd"));
    }
    match body[0] {
        0 => {
            if body.len() < 20 {
                return Err(Mp4IndexError::Malformed("truncated mdhd v0"));
            }
            Ok(read_u32(body, 12))
        }
        1 => {
            if body.len() < 32 {
                return Err(Mp4IndexError::Malformed("truncated mdhd v1"));
            }
            Ok(read_u32(body, 20))
        }
        _ => Err(Mp4IndexError::Malformed("unsupported mdhd version")),
    }
}

fn scan_trak<'a>(body: &'a [u8], budget: &mut AtomBudget, depth: u32) -> Result<RawAudioTrak<'a>, Mp4IndexError> {
    let mut trak = RawAudioTrak::default();
    walk_container(body, b"trak", budget, depth, &mut trak)?;
    Ok(trak)
}

fn walk_container<'a>(
    body: &'a [u8],
    parent_kind: &[u8; 4],
    budget: &mut AtomBudget,
    depth: u32,
    trak: &mut RawAudioTrak<'a>,
) -> Result<(), Mp4IndexError> {
    if depth > MAX_DEPTH {
        return Err(Mp4IndexError::Malformed("atom nesting too deep"));
    }
    let mut at = 0usize;
    while at < body.len() {
        if body.len() - at < 8 {
            return Err(Mp4IndexError::Malformed("truncated child atom"));
        }
        let atom = budget.read_atom(body, at)?;
        at = atom.end;
        let child = atom.body(body);
        match (parent_kind, &atom.kind) {
            (b"trak", b"mdia") | (b"trak", b"edts") | (b"mdia", b"minf") | (b"minf", b"stbl") => {
                walk_container(child, &atom.kind, budget, depth + 1, trak)?;
            }
            (b"mdia", b"hdlr") => {
                if child.len() < 12 {
                    return Err(Mp4IndexError::Malformed("truncated hdlr"));
                }
                trak.handler.copy_from_slice(&child[8..12]);
            }
            (b"mdia", b"mdhd") => trak.mdhd = Some(child),
            (b"edts", b"elst") => trak.elst = Some(child),
            (b"stbl", b"stsd") => trak.stsd = Some(child),
            (b"stbl", b"stts") => trak.stts = Some(child),
            (b"stbl", b"ctts") => trak.ctts = Some(child),
            (b"stbl", b"stss") => trak.stss = Some(child),
            (b"stbl", b"stsc") => trak.stsc = Some(child),
            (b"stbl", b"stsz") => trak.stsz = Some(child),
            (b"stbl", b"stz2") => trak.has_stz2 = true,
            (b"stbl", b"senc") => trak.has_senc = true,
            (b"stbl", b"stco") => trak.stco = Some(child),
            (b"stbl", b"co64") => trak.co64 = Some(child),
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// `stsd` & codec configs (v0 / v1 / v2; AAC, Opus, FLAC, ALAC, MP3)
// ---------------------------------------------------------------------------

struct ParsedStsd {
    codec: AudioCodec,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    codec_config: Vec<u8>,
    avg_bitrate: u32,
    max_bitrate: u32,
}

fn parse_stsd(body: &[u8], budget: &mut AtomBudget, depth: u32) -> Result<ParsedStsd, Mp4IndexError> {
    if depth > MAX_DEPTH {
        return Err(Mp4IndexError::Malformed("atom nesting too deep"));
    }
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated stsd"));
    }
    let entry_count = read_u32(body, 4);
    if entry_count == 0 {
        return Err(Mp4IndexError::Malformed("empty stsd"));
    }

    // Read all declared entries (bounded by `MAX_ATOMS`) so encrypted entries
    // are always detected before reporting `SampleTable` on multi-entry `stsd`.
    let mut entries = Vec::new();
    let mut at = 8usize;
    for _ in 0..entry_count {
        if body.len() - at < 8 {
            return Err(Mp4IndexError::Malformed("truncated stsd entry"));
        }
        let atom = budget.read_atom(body, at)?;
        at = atom.end;
        if is_encrypted_entry(&atom.kind) {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::Encrypted));
        }
        entries.push(atom);
    }

    if entry_count > 1 {
        return Err(Mp4IndexError::Unsupported(UnsupportedReason::SampleTable));
    }

    let entry = entries[0];
    let ebody = entry.body(body);
    let (mut sample_rate, mut channels, mut bits_per_sample, children_offset) = parse_sound_entry_header(ebody)?;
    let children = &ebody[children_offset..];

    // Scan child atoms (and one level of QuickTime `wave` wrapper) for
    // protection boxes and codec configuration boxes.
    let mut esds: Option<&[u8]> = None;
    let mut dops: Option<&[u8]> = None;
    let mut dfla: Option<&[u8]> = None;
    let mut alac: Option<&[u8]> = None;
    scan_sample_entry_children(children, budget, depth + 1, &mut esds, &mut dops, &mut dfla, &mut alac)?;

    let mut avg_bitrate = 0u32;
    let mut max_bitrate = 0u32;

    let (codec, codec_config) = match &entry.kind {
        b"mp4a" => {
            let esds_body = esds.ok_or(Mp4IndexError::Malformed("mp4a missing esds"))?;
            let parsed = parse_esds(esds_body)?;
            avg_bitrate = parsed.avg_bitrate;
            max_bitrate = parsed.max_bitrate;
            if let Some(sr) = parsed.sample_rate {
                sample_rate = sr;
            }
            if let Some(ch) = parsed.channels {
                channels = ch;
            }
            (parsed.codec, parsed.config)
        }
        b".mp3" => (AudioCodec::Mp3, Vec::new()),
        b"Opus" => {
            let dops_body = dops.ok_or(Mp4IndexError::Malformed("Opus missing dOps"))?;
            let (op_channels, config) = parse_dops(dops_body)?;
            sample_rate = 48_000;
            channels = op_channels;
            (AudioCodec::Opus, config)
        }
        b"fLaC" => {
            let dfla_body = dfla.ok_or(Mp4IndexError::Malformed("fLaC missing dfLa"))?;
            let parsed = parse_dfla(dfla_body)?;
            sample_rate = parsed.sample_rate;
            channels = parsed.channels;
            bits_per_sample = parsed.bits_per_sample;
            (AudioCodec::Flac, parsed.config)
        }
        b"alac" => {
            let alac_body = alac.ok_or(Mp4IndexError::Malformed("alac missing alac cookie"))?;
            let parsed = parse_alac_cookie(alac_body)?;
            if parsed.sample_rate > 0 {
                sample_rate = parsed.sample_rate;
            }
            if parsed.channels > 0 {
                channels = parsed.channels;
            }
            if parsed.bits_per_sample > 0 {
                bits_per_sample = parsed.bits_per_sample;
            }
            avg_bitrate = parsed.avg_bitrate;
            (AudioCodec::Alac, parsed.config)
        }
        _ => return Err(Mp4IndexError::Unsupported(UnsupportedReason::Codec)),
    };

    Ok(ParsedStsd { codec, sample_rate, channels, bits_per_sample, codec_config, avg_bitrate, max_bitrate })
}

fn is_encrypted_entry(kind: &[u8; 4]) -> bool {
    matches!(kind, b"enca" | b"aavd" | b"drms" | b"drmi")
}

/// Parses QuickTime/ISO `AudioSampleEntry` v0, v1, or v2 fixed fields.
/// Returns `(sample_rate, channels, bits_per_sample, children_offset)`.
fn parse_sound_entry_header(body: &[u8]) -> Result<(u32, u16, u16, usize), Mp4IndexError> {
    if body.len() < 28 {
        return Err(Mp4IndexError::Malformed("truncated audio sample entry"));
    }
    let version = read_u16(body, 8);
    match version {
        0 => {
            let channels = read_u16(body, 16);
            let bits = read_u16(body, 18);
            let rate = read_u32(body, 24) >> 16;
            Ok((rate, channels, bits, 28))
        }
        1 => {
            if body.len() < 44 {
                return Err(Mp4IndexError::Malformed("truncated audio sample entry v1"));
            }
            let channels = read_u16(body, 16);
            let bits = read_u16(body, 18);
            let rate = read_u32(body, 24) >> 16;
            Ok((rate, channels, bits, 44))
        }
        2 => {
            if body.len() < 64 {
                return Err(Mp4IndexError::Malformed("truncated audio sample entry v2"));
            }
            let struct_size = read_u32(body, 28);
            let children_offset = if struct_size >= 72 {
                let off = (struct_size - 8) as usize;
                if off > body.len() {
                    return Err(Mp4IndexError::Malformed("stsd v2 struct size out of bounds"));
                }
                off
            } else {
                64
            };
            let rate_f64 = f64::from_be_bytes(body[32..40].try_into().unwrap());
            if !rate_f64.is_finite() || rate_f64 < 1.0 || rate_f64 > f64::from(u32::MAX) {
                return Err(Mp4IndexError::Malformed("invalid stsd v2 sample rate"));
            }
            let rate = rate_f64.round() as u32;
            let channels_u32 = read_u32(body, 40);
            let channels =
                u16::try_from(channels_u32).map_err(|_| Mp4IndexError::Malformed("invalid stsd v2 channels"))?;
            let bits_u32 = read_u32(body, 48);
            let bits = u16::try_from(bits_u32).unwrap_or(0);
            Ok((rate, channels, bits, children_offset))
        }
        _ => Err(Mp4IndexError::Unsupported(UnsupportedReason::SampleTable)),
    }
}

fn scan_sample_entry_children<'a>(
    children: &'a [u8],
    budget: &mut AtomBudget,
    depth: u32,
    esds: &mut Option<&'a [u8]>,
    dops: &mut Option<&'a [u8]>,
    dfla: &mut Option<&'a [u8]>,
    alac: &mut Option<&'a [u8]>,
) -> Result<(), Mp4IndexError> {
    if depth > MAX_DEPTH {
        return Err(Mp4IndexError::Malformed("atom nesting too deep"));
    }
    let mut at = 0usize;
    while children.len() - at >= 8 {
        // QuickTime writers sometimes append trailing NUL padding after the
        // last child atom in a sound sample entry.
        if children[at..at + 8] == [0; 8] {
            break;
        }
        let atom = budget.read_atom(children, at)?;
        at = atom.end;
        let body = atom.body(children);
        match &atom.kind {
            b"sinf" | b"adrm" => return Err(Mp4IndexError::Unsupported(UnsupportedReason::Encrypted)),
            b"wave" => scan_sample_entry_children(body, budget, depth + 1, esds, dops, dfla, alac)?,
            b"esds" => *esds = Some(body),
            b"dOps" => *dops = Some(body),
            b"dfLa" => *dfla = Some(body),
            b"alac" => *alac = Some(body),
            _ => {}
        }
    }
    Ok(())
}

struct ParsedEsds {
    codec: AudioCodec,
    config: Vec<u8>,
    sample_rate: Option<u32>,
    channels: Option<u16>,
    avg_bitrate: u32,
    max_bitrate: u32,
}

fn parse_esds(body: &[u8]) -> Result<ParsedEsds, Mp4IndexError> {
    if body.len() < 4 {
        return Err(Mp4IndexError::Malformed("truncated esds"));
    }
    let mut cur = &body[4..];
    // Locate DecoderConfigDescriptor (tag 0x04), either directly or inside ES_Descriptor (tag 0x03).
    let dcd = loop {
        if cur.is_empty() {
            return Err(Mp4IndexError::Malformed("esds missing DecoderConfigDescriptor"));
        }
        let tag = cur[0];
        let (len, rest) = read_descriptor_len(&cur[1..])?;
        if len > rest.len() {
            return Err(Mp4IndexError::Malformed("esds descriptor out of bounds"));
        }
        let payload = &rest[..len];
        cur = &rest[len..];
        match tag {
            0x03 => {
                // ES_Descriptor: ES_ID (2) + flags (1) + optional fields.
                if payload.len() < 3 {
                    return Err(Mp4IndexError::Malformed("truncated ES_Descriptor"));
                }
                let flags = payload[2];
                let mut pos = 3usize;
                if flags & 0x80 != 0 {
                    pos = pos.checked_add(2).ok_or(Mp4IndexError::Malformed("ES_Descriptor overflow"))?;
                }
                if flags & 0x40 != 0 {
                    if pos >= payload.len() {
                        return Err(Mp4IndexError::Malformed("truncated ES_Descriptor URL"));
                    }
                    let url_len = usize::from(payload[pos]);
                    pos = pos.checked_add(1 + url_len).ok_or(Mp4IndexError::Malformed("ES_Descriptor URL overflow"))?;
                }
                if flags & 0x20 != 0 {
                    pos = pos.checked_add(2).ok_or(Mp4IndexError::Malformed("ES_Descriptor OCR overflow"))?;
                }
                if pos > payload.len() {
                    return Err(Mp4IndexError::Malformed("truncated ES_Descriptor header"));
                }
                cur = &payload[pos..];
            }
            0x04 => break payload,
            _ => {}
        }
    };

    if dcd.len() < 13 {
        return Err(Mp4IndexError::Malformed("truncated DecoderConfigDescriptor"));
    }
    let oti = dcd[0];
    let max_bitrate = read_u32(dcd, 5);
    let avg_bitrate = read_u32(dcd, 9);

    match oti {
        // MPEG-4 Audio (AAC) or MPEG-2 AAC (Main / LC / SSR).
        0x40 | 0x66 | 0x67 | 0x68 => {
            let mut sub = &dcd[13..];
            let mut dsi: Option<&[u8]> = None;
            while !sub.is_empty() {
                let tag = sub[0];
                let (len, rest) = read_descriptor_len(&sub[1..])?;
                if len > rest.len() {
                    return Err(Mp4IndexError::Malformed("esds sub-descriptor out of bounds"));
                }
                if tag == 0x05 {
                    dsi = Some(&rest[..len]);
                    break;
                }
                sub = &rest[len..];
            }
            let asc = dsi.ok_or(Mp4IndexError::Malformed("AAC esds missing AudioSpecificConfig"))?;
            if asc.is_empty() || asc.len() > MAX_CODEC_CONFIG_BYTES {
                return Err(Mp4IndexError::Malformed("invalid AudioSpecificConfig size"));
            }
            let (sample_rate, channels) = parse_aac_asc(asc);
            Ok(ParsedEsds {
                codec: AudioCodec::Aac,
                config: asc.to_vec(),
                sample_rate,
                channels,
                avg_bitrate,
                max_bitrate,
            })
        }
        // MPEG-1 Audio (MP3/MP2/MP1) or MPEG-2 Audio (MP3).
        0x6B | 0x69 => Ok(ParsedEsds {
            codec: AudioCodec::Mp3,
            config: Vec::new(),
            sample_rate: None,
            channels: None,
            avg_bitrate,
            max_bitrate,
        }),
        _ => Err(Mp4IndexError::Unsupported(UnsupportedReason::Codec)),
    }
}

/// Reads an ISO 14496-1 expandable 1-to-4-byte descriptor length.
fn read_descriptor_len(bytes: &[u8]) -> Result<(usize, &[u8]), Mp4IndexError> {
    let mut len = 0usize;
    for (i, &b) in bytes.iter().take(4).enumerate() {
        len = (len << 7) | usize::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Ok((len, &bytes[i + 1..]));
        }
    }
    Err(Mp4IndexError::Malformed("invalid esds descriptor length"))
}

/// Best-effort sample rate & channel count from `AudioSpecificConfig`
/// (including explicit hierarchical HE-AAC v1/v2 SBR/PS extension rates).
fn parse_aac_asc(asc: &[u8]) -> (Option<u32>, Option<u16>) {
    fn read_aot(bits: &mut BitReader<'_>) -> Option<u32> {
        let aot = bits.read(5)?;
        if aot == 31 { Some(32 + bits.read(6)?) } else { Some(aot) }
    }
    fn read_freq(bits: &mut BitReader<'_>) -> Option<u32> {
        const FREQS: [u32; 13] =
            [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
        let idx = bits.read(4)?;
        if idx == 15 { bits.read(24).filter(|&r| r > 0) } else { FREQS.get(idx as usize).copied() }
    }
    fn map_channels(c: u32) -> Option<u16> {
        match c {
            1..=6 => Some(c as u16),
            7 | 12 | 14 => Some(8),
            11 => Some(7),
            _ => None,
        }
    }

    let mut bits = BitReader::new(asc);
    let Some(aot) = read_aot(&mut bits) else { return (None, None) };
    let mut sample_rate = read_freq(&mut bits);
    let mut channels = bits.read(4).and_then(map_channels);
    if aot == 5 || aot == 29 {
        if let Some(ext_rate) = read_freq(&mut bits) {
            sample_rate = Some(ext_rate);
        }
        if read_aot(&mut bits) == Some(22) {
            channels = bits.read(4).and_then(map_channels);
        }
    }
    (sample_rate, channels)
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }

    fn read(&mut self, count: usize) -> Option<u32> {
        if self.bit_pos.checked_add(count)? > self.bytes.len() * 8 {
            return None;
        }
        let mut out = 0u32;
        for _ in 0..count {
            let byte = self.bytes[self.bit_pos / 8];
            let shift = 7 - (self.bit_pos % 8);
            out = (out << 1) | u32::from((byte >> shift) & 1);
            self.bit_pos += 1;
        }
        Some(out)
    }
}

fn parse_dops(body: &[u8]) -> Result<(u16, Vec<u8>), Mp4IndexError> {
    if body.len() < 11 || body.len() > MAX_CODEC_CONFIG_BYTES {
        return Err(Mp4IndexError::Malformed("invalid dOps size"));
    }
    if body[0] != 0 {
        return Err(Mp4IndexError::Malformed("unsupported dOps version"));
    }
    let channels = body[1];
    if channels == 0 {
        return Err(Mp4IndexError::Malformed("zero Opus channels"));
    }
    let mapping_family = body[10];
    if mapping_family != 0 {
        let expected = 13 + usize::from(channels);
        if body.len() < expected {
            return Err(Mp4IndexError::Malformed("truncated dOps channel mapping"));
        }
        let stream_count = body[11];
        let coupled_count = body[12];
        if stream_count == 0 || coupled_count > stream_count {
            return Err(Mp4IndexError::Malformed("invalid dOps stream counts"));
        }
    }
    Ok((u16::from(channels), body.to_vec()))
}

struct ParsedDfla {
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    config: Vec<u8>,
}

fn parse_dfla(body: &[u8]) -> Result<ParsedDfla, Mp4IndexError> {
    // 4-byte FullBox header + 4-byte STREAMINFO header + 34-byte STREAMINFO body.
    if body.len() < 42 || body.len() - 4 > MAX_CODEC_CONFIG_BYTES {
        return Err(Mp4IndexError::Malformed("invalid dfLa size"));
    }
    if body[0] != 0 || body[1..4] != [0, 0, 0] {
        return Err(Mp4IndexError::Malformed("unsupported dfLa version/flags"));
    }
    let blocks = &body[4..];
    let first_type = blocks[0] & 0x7F;
    let first_len = (usize::from(blocks[1]) << 16) | (usize::from(blocks[2]) << 8) | usize::from(blocks[3]);
    if first_type != 0 || first_len != 34 {
        return Err(Mp4IndexError::Malformed("dfLa first block is not 34-byte STREAMINFO"));
    }

    // Validate all metadata block lengths stay within `dfLa`.
    let mut pos = 0usize;
    loop {
        if blocks.len() - pos < 4 {
            return Err(Mp4IndexError::Malformed("truncated dfLa metadata block header"));
        }
        let is_last = blocks[pos] & 0x80 != 0;
        let len =
            (usize::from(blocks[pos + 1]) << 16) | (usize::from(blocks[pos + 2]) << 8) | usize::from(blocks[pos + 3]);
        pos += 4;
        if len > blocks.len() - pos {
            return Err(Mp4IndexError::Malformed("dfLa metadata block out of bounds"));
        }
        pos += len;
        if is_last || pos == blocks.len() {
            break;
        }
    }

    let si = &blocks[4..38];
    let packed = read_u64(si, 10);
    let sample_rate = ((packed >> 44) & 0xF_FFFF) as u32;
    let channels = (((packed >> 41) & 0x7) + 1) as u16;
    let bits_per_sample = (((packed >> 36) & 0x1F) + 1) as u16;
    if sample_rate == 0 {
        return Err(Mp4IndexError::Malformed("zero FLAC sample rate"));
    }

    Ok(ParsedDfla { sample_rate, channels, bits_per_sample, config: blocks.to_vec() })
}

struct ParsedAlac {
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    avg_bitrate: u32,
    config: Vec<u8>,
}

fn parse_alac_cookie(body: &[u8]) -> Result<ParsedAlac, Mp4IndexError> {
    if body.len() < 28 || body.len() - 4 > MAX_CODEC_CONFIG_BYTES {
        return Err(Mp4IndexError::Malformed("invalid alac cookie size"));
    }
    if body[0] != 0 || body[1..4] != [0, 0, 0] {
        return Err(Mp4IndexError::Malformed("unsupported alac cookie version/flags"));
    }
    let cookie = &body[4..];
    let bits_per_sample = u16::from(cookie[5]);
    let channels = u16::from(cookie[9]);
    let avg_bitrate = read_u32(cookie, 16);
    let sample_rate = read_u32(cookie, 20);
    Ok(ParsedAlac { sample_rate, channels, bits_per_sample, avg_bitrate, config: cookie.to_vec() })
}

// ---------------------------------------------------------------------------
// Sample tables: `stsz`, `stts`, `ctts`, `stco`/`co64`, `stsc`
// ---------------------------------------------------------------------------

fn parse_stsz(body: &[u8]) -> Result<(SampleSizes, u32, u32), Mp4IndexError> {
    if body.len() < 12 {
        return Err(Mp4IndexError::Malformed("truncated stsz"));
    }
    let uniform_size = read_u32(body, 4);
    let sample_count = read_u32(body, 8);
    if sample_count == 0 {
        return Err(Mp4IndexError::Malformed("empty stsz"));
    }
    if sample_count as usize > MAX_SAMPLES {
        return Err(Mp4IndexError::Malformed("sample count exceeds limit"));
    }
    if uniform_size > 0 {
        return Ok((SampleSizes::Uniform { size: uniform_size }, sample_count, uniform_size));
    }

    let needed = u64::from(sample_count).checked_mul(4).ok_or(Mp4IndexError::Malformed("stsz byte length overflow"))?;
    if needed > (body.len() - 12) as u64 {
        return Err(Mp4IndexError::Malformed("stsz entry count out of bounds"));
    }

    let mut compact = Vec::with_capacity(sample_count as usize);
    let mut overflow = Vec::new();
    let mut max_size = 0u32;
    let table = &body[12..12 + needed as usize];
    for (i, chunk) in table.as_chunks::<4>().0.iter().enumerate() {
        let size = u32::from_be_bytes(*chunk);
        if size > max_size {
            max_size = size;
        }
        if size < u32::from(u16::MAX) {
            compact.push(size as u16);
        } else {
            compact.push(u16::MAX);
            overflow.push((i as u32, size));
        }
    }
    Ok((SampleSizes::Variable { compact, overflow }, sample_count, max_size))
}

fn parse_stts(body: &[u8], sample_count: u32) -> Result<(Vec<SttsRun>, u64), Mp4IndexError> {
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated stts"));
    }
    let entry_count = read_u32(body, 4);
    let needed = u64::from(entry_count).checked_mul(8).ok_or(Mp4IndexError::Malformed("stts byte length overflow"))?;
    if needed > (body.len() - 8) as u64 {
        return Err(Mp4IndexError::Malformed("stts entry count out of bounds"));
    }

    let mut runs = Vec::new();
    let mut cur_sample = 0u64;
    let mut cur_ticks = 0u64;
    let table = &body[8..8 + needed as usize];

    for chunk in table.as_chunks::<8>().0 {
        let count = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let delta = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if count == 0 {
            continue;
        }
        let remaining = u64::from(sample_count).saturating_sub(cur_sample);
        if remaining == 0 {
            // Validate remaining stts counts don't overflow, then stop.
            let _ = cur_sample
                .checked_add(u64::from(count))
                .filter(|&s| s <= MAX_SAMPLES as u64)
                .ok_or(Mp4IndexError::Malformed("stts sample count exceeds limit"))?;
            break;
        }
        let used = u64::from(count).min(remaining);
        runs.push(SttsRun { start_sample: cur_sample as u32, sample_delta: delta, start_ticks: cur_ticks });
        let delta_ticks =
            used.checked_mul(u64::from(delta)).ok_or(Mp4IndexError::Malformed("stts duration overflow"))?;
        cur_ticks = cur_ticks.checked_add(delta_ticks).ok_or(Mp4IndexError::Malformed("stts timestamp overflow"))?;
        cur_sample = cur_sample.checked_add(used).ok_or(Mp4IndexError::Malformed("stts sample count overflow"))?;
    }

    if cur_sample < u64::from(sample_count) || runs.is_empty() {
        return Err(Mp4IndexError::Malformed("stts covers fewer samples than stsz"));
    }
    runs.shrink_to_fit();
    Ok((runs, cur_ticks))
}

fn has_nonzero_ctts(body: &[u8]) -> Result<bool, Mp4IndexError> {
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated ctts"));
    }
    let entry_count = read_u32(body, 4);
    let needed = u64::from(entry_count).checked_mul(8).ok_or(Mp4IndexError::Malformed("ctts byte length overflow"))?;
    if needed > (body.len() - 8) as u64 {
        return Err(Mp4IndexError::Malformed("ctts entry count out of bounds"));
    }
    for chunk in body[8..8 + needed as usize].as_chunks::<8>().0 {
        let count = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let offset = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if count > 0 && offset != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn has_non_sync_stss(body: &[u8], sample_count: u32) -> Result<bool, Mp4IndexError> {
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated stss"));
    }
    let entry_count = read_u32(body, 4);
    let needed = u64::from(entry_count).checked_mul(4).ok_or(Mp4IndexError::Malformed("stss byte length overflow"))?;
    if needed > (body.len() - 8) as u64 {
        return Err(Mp4IndexError::Malformed("stss entry count out of bounds"));
    }
    if entry_count < sample_count {
        return Ok(true);
    }
    for (i, chunk) in body[8..8 + needed as usize].as_chunks::<4>().0.iter().take(sample_count as usize).enumerate() {
        if u32::from_be_bytes(*chunk) != (i as u32) + 1 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_chunks(body: &[u8], wide: bool) -> Result<(ChunkOffsets, u32), Mp4IndexError> {
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated stco/co64"));
    }
    let entry_count = read_u32(body, 4);
    if entry_count == 0 {
        return Err(Mp4IndexError::Malformed("empty stco/co64"));
    }
    if entry_count as usize > MAX_SAMPLES {
        return Err(Mp4IndexError::Malformed("chunk count exceeds limit"));
    }
    let width = if wide { 8u64 } else { 4u64 };
    let needed =
        u64::from(entry_count).checked_mul(width).ok_or(Mp4IndexError::Malformed("stco/co64 byte length overflow"))?;
    if needed > (body.len() - 8) as u64 {
        return Err(Mp4IndexError::Malformed("stco/co64 entry count out of bounds"));
    }
    let table = &body[8..8 + needed as usize];
    if wide {
        let mut offsets = Vec::with_capacity(entry_count as usize);
        for chunk in table.as_chunks::<8>().0 {
            offsets.push(u64::from_be_bytes(*chunk));
        }
        Ok((ChunkOffsets::U64(offsets), entry_count))
    } else {
        let mut offsets = Vec::with_capacity(entry_count as usize);
        for chunk in table.as_chunks::<4>().0 {
            offsets.push(u32::from_be_bytes(*chunk));
        }
        Ok((ChunkOffsets::U32(offsets), entry_count))
    }
}

fn parse_stsc(body: &[u8], chunk_count: u32, sample_count: u32) -> Result<Vec<StscRun>, Mp4IndexError> {
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated stsc"));
    }
    let entry_count = read_u32(body, 4);
    if entry_count == 0 {
        return Err(Mp4IndexError::Malformed("empty stsc"));
    }
    if entry_count as usize > MAX_SAMPLES {
        return Err(Mp4IndexError::Malformed("stsc entry count exceeds limit"));
    }
    let needed = u64::from(entry_count).checked_mul(12).ok_or(Mp4IndexError::Malformed("stsc byte length overflow"))?;
    if needed > (body.len() - 8) as u64 {
        return Err(Mp4IndexError::Malformed("stsc entry count out of bounds"));
    }

    let table = &body[8..8 + needed as usize];
    let entries = table.as_chunks::<12>().0;

    let mut raw: Vec<(u32, u32)> = Vec::with_capacity(entries.len());
    let mut prev_first = 0u32;
    for chunk in entries {
        let first_chunk = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let samples_per_chunk = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let sample_desc_idx = u32::from_be_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
        if first_chunk == 0 || first_chunk <= prev_first {
            return Err(Mp4IndexError::Malformed("non-monotonic stsc first_chunk"));
        }
        if sample_desc_idx != 1 && sample_desc_idx != 0 {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::SampleTable));
        }
        prev_first = first_chunk;
        if first_chunk <= chunk_count {
            raw.push((first_chunk - 1, samples_per_chunk));
        }
    }
    if raw.is_empty() || raw[0].0 != 0 {
        return Err(Mp4IndexError::Malformed("stsc does not start at chunk 1"));
    }

    let mut runs = Vec::new();
    let mut cur_sample = 0u64;
    for i in 0..raw.len() {
        let (first_chunk, spc) = raw[i];
        let next_chunk = raw.get(i + 1).map_or(chunk_count, |&(c, _)| c);
        if spc == 0 {
            continue;
        }
        if cur_sample >= u64::from(sample_count) {
            break;
        }
        runs.push(StscRun { first_sample: cur_sample as u32, first_chunk, samples_per_chunk: spc });
        let chunk_span = u64::from(next_chunk - first_chunk);
        let added =
            chunk_span.checked_mul(u64::from(spc)).ok_or(Mp4IndexError::Malformed("stsc sample count overflow"))?;
        cur_sample = cur_sample.checked_add(added).ok_or(Mp4IndexError::Malformed("stsc total sample overflow"))?;
    }

    if cur_sample < u64::from(sample_count) || runs.is_empty() {
        return Err(Mp4IndexError::Malformed("stsc covers fewer samples than stsz"));
    }
    runs.shrink_to_fit();
    Ok(runs)
}

fn validate_chunk_offsets(
    stsc: &[StscRun],
    chunks: &ChunkOffsets,
    sizes: &SampleSizes,
    sample_count: u32,
) -> Result<u64, Mp4IndexError> {
    let mut sample_idx = 0u32;
    let mut max_end = 0u64;
    for (run_i, run) in stsc.iter().enumerate() {
        let run_end_sample = stsc.get(run_i + 1).map_or(sample_count, |next| next.first_sample).min(sample_count);
        let mut chunk_idx = run.first_chunk;
        while sample_idx < run_end_sample {
            let chunk_samples = (run_end_sample - sample_idx).min(run.samples_per_chunk);
            let mut offset = chunks.get(chunk_idx);
            match sizes {
                SampleSizes::Uniform { size } => {
                    let bytes = u64::from(chunk_samples)
                        .checked_mul(u64::from(*size))
                        .ok_or(Mp4IndexError::Malformed("chunk byte size overflow"))?;
                    offset = offset.checked_add(bytes).ok_or(Mp4IndexError::Malformed("sample offset overflow"))?;
                }
                SampleSizes::Variable { .. } => {
                    for i in sample_idx..sample_idx + chunk_samples {
                        offset = offset
                            .checked_add(u64::from(sizes.get(i)))
                            .ok_or(Mp4IndexError::Malformed("sample offset overflow"))?;
                    }
                }
            }
            if offset > max_end {
                max_end = offset;
            }
            sample_idx += chunk_samples;
            chunk_idx += 1;
        }
    }
    Ok(max_end)
}

// ---------------------------------------------------------------------------
// Simple 1–2 entry `elst` & bounded ASCII `iTunSMPB`
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ElstInfo {
    pts_offset_us: u64,
    encoder_delay: u32,
    encoder_padding: u32,
}

#[derive(Clone, Copy)]
struct ElstEntry {
    segment_duration: u64,
    media_time: i64,
    rate_int: i16,
    rate_frac: i16,
}

fn parse_elst(
    body: &[u8],
    mvhd_timescale: Option<u32>,
    mdhd_timescale: u32,
    sample_rate: u32,
    stts: &[SttsRun],
    sample_count: u32,
    total_media_ticks: u64,
) -> Result<ElstInfo, Mp4IndexError> {
    if body.len() < 8 {
        return Err(Mp4IndexError::Malformed("truncated elst"));
    }
    let version = body[0];
    let entry_width: u64 = match version {
        0 => 12,
        1 => 20,
        _ => return Err(Mp4IndexError::Malformed("unsupported elst version")),
    };
    let entry_count = read_u32(body, 4);
    let needed =
        u64::from(entry_count).checked_mul(entry_width).ok_or(Mp4IndexError::Malformed("elst byte length overflow"))?;
    if needed > (body.len() - 8) as u64 {
        return Err(Mp4IndexError::Malformed("elst entry count out of bounds"));
    }
    if entry_count == 0 {
        return Ok(ElstInfo::default());
    }
    if entry_count > 2 {
        return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
    }

    let mut entries = [ElstEntry { segment_duration: 0, media_time: 0, rate_int: 0, rate_frac: 0 }; 2];
    for (i, slot) in entries.iter_mut().take(entry_count as usize).enumerate() {
        let off = 8 + i * entry_width as usize;
        *slot = if version == 0 {
            ElstEntry {
                segment_duration: u64::from(read_u32(body, off)),
                media_time: i64::from(read_i32(body, off + 4)),
                rate_int: read_i16(body, off + 8),
                rate_frac: read_i16(body, off + 10),
            }
        } else {
            ElstEntry {
                segment_duration: read_u64(body, off),
                media_time: read_i64(body, off + 8),
                rate_int: read_i16(body, off + 16),
                rate_frac: read_i16(body, off + 18),
            }
        };
        if slot.rate_int != 1 || slot.rate_frac != 0 {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
        }
        if slot.media_time < -1 {
            return Err(Mp4IndexError::Malformed("invalid negative elst media_time"));
        }
    }

    let (empty_dur, media_entry) = if entry_count == 1 {
        if entries[0].media_time < 0 {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
        }
        (0u64, entries[0])
    } else {
        if entries[0].media_time != -1 || entries[1].media_time < 0 {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
        }
        (entries[0].segment_duration, entries[1])
    };

    let needs_mvhd = empty_dur > 0 || media_entry.segment_duration > 0;
    let mvhd_ts = if needs_mvhd {
        mvhd_timescale
            .filter(|&ts| ts > 0)
            .ok_or(Mp4IndexError::Malformed("missing or zero mvhd timescale for elst"))?
    } else {
        1
    };

    let pts_offset_us = if empty_dur > 0 { ticks_to_us(empty_dur, mvhd_ts) } else { 0 };

    let media_time = media_entry.media_time as u64;
    let max_delay_ticks = edge_frames_ticks(stts, sample_count, total_media_ticks, true);
    let max_padding_ticks = edge_frames_ticks(stts, sample_count, total_media_ticks, false);

    if media_time > 0 && (media_time > max_delay_ticks || media_time >= total_media_ticks) {
        return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
    }

    let padding_ticks = if media_entry.segment_duration == 0 {
        0u64
    } else {
        let seg_media_ticks = scale_rounded_u64(media_entry.segment_duration, mdhd_timescale, mvhd_ts)
            .ok_or(Mp4IndexError::Malformed("elst segment_duration overflow"))?;
        let edit_end = media_time.checked_add(seg_media_ticks).ok_or(Mp4IndexError::Malformed("elst end overflow"))?;
        let mvhd_slop = (u64::from(mdhd_timescale) / u64::from(mvhd_ts)).max(1);
        if edit_end > total_media_ticks.saturating_add(max_delay_ticks).saturating_add(mvhd_slop) {
            return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
        }
        if edit_end >= total_media_ticks {
            0
        } else {
            let pad = total_media_ticks - edit_end;
            if pad > max_padding_ticks {
                return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
            }
            pad
        }
    };

    let encoder_delay = scale_to_pcm_samples(media_time, sample_rate, mdhd_timescale)?;
    let encoder_padding = scale_to_pcm_samples(padding_ticks, sample_rate, mdhd_timescale)?;

    Ok(ElstInfo { pts_offset_us, encoder_delay, encoder_padding })
}

/// Duration in media ticks of up to [`MAX_GAPLESS_TRIM_FRAMES`] samples at the
/// start (`from_start == true`) or end (`from_start == false`) of the track.
fn edge_frames_ticks(stts: &[SttsRun], sample_count: u32, total_media_ticks: u64, from_start: bool) -> u64 {
    let take = (sample_count as usize).min(MAX_GAPLESS_TRIM_FRAMES) as u32;
    if from_start {
        if take == sample_count {
            return total_media_ticks;
        }
        let r = stts.partition_point(|run| run.start_sample <= take) - 1;
        let tr = stts[r];
        tr.start_ticks + u64::from(take - tr.start_sample) * u64::from(tr.sample_delta)
    } else {
        let start = sample_count - take;
        if start == 0 {
            return total_media_ticks;
        }
        let r = stts.partition_point(|run| run.start_sample <= start) - 1;
        let tr = stts[r];
        let start_ticks = tr.start_ticks + u64::from(start - tr.start_sample) * u64::from(tr.sample_delta);
        total_media_ticks.saturating_sub(start_ticks)
    }
}

fn scale_to_pcm_samples(ticks: u64, sample_rate: u32, timescale: u32) -> Result<u32, Mp4IndexError> {
    if ticks == 0 {
        return Ok(0);
    }
    let scaled = if sample_rate == timescale {
        ticks
    } else {
        scale_rounded_u64(ticks, sample_rate, timescale)
            .ok_or(Mp4IndexError::Malformed("gapless sample count overflow"))?
    };
    if scaled > i32::MAX as u64 {
        return Err(Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList));
    }
    Ok(scaled as u32)
}

/// Looks for `iTunSMPB` inside `moov/udta/meta/ilst` or `moov/meta/ilst`.
fn find_itunsmpb(
    udta_boxes: &[&[u8]],
    meta_boxes: &[&[u8]],
    budget: &mut AtomBudget,
) -> Result<Option<(u32, u32)>, Mp4IndexError> {
    for &meta in meta_boxes {
        if let Some(found) = scan_meta_for_itunsmpb(meta, budget, 2)? {
            return Ok(Some(found));
        }
    }
    for &udta in udta_boxes {
        let mut at = 0usize;
        while udta.len() - at >= 8 {
            let Ok(atom) = budget.read_atom(udta, at) else { break };
            at = atom.end;
            if &atom.kind == b"meta"
                && let Some(found) = scan_meta_for_itunsmpb(atom.body(udta), budget, 3)?
            {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

fn scan_meta_for_itunsmpb(
    mut meta_body: &[u8],
    budget: &mut AtomBudget,
    depth: u32,
) -> Result<Option<(u32, u32)>, Mp4IndexError> {
    if depth > MAX_DEPTH || meta_body.len() < 8 {
        return Ok(None);
    }
    // `meta` normally has a 4-byte FullBox header, except QuickTime writers
    // that place a child atom directly at offset 0.
    if !matches!(&meta_body[4..8], b"hdlr" | b"ilst" | b"mhdr" | b"ctry" | b"lang") {
        meta_body = &meta_body[4..];
    }
    let mut at = 0usize;
    while meta_body.len() - at >= 8 {
        let Ok(atom) = budget.read_atom(meta_body, at) else { break };
        at = atom.end;
        if &atom.kind == b"ilst"
            && let Some(found) = scan_ilst_for_itunsmpb(atom.body(meta_body), budget, depth + 1)?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

fn scan_ilst_for_itunsmpb(
    ilst: &[u8],
    budget: &mut AtomBudget,
    depth: u32,
) -> Result<Option<(u32, u32)>, Mp4IndexError> {
    if depth > MAX_DEPTH {
        return Ok(None);
    }
    let mut at = 0usize;
    while ilst.len() - at >= 8 {
        let Ok(item) = budget.read_atom(ilst, at) else { break };
        at = item.end;
        if &item.kind != b"----" {
            continue;
        }
        let body = item.body(ilst);
        let (mut is_itunes, mut is_smpb, mut data_payload) = (false, false, None);
        let mut inner = 0usize;
        while body.len() - inner >= 8 {
            let Ok(part) = budget.read_atom(body, inner) else { break };
            inner = part.end;
            let pbody = part.body(body);
            match &part.kind {
                b"mean" if pbody.len() >= 4 => is_itunes = &pbody[4..] == b"com.apple.iTunes",
                b"name" if pbody.len() >= 4 => is_smpb = &pbody[4..] == b"iTunSMPB",
                b"data" if pbody.len() > 8 => {
                    let kind = read_u32(pbody, 0);
                    if kind == 1 || kind == 0 {
                        data_payload = Some(&pbody[8..]);
                    }
                }
                _ => {}
            }
        }
        if is_itunes
            && is_smpb
            && let Some(raw) = data_payload
            && let Some(parsed) = parse_itunsmpb_ascii(raw)
        {
            return Ok(Some(parsed));
        }
    }
    Ok(None)
}

/// Parses bounded ASCII `iTunSMPB` payload:
/// `" 00000000 <delay_hex> <padding_hex> ..."`.
fn parse_itunsmpb_ascii(raw: &[u8]) -> Option<(u32, u32)> {
    if raw.is_empty() || raw.len() > MAX_ITUNSMPB_BYTES || !raw.is_ascii() {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let mut fields = text.split_ascii_whitespace();
    let f0 = fields.next()?;
    let f1 = fields.next()?;
    let f2 = fields.next()?;
    // Standard iTunSMPB fields are 8-digit hex words (reject malformed text).
    if f0.len() != 8 || f1.len() != 8 || f2.len() != 8 {
        return None;
    }
    let _ = u32::from_str_radix(f0, 16).ok()?;
    let delay = u32::from_str_radix(f1, 16).ok()?;
    let padding = u32::from_str_radix(f2, 16).ok()?;
    if delay == 0 && padding == 0 {
        return None;
    }
    if delay > i32::MAX as u32 || padding > i32::MAX as u32 {
        return None;
    }
    Some((delay, padding))
}

// ---------------------------------------------------------------------------
// Checked arithmetic & big-endian helpers
// ---------------------------------------------------------------------------

fn ticks_to_us(ticks: u64, timescale: u32) -> u64 {
    let us = u128::from(ticks) * 1_000_000 / u128::from(timescale);
    u64::try_from(us).unwrap_or(u64::MAX)
}

fn max_tick_for_us(us: u64, timescale: u32) -> u64 {
    let num = (u128::from(us) + 1) * u128::from(timescale) - 1;
    u64::try_from(num / 1_000_000).unwrap_or(u64::MAX)
}

fn min_tick_for_us(us: u64, timescale: u32) -> u64 {
    let num = u128::from(us) * u128::from(timescale);
    u64::try_from(num.div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

fn scale_rounded_u64(value: u64, num: u32, den: u32) -> Option<u64> {
    let scaled = (u128::from(value) * u128::from(num) + u128::from(den) / 2) / u128::from(den);
    u64::try_from(scaled).ok()
}

fn read_u16(buf: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([buf[at], buf[at + 1]])
}

fn read_i16(buf: &[u8], at: usize) -> i16 {
    i16::from_be_bytes([buf[at], buf[at + 1]])
}

fn read_u32(buf: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

fn read_i32(buf: &[u8], at: usize) -> i32 {
    i32::from_be_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

fn read_u64(buf: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(buf[at..at + 8].try_into().unwrap())
}

fn read_i64(buf: &[u8], at: usize) -> i64 {
    i64::from_be_bytes(buf[at..at + 8].try_into().unwrap())
}

#[cfg(test)]
mod tests;
