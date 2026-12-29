//! Collect sensitive spans in the original text before emitting replacements.
//! A short secret can occur in a path prefix, a JSON key or even the word
//! "redacted". Replacing it first would hide other matches from later rules.

use serde::de::IgnoredAny;
use std::cmp::Reverse;

#[derive(Default)]
pub struct Redactor {
    needles: Vec<String>,
}

impl Redactor {
    pub fn new(secrets: &[&str], folders: &[&str]) -> Self {
        let mut needles = Vec::new();
        let folders = folders.iter().filter(|s| s.chars().count() >= 4);
        for &needle in secrets.iter().chain(folders).filter(|s| !s.is_empty()) {
            needles.push(needle.to_owned());
            let json = serde_json::to_string(needle).unwrap();
            if needle.contains('/') {
                needles.push(json[1..json.len() - 1].replace('/', r"\/"));
            }
            for quoted in [format!("{needle:?}"), json] {
                needles.push(quoted[1..quoted.len() - 1].to_owned());
            }
        }
        needles.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
        needles.dedup();
        Self { needles }
    }

    pub fn redact(&self, text: &str) -> String {
        let mut spans: Vec<Span> = Vec::new();
        for needle in &self.needles {
            // Advance by one scalar so overlapping matches cannot leak a suffix.
            let first = spans.len();
            let mut from = 0;
            while let Some(at) = text[from..].find(needle) {
                let start = from + at;
                from = text.ceil_char_boundary(start + 1);
                // A short secret repeated across a log can otherwise cost
                // a span and a replacement string for every byte.
                if let Some(last) = spans[first..].last_mut()
                    && start <= last.1
                {
                    last.1 = start + needle.len();
                } else {
                    spans.push((start, start + needle.len(), "<redacted>"));
                }
            }
        }
        json_values(text, &mut spans);
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            let line = raw.trim_end_matches(['\r', '\n']);
            let lower = line.to_ascii_lowercase();
            for header in ["authorization:", "bearer ", "bearer\t", "deepl-auth-key"] {
                let mut value_end = value_ends(line);
                for (at, _) in lower.match_indices(header) {
                    let end = value_end(at);
                    let value = line[at + header.len()..end].trim_start_matches([' ', '\t', ':', '=']);
                    if !value.is_empty() {
                        spans.push((offset + end - value.len(), offset + end, "<redacted>"));
                    }
                    if end == line.len() {
                        break;
                    }
                }
            }
            if let Some(at) = sliced_char(line) {
                spans.push((offset + at.start, offset + at.end, "<redacted>"));
            }
            paths(&lower, offset, &mut spans);
            private_names(&lower, offset, &mut spans);
            offset += raw.len();
        }
        spans.sort_unstable_by_key(|&(start, end, _)| (start, Reverse(end)));
        let mut out = String::new();
        let mut cursor = 0;
        for (start, end, replacement) in spans {
            if start >= cursor {
                out.push_str(&text[cursor..start]);
                out.push_str(replacement);
            }
            cursor = cursor.max(end);
        }
        out.push_str(&text[cursor..]);
        out
    }
}

type Span = (usize, usize, &'static str);

/// Use the JSON parser for both escaped key spellings and the entire
/// value (including arrays and objects), even inside prefixed log lines.
fn json_values(text: &str, spans: &mut Vec<Span>) {
    let mut skip = 0;
    for (at, _) in text.match_indices('"') {
        if at < skip {
            continue;
        }
        let rest = &text[at..];
        // Even if every character is a unicode escape, the longest key
        // fits in 80 bytes. Bound lookahead on malformed log fragments.
        let prefix = &rest[..rest.floor_char_boundary(80.min(rest.len()))];
        let mut keys = serde_json::Deserializer::from_str(prefix).into_iter::<String>();
        let Some(Ok(key)) = keys.next() else { continue };
        if !matches!(
            key.to_ascii_lowercase().as_str(),
            "token"
                | "password"
                | "api_key"
                | "auth_key"
                | "authorization"
                | "cookie"
                | "secret"
                | "userkey"
                | "deepl-auth-key"
        ) {
            continue;
        }
        let Some(value) = rest[keys.byte_offset()..].trim_start().strip_prefix(':') else { continue };
        let value = value.trim_start();
        let start = text.len() - value.len();
        let mut values = serde_json::Deserializer::from_str(value).into_iter::<IgnoredAny>();
        skip = start
            + if matches!(values.next(), Some(Ok(_))) {
                values.byte_offset()
            } else {
                value.find('\n').unwrap_or(value.len())
            };
        spans.push((start, skip, "\"<redacted>\""));
    }
}

/// The character that a string slicing panic quotes from its text, such as
/// `start byte index 7 is not a char boundary; it is inside 'é' (bytes 6..8
/// of string)`. Before 1.96 Rust quoted the text itself too; the test of real
/// messages fails if a later one does so again.
fn sliced_char(line: &str) -> Option<std::ops::Range<usize>> {
    let quoted = " is not a char boundary; it is inside ";
    let start = line.find(quoted)? + quoted.len();
    Some(start..start + line[start..].find(" (bytes ")?)
}

/// A header or path inside a JSON or Debug string ends at its closing
/// quote. In an unquoted path, quotes can be part of the title. Scan
/// the quotes once as matches arrive left to right.
fn value_ends(line: &str) -> impl FnMut(usize) -> usize + '_ {
    let mut escaped = false;
    let mut quotes = line
        .bytes()
        .enumerate()
        .filter_map(move |(i, byte)| {
            let quote = byte == b'"' && !escaped;
            escaped = byte == b'\\' && !escaped;
            quote.then_some(i)
        })
        .peekable();
    let mut quoted = false;
    move |at| {
        while quotes.next_if(|&i| i < at).is_some() {
            quoted = !quoted;
        }
        if quoted { quotes.peek().copied().unwrap_or(line.len()) } else { line.len() }
    }
}

