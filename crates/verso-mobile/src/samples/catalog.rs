//! Sample Readaloud catalog manifest parsing and strict untrusted-input validation.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;
use verso_core::library::intake;

use super::types::{SampleError, SampleInfo};

/// Default production origin for hosted Readaloud samples.
pub const DEFAULT_ORIGIN: &str = "updates.verso-reader.app";
/// Default production manifest URL.
pub const DEFAULT_MANIFEST_URL: &str = "https://updates.verso-reader.app/samples/catalog.json";
/// Required URL path prefix for every sample download.
pub const SAMPLES_PATH_PREFIX: &str = "/samples/";

/// Maximum manifest response size (64 KiB).
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// Maximum number of samples accepted from one manifest.
pub const MAX_SAMPLES: usize = 16;
/// Maximum sample EPUB size (64 MiB).
pub const MAX_SAMPLE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum sample audio duration (30 days), well within `i64::MAX`.
pub const MAX_SAMPLE_DURATION_SECONDS: u64 = 30 * 24 * 60 * 60;
/// Maximum length of a sample slug ID, in bytes.
pub const MAX_SAMPLE_ID_BYTES: usize = 64;
/// Maximum length of a sample download URL, in bytes.
pub const MAX_URL_BYTES: usize = 1024;

const MAX_TITLE_CHARS: usize = 200;
const MAX_AUTHOR_CHARS: usize = 200;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_LANGUAGE_CHARS: usize = 32;

/// Where the sample catalog is fetched from and what origin its entry URLs
/// must match. Injectable in tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SampleSource {
    pub manifest_url: String,
    pub expected_host: String,
    /// `None` in production: rejects any explicit/non-default port.
    /// `Some(port)` in tests against an ephemeral local HTTP server.
    pub expected_port: Option<u16>,
    /// `true` in production: enforces `https://` in both URL validation and `Client`.
    pub https_only: bool,
}

impl SampleSource {
    pub(crate) fn public() -> Self {
        Self {
            manifest_url: DEFAULT_MANIFEST_URL.into(),
            expected_host: DEFAULT_ORIGIN.into(),
            expected_port: None,
            https_only: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(base_url: &str) -> Self {
        let rest = base_url.strip_prefix("http://").expect("test server uses http://");
        let (host, port) = rest.split_once(':').expect("test server has a port");
        let port = port.split('/').next().unwrap().parse::<u16>().expect("numeric port");
        Self {
            manifest_url: format!("{}/samples/catalog.json", base_url.trim_end_matches('/')),
            expected_host: host.to_owned(),
            expected_port: Some(port),
            https_only: false,
        }
    }
}

/// One validated catalog entry, carrying its validated download URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogEntry {
    pub info: SampleInfo,
    pub url: String,
}

#[derive(Deserialize)]
struct RawManifest {
    version: u32,
    samples: Vec<RawSample>,
}

#[derive(Deserialize)]
struct RawSample {
    id: String,
    title: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    language: String,
    #[serde(default)]
    duration_seconds: u64,
    filename: String,
    size_bytes: u64,
    sha256: String,
    url: String,
}

/// Validates a sample slug ID: short non-empty ASCII lowercase alphanumeric,
/// `-` or `_`, starting with an ASCII lowercase letter or digit.
pub(crate) fn is_valid_sample_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_SAMPLE_ID_BYTES {
        return false;
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

/// Lowercase 64-character hexadecimal SHA-256 digest.
pub(crate) fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Strips control characters, collapses whitespace, and bounds length.
pub(crate) fn sanitize_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut out = String::new();
    let mut count = 0usize;
    for word in cleaned.split_whitespace() {
        if !out.is_empty() {
            if count >= max_chars {
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars() {
            if count >= max_chars {
                break;
            }
            out.push(ch);
            count += 1;
        }
        if count >= max_chars {
            break;
        }
    }
    out
}

/// Validates a sample filename: passes `intake::sanitize_book_name` and has
/// an ASCII case-insensitive `.epub` extension.
pub(crate) fn validate_filename(raw: &str) -> Result<String, String> {
    let sanitized = intake::sanitize_book_name(raw).map_err(|e| format!("invalid filename: {e}"))?;
    let is_epub = Path::new(&sanitized).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("epub"));
    if !is_epub {
        return Err("sample filename must end with .epub".into());
    }
    Ok(sanitized)
}

/// Validates a sample download URL against `source`:
/// - length ≤ `MAX_URL_BYTES`, no control chars, whitespace, or backslashes
/// - `scheme == "https"` (when `source.https_only`)
/// - exact host match, no userinfo, no non-default port
/// - path under `/samples/` with no `..`, `.`, empty segments, query, fragment,
///   or percent-encoded traversal/control bytes.
pub(crate) fn validate_url(url: &str, source: &SampleSource) -> Result<String, String> {
    if url.is_empty() || url.len() > MAX_URL_BYTES {
        return Err("URL length out of bounds".into());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return Err("URL contains forbidden characters".into());
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("URL missing scheme".into());
    };
    if source.https_only {
        if scheme != "https" {
            return Err("URL scheme must be https".into());
        }
    } else if scheme != "http" && scheme != "https" {
        return Err("URL scheme must be http or https".into());
    }
    let Some(slash) = rest.find('/') else {
        return Err("URL missing path".into());
    };
    let authority = &rest[..slash];
    let path = &rest[slash..];
    if authority.is_empty() || authority.contains(['@', '?', '#']) {
        return Err("URL authority invalid or contains userinfo".into());
    }
    match source.expected_port {
        None => {
            if authority.contains(':') {
                return Err("URL must not specify a port".into());
            }
            if authority != source.expected_host {
                return Err("URL host does not match allowed origin".into());
            }
        }
        Some(expected_port) => {
            let Some((host, port_str)) = authority.split_once(':') else {
                return Err("URL missing expected test port".into());
            };
            let port = port_str.parse::<u16>().map_err(|_| "invalid port".to_owned())?;
            if host != source.expected_host || port != expected_port {
                return Err("URL host or port does not match allowed origin".into());
            }
        }
    }
    if path.contains(['?', '#']) {
        return Err("URL must not contain query or fragment".into());
    }
    if !path.starts_with(SAMPLES_PATH_PREFIX) || path.len() <= SAMPLES_PATH_PREFIX.len() {
        return Err("URL path must be under /samples/".into());
    }
    for segment in path[1..].split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err("URL path contains invalid segment".into());
        }
        let decoded = decode_percent_segment(segment)?;
        if decoded.is_empty()
            || decoded == "."
            || decoded == ".."
            || decoded.contains(['/', '\\'])
            || decoded.chars().any(char::is_control)
        {
            return Err("URL path contains forbidden encoded characters".into());
        }
    }
    Ok(url.to_owned())
}

