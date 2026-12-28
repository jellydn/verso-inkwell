//! Tests for [`Mp4AudioIndex`]: reference-table parity across codecs, 64-bit
//! offsets/sizes, `stsd` v0/v1/v2, `stsz` `u16` overflow and constant sizes,
//! gapless `elst`/`iTunSMPB`, `Unsupported` delegation cases, and hostile
//! malformed inputs.

use super::*;

// ---------------------------------------------------------------------------
// Synthetic MP4 box builders
// ---------------------------------------------------------------------------

fn box32(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn box64(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(&((body.len() + 16) as u64).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn box_open(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn full_box(kind: &[u8; 4], version: u8, flags: [u8; 3], payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.extend_from_slice(&flags);
    body.extend_from_slice(payload);
    box32(kind, &body)
}

fn mvhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // creation
    p.extend_from_slice(&0u32.to_be_bytes()); // modification
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&[0u8; 80]); // rest of mvhd
    full_box(b"mvhd", 0, [0; 3], &p)
}

fn mvhd_v1(timescale: u32, duration: u64) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&[0u8; 80]);
    full_box(b"mvhd", 1, [0; 3], &p)
}

fn mdhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&[0u8; 4]);
    full_box(b"mdhd", 0, [0; 3], &p)
}

fn mdhd_v1(timescale: u32, duration: u64) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&[0u8; 4]);
    full_box(b"mdhd", 1, [0; 3], &p)
}

fn hdlr(handler: &[u8; 4]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    p.extend_from_slice(handler);
    p.extend_from_slice(&[0u8; 12]); // reserved
    p.push(0); // name
    full_box(b"hdlr", 0, [0; 3], &p)
}

fn sound_entry_v0(kind: &[u8; 4], channels: u16, bits: u16, sample_rate: u32, children: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(28 + children.len());
    body.extend_from_slice(&[0u8; 6]); // reserved
    body.extend_from_slice(&1u16.to_be_bytes()); // data_ref_idx
    body.extend_from_slice(&0u16.to_be_bytes()); // version 0
    body.extend_from_slice(&0u16.to_be_bytes()); // revision
    body.extend_from_slice(&0u32.to_be_bytes()); // vendor
    body.extend_from_slice(&channels.to_be_bytes());
    body.extend_from_slice(&bits.to_be_bytes());
    body.extend_from_slice(&0i16.to_be_bytes()); // compression_id
    body.extend_from_slice(&0u16.to_be_bytes()); // packet_size
    body.extend_from_slice(&(sample_rate << 16).to_be_bytes());
    body.extend_from_slice(children);
    box32(kind, &body)
}

fn sound_entry_v1(kind: &[u8; 4], channels: u16, bits: u16, sample_rate: u32, children: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(44 + children.len());
    body.extend_from_slice(&[0u8; 6]);
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes()); // version 1
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&channels.to_be_bytes());
    body.extend_from_slice(&bits.to_be_bytes());
    body.extend_from_slice(&0i16.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&(sample_rate << 16).to_be_bytes());
    // v1 extra 16 bytes
    body.extend_from_slice(&1024u32.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&2u32.to_be_bytes());
    body.extend_from_slice(children);
    box32(kind, &body)
}

fn sound_entry_v2(
    kind: &[u8; 4],
    sample_rate: f64,
    channels: u32,
    bits: u32,
    struct_size: u32,
    children: &[u8],
) -> Vec<u8> {
    let extra = (struct_size.saturating_sub(72)) as usize;
    let mut body = Vec::with_capacity(64 + extra + children.len());
    body.extend_from_slice(&[0u8; 6]);
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&2u16.to_be_bytes()); // version 2
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&3u16.to_be_bytes()); // always3
    body.extend_from_slice(&16u16.to_be_bytes()); // always16
    body.extend_from_slice(&(-2i16).to_be_bytes()); // alwaysMinus2
    body.extend_from_slice(&0u16.to_be_bytes()); // always0
    body.extend_from_slice(&65536u32.to_be_bytes()); // always65536
    body.extend_from_slice(&struct_size.to_be_bytes());
    body.extend_from_slice(&sample_rate.to_be_bytes());
    body.extend_from_slice(&channels.to_be_bytes());
    body.extend_from_slice(&0x7F00_0000u32.to_be_bytes());
    body.extend_from_slice(&bits.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes()); // formatSpecificFlags
    body.extend_from_slice(&0u32.to_be_bytes()); // constBytesPerAudioPacket
    body.extend_from_slice(&0u32.to_be_bytes()); // constLPCMFramesPerAudioPacket
    body.extend_from_slice(&vec![0u8; extra]);
    body.extend_from_slice(children);
    box32(kind, &body)
}

fn stsd_entries(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for e in entries {
        p.extend_from_slice(e);
    }
    full_box(b"stsd", 0, [0; 3], &p)
}

fn esds_box(oti: u8, asc: Option<&[u8]>, max_br: u32, avg_br: u32) -> Vec<u8> {
    let mut dcd = Vec::new();
    dcd.push(oti);
    dcd.push(0x15); // audio stream
    dcd.extend_from_slice(&[0, 0, 0]); // bufferSizeDB
    dcd.extend_from_slice(&max_br.to_be_bytes());
    dcd.extend_from_slice(&avg_br.to_be_bytes());
    if let Some(cfg) = asc {
        dcd.push(0x05);
        encode_desc_len(cfg.len(), &mut dcd);
        dcd.extend_from_slice(cfg);
    }

    let mut es = Vec::new();
    es.extend_from_slice(&1u16.to_be_bytes()); // ES_ID
    es.push(0); // flags
    es.push(0x04);
    encode_desc_len(dcd.len(), &mut es);
    es.extend_from_slice(&dcd);
    // SLConfigDescriptor
    es.extend_from_slice(&[0x06, 0x01, 0x02]);

    let mut payload = Vec::new();
    payload.push(0x03);
    // Use 4-byte expandable length to exercise multi-byte lengths too.
    payload.extend_from_slice(&[0x80, 0x80, 0x80, es.len() as u8]);
    payload.extend_from_slice(&es);
    full_box(b"esds", 0, [0; 3], &payload)
}

fn encode_desc_len(len: usize, out: &mut Vec<u8>) {
    assert!(len < 128);
    out.push(len as u8);
}

fn dops_box(channels: u8, pre_skip: u16, input_rate: u32) -> Vec<u8> {
    let mut body = Vec::new();
    body.push(0); // version
    body.push(channels);
    body.extend_from_slice(&pre_skip.to_be_bytes());
    body.extend_from_slice(&input_rate.to_be_bytes());
    body.extend_from_slice(&0i16.to_be_bytes()); // gain
    body.push(0); // mapping family 0
    box32(b"dOps", &body)
}

fn dfla_box(sample_rate: u32, channels: u8, bits_per_sample: u8) -> Vec<u8> {
    let mut si = [0u8; 34];
    si[0..2].copy_from_slice(&4096u16.to_be_bytes());
    si[2..4].copy_from_slice(&4096u16.to_be_bytes());
    let packed: u64 = (u64::from(sample_rate) << 44)
        | (u64::from(channels - 1) << 41)
        | (u64::from(bits_per_sample - 1) << 36)
        | 44100u64;
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    let mut payload = Vec::new();
    // Last-block flag + STREAMINFO type 0, length 34.
    payload.extend_from_slice(&[0x80, 0, 0, 34]);
    payload.extend_from_slice(&si);
    full_box(b"dfLa", 0, [0; 3], &payload)
}

