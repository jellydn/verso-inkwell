//! The text encodings of audio tags and chapter titles, and the cap on what
//! is kept of them.

use std::borrow::Cow;

use super::MAX_TEXT;

/// `text` on one line, without control characters, cut to [`MAX_TEXT`] bytes.
pub(super) fn clean(text: &str) -> String {
    // Cut first: a huge value isn't copied to keep a line of it.
    let text: String = cut(text, 4 * MAX_TEXT).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut out = crate::library::squash(&text);
    out.truncate(cut(&out, MAX_TEXT).len());
    out.truncate(out.trim_end().len());
    out
}

fn cut(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

/// A chapter title whose encoding nothing states: UTF-16 behind a byte order
/// mark, else UTF-8, else Windows-1252 (old Nero and QuickTime writers).
pub(super) fn unmarked(bytes: &[u8]) -> Cow<'_, str> {
    match bytes {
        [0xfe, 0xff, rest @ ..] => utf16(rest, true).into(),
        [0xff, 0xfe, rest @ ..] => utf16(rest, false).into(),
        _ => std::str::from_utf8(bytes)
            .map_or_else(|_| encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0, Cow::Borrowed),
    }
}

pub(super) fn utf16(bytes: &[u8], big: bool) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| if big { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) });
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// The values of an ID3v2 text field in encoding `encoding` (0 ISO-8859-1,
/// 1 UTF-16 with a byte order mark, 2 UTF-16BE, 3 UTF-8), split at its
/// terminators. Empty values are kept, so a description and its value stay
/// apart.
pub(super) fn id3(encoding: u8, bytes: &[u8]) -> Vec<String> {
    match encoding {
        1 | 2 => {
            let units = bytes.as_chunks::<2>().0;
            // Without a mark, the side the zeros of Latin text are on.
            let mut big = encoding == 2
                || units.iter().filter(|c| c[0] == 0 && c[1] != 0).count()
                    > units.iter().filter(|c| c[1] == 0 && c[0] != 0).count();
            let mut values = Vec::new();
            for value in units.split(|unit| *unit == [0, 0]) {
                let mut value = value.as_flattened().to_vec();
                // Each value may carry its own mark.
                if let [a @ (0xfe | 0xff), b @ (0xfe | 0xff), ..] = value[..]
                    && a != b
                {
                    big = a == 0xfe;
                    value.drain(..2);
                }
                values.push(utf16(&value, big));
            }
            values
        }
        3 => bytes.split(|&b| b == 0).map(|v| String::from_utf8_lossy(v).into_owned()).collect(),
        // ISO-8859-1: each byte is its code point.
        _ => bytes.split(|&b| b == 0).map(|v| v.iter().map(|&b| char::from(b)).collect()).collect(),
    }
}
