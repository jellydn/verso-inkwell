//! The phone's report bridge. Only verso-reports reads logs and queue files
//! or talks to the server. Every operation gets its own event, including an
//! exit's durable ingestion receipt. Kotlin may advance its exit watermark
//! (or remove a pending marker) only after that receipt says saved. A low
//! memory exit counts as saved, but isn't queued, while crash reports are off.
//!
//! While the linked folders or secrets are unknown, background work waits
//! for a wake from their loaders. Interactive diagnostics fail promptly.
//! Feedback without attachments needs only a network connection.
//!
//! One crash prompt is offered per run. Sending it sends only the report the
//! reader saw; dismissing it deletes every crash that waits for a choice.

mod queue;
#[cfg(test)]
mod tests;
mod tombstone;
mod worker;

use crate::{
    MobileError,
    app::PhoneNetwork,
    bridge::{self, Bridge, Waker, dirty},
    credentials::SecretStore,
    jobs::JobWorker,
    settings::SavedSettings,
    source::Links,
};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use verso_core::lock::MutexExt;

#[derive(uniffi::Record)]
pub struct ReportDevice {
    pub model: String,
    pub os: String,
    pub abi: String,
    pub low_ram: bool,
    /// Only DebugHarness supplies this. Release always passes null.
    pub debug_url: Option<String>,
}

/// The build that crashed, which an update may have replaced since.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CapturedBuild {
    pub app_version: String,
    pub build_id: String,
}

impl CapturedBuild {
    pub(crate) fn running(build_id: &str) -> Self {
        let id: String = build_id.split_whitespace().collect();
        Self {
            app_version: env!("CARGO_PKG_VERSION").into(),
            build_id: if id.is_empty() { "unknown".into() } else { id },
        }
    }

    /// The first line of `pending-panic.txt` and `pending-jvm.txt`:
    ///
    /// ```text
    /// verso-build <app version> <build ID>
    /// ```
    ///
    /// with single spaces, a line feed, and no whitespace inside either
    /// value. The report's text follows it. Kotlin's crash handler writes
    /// the same line itself, as it can't count on this library then. Kotlin
    /// hands over a marker whole, and `split_marker` takes the line off.
    pub(crate) fn marker_line(&self) -> String {
        format!("verso-build {} {}\n", self.app_version, self.build_id)
    }

    /// The build a marker names and the text after it. A marker without
    /// the line, from before it was added, comes back as it is.
    pub(crate) fn split_marker(marker: String) -> (Option<Self>, String) {
        let named = marker.split_once('\n').and_then(|(line, text)| {
            let values: Vec<_> = line.strip_prefix("verso-build ")?.split_whitespace().collect();
            let [app_version, build_id] = values[..] else { return None };
            Some((Self { app_version: app_version.into(), build_id: build_id.into() }, text.to_owned()))
        });
        match named {
            Some((build, text)) => (Some(build), text),
            None => (None, marker),
        }
    }
}

/// One OS exit or one pending marker. Kotlin reads markers on its IO
/// dispatcher and keeps the original until Ingested confirms storage.
#[derive(uniffi::Enum)]
pub enum ExitReport {
    Crash { exit_json: String, tombstone: Option<Vec<u8>> },
    Anr { exit_json: String, trace: Option<String> },
    Oom { exit_json: String },
    Jvm { stack: String },
    Panic { stack: String },
}

#[derive(Clone, uniffi::Record)]
pub struct ReportFile {
    pub name: String,
    /// Binary attachments are listed by name only.
    pub text: Option<String>,
}

#[derive(Clone, uniffi::Record)]
pub struct PendingPrompt {
    pub id: String,
    pub created_at_unix: i64,
    pub files: Vec<ReportFile>,
}

/// Why a report wasn't sent or dismissed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReportFailure {
    /// Offline, or something else that may pass. Nothing was lost.
    Retry,
    /// The saved logins or linked folders are unknown, so logs can't be
    /// redacted, or the logs can't be read. Feedback can go without them.
    LogsUnavailable,
    /// The ID is no longer the latest preview's or the prompt's.
    Stale,
    /// Refused for good. A crash report is deleted.
    Rejected,
}

#[derive(uniffi::Enum)]
pub enum ReportsEvent {
    Ingested { request_id: u64, saved: bool },
    Preview { request_id: u64, files: Option<Vec<ReportFile>> },
    Sent { request_id: u64, failure: Option<ReportFailure> },
    Dismissed { request_id: u64, failure: Option<ReportFailure> },
    WorkerGone,
}

enum Job {
    Ingest(u64, ExitReport, Option<CapturedBuild>),
    Flush,
    Resume,
    Send(u64, String),
    Dismiss(u64, String),
    Preview(u64),
    Feedback {
        id: u64,
        message: String,
        contact: Option<String>,
        logs: bool,
        preview: Option<u64>,
    },
    #[cfg(test)]
    Die,
}