fn alac_cookie_box(sample_rate: u32, channels: u8, bits: u8, avg_bitrate: u32) -> Vec<u8> {
    let mut cookie = [0u8; 24];
    cookie[0..4].copy_from_slice(&4096u32.to_be_bytes());
    cookie[5] = bits;
    cookie[6] = 40;
    cookie[7] = 10;
    cookie[8] = 14;
    cookie[9] = channels;
    cookie[10..12].copy_from_slice(&255u16.to_be_bytes());
    cookie[16..20].copy_from_slice(&avg_bitrate.to_be_bytes());
    cookie[20..24].copy_from_slice(&sample_rate.to_be_bytes());
    full_box(b"alac", 0, [0; 3], &cookie)
}

fn stts_box(entries: &[(u32, u32)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for &(count, delta) in entries {
        p.extend_from_slice(&count.to_be_bytes());
        p.extend_from_slice(&delta.to_be_bytes());
    }
    full_box(b"stts", 0, [0; 3], &p)
}

fn stsc_box(entries: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for &(first, spc, sdi) in entries {
        p.extend_from_slice(&first.to_be_bytes());
        p.extend_from_slice(&spc.to_be_bytes());
        p.extend_from_slice(&sdi.to_be_bytes());
    }
    full_box(b"stsc", 0, [0; 3], &p)
}

fn stsz_var(sizes: &[u32]) -> Vec<u8> {
    let mut p = Vec::with_capacity(8 + sizes.len() * 4);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
    for &s in sizes {
        p.extend_from_slice(&s.to_be_bytes());
    }
    full_box(b"stsz", 0, [0; 3], &p)
}

fn stsz_uniform(sample_size: u32, sample_count: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&sample_size.to_be_bytes());
    p.extend_from_slice(&sample_count.to_be_bytes());
    full_box(b"stsz", 0, [0; 3], &p)
}

fn stco_box(offsets: &[u32]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for &o in offsets {
        p.extend_from_slice(&o.to_be_bytes());
    }
    full_box(b"stco", 0, [0; 3], &p)
}

fn co64_box(offsets: &[u64]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for &o in offsets {
        p.extend_from_slice(&o.to_be_bytes());
    }
    full_box(b"co64", 0, [0; 3], &p)
}

fn elst_v0(entries: &[(u32, i32, i16, i16)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for &(dur, mt, ri, rf) in entries {
        p.extend_from_slice(&dur.to_be_bytes());
        p.extend_from_slice(&mt.to_be_bytes());
        p.extend_from_slice(&ri.to_be_bytes());
        p.extend_from_slice(&rf.to_be_bytes());
    }
    box32(b"edts", &full_box(b"elst", 0, [0; 3], &p))
}

fn elst_v1(entries: &[(u64, i64, i16, i16)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for &(dur, mt, ri, rf) in entries {
        p.extend_from_slice(&dur.to_be_bytes());
        p.extend_from_slice(&mt.to_be_bytes());
        p.extend_from_slice(&ri.to_be_bytes());
        p.extend_from_slice(&rf.to_be_bytes());
    }
    box32(b"edts", &full_box(b"elst", 1, [0; 3], &p))
}

fn itunsmpb_udta(text: &[u8], fullbox_meta: bool) -> Vec<u8> {
    let mean = full_box(b"mean", 0, [0; 3], b"com.apple.iTunes");
    let name = full_box(b"name", 0, [0; 3], b"iTunSMPB");
    let mut data_body = Vec::new();
    data_body.extend_from_slice(&1u32.to_be_bytes()); // UTF-8
    data_body.extend_from_slice(&0u32.to_be_bytes()); // locale
    data_body.extend_from_slice(text);
    let data = box32(b"data", &data_body);
    let item = box32(b"----", &[mean, name, data].concat());
    let ilst = box32(b"ilst", &item);
    let meta = if fullbox_meta { full_box(b"meta", 0, [0; 3], &ilst) } else { box32(b"meta", &ilst) };
    box32(b"udta", &meta)
}

fn audio_trak(mdhd: Vec<u8>, stbl_parts: &[Vec<u8>], edts: Option<Vec<u8>>) -> Vec<u8> {
    let stbl = box32(b"stbl", &stbl_parts.concat());
    let minf = box32(b"minf", &stbl);
    let mdia = box32(b"mdia", &[mdhd, hdlr(b"soun"), minf].concat());
    let mut trak_body = Vec::new();
    if let Some(e) = edts {
        trak_body.extend_from_slice(&e);
    }
    trak_body.extend_from_slice(&mdia);
    box32(b"trak", &trak_body)
}

/// Independent brute-force reference sample table for verifying `Mp4AudioIndex`.
fn reference_samples(
    timescale: u32,
    pts_offset_us: u64,
    stts: &[(u32, u32)],
    stsc: &[(u32, u32)],
    chunks: &[u64],
    sizes: &[u32],
) -> Vec<SampleEntry> {
    let mut deltas = Vec::new();
    for &(count, delta) in stts {
        deltas.extend(std::iter::repeat_n(delta, count as usize));
    }
    let mut out = Vec::with_capacity(sizes.len());
    let mut sample_idx = 0usize;
    let mut ticks = 0u64;
    for (chunk_0, &chunk_off) in chunks.iter().enumerate() {
        let chunk_1 = (chunk_0 + 1) as u32;
        let spc = stsc.iter().rev().find(|&&(first, _)| first <= chunk_1).map_or(0, |&(_, spc)| spc);
        let mut off = chunk_off;
        for _ in 0..spc {
            if sample_idx >= sizes.len() {
                return out;
            }
            let size = sizes[sample_idx];
            let pts_us = pts_offset_us + (u128::from(ticks) * 1_000_000 / u128::from(timescale)) as u64;
            out.push(SampleEntry { offset: off, size, pts_us });
            off += u64::from(size);
            ticks += u64::from(deltas[sample_idx]);
            sample_idx += 1;
        }
    }
    out
}

fn assert_matches_reference(index: &Mp4AudioIndex, expected: &[SampleEntry]) {
    assert_eq!(index.sample_count() as usize, expected.len());

    // Random access `sample_at`.
    for (i, &exp) in expected.iter().enumerate() {
        assert_eq!(index.sample_at(i as u32), Some(exp), "sample_at({i})");
    }
    assert_eq!(index.sample_at(expected.len() as u32), None);

    // Batched cursor reads across multiple batch sizes.
    for batch_size in [1, 2, 3, 7, 256, 512] {
        let mut cursor = index.cursor_at(0).unwrap();
        let mut got = Vec::new();
        loop {
            let n = index.next_batch(&mut cursor, batch_size, &mut got);
            if n == 0 {
                break;
            }
        }
        assert_eq!(cursor.sample_index() as usize, expected.len());
        assert_eq!(got, expected, "cursor batch_size={batch_size}");
    }

    // Convenience `samples(start, max_count)` slices.
    for start in [0, 1, expected.len() / 2, expected.len().saturating_sub(1), expected.len()] {
        let slice = index.samples(start as u32, 4);
        let end = (start + 4).min(expected.len());
        assert_eq!(slice, &expected[start..end], "samples({start}, 4)");
    }

    // Seek accuracy at every boundary: pts - 1, pts, pts + 1, and extremes.
    let expected_seek = |t: u64| -> usize {
        let last_le = expected.partition_point(|s| s.pts_us <= t).saturating_sub(1);
        let target_pts = expected[last_le].pts_us;
        expected.partition_point(|s| s.pts_us < target_pts)
    };
    let mut probes = vec![0u64, 1, index.duration_us(), index.duration_us().saturating_add(10_000), u64::MAX];
    for s in expected {
        if s.pts_us > 0 {
            probes.push(s.pts_us - 1);
        }
        probes.push(s.pts_us);
        probes.push(s.pts_us.saturating_add(1));
    }
    for t in probes {
        let exp_idx = expected_seek(t);
        let (target, mut cursor) = index.seek_cursor(t);
        assert_eq!(target.sample_index as usize, exp_idx, "seek({t})");
        assert_eq!(target.sample, expected[exp_idx], "seek({t}) entry");
        // Verify streaming from seek_cursor produces the remaining tail verbatim.
        let mut tail = Vec::new();
        index.next_batch(&mut cursor, 5, &mut tail);
        let tail_end = (exp_idx + 5).min(expected.len());
        assert_eq!(tail, &expected[exp_idx..tail_end], "seek_cursor({t}) tail");
    }
}

/// Minimal valid AAC `moov` box for mutation / error tests.
fn simple_aac_moov() -> Vec<u8> {
    // AAC-LC, 44100 Hz (index 4), stereo (2 ch): 00010 0100 0010 000 = 0x12 0x10
    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 128_000, 64_000);
    let stsd = stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]);
    let trak = audio_trak(
        mdhd_v0(44100, 4096),
        &[
            stsd,
            stts_box(&[(4, 1024)]),
            stsc_box(&[(1, 2, 1)]),
            stsz_var(&[300, 310, 320, 330]),
            stco_box(&[1000, 2000]),
        ],
        None,
    );
    box32(b"moov", &[mvhd_v0(1000, 93), trak].concat())
}

