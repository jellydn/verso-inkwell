//! UniFFI wrapper over [`verso_core::audio::mp4_index::Mp4AudioIndex`] for
//! Media3's `CompactMp4Extractor`.
//!
//! Unlike the session objects in `crate::audio` and `crate::reader`, these
//! objects never touch `BridgeDispatcher`, `Store`, or any core worker: Media3
//! owns [`Mp4Index`] (and transiently [`Mp4MoovBuilder`]) directly on
//! ExoPlayer's playback/loader thread and closes them on release or fallback.
//!
//! - **Bounded `moov` feeding.** [`Mp4MoovBuilder`] accepts chunks up to
//!   [`MAX_MOOV_BYTES`] (64 MiB) so Kotlin never has to allocate a multi-MB
//!   `moov` array on the ART heap.
//! - **Signed JVM bounds.** Every offset, size, timestamp, and duration is
//!   validated against `i64::MAX`/`i32::MAX` at parse time so Kotlin never sees
//!   wrapped negative numbers.
//! - **Cursor isolation.** [`Mp4Index::seek_point`] is read-only and serves
//!   Media3's `SeekMap.getSeekPoints(timeUs)` without disturbing the streaming
//!   [`SampleCursor`]; only [`Mp4Index::seek_cursor`], [`Mp4Index::reset_cursor`],
//!   and [`Mp4Index::next_samples`] move the playback cursor.

use std::sync::{Arc, Mutex};

use verso_core::audio::mp4_index::{
    AudioCodec, MAX_MOOV_BYTES as CORE_MAX_MOOV_BYTES, Mp4AudioIndex, Mp4IndexError as CoreError, SampleCursor,
    SampleEntry,
};
use verso_core::lock::MutexExt;

/// Maximum `moov` payload accepted across the phone bridge (64 MiB).
const MAX_MOOV_BYTES: usize = CORE_MAX_MOOV_BYTES;
/// Initial capacity cap when pre-allocating a `moov` buffer from an untrusted
/// box header length; grows naturally up to [`MAX_MOOV_BYTES`] as bytes arrive.
const INITIAL_MOOV_CAP: usize = 256 * 1024;
/// Upper bound on samples returned by one [`Mp4Index::next_samples`] call.
const MAX_BATCH_SIZE: usize = 4096;

/// Why an MP4 `moov` box could not be indexed by [`Mp4Index`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum Mp4IndexError {
    /// Fragmented MP4 (`mvex` present): delegate to `FragmentedMp4Extractor`.
    #[error("fragmented MP4")]
    Fragmented,
    /// Valid MP4 outside the compact index's scope: delegate to stock `Mp4Extractor`.
    #[error("unsupported MP4: {detail}")]
    Unsupported { detail: String },
    /// Malformed or limit-exceeding `moov` input: delegate to stock `Mp4Extractor`.
    #[error("malformed MP4: {detail}")]
    Malformed { detail: String },
}

/// Audio codec identified from the MP4 track's `stsd` box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Mp4AudioCodec {
    Aac,
    Opus,
    Flac,
    Alac,
    Mp3,
}

/// Static audio track metadata, validated to fit in signed JVM `Int`/`Long`.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Mp4TrackInfo {
    pub codec: Mp4AudioCodec,
    pub sample_rate: i32,
    pub channels: i32,
    pub bits_per_sample: i32,
    pub codec_config: Vec<u8>,
    pub encoder_delay: i32,
    pub encoder_padding: i32,
    pub duration_us: i64,
    pub sample_count: i32,
    pub max_sample_size: i32,
    pub avg_bitrate: i32,
    pub max_bitrate: i32,
}

/// Byte location and presentation timestamp of one audio sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Mp4Sample {
    pub offset: i64,
    pub size: i32,
    pub pts_us: i64,
}

/// Seek target returned by [`Mp4Index::seek_point`] and [`Mp4Index::seek_cursor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Mp4SeekPoint {
    pub sample_index: i32,
    pub offset: i64,
    pub pts_us: i64,
}

/// Bounded accumulator that collects `moov` body chunks in Rust before parsing.
#[derive(uniffi::Object)]
pub struct Mp4MoovBuilder {
    buf: Mutex<Option<Vec<u8>>>,
}

#[uniffi::export]
impl Mp4MoovBuilder {
    /// Creates a builder for a `moov` body of up to `expected_bytes` (capped at 64 MiB).
    #[uniffi::constructor]
    pub fn new(expected_bytes: u32) -> Result<Arc<Self>, Mp4IndexError> {
        let expected = expected_bytes as usize;
        if expected > MAX_MOOV_BYTES {
            return Err(Mp4IndexError::Malformed { detail: "moov exceeds 64 MiB limit".into() });
        }
        Ok(Arc::new(Self { buf: Mutex::new(Some(Vec::with_capacity(expected.min(INITIAL_MOOV_CAP)))) }))
    }