pub(crate) struct Inputs {
    pub data: PathBuf,
    pub network: Arc<PhoneNetwork>,
    pub links: Arc<Links>,
    pub settings: Arc<SavedSettings>,
    pub secrets: Arc<OnceLock<Arc<SecretStore>>>,
    pub build: CapturedBuild,
    pub prompt_answered: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    waiting: AtomicBool,
    closed: AtomicBool,
    prompt: Mutex<Option<PendingPrompt>>,
}

#[derive(uniffi::Object)]
pub struct Reports {
    bridge: Arc<Bridge<ReportsEvent>>,
    jobs: JobWorker<Job>,
    shared: Arc<Shared>,
}

impl Reports {
    pub(crate) fn open(inputs: Inputs, device: ReportDevice, waker: Arc<dyn Waker>) -> Result<Arc<Self>, MobileError> {
        let bridge = Arc::new(Bridge::new(waker, dirty::REPORTS));
        let shared = Arc::new(Shared::default());
        let mut worker = worker::Worker::new(inputs, device, bridge.clone(), shared.clone());
        let jobs =
            JobWorker::spawn("verso-reports", bridge.clone(), ReportsEvent::WorkerGone, move |job| worker.handle(job))
                .map_err(|e| MobileError::Io { message: e.to_string() })?;
        jobs.detach();
        Ok(Arc::new(Self { bridge, jobs, shared }))
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    fn guarded<T>(&self, f: impl FnOnce() -> Result<T, MobileError>) -> Result<T, MobileError> {
        if self.is_closed() {
            return Err(MobileError::Closed);
        }
        let result = bridge::call("Reports", f);
        if matches!(result, Err(MobileError::Panicked { .. })) {
            self.shared.closed.store(true, Ordering::Release);
        }
        result
    }

    fn request(&self, job: impl FnOnce(u64) -> Job) -> Result<u64, MobileError> {
        self.guarded(|| {
            // A draft can outlive its worker. Never let its preview ID
            // select a different log snapshot after reopening Reports.
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            self.jobs.send(job(id))?;
            Ok(id)
        })
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}

#[uniffi::export]
impl Reports {
    /// `build` is the one that crashed; without it the report names the
    /// running one. A marker's own first line goes before both.
    pub fn ingest_exit(&self, report: ExitReport, build: Option<CapturedBuild>) -> Result<u64, MobileError> {
        self.request(|id| Job::Ingest(id, report, build))
    }

    /// Enqueue after startup ingestion, also when there were no new exits.
    pub fn flush_if_enabled(&self) -> Result<(), MobileError> {
        self.guarded(|| self.jobs.send(Job::Flush))
    }

    pub fn pending_prompt(&self) -> Result<Option<PendingPrompt>, MobileError> {
        self.guarded(|| Ok(self.shared.prompt.lock_unpoisoned().clone()))
    }

    /// Kotlin compares this on every drain. The prompt itself holds whole
    /// logs, too much to hand over again each time a book opens.
    pub fn pending_prompt_id(&self) -> Result<Option<String>, MobileError> {
        self.guarded(|| Ok(self.shared.prompt.lock_unpoisoned().as_ref().map(|prompt| prompt.id.clone())))
    }

    /// Sends only the prompt's report. Unless it fails with Retry or
    /// LogsUnavailable, no other prompt follows in this run.
    pub fn send_pending(&self, prompt_id: String) -> Result<u64, MobileError> {
        self.request(|id| Job::Send(id, prompt_id))
    }

    /// Deletes every crash that waits for the reader's choice, and offers
    /// no other in this run.
    pub fn dismiss_pending(&self, prompt_id: String) -> Result<u64, MobileError> {
        self.request(|id| Job::Dismiss(id, prompt_id))
    }

    pub fn preview_feedback(&self) -> Result<u64, MobileError> {
        self.request(Job::Preview)
    }

    /// Pass the preview's request ID if the reader viewed logs. A stale
    /// preview fails closed instead of silently reading a different log.
    pub fn send_feedback(
        &self,
        message: String,
        contact: Option<String>,
        include_logs: bool,
        preview_id: Option<u64>,
    ) -> Result<u64, MobileError> {
        self.request(|id| Job::Feedback { id, message, contact, logs: include_logs, preview: preview_id })
    }

    pub fn drain(&self) -> Result<Vec<ReportsEvent>, MobileError> {
        self.guarded(|| {
            let events = self.bridge.drain();
            if events.iter().any(|e| matches!(e, ReportsEvent::WorkerGone)) {
                self.shared.closed.store(true, Ordering::Release);
            } else if self.shared.waiting.load(Ordering::Acquire) {
                // A failed send has its own WorkerGone wake. Still hand
                // over any operations that completed before that.
                let _ = self.jobs.send(Job::Resume);
            }
            Ok(events)
        })
    }
}