// ---------------------------------------------------------------------------
// 1. Reference-table accuracy across AAC, Opus, FLAC, ALAC, and MP3
// ---------------------------------------------------------------------------

#[test]
fn reference_parity_aac_m4b_multi_run_tables() {
    // 19 samples across 5 chunks (including a 0-sample-per-chunk run and a partial final chunk),
    // and 3 stts runs with varying deltas (including a 0-delta run).
    let sizes: Vec<u32> = (0..19).map(|i| 200 + i * 37).collect();
    let stts = [(5, 1024), (2, 0), (11, 1024), (1, 512)];
    let stsc_raw = [(1, 3), (3, 0), (4, 5), (6, 4)];
    let stsc_box_entries = [(1, 3, 1), (3, 0, 1), (4, 5, 1), (6, 4, 1)];
    let chunks = [100u64, 2000, 4000, 5000, 10_000, 20_000, 30_000];
    let stco_u32: Vec<u32> = chunks.iter().map(|&c| c as u32).collect();

    // AAC-LC 44100 Hz stereo
    let asc = [0x12, 0x10];
    let esds = esds_box(0x40, Some(&asc), 96_000, 64_000);
    let stsd = stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]);
    let trak = audio_trak(
        mdhd_v0(44100, 16 * 1024 + 512),
        &[stsd, stts_box(&stts), stsc_box(&stsc_box_entries), stsz_var(&sizes), stco_box(&stco_u32)],
        None,
    );
    let moov = box32(b"moov", &[mvhd_v0(1000, 400), trak].concat());

    let idx = Mp4AudioIndex::parse_moov(&moov).unwrap();
    let info = idx.info();
    assert_eq!(info.codec, AudioCodec::Aac);
    assert_eq!(info.sample_rate, 44100);
    assert_eq!(info.timescale, 44100);
    assert_eq!(info.channels, 2);
    assert_eq!(info.codec_config, asc);
    assert_eq!(info.avg_bitrate, 64_000);
    assert_eq!(info.max_bitrate, 96_000);
    assert_eq!(info.max_sample_size, *sizes.iter().max().unwrap());

    let expected = reference_samples(44100, 0, &stts, &stsc_raw, &chunks, &sizes);
    assert_matches_reference(&idx, &expected);

    // Check tricky 44100 Hz rounding: sample 1 is at 1024 ticks = 23219.95 us -> 23219 us.
    assert_eq!(expected[1].pts_us, 23_219);
    assert_eq!(idx.seek(23_219).sample_index, 1);
    assert_eq!(idx.seek(23_218).sample_index, 0);
}

#[test]
fn reference_parity_opus_flac_alac_and_mp3() {
    let sizes = [400u32, 512, 620, 700, 810];
    let chunks = [512u64, 4096];
    let stsc = [(1, 3, 1), (2, 2, 1)];
    let stsc_ref = [(1, 3), (2, 2)];

    // 1. Opus (`Opus` + `dOps`)
    let dops = dops_box(2, 312, 44100);
    let dops_body = dops[8..].to_vec();
    let opus_moov = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(48000, 4800),
            &[
                stsd_entries(&[sound_entry_v0(b"Opus", 2, 16, 48000, &dops)]),
                stts_box(&[(5, 960)]),
                stsc_box(&stsc),
                stsz_var(&sizes),
                stco_box(&[512, 4096]),
            ],
            None,
        ),
    );
    let idx = Mp4AudioIndex::parse_moov(&opus_moov).unwrap();
    assert_eq!(idx.info().codec, AudioCodec::Opus);
    assert_eq!(idx.info().sample_rate, 48_000);
    assert_eq!(idx.info().channels, 2);
    assert_eq!(idx.info().codec_config, dops_body);
    assert_matches_reference(&idx, &reference_samples(48_000, 0, &[(5, 960)], &stsc_ref, &chunks, &sizes));

    // 2. FLAC (`fLaC` + `dfLa`) at 96 kHz / 24-bit (> 65535 Hz overrides stsd v0!)
    let dfla = dfla_box(96_000, 2, 24);
    let dfla_blocks = dfla[12..].to_vec(); // skip 8-byte header + 4-byte FullBox header
    let flac_moov = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(96_000, 20_480),
            &[
                stsd_entries(&[sound_entry_v0(b"fLaC", 2, 16, 0, &dfla)]),
                stts_box(&[(5, 4096)]),
                stsc_box(&stsc),
                stsz_var(&sizes),
                stco_box(&[512, 4096]),
            ],
            None,
        ),
    );
    let idx = Mp4AudioIndex::parse_moov(&flac_moov).unwrap();
    assert_eq!(idx.info().codec, AudioCodec::Flac);
    assert_eq!(idx.info().sample_rate, 96_000);
    assert_eq!(idx.info().channels, 2);
    assert_eq!(idx.info().bits_per_sample, 24);
    assert_eq!(idx.info().codec_config, dfla_blocks);
    assert_matches_reference(&idx, &reference_samples(96_000, 0, &[(5, 4096)], &stsc_ref, &chunks, &sizes));

    // 3. ALAC (`alac` + `alac` magic cookie) at 192 kHz / 24-bit
    let alac = alac_cookie_box(192_000, 1, 24, 900_000);
    let alac_cookie = alac[12..].to_vec();
    let alac_moov = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(192_000, 20_480),
            &[
                stsd_entries(&[sound_entry_v0(b"alac", 2, 16, 44100, &alac)]),
                stts_box(&[(5, 4096)]),
                stsc_box(&stsc),
                stsz_var(&sizes),
                stco_box(&[512, 4096]),
            ],
            None,
        ),
    );
    let idx = Mp4AudioIndex::parse_moov(&alac_moov).unwrap();
    assert_eq!(idx.info().codec, AudioCodec::Alac);
    assert_eq!(idx.info().sample_rate, 192_000);
    assert_eq!(idx.info().channels, 1);
    assert_eq!(idx.info().bits_per_sample, 24);
    assert_eq!(idx.info().avg_bitrate, 900_000);
    assert_eq!(idx.info().codec_config, alac_cookie);
    assert_matches_reference(&idx, &reference_samples(192_000, 0, &[(5, 4096)], &stsc_ref, &chunks, &sizes));

    // 4. MP3 via `mp4a` OTI 0x6B, OTI 0x69, and `.mp3` sample entry
    for (label, entry) in [
        ("mp4a OTI 0x6B", sound_entry_v0(b"mp4a", 2, 16, 44100, &esds_box(0x6B, None, 192_000, 128_000))),
        ("mp4a OTI 0x69", sound_entry_v0(b"mp4a", 2, 16, 44100, &esds_box(0x69, None, 192_000, 128_000))),
        (".mp3 entry", sound_entry_v0(b".mp3", 2, 16, 44100, &[])),
    ] {
        let mp3_moov = box32(
            b"moov",
            &audio_trak(
                mdhd_v0(44100, 5 * 1152),
                &[
                    stsd_entries(&[entry]),
                    stts_box(&[(5, 1152)]),
                    stsc_box(&stsc),
                    stsz_var(&sizes),
                    stco_box(&[512, 4096]),
                ],
                None,
            ),
        );
        let idx = Mp4AudioIndex::parse_moov(&mp3_moov).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(idx.info().codec, AudioCodec::Mp3, "{label}");
        assert_eq!(idx.info().sample_rate, 44100, "{label}");
        assert_eq!(idx.info().channels, 2, "{label}");
        assert!(idx.info().codec_config.is_empty(), "{label}");
        assert_matches_reference(&idx, &reference_samples(44100, 0, &[(5, 1152)], &stsc_ref, &chunks, &sizes));
    }
}