fn decode_percent_segment(segment: &str) -> Result<String, String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(hex) = bytes.get(i + 1..i + 3) else {
                return Err("truncated percent-encoding in URL path".into());
            };
            let hex = std::str::from_utf8(hex).map_err(|_| "invalid percent-encoding".to_owned())?;
            let byte = u8::from_str_radix(hex, 16).map_err(|_| "invalid hex in percent-encoding".to_owned())?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "non-UTF-8 percent-encoded URL path".into())
}

/// Parses and validates `samples/catalog.json` bytes against `source`.
pub(crate) fn parse_manifest(bytes: &[u8], source: &SampleSource) -> Result<Vec<CatalogEntry>, SampleError> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(SampleError::BadResponse);
    }
    let manifest: RawManifest =
        serde_json::from_slice(bytes).map_err(|e| SampleError::CatalogInvalid { detail: e.to_string() })?;
    if manifest.version != 1 {
        return Err(SampleError::CatalogInvalid {
            detail: format!("unsupported catalog version {}", manifest.version),
        });
    }
    if manifest.samples.len() > MAX_SAMPLES {
        return Err(SampleError::CatalogInvalid { detail: format!("too many samples (max {MAX_SAMPLES})") });
    }
    let mut seen = HashSet::with_capacity(manifest.samples.len());
    let mut entries = Vec::with_capacity(manifest.samples.len());
    for raw in manifest.samples {
        if !is_valid_sample_id(&raw.id) {
            return Err(SampleError::CatalogInvalid { detail: "invalid sample id".into() });
        }
        if !seen.insert(raw.id.clone()) {
            return Err(SampleError::CatalogInvalid { detail: format!("duplicate sample id {}", raw.id) });
        }
        let title = sanitize_text(&raw.title, MAX_TITLE_CHARS);
        if title.is_empty() {
            return Err(SampleError::CatalogInvalid { detail: format!("sample {} missing title", raw.id) });
        }
        let author = sanitize_text(&raw.author, MAX_AUTHOR_CHARS);
        let description = sanitize_text(&raw.description, MAX_DESCRIPTION_CHARS);
        let language = sanitize_text(&raw.language, MAX_LANGUAGE_CHARS);
        let filename = validate_filename(&raw.filename).map_err(|detail| SampleError::CatalogInvalid { detail })?;
        if raw.duration_seconds > MAX_SAMPLE_DURATION_SECONDS {
            return Err(SampleError::CatalogInvalid { detail: format!("sample {} duration out of bounds", raw.id) });
        }
        if raw.size_bytes == 0 || raw.size_bytes > MAX_SAMPLE_BYTES {
            return Err(SampleError::CatalogInvalid { detail: format!("sample {} size out of bounds", raw.id) });
        }
        if !is_valid_sha256(&raw.sha256) {
            return Err(SampleError::CatalogInvalid { detail: format!("sample {} invalid sha256", raw.id) });
        }
        let url = validate_url(&raw.url, source).map_err(|detail| SampleError::CatalogInvalid { detail })?;
        entries.push(CatalogEntry {
            info: SampleInfo {
                id: raw.id,
                title,
                author,
                description,
                language,
                duration_seconds: raw.duration_seconds,
                size_bytes: raw.size_bytes,
                filename,
                sha256: raw.sha256,
            },
            url,
        });
    }
    Ok(entries)
}