    /// Appends a chunk of `moov` body bytes, rejecting totals over 64 MiB.
    pub fn append(&self, chunk: Vec<u8>) -> Result<(), Mp4IndexError> {
        let mut guard = self.buf.lock_unpoisoned();
        let Some(buf) = guard.as_mut() else {
            return Err(Mp4IndexError::Malformed { detail: "moov builder already finished".into() });
        };
        let next_len = buf.len().checked_add(chunk.len());
        if next_len.is_none_or(|n| n > MAX_MOOV_BYTES) {
            *guard = None;
            return Err(Mp4IndexError::Malformed { detail: "moov exceeds 64 MiB limit".into() });
        }
        buf.extend_from_slice(&chunk);
        Ok(())
    }

    /// Consumes the buffered `moov` body and builds a compact [`Mp4Index`].
    pub fn finish(&self) -> Result<Arc<Mp4Index>, Mp4IndexError> {
        let bytes = self
            .buf
            .lock_unpoisoned()
            .take()
            .ok_or_else(|| Mp4IndexError::Malformed { detail: "moov builder already finished".into() })?;
        Mp4Index::from_moov_body(bytes)
    }
}

/// Compact in-memory MP4 audio sample index with a stateful playback cursor.
#[derive(uniffi::Object)]
pub struct Mp4Index {
    index: Mp4AudioIndex,
    info: Mp4TrackInfo,
    cursor: Mutex<SampleCursor>,
}

#[uniffi::export]
impl Mp4Index {
    /// Parses a complete `moov` body (after the 8- or 16-byte `moov` header).
    #[uniffi::constructor]
    pub fn from_moov_body(moov_body: Vec<u8>) -> Result<Arc<Self>, Mp4IndexError> {
        let parsed =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Mp4AudioIndex::parse_moov_body(&moov_body)));
        let index = match parsed {
            Ok(Ok(idx)) => idx,
            Ok(Err(err)) => return Err(map_core_error(err)),
            Err(_) => return Err(Mp4IndexError::Malformed { detail: "panic while parsing moov".into() }),
        };
        let info = validate_and_convert_info(&index)?;
        let cursor = index
            .cursor_at(0)
            .ok_or_else(|| Mp4IndexError::Malformed { detail: "missing initial sample cursor".into() })?;
        Ok(Arc::new(Self { index, info, cursor: Mutex::new(cursor) }))
    }

    /// Static track metadata and codec configuration.
    pub fn info(&self) -> Mp4TrackInfo {
        self.info.clone()
    }

    /// Track duration in microseconds.
    pub fn duration_us(&self) -> i64 {
        self.info.duration_us
    }

    /// Pure seek lookup for Media3 `SeekMap.getSeekPoints(timeUs)`.
    /// Does not modify the streaming playback cursor.
    pub fn seek_point(&self, time_us: i64) -> Mp4SeekPoint {
        let target = self.index.seek(time_us.max(0) as u64);
        Mp4SeekPoint {
            sample_index: target.sample_index as i32,
            offset: target.sample.offset as i64,
            pts_us: target.sample.pts_us as i64,
        }
    }

    /// Repositions the internal playback cursor to the sample at or immediately
    /// before `time_us` and returns its seek target.
    pub fn seek_cursor(&self, time_us: i64) -> Mp4SeekPoint {
        let (target, cursor) = self.index.seek_cursor(time_us.max(0) as u64);
        *self.cursor.lock_unpoisoned() = cursor;
        Mp4SeekPoint {
            sample_index: target.sample_index as i32,
            offset: target.sample.offset as i64,
            pts_us: target.sample.pts_us as i64,
        }
    }

    /// Repositions the internal playback cursor to `sample_index` (`0..=sample_count`).
    /// Returns `false` if `sample_index` is out of range.
    pub fn reset_cursor(&self, sample_index: i32) -> bool {
        let Ok(idx) = u32::try_from(sample_index) else {
            return false;
        };
        let Some(cursor) = self.index.cursor_at(idx) else {
            return false;
        };
        *self.cursor.lock_unpoisoned() = cursor;
        true
    }

    /// Yields up to `max_count` samples (clamped to [`MAX_BATCH_SIZE`]) from
    /// the current cursor position in O(count) time, advancing the cursor.
    pub fn next_samples(&self, max_count: u32) -> Vec<Mp4Sample> {
        let count = (max_count as usize).min(MAX_BATCH_SIZE);
        if count == 0 {
            return Vec::new();
        }
        let mut raw: Vec<SampleEntry> = Vec::with_capacity(count);
        {
            let mut cursor = self.cursor.lock_unpoisoned();
            self.index.next_batch(&mut cursor, count, &mut raw);
        }
        raw.into_iter()
            .map(|s| Mp4Sample { offset: s.offset as i64, size: s.size as i32, pts_us: s.pts_us as i64 })
            .collect()
    }
}