// ---------------------------------------------------------------------------
// 2. `co64`, 64-bit `largesize` > 4 GB, and `size == 0`
// ---------------------------------------------------------------------------

#[test]
fn co64_over_4gb_and_largesize_and_open_ended_boxes() {
    let base1 = (1u64 << 32) + 4096; // > 4 GiB
    let base2 = 100u64 * 1024 * 1024 * 1024 + 123; // 100 GiB
    let chunks = [base1, base2];
    let sizes = [500u32, 600, 700, 800, 900];
    let stts = [(5, 1024)];
    let stsc = [(1, 3, 1), (2, 2, 1)];

    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 0, 0);
    let stsd = stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]);
    // Use 64-bit `largesize` for `co64`, `stbl`, `trak`, and `moov`, plus `size == 0` for trailing `co64` in variant 2.
    let co64_large = box64(b"co64", &co64_box(&chunks)[8..]);
    let stbl = box64(b"stbl", &[stsd.clone(), stts_box(&stts), stsc_box(&stsc), stsz_var(&sizes), co64_large].concat());
    let minf = box32(b"minf", &stbl);
    let mdia = box32(b"mdia", &[mdhd_v1(44100, 5120), hdlr(b"soun"), minf].concat());
    let trak = box64(b"trak", &mdia);
    let moov_large = box64(b"moov", &[mvhd_v1(1000, 116), trak].concat());

    let idx = Mp4AudioIndex::parse_moov(&moov_large).unwrap();
    let expected = reference_samples(44100, 0, &stts, &[(1, 3), (2, 2)], &chunks, &sizes);
    assert_eq!(expected[0].offset, base1);
    assert_eq!(expected[1].offset, base1 + 500);
    assert_eq!(expected[3].offset, base2);
    assert_eq!(expected[4].offset, base2 + 800);
    assert_matches_reference(&idx, &expected);

    // Also verify `size == 0` ("to end of parent") on both `moov` and a trailing child box (`co64`).
    let co64_open = box_open(b"co64", &co64_box(&chunks)[8..]);
    let stbl_open = box_open(b"stbl", &[stsd, stts_box(&stts), stsc_box(&stsc), stsz_var(&sizes), co64_open].concat());
    let minf_open = box_open(b"minf", &stbl_open);
    let mdia_open = box_open(b"mdia", &[mdhd_v1(44100, 5120), hdlr(b"soun"), minf_open].concat());
    let trak_open = box_open(b"trak", &mdia_open);
    let moov_open = box_open(b"moov", &[mvhd_v1(1000, 116), trak_open].concat());

    let idx2 = Mp4AudioIndex::parse_moov(&moov_open).unwrap();
    assert_matches_reference(&idx2, &expected);

    // A 64-bit `largesize` > 4 GiB inside `moov` (e.g. `(1<<32) + 16`) must NEVER truncate to 16 bytes!
    let mut bad = Vec::new();
    bad.extend_from_slice(&1u32.to_be_bytes());
    bad.extend_from_slice(b"free");
    bad.extend_from_slice(&((1u64 << 32) + 16).to_be_bytes());
    let bad_moov = box32(b"moov", &bad);
    assert!(matches!(Mp4AudioIndex::parse_moov(&bad_moov), Err(Mp4IndexError::Malformed(_))));
}

// ---------------------------------------------------------------------------
// 3. `stsd` v1 & v2 (plus QuickTime `wave` wrapper and trailing NUL padding)
// ---------------------------------------------------------------------------

#[test]
fn stsd_v1_with_wave_and_stsd_v2_f64_rate() {
    // v1 with QuickTime `wave` wrapper around `esds`, plus trailing zero padding.
    let asc = [0x11, 0x90]; // AAC-LC 48000 Hz stereo
    let wave = box32(b"wave", &[box32(b"frma", b"mp4a"), esds_box(0x40, Some(&asc), 0, 0), [0u8; 8].to_vec()].concat());
    let entry_v1 = sound_entry_v1(b"mp4a", 2, 16, 48000, &[wave, [0u8; 8].to_vec()].concat());
    let moov_v1 = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(48000, 2048),
            &[
                stsd_entries(&[entry_v1]),
                stts_box(&[(2, 1024)]),
                stsc_box(&[(1, 2, 1)]),
                stsz_var(&[200, 250]),
                stco_box(&[64]),
            ],
            None,
        ),
    );
    let idx = Mp4AudioIndex::parse_moov(&moov_v1).unwrap();
    assert_eq!(idx.info().codec, AudioCodec::Aac);
    assert_eq!(idx.info().sample_rate, 48_000);
    assert_eq!(idx.info().channels, 2);
    assert_eq!(idx.info().codec_config, asc);

    // v2 with f64 sample rate (96000.0 Hz), 6 channels, 24 bits, and extended `sizeOfStructOnly = 80`.
    let entry_v2 = sound_entry_v2(b".mp3", 96_000.0, 6, 24, 80, &[]);
    let moov_v2 = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(96_000, 2304),
            &[
                stsd_entries(&[entry_v2]),
                stts_box(&[(2, 1152)]),
                stsc_box(&[(1, 2, 1)]),
                stsz_var(&[417, 418]),
                stco_box(&[128]),
            ],
            None,
        ),
    );
    let idx2 = Mp4AudioIndex::parse_moov(&moov_v2).unwrap();
    assert_eq!(idx2.info().codec, AudioCodec::Mp3);
    assert_eq!(idx2.info().sample_rate, 96_000);
    assert_eq!(idx2.info().channels, 6);
    assert_eq!(idx2.info().bits_per_sample, 24);

    // v2 with invalid f64 sample rates (NaN, Infinity, negative, zero) -> Malformed.
    for bad_rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -48_000.0, 0.0, 1e12] {
        let entry = sound_entry_v2(b".mp3", bad_rate, 2, 16, 72, &[]);
        let moov = box32(
            b"moov",
            &audio_trak(
                mdhd_v0(48000, 1152),
                &[
                    stsd_entries(&[entry]),
                    stts_box(&[(1, 1152)]),
                    stsc_box(&[(1, 1, 1)]),
                    stsz_var(&[100]),
                    stco_box(&[64]),
                ],
                None,
            ),
        );
        assert!(matches!(Mp4AudioIndex::parse_moov(&moov), Err(Mp4IndexError::Malformed(_))), "rate={bad_rate}");
    }
}

// ---------------------------------------------------------------------------
// 4. `stsz` `u16` overflow (>= 65,535 B) & constant `sample_size`
// ---------------------------------------------------------------------------

