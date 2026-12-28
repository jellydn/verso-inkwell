//! Shared diagnostic report format. Encode on a worker with the caller's
//! current secrets. Queue the resulting gzip bytes so retries send exactly
//! what was prepared, even if the secrets or logs change meanwhile.

mod redact;
#[cfg(test)]
mod tests;

pub use redact::Redactor;

use crate::net::{Client, FetchError};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

pub const ENDPOINT: &str = "https://reports.verso-reader.app/v1/reports";
const LOG_LIMIT: usize = 128 * 1024;
pub const MAX_GZIP: usize = 512 * 1024;
const MAX_JSON: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Kindle,
    Kobo,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Crash,
    Anr,
    Panic,
    Oom,
    Feedback,
    Manual,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceInfo {
    pub model: String,
    pub os: String,
    pub abi: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_ram: Option<bool>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub struct Feedback {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub struct ReportEnvelope {
    pub schema: u32,
    pub platform: Platform,
    pub kind: ReportKind,
    pub app_version: String,
    pub build_id: String,
    pub created_at_unix: i64,
    pub device: DeviceInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<Feedback>,
    #[serde(default)]
    pub files: Vec<Attachment>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    encoding: String,
    pub content: String,
}

impl Attachment {
    pub fn text(name: &str, content: String) -> Self {
        Self { name: name.into(), encoding: "utf8".into(), content }
    }

    /// Only pass a privacy-filtered tombstone, never the raw process dump.
    pub fn tombstone(filtered: &[u8]) -> Result<Self> {
        ensure!(filtered.len() <= 256 * 1024, "tombstone too large");
        Ok(Self { name: "tombstone.pb".into(), encoding: "base64".into(), content: STANDARD.encode(filtered) })
    }

    /// Validate the wire representation without touching redacted text.
    pub fn tombstone_bytes(&self) -> Result<Vec<u8>> {
        ensure!(
            self.name == "tombstone.pb" && self.encoding == "base64" && self.content.len() <= 349_528,
            "invalid tombstone"
        );
        let bytes = STANDARD.decode(&self.content)?;
        ensure!(bytes.len() <= 256 * 1024, "tombstone too large");
        Ok(bytes)
    }

    fn validate(&self) -> Result<()> {
        let limit = match self.name.as_str() {
            "tombstone.pb" => return self.tombstone_bytes().map(drop),
            "verso.log" | "verso.log.old" => LOG_LIMIT,
            "crash.txt" | "panic.txt" | "anr.txt" | "exit.json" | "dmesg.txt" | "settings.json" | "system.txt" => {
                512 * 1024
            }
            _ => anyhow::bail!("unknown attachment"),
        };
        ensure!(self.encoding == "utf8" && self.content.len() <= limit, "invalid text attachment");
        Ok(())
    }

    fn prepare(&mut self, redactor: &Redactor) -> Result<()> {
        if matches!(self.name.as_str(), "verso.log" | "verso.log.old") {
            self.content = redactor.redact(complete_tail(&self.content, LOG_LIMIT));
            self.content = tail(&self.content, LOG_LIMIT).into();
            return self.validate();
        }
        self.validate()?;
        if self.name == "tombstone.pb" {
            return Ok(());
        }
        self.content = redactor.redact(&self.content);
        ensure!(self.content.len() <= 512 * 1024, "redacted attachment too large");
        Ok(())
    }
}

/// A cut can lose an authorization header or the start of a secret.
/// Never pass a partial first line to the redactor.
fn complete_tail(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let start = text.ceil_char_boundary(text.len() - limit - 1);
    text[start..].split_once('\n').map_or("", |(_, lines)| lines)
}

/// Once redacted, even a single long line is safe to keep in part.
fn tail(text: &str, limit: usize) -> &str {
    let lines = complete_tail(text, limit);
    if lines.is_empty() && text.len() > limit {
        return &text[text.ceil_char_boundary(text.len() - limit)..];
    }
    lines
}

fn read_logs(dir: &Path) -> std::io::Result<Vec<Attachment>> {
    let mut files = Vec::new();
    for name in ["verso.log", "verso.log.old"] {
        let mut file = match File::open(dir.join(name)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        // Stop at the observed end. A concurrent append could otherwise
        // leave a partial secret at the read limit of a shorter log.
        let end = file.metadata()?.len();
        let start = end.saturating_sub(LOG_LIMIT as u64 + 1);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(end - start).read_to_end(&mut bytes)?;
        files.push(Attachment::text(name, complete_tail(&String::from_utf8_lossy(&bytes), LOG_LIMIT).into()));
    }
    Ok(files)
}

/// An immutable preview. Only the preparation step can populate this,
/// so sending it neither rereads logs nor redacts placeholders a second time.
pub struct FeedbackLogs(Vec<Attachment>);

impl FeedbackLogs {
    pub fn read(dir: &Path, redactor: &Redactor) -> Result<Self> {
        let mut files = read_logs(dir)?;
        for file in &mut files {
            file.prepare(redactor)?;
        }
        Ok(Self(files))
    }

    pub fn files(&self) -> &[Attachment] {
        &self.0
    }

    pub fn encode(&self, mut report: ReportEnvelope) -> Result<Vec<u8>> {
        ensure!(report.kind == ReportKind::Feedback && report.files.is_empty(), "expected bare feedback");
        report.files = self.0.clone();
        report.sanitize()?;
        report.compress(false)
    }
}

impl ReportEnvelope {
    /// Validate the size, gzip checksum and schema before retrying a queued report.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_GZIP, "report too large");
        let mut json = Vec::new();
        let mut decoder = flate2::bufread::GzDecoder::new(bytes);
        decoder.by_ref().take(MAX_JSON as u64 + 1).read_to_end(&mut json)?;
        ensure!(json.len() <= MAX_JSON && decoder.into_inner().is_empty(), "invalid report size");
        let mut report: Self = serde_json::from_slice(&json)?;
        report.sanitize()?;
        for file in &report.files {
            file.validate()?;
        }
        // We retry the original bytes. Unknown fields and unsanitized
        // metadata must not hitch a ride in that original payload.
        ensure!(serde_json::to_vec(&report)? == json, "noncanonical queued report");
        Ok(report)
    }

    /// Read a bounded suffix from each available log. Include the byte
    /// before the cut to distinguish complete lines from partial ones.
    pub fn attach_logs(&mut self, dir: &Path) -> std::io::Result<()> {
        self.files.extend(read_logs(dir)?);
        Ok(())
    }

    fn sanitize(&mut self) -> Result<()> {
        fn clean(s: &mut String, limit: usize) {
            *s = s.chars().filter(|c| !c.is_control()).take(limit).collect();
        }
        ensure!(self.schema == 1 && self.created_at_unix >= 0, "invalid report metadata");
        clean(&mut self.app_version, 32);
        clean(&mut self.build_id, 64);
        ensure!(!self.app_version.trim().is_empty() && !self.build_id.trim().is_empty(), "missing version");
        clean(&mut self.device.model, 128);
        clean(&mut self.device.os, 128);
        clean(&mut self.device.abi, 128);
        if let Some(feedback) = &mut self.feedback {
            feedback.message = feedback
                .message
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
                .take(4000)
                .collect();
            ensure!(!feedback.message.trim().is_empty(), "empty feedback");
            if let Some(contact) = &mut feedback.contact {
                clean(contact, 200);
            }
        } else {
            ensure!(self.kind != ReportKind::Feedback, "missing feedback");
        }
        ensure!(self.files.len() <= 8, "too many attachments");
        for (index, file) in self.files.iter().enumerate() {
            ensure!(!self.files[..index].iter().any(|f| f.name == file.name), "duplicate attachment");
        }
        Ok(())
    }

    /// Redact all text files and shrink only logs if the bundle overflows.
    /// The reader's own feedback and contact are sent as entered, subject
    /// to metadata limits.
    pub fn encode(mut self, redactor: &Redactor) -> Result<Vec<u8>> {
        self.sanitize()?;
        for file in &mut self.files {
            file.prepare(redactor)?;
        }
        self.compress(true)
    }

    fn compress(mut self, shed_logs: bool) -> Result<Vec<u8>> {
        let mut limit = LOG_LIMIT;
        loop {
            ensure!(self.kind == ReportKind::Feedback || !self.files.is_empty(), "missing attachment");
            let json = serde_json::to_vec(&self)?;
            if json.len() <= MAX_JSON {
                let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
                gzip.write_all(&json)?;
                let bytes = gzip.finish()?;
                if bytes.len() <= MAX_GZIP {
                    return Ok(bytes);
                }
            }
            ensure!(shed_logs, "preview too large");
            if let Some(index) = self.files.iter().position(|file| file.name == "verso.log.old") {
                self.files.remove(index);
            } else if limit > 16 * 1024
                && let Some(log) = self.files.iter_mut().find(|f| f.name == "verso.log")
            {
                limit /= 2;
                log.content = tail(&log.content, limit).into();
            } else {
                anyhow::bail!("report too large");
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum UploadError {
    Rejected(u16),
    Retry { error: FetchError, retry_after: Option<u64> },
}

/// Send the queued gzip bytes. Only a permanent rejection or acceptance
/// retires the queue entry. A redirect never forwards the reader's data.
pub fn upload(gzip: &[u8]) -> Result<(), UploadError> {
    let client = Client::new(Duration::from_secs(8), Duration::from_secs(15), true);
    upload_to(&client, ENDPOINT, gzip)
}

/// For local test servers. The client controls whether HTTPS is required.
pub fn upload_to(client: &Client, url: &str, gzip: &[u8]) -> Result<(), UploadError> {
    let answer = client.post_gzip(url, gzip, 4096).map_err(|error| UploadError::Retry { error, retry_after: None })?;
    match answer.status {
        202 => Ok(()),
        status @ (400 | 413 | 415) => Err(UploadError::Rejected(status)),
        status => Err(UploadError::Retry { error: FetchError::Status(status), retry_after: answer.retry_after }),
    }
}