fn paths(line: &str, offset: usize, spans: &mut Vec<Span>) {
    // Older sharing failures logged only a basename derived from the title.
    if let Some((_, failure)) = line.split_once("sharing: sharing ")
        && failure.contains(" failed:")
    {
        spans.push((offset + line.len() - failure.len(), offset + line.len(), "<path>"));
    }
    // Android names a document by its storage volume and path there, such
    // as `primary:Books/Title.epub`, and its errors quote that.
    let mut value_end = value_ends(line);
    for (at, _) in line.match_indices(':') {
        let start = line[..at].rfind(|c: char| !c.is_ascii_alphanumeric() && c != '-').map_or(0, |i| {
            // The character before the volume may take several bytes.
            line.ceil_char_boundary(i + 1)
        });
        if volume(&line[start..at]) && line[at + 1..].starts_with(|c: char| !c.is_whitespace()) {
            let end = value_end(at);
            spans.push((offset + start, offset + end - kept_extension(&line[at..end]), "<path>"));
            // The rest of this value is gone with it.
            if end == line.len() {
                break;
            }
        }
    }
    let mut value_end = value_ends(line);
    let mut skip = 0;
    for (at, _) in line.match_indices('/') {
        if at < skip {
            continue;
        }
        let rest = &line[at..];
        // JSON writers may escape each slash as `\/`.
        let Some((folder, tail)) = rest[1..].split_once('/') else { break };
        let before = line[..at].strip_suffix('\\').unwrap_or(&line[..at]);
        let start = match folder.strip_suffix('\\').unwrap_or(folder) {
            "" if before.ends_with("content:") => before.len() - "content:".len(),
            // E-readers mount personal storage under /mnt/<volume>/.
            "mnt"
                if tail.split_once('/').is_some_and(|(volume, _)| {
                    !volume.trim_end_matches('\\').is_empty() && !volume.contains(['"', ' ', '\t'])
                }) =>
            {
                before.len()
            }
            "storage" | "sdcard" | "verso-linked" => before.len(),
            "share" if !before.ends_with("/cache") => continue,
            // Verso's own fonts and the system's name nothing private.
            "fonts" if !before.ends_with("/files") => continue,
            "books" | "exports" | "share" | "dictionaries" | "fonts" | "media_rw" => {
                before.rfind([' ', '\t', '"', '(', '=', ':', '[']).map_or(0, |i| i + 1)
            }
            _ => continue,
        };
        // Spaces and punctuation can belong to a title. Prefer dropping
        // trailing diagnostics to exposing an unquoted filename.
        skip = value_end(at);
        spans.push((offset + start, offset + skip - kept_extension(&line[at..skip]), "<path>"));
    }
}

/// crengine's errors name the book's layout cache after the book
/// (`Some_Ti-thor.epub.571d7876.0.cr3`, never with a space), and name files
/// inside a book at the end of the line. Raw e-reader logs also keep
/// messages from older releases that named books and network peers.
fn private_names(line: &str, offset: usize, spans: &mut Vec<Span>) {
    for (at, found) in line.match_indices(".cr3") {
        let start = line[..at].rfind([' ', '\t', '/', '"']).map_or(0, |i| i + 1);
        spans.push((offset + start, offset + at + found.len(), "<cache>"));
    }
    if let Some(at) = line.find("wi-fi transfer: ")
        && let Some(peer) = line[at..].find(" at some(").or_else(|| line[at..].find(" as some("))
    {
        spans.push((offset + at + peer, offset + line.len(), "<redacted>"));
    }
    for message in [
        "book \"",
        "library folders changed: ",
        "web app: received ",
        "web app: refusing ",
        "highlights zip entry ",
        "mdns: advertising ",
        "web app: preparing a connection from ",
        "cannot open stream by name ",
        "cannot read archive contents from ",
        "cannot open archive file ",
        "cannot open coverpage image from ",
        "document type is not xml/xhtml for fragment ",
        "go to link: cannot find file ",
        "zip stream ",
    ] {
        if let Some(at) = line.find(message) {
            spans.push((offset + at + message.len(), offset + line.len(), "<redacted>"));
        }
    }
}

/// The phone's own storage, or a card by its number, such as `1a2b-3c4d`.
fn volume(name: &str) -> bool {
    name == "primary"
        || name.len() == 9
            && name.bytes().enumerate().all(|(i, b)| if i == 4 { b == b'-' } else { b.is_ascii_hexdigit() })
}

/// The length of a known book extension at the end of `path`, dot included.
fn kept_extension(path: &str) -> usize {
    let name = path.split(['?', '#']).next().unwrap();
    match crate::library::format::split_name(name).1 {
        Some(
            ext @ ("epub" | "markdown" | "md" | "pdf" | "cbz" | "cbt" | "fb2" | "fb2.zip" | "fbz" | "txt" | "m4b"
            | "m4a" | "mp3" | "opus" | "ogg" | "flac"),
        ) if name.len() == path.len() => ext.len() + 1,
        _ => 0,
    }
}