#[test]
fn stsz_u16_overflow_and_uniform_sample_size() {
    let sizes = [0u32, 1, 65_534, 65_535, 65_536, 200_000, 123, 1_500_000, 65_535];
    let chunks = [1000u64, 5_000_000];
    let stsc = [(1, 5, 1), (2, 4, 1)];
    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 0, 0);
    let moov = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, 9 * 1024),
            &[
                stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]),
                stts_box(&[(9, 1024)]),
                stsc_box(&stsc),
                stsz_var(&sizes),
                co64_box(&chunks),
            ],
            None,
        ),
    );
    let idx = Mp4AudioIndex::parse_moov(&moov).unwrap();
    assert_eq!(idx.info().max_sample_size, 1_500_000);
    let expected = reference_samples(44100, 0, &[(9, 1024)], &[(1, 5), (2, 4)], &chunks, &sizes);
    assert_matches_reference(&idx, &expected);

    // Constant `sample_size > 0`: 10,000 samples with 0 bytes allocated for `stsz`!
    let uniform_count = 10_000u32;
    let uniform_size = 512u32;
    let chunk_offsets: Vec<u32> = (0..100).map(|c| 4096 + c * 100 * uniform_size).collect();
    let moov_u = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, uniform_count * 1024),
            &[
                stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]),
                stts_box(&[(uniform_count, 1024)]),
                stsc_box(&[(1, 100, 1)]),
                stsz_uniform(uniform_size, uniform_count),
                stco_box(&chunk_offsets),
            ],
            None,
        ),
    );
    let idx_u = Mp4AudioIndex::parse_moov(&moov_u).unwrap();
    assert_eq!(idx_u.sample_count(), uniform_count);
    assert_eq!(idx_u.info().max_sample_size, uniform_size);
    // Compact table should be tiny: only ~100 u32 chunk offsets + 1 stts + 1 stsc (< 1 KiB).
    assert!(idx_u.sample_table_bytes() < 1024, "bytes={}", idx_u.sample_table_bytes());
    assert_eq!(idx_u.sample_at(0).unwrap().offset, 4096);
    assert_eq!(idx_u.sample_at(99).unwrap().offset, 4096 + 99 * 512);
    assert_eq!(idx_u.sample_at(100).unwrap().offset, 4096 + 100 * 512);
    assert_eq!(idx_u.sample_at(9999).unwrap().offset, 4096 + 9999 * 512);
    assert_eq!(idx_u.sample_at(9999).unwrap().size, uniform_size);
}

// ---------------------------------------------------------------------------
// 5. Gapless delay / padding (`elst` and `iTunSMPB`)
// ---------------------------------------------------------------------------

#[test]
fn gapless_itunsmpb_and_simple_elst() {
    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 0, 0);
    let make_stbl = || {
        vec![
            stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]),
            stts_box(&[(100, 1024)]), // 102,400 ticks at 44100 Hz (~2.322 s)
            stsc_box(&[(1, 100, 1)]),
            stsz_uniform(256, 100),
            stco_box(&[1000]),
        ]
    };

    // 1. `iTunSMPB` alone (FullBox `meta` and headerless QuickTime `meta`)
    let smpb = b" 00000000 00000840 000001C0 0000000000018600 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000";
    for fullbox_meta in [true, false] {
        let moov = box32(
            b"moov",
            &[
                mvhd_v0(44100, 99_840),
                audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), None),
                itunsmpb_udta(smpb, fullbox_meta),
            ]
            .concat(),
        );
        let idx = Mp4AudioIndex::parse_moov(&moov).unwrap();
        assert_eq!(idx.info().encoder_delay, 0x840); // 2112
        assert_eq!(idx.info().encoder_padding, 0x1C0); // 448
    }

    // 2. 1-entry `elst` (v0 & v1) with priming delay 2112 & end padding 448 (exact timescale = 44100).
    for edts in [elst_v0(&[(99_840, 2112, 1, 0)]), elst_v1(&[(99_840, 2112, 1, 0)])] {
        let moov = box32(
            b"moov",
            &[mvhd_v0(44100, 99_840), audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), Some(edts))].concat(),
        );
        let idx = Mp4AudioIndex::parse_moov(&moov).unwrap();
        assert_eq!(idx.info().encoder_delay, 2112);
        assert_eq!(idx.info().encoder_padding, 448);
    }

    // 3. 1-entry `elst` with coarse `mvhd.timescale = 1000` (1 ms rounding slop when segment_duration rounds up).
    let moov_coarse = box32(
        b"moov",
        &[mvhd_v0(1000, 2323), audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), Some(elst_v0(&[(2323, 0, 1, 0)])))]
            .concat(),
    );
    let idx_coarse = Mp4AudioIndex::parse_moov(&moov_coarse).unwrap();
    assert_eq!(idx_coarse.info().encoder_delay, 0);
    assert_eq!(idx_coarse.info().encoder_padding, 0);

    // 4. Both `iTunSMPB` AND `elst`: `iTunSMPB` wins without double-counting.
    let moov_both = box32(
        b"moov",
        &[
            mvhd_v0(1000, 2264),
            audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), Some(elst_v0(&[(2264, 2112, 1, 0)]))),
            itunsmpb_udta(smpb, true),
        ]
        .concat(),
    );
    let idx_both = Mp4AudioIndex::parse_moov(&moov_both).unwrap();
    assert_eq!(idx_both.info().encoder_delay, 2112);
    assert_eq!(idx_both.info().encoder_padding, 448);

    // 5. 2-entry `elst`: 500 ms empty edit + media segment with 1024 priming delay.
    let edts2 = elst_v0(&[(500, -1, 1, 0), (2299, 1024, 1, 0)]);
    let moov2 =
        box32(b"moov", &[mvhd_v0(1000, 2799), audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), Some(edts2))].concat());
    let idx2 = Mp4AudioIndex::parse_moov(&moov2).unwrap();
    assert_eq!(idx2.info().encoder_delay, 1024);
    assert_eq!(idx2.sample_at(0).unwrap().pts_us, 500_000);
    assert_eq!(idx2.seek(0).sample_index, 0);
    assert_eq!(idx2.seek(499_999).sample_index, 0);
    assert_eq!(idx2.seek(500_000).sample_index, 0);
    assert_eq!(idx2.seek(500_000 + 23_219).sample_index, 1);
    assert_eq!(idx2.duration_us(), 500_000 + (102_400u128 * 1_000_000 / 44_100) as u64);

    // 6. `iTunSMPB` directly under `moov/meta/ilst` (no `udta`) and `elst` with `mdhd.timescale != sample_rate`.
    let meta_direct = {
        let mean = full_box(b"mean", 0, [0; 3], b"com.apple.iTunes");
        let name = full_box(b"name", 0, [0; 3], b"iTunSMPB");
        let mut data_body = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data_body.extend_from_slice(smpb);
        let ilst = box32(b"ilst", &box32(b"----", &[mean, name, box32(b"data", &data_body)].concat()));
        full_box(b"meta", 0, [0; 3], &ilst)
    };
    let moov_meta = box32(
        b"moov",
        &[mvhd_v0(44100, 99_840), audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), None), meta_direct].concat(),
    );
    let idx_meta = Mp4AudioIndex::parse_moov(&moov_meta).unwrap();
    assert_eq!((idx_meta.info().encoder_delay, idx_meta.info().encoder_padding), (2112, 448));

    // `mdhd.timescale = 96_000` while AAC `sample_rate = 48_000` (2:1 scaling of `elst` delay/padding).
    let esds_48k = esds_box(0x40, Some(&[0x11, 0x90]), 0, 0); // AAC-LC 48 kHz stereo
    let stbl_96k = vec![
        stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 48000, &esds_48k)]),
        stts_box(&[(20, 2048)]), // 40,960 ticks at 96 kHz
        stsc_box(&[(1, 20, 1)]),
        stsz_uniform(256, 20),
        stco_box(&[1000]),
    ];
    let moov_scaled = box32(
        b"moov",
        &[
            mvhd_v0(96_000, 38_000),
            audio_trak(mdhd_v0(96_000, 40_960), &stbl_96k, Some(elst_v0(&[(38_000, 2048, 1, 0)]))),
        ]
        .concat(),
    );
    let idx_scaled = Mp4AudioIndex::parse_moov(&moov_scaled).unwrap();
    assert_eq!(idx_scaled.info().sample_rate, 48_000);
    assert_eq!(idx_scaled.info().timescale, 96_000);
    assert_eq!(idx_scaled.info().encoder_delay, 1024); // 2048 * 48000 / 96000
    assert_eq!(idx_scaled.info().encoder_padding, 456); // (40960 - 40048) * 48000 / 96000 = 912 / 2

    // 7. Oversized or non-ASCII `iTunSMPB` is safely ignored (no panic, no error).
    let huge_smpb = vec![b'0'; 512];
    let moov_bad_smpb = box32(
        b"moov",
        &[
            mvhd_v0(44100, 102_400),
            audio_trak(mdhd_v0(44100, 102_400), &make_stbl(), None),
            itunsmpb_udta(&huge_smpb, true),
        ]
        .concat(),
    );
    let idx_bad = Mp4AudioIndex::parse_moov(&moov_bad_smpb).unwrap();
    assert_eq!((idx_bad.info().encoder_delay, idx_bad.info().encoder_padding), (0, 0));

    // 8. Explicit hierarchical HE-AAC v1 (`aot == 5`, core 22050 Hz -> ext 44100 Hz, stereo, core AOT 2):
    // must use the 44100 Hz extension rate for both `sample_rate` and `elst` gapless scaling.
    // Bits: 00101 (5) 0111 (22050) 0010 (2 ch) 0100 (44100) 00010 (AAC-LC) 00 = 0x2B, 0x92, 0x08.
    let he_esds = esds_box(0x40, Some(&[0x2B, 0x92, 0x08]), 0, 0);
    let he_stbl = vec![
        stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 22050, &he_esds)]),
        stts_box(&[(20, 2048)]),
        stsc_box(&[(1, 20, 1)]),
        stsz_uniform(256, 20),
        stco_box(&[1000]),
    ];
    let he_moov = box32(
        b"moov",
        &[mvhd_v0(44100, 38_000), audio_trak(mdhd_v0(44100, 40_960), &he_stbl, Some(elst_v0(&[(38_000, 2048, 1, 0)])))]
            .concat(),
    );
    let idx_he = Mp4AudioIndex::parse_moov(&he_moov).unwrap();
    assert_eq!(idx_he.info().sample_rate, 44_100);
    assert_eq!(idx_he.info().channels, 2);
    assert_eq!(idx_he.info().encoder_delay, 2048);
    assert_eq!(idx_he.info().encoder_padding, 912);
}