fn map_core_error(err: CoreError) -> Mp4IndexError {
    if err.is_fragmented() {
        return Mp4IndexError::Fragmented;
    }
    match err {
        CoreError::Unsupported(reason) => Mp4IndexError::Unsupported { detail: format!("{reason:?}") },
        CoreError::Malformed(msg) => Mp4IndexError::Malformed { detail: msg.to_owned() },
    }
}

fn validate_and_convert_info(index: &Mp4AudioIndex) -> Result<Mp4TrackInfo, Mp4IndexError> {
    let info = index.info();
    let sample_rate = i32::try_from(info.sample_rate)
        .map_err(|_| Mp4IndexError::Unsupported { detail: "sample rate exceeds 31-bit JVM limit".into() })?;
    let max_sample_size = i32::try_from(info.max_sample_size)
        .map_err(|_| Mp4IndexError::Unsupported { detail: "sample size exceeds 31-bit JVM limit".into() })?;
    let encoder_delay = i32::try_from(info.encoder_delay)
        .map_err(|_| Mp4IndexError::Unsupported { detail: "encoder delay exceeds 31-bit JVM limit".into() })?;
    let encoder_padding = i32::try_from(info.encoder_padding)
        .map_err(|_| Mp4IndexError::Unsupported { detail: "encoder padding exceeds 31-bit JVM limit".into() })?;
    let sample_count = i32::try_from(info.sample_count)
        .map_err(|_| Mp4IndexError::Unsupported { detail: "sample count exceeds 31-bit JVM limit".into() })?;
    let duration_us = i64::try_from(info.duration_us)
        .map_err(|_| Mp4IndexError::Unsupported { detail: "duration exceeds 63-bit JVM limit".into() })?;
    if index.max_sample_end_offset() > i64::MAX as u64 {
        return Err(Mp4IndexError::Unsupported { detail: "sample offset exceeds 63-bit JVM limit".into() });
    }
    if info.sample_count > 0 && index.sample_at(info.sample_count - 1).is_some_and(|last| last.pts_us > i64::MAX as u64)
    {
        return Err(Mp4IndexError::Unsupported { detail: "sample timestamp exceeds 63-bit JVM limit".into() });
    }

    let codec = match info.codec {
        AudioCodec::Aac => Mp4AudioCodec::Aac,
        AudioCodec::Opus => Mp4AudioCodec::Opus,
        AudioCodec::Flac => Mp4AudioCodec::Flac,
        AudioCodec::Alac => Mp4AudioCodec::Alac,
        AudioCodec::Mp3 => Mp4AudioCodec::Mp3,
    };

    Ok(Mp4TrackInfo {
        codec,
        sample_rate,
        channels: i32::from(info.channels),
        bits_per_sample: i32::from(info.bits_per_sample),
        codec_config: info.codec_config.clone(),
        encoder_delay,
        encoder_padding,
        duration_us,
        sample_count,
        max_sample_size,
        // Match Media3 BoxParser's Ints.saturatedCast for bitrate hints.
        avg_bitrate: info.avg_bitrate.min(i32::MAX as u32) as i32,
        max_bitrate: info.max_bitrate.min(i32::MAX as u32) as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_bytes(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full_box(kind: &[u8; 4], version: u8, flags: [u8; 3], body: &[u8]) -> Vec<u8> {
        let mut payload = Vec::with_capacity(4 + body.len());
        payload.push(version);
        payload.extend_from_slice(&flags);
        payload.extend_from_slice(body);
        box_bytes(kind, &payload)
    }

    fn aac_esds(asc: &[u8], avg_bitrate: u32, max_bitrate: u32) -> Vec<u8> {
        let mut dsi = vec![0x05, asc.len() as u8];
        dsi.extend_from_slice(asc);
        let mut dcd = vec![0x40, 0x15, 0, 0, 0];
        dcd.extend_from_slice(&max_bitrate.to_be_bytes());
        dcd.extend_from_slice(&avg_bitrate.to_be_bytes());
        dcd.extend_from_slice(&dsi);
        let mut es = vec![0, 1, 0, 0x04, dcd.len() as u8];
        es.extend_from_slice(&dcd);
        let mut body = vec![0x03, es.len() as u8];
        body.extend_from_slice(&es);
        full_box(b"esds", 0, [0; 3], &body)
    }

    fn make_aac_moov_body(
        sample_sizes: &[u32],
        stsc: &[(u32, u32)],
        co64_offsets: &[u64],
        sample_delta: u32,
        timescale: u32,
        fragmented: bool,
    ) -> Vec<u8> {
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&0u32.to_be_bytes());
        mvhd.extend_from_slice(&0u32.to_be_bytes());
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        let mvhd_box = full_box(b"mvhd", 0, [0; 3], &mvhd);

        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&timescale.to_be_bytes());
        mdhd.extend_from_slice(&(sample_sizes.len() as u32 * sample_delta).to_be_bytes());
        let mdhd_box = full_box(b"mdhd", 0, [0; 3], &mdhd);

        let mut hdlr = vec![0u8; 4];
        hdlr.extend_from_slice(b"soun");
        hdlr.extend_from_slice(&[0u8; 12]);
        let hdlr_box = full_box(b"hdlr", 0, [0; 3], &hdlr);

        // AAC-LC 44100 Hz stereo ASC = [0x12, 0x10]
        let esds = aac_esds(&[0x12, 0x10], 64_000, 96_000);
        let mut mp4a = vec![0u8; 28];
        mp4a[16..18].copy_from_slice(&2u16.to_be_bytes());
        mp4a[18..20].copy_from_slice(&16u16.to_be_bytes());
        mp4a[24..28].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
        mp4a.extend_from_slice(&esds);
        let mp4a_box = box_bytes(b"mp4a", &mp4a);
        let mut stsd = Vec::new();
        stsd.extend_from_slice(&1u32.to_be_bytes());
        stsd.extend_from_slice(&mp4a_box);
        let stsd_box = full_box(b"stsd", 0, [0; 3], &stsd);

        let mut stts = Vec::new();
        stts.extend_from_slice(&1u32.to_be_bytes());
        stts.extend_from_slice(&(sample_sizes.len() as u32).to_be_bytes());
        stts.extend_from_slice(&sample_delta.to_be_bytes());
        let stts_box = full_box(b"stts", 0, [0; 3], &stts);

        let mut stsc_body = Vec::new();
        stsc_body.extend_from_slice(&(stsc.len() as u32).to_be_bytes());
        for &(first_chunk, spc) in stsc {
            stsc_body.extend_from_slice(&first_chunk.to_be_bytes());
            stsc_body.extend_from_slice(&spc.to_be_bytes());
            stsc_body.extend_from_slice(&1u32.to_be_bytes());
        }
        let stsc_box = full_box(b"stsc", 0, [0; 3], &stsc_body);

        let mut stsz = Vec::new();
        stsz.extend_from_slice(&0u32.to_be_bytes());
        stsz.extend_from_slice(&(sample_sizes.len() as u32).to_be_bytes());
        for &s in sample_sizes {
            stsz.extend_from_slice(&s.to_be_bytes());
        }
        let stsz_box = full_box(b"stsz", 0, [0; 3], &stsz);

        let mut co64 = Vec::new();
        co64.extend_from_slice(&(co64_offsets.len() as u32).to_be_bytes());
        for &off in co64_offsets {
            co64.extend_from_slice(&off.to_be_bytes());
        }
        let co64_box = full_box(b"co64", 0, [0; 3], &co64);

        let stbl = box_bytes(b"stbl", &[stsd_box, stts_box, stsc_box, stsz_box, co64_box].concat());
        let minf = box_bytes(b"minf", &stbl);
        let mdia = box_bytes(b"mdia", &[mdhd_box, hdlr_box, minf].concat());
        let trak = box_bytes(b"trak", &mdia);

        let mut moov = Vec::new();
        moov.extend_from_slice(&mvhd_box);
        moov.extend_from_slice(&trak);
        if fragmented {
            moov.extend_from_slice(&box_bytes(b"mvex", &[]));
        }
        moov
    }

    #[test]
    fn builder_streams_chunks_and_enforces_moov_cap() {
        let moov = make_aac_moov_body(&[100, 200, 150], &[(1, 3)], &[1024], 1024, 44_100, false);
        let builder = Mp4MoovBuilder::new(moov.len() as u32).expect("valid expected length");
        for chunk in moov.chunks(17) {
            builder.append(chunk.to_vec()).expect("append chunk");
        }
        let index = builder.finish().expect("finish index");
        let info = index.info();
        assert_eq!(info.codec, Mp4AudioCodec::Aac);
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_count, 3);
        assert_eq!(info.max_sample_size, 200);
        assert_eq!(info.avg_bitrate, 64_000);
        assert_eq!(info.max_bitrate, 96_000);
        assert_eq!(info.codec_config, vec![0x12, 0x10]);

        // Reusing a finished builder fails cleanly.
        assert!(matches!(builder.append(vec![1]), Err(Mp4IndexError::Malformed { .. })));
        assert!(matches!(builder.finish(), Err(Mp4IndexError::Malformed { .. })));

        // Over-limit expected size and over-limit chunk append are both rejected.
        assert!(matches!(Mp4MoovBuilder::new(MAX_MOOV_BYTES as u32 + 1), Err(Mp4IndexError::Malformed { .. })));
        let cap_builder = Mp4MoovBuilder::new(1024).unwrap();
        cap_builder.append(vec![0u8; MAX_MOOV_BYTES]).unwrap();
        assert!(matches!(cap_builder.append(vec![0u8; 1]), Err(Mp4IndexError::Malformed { .. })));
    }

    #[test]
    fn seek_point_does_not_mutate_streaming_cursor_and_batches_cross_chunk_runs() {
        let sizes = [50, 60, 70, 80, 90, 100];
        let moov =
            make_aac_moov_body(&sizes, &[(1, 2), (2, 1), (4, 2)], &[1000, 2000, 3000, 4000], 1024, 44_100, false);
        let index = Mp4Index::from_moov_body(moov).expect("index");

        // Consume first 2 samples (chunk 0).
        let first = index.next_samples(2);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0], Mp4Sample { offset: 1000, size: 50, pts_us: 0 });
        assert_eq!(first[1], Mp4Sample { offset: 1050, size: 60, pts_us: 23_219 });

        // Read-only seek_point must NOT disturb the playback cursor.
        let sp = index.seek_point(100_000);
        assert_eq!(sp.sample_index, 4);
        assert_eq!(sp.offset, 4000);
        assert_eq!(index.seek_point(-500).sample_index, 0);

        // Next batch continues seamlessly at sample 2 (chunk 1) across runs to EOF.
        let rest = index.next_samples(10);
        assert_eq!(rest.len(), 4);
        assert_eq!(rest[0].offset, 2000);
        assert_eq!(rest[1].offset, 3000);
        assert_eq!(rest[2].offset, 4000);
        assert_eq!(rest[3].offset, 4090);
        assert!(index.next_samples(4).is_empty());

        // seek_cursor DOES move the cursor; reset_cursor repositions by index.
        let target = index.seek_cursor(50_000);
        assert_eq!(target.sample_index, 2);
        let after_seek = index.next_samples(2);
        assert_eq!(after_seek.len(), 2);
        assert_eq!(after_seek[0].offset, 2000);
        assert_eq!(after_seek[1].offset, 3000);

        assert!(index.reset_cursor(5));
        let tail = index.next_samples(2);
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].offset, 4090);
        assert!(!index.reset_cursor(-1));
        assert!(!index.reset_cursor(7));
    }

    #[test]
    fn maps_fragmented_unsupported_malformed_and_jvm_bounds_errors() {
        // Fragmented (`mvex`) maps to Mp4IndexError::Fragmented.
        let frag = make_aac_moov_body(&[100], &[(1, 1)], &[1024], 1024, 44_100, true);
        assert_eq!(Mp4Index::from_moov_body(frag).err(), Some(Mp4IndexError::Fragmented));

        // Sample offset > i64::MAX is rejected as Unsupported so JVM Long never wraps negative.
        let high_offset = make_aac_moov_body(&[100], &[(1, 1)], &[i64::MAX as u64 - 50], 1024, 44_100, false);
        assert!(matches!(Mp4Index::from_moov_body(high_offset), Err(Mp4IndexError::Unsupported { .. })));

        // Sample size > i32::MAX is rejected as Unsupported so JVM Int never wraps negative.
        let huge_sample = make_aac_moov_body(&[i32::MAX as u32 + 1], &[(1, 1)], &[1024], 1024, 44_100, false);
        assert!(matches!(Mp4Index::from_moov_body(huge_sample), Err(Mp4IndexError::Unsupported { .. })));

        // Truncated/invalid moov maps to Malformed.
        assert!(matches!(Mp4Index::from_moov_body(b"bad".to_vec()), Err(Mp4IndexError::Malformed { .. })));
    }
}
