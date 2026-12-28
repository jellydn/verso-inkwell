//! Re-encode only the diagnostic fields of AOSP system/core's
//! debuggerd/proto/tombstone.proto. Unknown messages are opaque. The only
//! recursive path beyond one level is Tombstone → map entry → Thread → Frame.
//! Field 15 is causes (including memory errors), 16 is the thread map.

use verso_core::report::Redactor;

const INPUT_LIMIT: usize = 8 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 256 * 1024;

/// Keep complete fields before the Android read cap. A malformed trace
/// otherwise contributes no attachment.
pub(super) fn filter(raw: &[u8], redactor: &Redactor) -> Option<Vec<u8>> {
    let raw = &raw[..raw.len().min(INPUT_LIMIT)];
    let out = Message::Tombstone.scrub(raw, Some(redactor), OUTPUT_LIMIT).ok()?;
    (!out.is_empty()).then_some(out)
}

/// On retry check that every field survived the allowlist. Text was
/// already redacted, including possible matches in a process or .so name.
pub(super) fn valid_filtered(bytes: &[u8]) -> bool {
    !bytes.is_empty() && Message::Tombstone.scrub(bytes, None, OUTPUT_LIMIT).is_ok_and(|out| out == bytes)
}

#[derive(Clone, Copy, PartialEq)]
enum Message {
    Tombstone,
    Signal,
    Entry,
    Thread,
    Frame,
}

impl Message {
    fn scrub(self, mut raw: &[u8], redactor: Option<&Redactor>, limit: usize) -> Result<Vec<u8>, Invalid> {
        use Message::*;
        use Value::*;

        let capped = self == Tombstone && raw.len() == INPUT_LIMIT;
        let mut out = Vec::new();
        let mut saw_process = false;
        let mut library = false;
        while !raw.is_empty() {
            let (number, value) = match field(&mut raw) {
                Err(Invalid::Short) if capped => break,
                result => result?,
            };
            let before = out.len();
            // Reserve up to two tag bytes and three length bytes so a
            // long backtrace can still fit inside its map entry.
            let remaining = limit.saturating_sub(before + 5);
            match (self, number, value) {
                // Architecture, pid, tid. Signal number, code and fault address.
                // Map key, thread id, frame relative PC and function offset.
                (Tombstone, 1 | 5 | 6, Int(n))
                | (Signal, 1 | 3 | 8 | 9, Int(n))
                | (Entry | Thread, 1, Int(n))
                | (Frame, 1 | 5, Int(n)) => {
                    put_varint(&mut out, number << 3);
                    put_varint(&mut out, n);
                }
                (Tombstone, 10, Bytes(data)) => append(&mut out, number, &Signal.scrub(data, redactor, remaining)?),
                (Tombstone, 16, Bytes(data)) => append(&mut out, number, &Entry.scrub(data, redactor, remaining)?),
                (Entry, 2, Bytes(data)) => append(&mut out, number, &Thread.scrub(data, redactor, remaining)?),
                (Thread, 4, Bytes(data)) => append(&mut out, number, &Frame.scrub(data, redactor, remaining)?),
                // Fingerprint, first command_line only, abort message, signal
                // names, thread name, function name, file name and build ID.
                (Tombstone, 2 | 9 | 14, Bytes(data))
                | (Signal, 2 | 4, Bytes(data))
                | (Thread, 2, Bytes(data))
                | (Frame, 4 | 6 | 8, Bytes(data)) => {
                    if self == Tombstone && number == 9 && std::mem::replace(&mut saw_process, true) {
                        continue;
                    }
                    // Never clip a string before redaction.
                    if data.len() > OUTPUT_LIMIT {
                        continue;
                    }
                    let mut text = std::str::from_utf8(data).map_err(|_| Invalid::Wire)?;
                    if self == Tombstone && number == 9 {
                        text = text.split(['\0', ' ']).next().unwrap_or_default();
                        let process = if redactor.is_none() { text.replace("<redacted>", "") } else { text.to_owned() };
                        if !process.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:".contains(&b)) {
                            continue;
                        }
                    }
                    if !(self == Tombstone && number == 14) && text.chars().any(char::is_control) {
                        return Err(Invalid::Wire);
                    }
                    if self == Frame && number == 6 {
                        text = text.rsplit('/').next().unwrap_or_default();
                        if !(text.ends_with(".so") || redactor.is_none() && text.contains("<redacted>")) {
                            continue;
                        }
                        library = true;
                    }
                    if let Some(redactor) = redactor {
                        append(&mut out, number, redactor.redact(text).as_bytes());
                    } else {
                        append(&mut out, number, text.as_bytes());
                    }
                }
                _ => {}
            }
            if out.len() > limit {
                out.truncate(if self == Frame { 0 } else { before });
                break;
            }
        }
        if self == Frame && !library {
            out.clear();
        }
        Ok(out)
    }
}

#[derive(Debug)]
enum Invalid {
    Short,
    Wire,
}

enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn field<'a>(raw: &mut &'a [u8]) -> Result<(u64, Value<'a>), Invalid> {
    let tag = varint(raw)?;
    let number = tag >> 3;
    if number == 0 || tag > u32::MAX as u64 {
        return Err(Invalid::Wire);
    }
    let value = match tag & 7 {
        0 => Value::Int(varint(raw)?),
        2 => {
            let len = i32::try_from(varint(raw)?).map_err(|_| Invalid::Wire)?;
            Value::Bytes(raw.split_off(..len as usize).ok_or(Invalid::Short)?)
        }
        wire @ (1 | 5) => {
            raw.split_off(..if wire == 1 { 8 } else { 4 }).ok_or(Invalid::Short)?;
            Value::Fixed
        }
        _ => return Err(Invalid::Wire), // including deprecated start/end groups
    };
    Ok((number, value))
}

fn varint(raw: &mut &[u8]) -> Result<u64, Invalid> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let byte = raw.split_off_first().ok_or(Invalid::Short)?;
        if shift == 63 && *byte > 1 {
            return Err(Invalid::Wire);
        }
        n |= u64::from(byte & 127) << shift;
        if *byte < 128 {
            return Ok(n);
        }
    }
    Err(Invalid::Wire)
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn append(out: &mut Vec<u8>, number: u64, bytes: &[u8]) {
    if !bytes.is_empty() {
        put_varint(out, number << 3 | 2);
        put_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(number: u64, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        append(&mut out, number, data);
        out
    }

    fn thread(fields: &[u8]) -> Vec<u8> {
        bytes(16, &[vec![8, 12], bytes(2, fields)].concat())
    }

    #[test]
    fn reconstructs_the_thread_map_and_signal_without_private_fields() {
        let private = b"private";
        let header = [vec![8, 1], bytes(2, b"build"), vec![40, 11, 48, 12], bytes(9, b"app.versoreader")].concat();
        let signal = [vec![8, 11], bytes(2, b"SIGSEGV"), vec![24, 1], bytes(4, b"SEGV_MAPERR")].concat();
        let name = [vec![8, 12], bytes(2, b"verso-book")].concat();
        let frame = [vec![8, 0x81, 1], bytes(4, b"render"), vec![40, 3], bytes(8, b"abcd")].concat();
        let raw_frame =
            [frame.clone(), vec![16, 42, 24, 51], bytes(6, b"/data/private/base.apk!libverso_mobile.so")].concat();
        let raw = [
            header.clone(),
            bytes(9, private),
            bytes(10, &[signal.clone(), bytes(10, private)].concat()),
            bytes(14, b"failed: token"),
            bytes(15, private),
            thread(
                &[
                    name.clone(),
                    bytes(3, private),
                    bytes(4, &raw_frame),
                    bytes(5, private),
                    bytes(4, &bytes(6, b"/storage/private.epub")),
                ]
                .concat(),
            ),
            bytes(17, private),
            bytes(18, private),
            bytes(19, private),
        ]
        .concat();
        let expected = [
            header,
            bytes(10, &signal),
            bytes(14, b"failed: <redacted>"),
            thread(&[name, bytes(4, &[frame, bytes(6, b"base.apk!libverso_mobile.so")].concat())].concat()),
        ]
        .concat();
        assert!(!valid_filtered(&raw));
        assert!(valid_filtered(&expected));
        assert!(valid_filtered(&filter(&raw, &Redactor::new(&["app", "so"], &[])).unwrap()));
        assert_eq!(filter(&raw, &Redactor::new(&["token"], &[])), Some(expected));
    }

    #[test]
    fn salvages_complete_fields_at_the_read_cap_and_emits_a_parseable_prefix_at_the_output_cap() {
        let redact = Redactor::default();
        let mut raw = vec![8, 1];
        put_varint(&mut raw, 19 << 3 | 2);
        put_varint(&mut raw, INPUT_LIMIT as u64);
        raw.resize(INPUT_LIMIT, 0);
        assert_eq!(filter(&raw, &redact), Some(vec![8, 1]));

        let frame = bytes(4, &bytes(6, b"libverso_mobile.so"));
        let raw = thread(&frame.repeat(OUTPUT_LIMIT / frame.len() + 1));
        let result = filter(&raw, &redact).unwrap();
        assert!((OUTPUT_LIMIT - 64..=OUTPUT_LIMIT).contains(&result.len()));
        assert_eq!(filter(&result, &redact), Some(result));
    }

    #[test]
    fn malformed_tags_lengths_groups_and_nested_messages_are_rejected() {
        let mut nested = bytes(2, b"private");
        for _ in 0..500 {
            nested = bytes(2, &nested)
        }
        let mut overflow = vec![8];
        overflow.extend([255; 9]);
        overflow.push(2);
        for raw in [
            vec![0],
            vec![8, 128],
            vec![18, 255, 1],
            vec![11],
            vec![12],
            thread(&[35]),
            vec![255; 11],
            overflow,
            thread(&nested),
        ] {
            assert_eq!(filter(&raw, &Redactor::default()), None);
        }
    }
}