// ---------------------------------------------------------------------------
// 6. `Unsupported` rejection & M4B non-audio companion tracks
// ---------------------------------------------------------------------------

#[test]
fn m4b_with_chapter_text_and_cover_video_tracks_is_accepted() {
    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 0, 0);
    let stss_all = full_box(b"stss", 0, [0; 3], &[2u32.to_be_bytes(), 1u32.to_be_bytes(), 2u32.to_be_bytes()].concat());
    let soun = audio_trak(
        mdhd_v0(44100, 2048),
        &[
            stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]),
            stts_box(&[(2, 1024)]),
            stss_all,
            stsc_box(&[(1, 2, 1)]),
            stsz_var(&[300, 320]),
            stco_box(&[1000]),
        ],
        None,
    );
    // Chapter text track (`text`), subtitle track (`sbtl`), and MJPEG cover track (`vide`)
    // — even with unsupported sample entries, `stz2`, or weird `mdhd` on those non-audio tracks.
    let make_non_audio = |handler: &[u8; 4], sample_kind: &[u8; 4]| {
        let entry = box32(sample_kind, &[0u8; 32]);
        let stbl = box32(b"stbl", &[stsd_entries(&[entry]), full_box(b"stz2", 0, [0; 3], &[0; 8])].concat());
        let odd_mdhd = full_box(b"mdhd", 2, [0; 3], &[0; 16]);
        box32(b"trak", &box32(b"mdia", &[odd_mdhd, hdlr(handler), box32(b"minf", &stbl)].concat()))
    };
    let moov = box32(
        b"moov",
        &[
            mvhd_v0(1000, 46),
            make_non_audio(b"text", b"tx3g"),
            soun,
            make_non_audio(b"sbtl", b"tx3g"),
            make_non_audio(b"vide", b"jpeg"),
        ]
        .concat(),
    );

    let idx = Mp4AudioIndex::parse_moov(&moov).unwrap();
    assert_eq!(idx.sample_count(), 2);
    assert_eq!(idx.info().codec, AudioCodec::Aac);
}

#[test]
fn unsupported_cases_return_typed_reasons() {
    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 0, 0);
    let make_soun = |stsd: Vec<u8>, extra_stbl: Vec<u8>, edts: Option<Vec<u8>>| {
        let mut parts =
            vec![stsd, stts_box(&[(10, 1024)]), stsc_box(&[(1, 10, 1)]), stsz_uniform(200, 10), stco_box(&[500])];
        if !extra_stbl.is_empty() {
            parts.push(extra_stbl);
        }
        audio_trak(mdhd_v0(44100, 10 * 1024), &parts, edts)
    };
    let valid_stsd = stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]);

    // 1. Fragmented (`mvex`) — even when `trak` has empty sample tables (real fMP4 layout!)
    let empty_fmp4_trak = audio_trak(
        mdhd_v0(44100, 0),
        &[valid_stsd.clone(), stts_box(&[]), stsc_box(&[]), stsz_var(&[]), stco_box(&[])],
        None,
    );
    let fmp4_after = box32(b"moov", &[mvhd_v0(1000, 0), empty_fmp4_trak.clone(), box32(b"mvex", &[0; 16])].concat());
    let fmp4_before = box32(b"moov", &[box32(b"mvex", &[0; 16]), empty_fmp4_trak].concat());
    for (label, bytes) in [("mvex after trak", fmp4_after), ("mvex before trak", fmp4_before)] {
        let err = Mp4AudioIndex::parse_moov(&bytes).unwrap_err();
        assert_eq!(err, Mp4IndexError::Unsupported(UnsupportedReason::Fragmented), "{label}");
        assert!(err.is_fragmented(), "{label}");
    }

    // 2. Encrypted (`enca`, `aavd`, `drms`, `drmi`, `sinf`, `adrm`, `sinf` inside `wave`)
    for (label, stsd) in [
        ("enca", stsd_entries(&[sound_entry_v0(b"enca", 2, 16, 44100, &[])])),
        ("aavd", stsd_entries(&[sound_entry_v0(b"aavd", 2, 16, 44100, &[])])),
        ("drms", stsd_entries(&[sound_entry_v0(b"drms", 2, 16, 44100, &[])])),
        ("drmi", stsd_entries(&[sound_entry_v0(b"drmi", 2, 16, 44100, &[])])),
        (
            "mp4a + sinf",
            stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &[esds.clone(), box32(b"sinf", &[0; 8])].concat())]),
        ),
        ("alac + adrm", stsd_entries(&[sound_entry_v0(b"alac", 2, 16, 44100, &box32(b"adrm", &[0; 8]))])),
        (
            "wave + sinf",
            stsd_entries(&[sound_entry_v1(b"mp4a", 2, 16, 44100, &box32(b"wave", &box32(b"sinf", &[0; 8])))]),
        ),
    ] {
        let moov = box32(b"moov", &make_soun(stsd, Vec::new(), None));
        assert_eq!(
            Mp4AudioIndex::parse_moov(&moov).unwrap_err(),
            Mp4IndexError::Unsupported(UnsupportedReason::Encrypted),
            "{label}"
        );
    }
    let senc_moov = box32(b"moov", &make_soun(valid_stsd.clone(), full_box(b"senc", 0, [0; 3], &[0; 4]), None));
    assert_eq!(
        Mp4AudioIndex::parse_moov(&senc_moov).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::Encrypted),
        "stbl senc"
    );

    // 3. Zero or multiple `soun` tracks
    let empty_moov = box32(b"moov", &mvhd_v0(1000, 0));
    assert_eq!(
        Mp4AudioIndex::parse_moov(&empty_moov).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::AudioTrackCount)
    );
    let two_audio = box32(
        b"moov",
        &[make_soun(valid_stsd.clone(), Vec::new(), None), make_soun(valid_stsd.clone(), Vec::new(), None)].concat(),
    );
    assert_eq!(
        Mp4AudioIndex::parse_moov(&two_audio).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::AudioTrackCount)
    );

    // 4. Complex `elst`
    for (label, edts) in [
        ("3 entries", elst_v0(&[(100, -1, 1, 0), (100, 0, 1, 0), (100, 50, 1, 0)])),
        ("rate != 1", elst_v0(&[(10_240, 0, 2, 0)])),
        ("rate frac != 0", elst_v0(&[(10_240, 0, 1, 1)])),
        ("single empty edit", elst_v0(&[(1000, -1, 1, 0)])),
        ("two media segments", elst_v0(&[(5000, 0, 1, 0), (5000, 5000, 1, 0)])),
        ("media then empty", elst_v0(&[(5000, 0, 1, 0), (1000, -1, 1, 0)])),
        ("large start skip", elst_v0(&[(1000, 9000, 1, 0)])),
        ("large end trim", elst_v0(&[(1000, 0, 1, 0)])),
    ] {
        let moov =
            box32(b"moov", &[mvhd_v0(44100, 10_240), make_soun(valid_stsd.clone(), Vec::new(), Some(edts))].concat());
        assert_eq!(
            Mp4AudioIndex::parse_moov(&moov).unwrap_err(),
            Mp4IndexError::Unsupported(UnsupportedReason::ComplexEditList),
            "{label}"
        );
    }

    // 5. Unsupported codecs
    for (label, stsd) in [
        ("ac-3", stsd_entries(&[sound_entry_v0(b"ac-3", 6, 16, 48000, &[])])),
        ("ec-3", stsd_entries(&[sound_entry_v0(b"ec-3", 6, 16, 48000, &[])])),
        ("lpcm", stsd_entries(&[sound_entry_v0(b"lpcm", 2, 16, 44100, &[])])),
        ("mp4a vorbis OTI 0xDD", stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds_box(0xDD, None, 0, 0))])),
    ] {
        let moov = box32(b"moov", &make_soun(stsd, Vec::new(), None));
        assert_eq!(
            Mp4AudioIndex::parse_moov(&moov).unwrap_err(),
            Mp4IndexError::Unsupported(UnsupportedReason::Codec),
            "{label}"
        );
    }

    // 6. Unsupported sample tables: `stz2`, multi-entry `stsd`, `sample_desc_index = 2`, non-zero `ctts`.
    let stz2_moov = box32(b"moov", &make_soun(valid_stsd.clone(), full_box(b"stz2", 0, [0; 3], &[0; 8]), None));
    assert_eq!(
        Mp4AudioIndex::parse_moov(&stz2_moov).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::SampleTable)
    );

    let multi_stsd =
        stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds), sound_entry_v0(b".mp3", 2, 16, 44100, &[])]);
    let multi_stsd_moov = box32(b"moov", &make_soun(multi_stsd, Vec::new(), None));
    assert_eq!(
        Mp4AudioIndex::parse_moov(&multi_stsd_moov).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::SampleTable)
    );

    let bad_sdi_trak = audio_trak(
        mdhd_v0(44100, 1024),
        &[valid_stsd.clone(), stts_box(&[(1, 1024)]), stsc_box(&[(1, 1, 2)]), stsz_var(&[200]), stco_box(&[500])],
        None,
    );
    assert_eq!(
        Mp4AudioIndex::parse_moov(&box32(b"moov", &bad_sdi_trak)).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::SampleTable)
    );

    let ctts = full_box(b"ctts", 0, [0; 3], &[1u32.to_be_bytes(), 1u32.to_be_bytes(), 512u32.to_be_bytes()].concat());
    let ctts_moov = box32(b"moov", &make_soun(valid_stsd.clone(), ctts, None));
    assert_eq!(
        Mp4AudioIndex::parse_moov(&ctts_moov).unwrap_err(),
        Mp4IndexError::Unsupported(UnsupportedReason::SampleTable)
    );

    for (label, stss_payload) in [
        ("empty stss", 0u32.to_be_bytes().to_vec()),
        ("sparse stss", [2u32.to_be_bytes(), 1u32.to_be_bytes(), 5u32.to_be_bytes()].concat()),
    ] {
        let stss = full_box(b"stss", 0, [0; 3], &stss_payload);
        let moov = box32(b"moov", &make_soun(valid_stsd.clone(), stss, None));
        assert_eq!(
            Mp4AudioIndex::parse_moov(&moov).unwrap_err(),
            Mp4IndexError::Unsupported(UnsupportedReason::SampleTable),
            "{label}"
        );
    }
}

// ---------------------------------------------------------------------------
// 7. Hostile, truncated, malformed, huge-count, oversized, and overflow inputs
// ---------------------------------------------------------------------------

#[test]
fn truncated_every_prefix_never_panics() {
    let valid = simple_aac_moov();
    assert!(Mp4AudioIndex::parse_moov(&valid).is_ok());
    for len in 0..valid.len() {
        let res = Mp4AudioIndex::parse_moov(&valid[..len]);
        assert!(res.is_err(), "prefix len {len} should fail");
    }
    // Also test `parse_moov_body` on every prefix of the body.
    let body = &valid[8..];
    assert!(Mp4AudioIndex::parse_moov_body(body).is_ok());
    for len in 0..body.len() {
        assert!(Mp4AudioIndex::parse_moov_body(&body[..len]).is_err(), "body prefix len {len}");
    }
}

#[test]
fn oversized_moov_too_deep_too_many_atoms_and_overflows() {
    // 1. Oversized `moov` (> MAX_MOOV_BYTES)
    let too_big = vec![0u8; MAX_MOOV_BYTES + 1];
    assert!(matches!(Mp4AudioIndex::parse_moov(&too_big), Err(Mp4IndexError::Malformed(_))));
    assert!(matches!(Mp4AudioIndex::parse_moov_body(&too_big), Err(Mp4IndexError::Malformed(_))));

    // 2. Too deeply nested `wave` containers inside `stsd` (> MAX_DEPTH)
    let esds = esds_box(0x40, Some(&[0x12, 0x10]), 0, 0);
    let mut deep_wave = esds.clone();
    for _ in 0..=MAX_DEPTH {
        deep_wave = box32(b"wave", &deep_wave);
    }
    let deep_stsd = stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &deep_wave)]);
    let deep = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, 1024),
            &[deep_stsd, stts_box(&[(1, 1024)]), stsc_box(&[(1, 1, 1)]), stsz_uniform(100, 1), stco_box(&[100])],
            None,
        ),
    );
    assert!(matches!(Mp4AudioIndex::parse_moov(&deep), Err(Mp4IndexError::Malformed(_))));

    // 3. Too many atoms (> MAX_ATOMS)
    let crowd = box32(b"free", &[]).repeat(MAX_ATOMS as usize + 1);
    let crowded = box32(b"moov", &crowd);
    assert!(matches!(Mp4AudioIndex::parse_moov(&crowded), Err(Mp4IndexError::Malformed(_))));

    let stsd = stsd_entries(&[sound_entry_v0(b"mp4a", 2, 16, 44100, &esds)]);

    // 4. Huge `stsz` count (> MAX_SAMPLES) with uniform size (no huge payload needed!)
    let huge_stsz = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, 1024),
            &[
                stsd.clone(),
                stts_box(&[(1, 1024)]),
                stsc_box(&[(1, 1, 1)]),
                stsz_uniform(100, MAX_SAMPLES as u32 + 1),
                stco_box(&[100]),
            ],
            None,
        ),
    );
    assert!(matches!(Mp4AudioIndex::parse_moov(&huge_stsz), Err(Mp4IndexError::Malformed(_))));

    // 5. Huge `stsz` variable count claiming u32::MAX entries in a tiny box (bounded allocation!)
    let lie_stsz = full_box(b"stsz", 0, [0; 3], &[0u32.to_be_bytes(), u32::MAX.to_be_bytes()].concat());
    let lie_moov = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, 1024),
            &[stsd.clone(), stts_box(&[(1, 1024)]), stsc_box(&[(1, 1, 1)]), lie_stsz, stco_box(&[100])],
            None,
        ),
    );
    assert!(matches!(Mp4AudioIndex::parse_moov(&lie_moov), Err(Mp4IndexError::Malformed(_))));

    // 6. Huge declared entry counts in `stts`, `stsc`, `stco`, `co64` (bounded allocation!) and short `stts`.
    for (label, bad_stbl) in [
        (
            "stts u32::MAX entries",
            vec![
                stsd.clone(),
                full_box(b"stts", 0, [0; 3], &u32::MAX.to_be_bytes()),
                stsc_box(&[(1, 1, 1)]),
                stsz_uniform(100, 1),
                stco_box(&[100]),
            ],
        ),
        (
            "stsc u32::MAX entries",
            vec![
                stsd.clone(),
                stts_box(&[(1, 1024)]),
                full_box(b"stsc", 0, [0; 3], &u32::MAX.to_be_bytes()),
                stsz_uniform(100, 1),
                stco_box(&[100]),
            ],
        ),
        (
            "stco u32::MAX entries",
            vec![
                stsd.clone(),
                stts_box(&[(1, 1024)]),
                stsc_box(&[(1, 1, 1)]),
                stsz_uniform(100, 1),
                full_box(b"stco", 0, [0; 3], &u32::MAX.to_be_bytes()),
            ],
        ),
        (
            "co64 u32::MAX entries",
            vec![
                stsd.clone(),
                stts_box(&[(1, 1024)]),
                stsc_box(&[(1, 1, 1)]),
                stsz_uniform(100, 1),
                full_box(b"co64", 0, [0; 3], &u32::MAX.to_be_bytes()),
            ],
        ),
        (
            "stts shorter than stsz",
            vec![stsd.clone(), stts_box(&[(2, 1024)]), stsc_box(&[(1, 4, 1)]), stsz_uniform(100, 4), stco_box(&[100])],
        ),
        (
            "stss u32::MAX entries",
            vec![
                stsd.clone(),
                stts_box(&[(1, 1024)]),
                full_box(b"stss", 0, [0; 3], &u32::MAX.to_be_bytes()),
                stsc_box(&[(1, 1, 1)]),
                stsz_uniform(100, 1),
                stco_box(&[100]),
            ],
        ),
        (
            "alac cookie non-zero flags",
            vec![
                stsd_entries(&[sound_entry_v0(b"alac", 2, 16, 44100, &full_box(b"alac", 0, [0, 0, 36], &[0; 24]))]),
                stts_box(&[(1, 4096)]),
                stsc_box(&[(1, 1, 1)]),
                stsz_uniform(100, 1),
                stco_box(&[100]),
            ],
        ),
    ] {
        let moov = box32(b"moov", &audio_trak(mdhd_v0(44100, 4096), &bad_stbl, None));
        assert!(matches!(Mp4AudioIndex::parse_moov(&moov), Err(Mp4IndexError::Malformed(_))), "{label}");
    }

    // 7. `co64` sample offset + size `u64` overflow!
    let overflow_co64 = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, 2048),
            &[
                stsd.clone(),
                stts_box(&[(2, 1024)]),
                stsc_box(&[(1, 2, 1)]),
                stsz_var(&[100, 100]),
                co64_box(&[u64::MAX - 150]),
            ],
            None,
        ),
    );
    assert!(matches!(Mp4AudioIndex::parse_moov(&overflow_co64), Err(Mp4IndexError::Malformed(_))));

    // 8. `stsc` malformed cases: first_chunk == 0, non-monotonic, covers fewer samples than stsz.
    for (label, stsc) in [
        ("first_chunk 0", stsc_box(&[(0, 4, 1)])),
        ("non-monotonic", stsc_box(&[(1, 2, 1), (1, 2, 1)])),
        ("does not start at 1", stsc_box(&[(2, 4, 1)])),
        ("too few samples", stsc_box(&[(1, 2, 1)])),
    ] {
        let moov = box32(
            b"moov",
            &audio_trak(
                mdhd_v0(44100, 4096),
                &[stsd.clone(), stts_box(&[(4, 1024)]), stsc, stsz_uniform(100, 4), stco_box(&[100])],
                None,
            ),
        );
        assert!(matches!(Mp4AudioIndex::parse_moov(&moov), Err(Mp4IndexError::Malformed(_))), "{label}");
    }

    // 9. Bad atom headers: size < 8, largesize < 16, wrong outer box kind.
    assert!(matches!(
        Mp4AudioIndex::parse_moov(&[0, 0, 0, 4, b'm', b'o', b'o', b'v']),
        Err(Mp4IndexError::Malformed(_))
    ));
    assert!(matches!(
        Mp4AudioIndex::parse_moov(&[0, 0, 0, 1, b'm', b'o', b'o', b'v', 0, 0, 0, 0, 0, 0, 0, 12]),
        Err(Mp4IndexError::Malformed(_))
    ));
    assert!(matches!(Mp4AudioIndex::parse_moov(&box32(b"ftyp", b"M4B ")), Err(Mp4IndexError::Malformed(_))));

    // 10. Large single-chunk track iterated via cursor in 256-sample batches (verifies O(count) cursor).
    let n = 2_000u32;
    let sizes: Vec<u32> = (0..n).map(|i| 100 + (i % 500)).collect();
    let single_chunk = box32(
        b"moov",
        &audio_trak(
            mdhd_v0(44100, n * 1024),
            &[stsd, stts_box(&[(n, 1024)]), stsc_box(&[(1, n, 1)]), stsz_var(&sizes), stco_box(&[8192])],
            None,
        ),
    );
    let idx = Mp4AudioIndex::parse_moov(&single_chunk).unwrap();
    let mut cursor = idx.cursor_at(0).unwrap();
    let mut all = Vec::new();
    while idx.next_batch(&mut cursor, 256, &mut all) > 0 {}
    assert_eq!(all.len(), n as usize);
    let mut expected_off = 8192u64;
    for (i, s) in all.iter().enumerate() {
        assert_eq!(s.offset, expected_off);
        assert_eq!(s.size, sizes[i]);
        expected_off += u64::from(sizes[i]);
    }
}
