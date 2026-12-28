//! Single owner of the queue and the latest feedback preview. Automatic
//! retries recheck consent before each upload. A prompt action addresses
//! exactly the entry the reader saw, even if a new crash has arrived.

use super::*;
use anyhow::{Result, ensure};
use queue::{Entry, Queue, now};
use std::time::Duration;
use verso_core::{
    net::Client,
    report::{
        self, Attachment, DeviceInfo, Feedback, FeedbackLogs, Platform, Redactor, ReportEnvelope, ReportKind,
        UploadError,
    },
};

pub(super) struct Worker {
    inputs: Inputs,
    device: ReportDevice,
    bridge: Arc<Bridge<ReportsEvent>>,
    shared: Arc<Shared>,
    queue: Queue,
    pending: Vec<(u64, ExitReport, Option<CapturedBuild>)>,
    flush: bool,
    preview: Option<(u64, FeedbackLogs)>,
}

impl Worker {
    pub fn new(inputs: Inputs, device: ReportDevice, bridge: Arc<Bridge<ReportsEvent>>, shared: Arc<Shared>) -> Self {
        let queue = Queue(inputs.data.join("reports/queue"));
        Self { inputs, device, bridge, shared, queue, pending: Vec::new(), flush: false, preview: None }
    }

    pub fn handle(&mut self, job: Job) {
        if self.shared.closed.load(Ordering::Acquire) {
            return;
        }
        let event = match job {
            Job::Ingest(id, report, build) => {
                // The startup batch has at most five OS exits and two
                // markers. Don't accumulate unbounded traces on a locked phone.
                if self.pending.len() >= 7 {
                    self.bridge.post_always(ReportsEvent::Ingested { request_id: id, saved: false });
                    return;
                }
                self.pending.push((id, report, build));
                self.resume();
                return;
            }
            Job::Flush | Job::Resume => {
                self.flush |= matches!(job, Job::Flush);
                self.resume();
                return;
            }
            Job::Send(id, key) => ReportsEvent::Sent { request_id: id, failure: self.send_prompted(&key).err() },
            Job::Dismiss(id, key) => ReportsEvent::Dismissed { request_id: id, failure: self.dismiss(&key).err() },
            Job::Preview(request_id) => {
                let files = self.logs().ok().map(|logs| {
                    let files = files(logs.files());
                    self.preview = Some((request_id, logs));
                    files
                });
                ReportsEvent::Preview { request_id, files }
            }
            Job::Feedback { id, message, contact, logs, preview } => {
                let failure = self.feedback(Feedback { message, contact }, logs, preview).err();
                ReportsEvent::Sent { request_id: id, failure }
            }
            #[cfg(test)]
            Job::Die => panic!("reports worker killed by test"),
        };
        self.bridge.post_always(event);
    }

    fn resume(&mut self) {
        if self.pending.is_empty() && !self.flush {
            return;
        }
        // Publish the wait before checking readiness so a concurrent
        // loader's wake cannot race past us.
        self.shared.waiting.store(true, Ordering::Release);
        if !self.credentials_ready() || matches!(self.inputs.links.folders(), Err(MobileError::NotReady)) {
            return;
        }
        self.shared.waiting.store(false, Ordering::Release);
        for (request_id, report, build) in std::mem::take(&mut self.pending) {
            let saved = self.ingest(report, build).is_ok();
            self.bridge.post_always(ReportsEvent::Ingested { request_id, saved });
        }
        let flush = std::mem::take(&mut self.flush);
        let Ok(enabled) = self.enabled() else { return };
        if enabled {
            self.prompt(None);
            if flush && let Ok(entries) = self.queue.list(now()) {
                for entry in entries.iter().rev() {
                    if !self.online() || !self.enabled().unwrap_or(false) {
                        break;
                    }
                    if self.send(entry).is_err() {
                        break;
                    }
                }
            }
        } else {
            self.refresh_prompt();
        }
    }

    fn credentials_ready(&self) -> bool {
        self.inputs.secrets.get().is_some_and(|s| s.report_secrets().is_some())
    }

    fn enabled(&self) -> Result<bool> {
        ensure!(self.credentials_ready(), "secrets unavailable");
        self.inputs.links.folders()?;
        Ok(self.inputs.settings.read()?.crash_reports)
    }

    fn online(&self) -> bool {
        !self.shared.closed.load(Ordering::Acquire) && !self.inputs.network.is_off()
    }

    fn redactor(&self) -> Result<Redactor> {
        let folders = self.inputs.links.folders()?;
        let settings = self.inputs.settings.read()?;
        let saved = settings.progress_sync;
        let secrets = self.inputs.secrets.get().and_then(|s| s.report_secrets()).ok_or(MobileError::NotReady)?;
        let sync = secrets.sync;
        let story = secrets.storyteller;
        Ok(Redactor::new(
            &[
                &saved.address,
                &saved.username,
                &saved.key,
                &saved.readest.username,
                &saved.readest.key,
                &saved.readest.key_id,
                &settings.storyteller_address,
                &story.address,
                &story.server_id,
                &story.token,
                secrets.deepl_key.as_deref().unwrap_or_default(),
                &sync.username,
                &sync.key,
                &sync.server,
                sync.server.split_once(' ').map_or("", |(_, url)| url),
                &sync.readest.username,
                &sync.readest.key,
                &sync.readest.key_id,
            ],
            &folders.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(),
        ))
    }

    fn envelope(&self, kind: ReportKind, build: CapturedBuild) -> ReportEnvelope {
        let d = &self.device;
        ReportEnvelope {
            schema: 1,
            platform: Platform::Android,
            kind,
            app_version: build.app_version,
            build_id: build.build_id,
            created_at_unix: (now() / 1_000_000_000) as i64,
            device: DeviceInfo {
                model: d.model.clone(),
                os: d.os.clone(),
                abi: d.abi.clone(),
                low_ram: Some(d.low_ram),
            },
            feedback: None,
            files: vec![],
        }
    }

    fn ingest(&self, exit: ExitReport, build: Option<CapturedBuild>) -> Result<()> {
        // Never offered, it would only push out crashes and start this
        // worker on every launch. So it counts as handled.
        if matches!(exit, ExitReport::Oom { .. }) && !self.inputs.settings.read()?.crash_reports {
            return Ok(());
        }
        let redactor = self.redactor()?;
        let mut files = Vec::new();
        let mut marked = None;
        let mut marker = |text| {
            let (build, text) = CapturedBuild::split_marker(text);
            marked = build;
            text
        };
        let kind = match exit {
            ExitReport::Crash { exit_json, tombstone } => {
                files.push(Attachment::text("exit.json", exit_json));
                if let Some(raw) = tombstone
                    && let Some(filtered) = tombstone::filter(&raw, &redactor)
                {
                    files.push(Attachment::tombstone(&filtered)?);
                }
                ReportKind::Crash
            }
            ExitReport::Anr { exit_json, trace } => {
                files.push(Attachment::text("exit.json", exit_json));
                if let Some(trace) = trace {
                    files.push(Attachment::text("anr.txt", trace));
                }
                ReportKind::Anr
            }
            ExitReport::Oom { exit_json } => {
                files.push(Attachment::text("exit.json", exit_json));
                ReportKind::Oom
            }
            ExitReport::Jvm { stack } => {
                files.push(Attachment::text("crash.txt", marker(stack)));
                ReportKind::Crash
            }
            ExitReport::Panic { stack } => {
                files.push(Attachment::text("panic.txt", marker(stack)));
                ReportKind::Panic
            }
        };
        let build = marked.or(build).unwrap_or_else(|| self.inputs.build.clone());
        let mut report = self.envelope(kind, build);
        report.files = files;
        if kind != ReportKind::Oom {
            report.attach_logs(&self.inputs.data)?;
        }
        self.queue.push(&report.encode(&redactor)?, now())
    }

    fn prompt(&self, prompt: Option<PendingPrompt>) {
        *self.shared.prompt.lock_unpoisoned() = prompt;
        self.bridge.wake();
    }

    fn refresh_prompt(&self) {
        if self.inputs.prompt_answered.load(Ordering::Acquire) {
            return self.prompt(None);
        }
        let entry = self.queue.list(now()).ok().and_then(|entries| entries.into_iter().find(awaits_choice));
        self.prompt(entry.map(|entry| PendingPrompt {
            id: entry.id,
            created_at_unix: entry.report.created_at_unix,
            files: files(&entry.report.files),
        }));
    }

    /// Ok while the prompt with this ID still waits for an answer.
    fn check_prompt(&self, key: &str) -> Result<(), ReportFailure> {
        let settings = self.inputs.settings.read().map_err(|_| ReportFailure::Retry)?;
        let shown = self.shared.prompt.lock_unpoisoned().as_ref().is_some_and(|p| p.id == key);
        if shown && !settings.crash_reports { Ok(()) } else { Err(ReportFailure::Stale) }
    }

    fn diagnostics_ready(&self) -> Result<(), ReportFailure> {
        if self.credentials_ready() && self.inputs.links.folders().is_ok() {
            Ok(())
        } else {
            Err(ReportFailure::LogsUnavailable)
        }
    }

    fn send_prompted(&self, key: &str) -> Result<(), ReportFailure> {
        self.check_prompt(key)?;
        self.diagnostics_ready()?;
        if !self.online() {
            return Err(ReportFailure::Retry);
        }
        let entries = self.queue.list(now()).map_err(|_| ReportFailure::Retry)?;
        let outcome = match entries.iter().find(|e| e.id == key) {
            Some(entry) => match self.send(entry) {
                Ok(true) => Ok(()),
                Ok(false) => Err(ReportFailure::Rejected),
                Err(_) => return Err(ReportFailure::Retry),
            },
            None => Err(ReportFailure::Stale), // it expired
        };
        self.end_prompt();
        outcome
    }

    fn dismiss(&self, key: &str) -> Result<(), ReportFailure> {
        self.check_prompt(key)?;
        // The prompt stays until all are gone, so a failure can be tried again.
        self.queue
            .list(now())
            .and_then(|entries| entries.iter().filter(|e| awaits_choice(e)).try_for_each(Entry::delete))
            .map_err(|_| ReportFailure::Retry)?;
        self.end_prompt();
        Ok(())
    }

    fn end_prompt(&self) {
        self.inputs.prompt_answered.store(true, Ordering::Release);
        self.prompt(None);
    }

    /// Whether the entry was accepted. It's gone either way, but not on an error.
    fn send(&self, entry: &Entry) -> Result<bool> {
        let sent = match self.upload(&entry.gzip) {
            Ok(()) => true,
            Err(UploadError::Rejected(_)) => false,
            Err(UploadError::Retry { .. }) => anyhow::bail!("retry later"),
        };
        entry.delete()?;
        Ok(sent)
    }

    fn logs(&self) -> Result<FeedbackLogs> {
        FeedbackLogs::read(&self.inputs.data, &self.redactor()?)
    }

    fn feedback(&mut self, feedback: Feedback, logs: bool, preview: Option<u64>) -> Result<(), ReportFailure> {
        if !self.online() {
            return Err(ReportFailure::Retry);
        }
        if logs {
            self.diagnostics_ready()?;
        }
        let mut report = self.envelope(ReportKind::Feedback, self.inputs.build.clone());
        report.feedback = Some(feedback);
        let encoded = if !logs {
            report.encode(&Redactor::default())
        } else if let Some(id) = preview {
            let (_, logs) = self.preview.as_ref().filter(|(key, _)| *key == id).ok_or(ReportFailure::Stale)?;
            logs.encode(report)
        } else {
            self.logs().map_err(|_| ReportFailure::LogsUnavailable)?.encode(report)
        };
        // It fails only for a message or size the server would refuse too.
        let gzip = encoded.map_err(|_| ReportFailure::Rejected)?;
        self.upload(&gzip).map_err(|error| match error {
            UploadError::Rejected(_) => ReportFailure::Rejected,
            UploadError::Retry { .. } => ReportFailure::Retry,
        })?;
        self.preview = None;
        Ok(())
    }

    fn upload(&self, gzip: &[u8]) -> Result<(), UploadError> {
        if let Some(url) = &self.device.debug_url {
            let client = Client::new(Duration::from_secs(8), Duration::from_secs(15), false);
            report::upload_to(&client, url, gzip)
        } else {
            report::upload(gzip)
        }
    }
}

/// An OOM kill is never worth a prompt: it only goes out with the rest.
fn awaits_choice(entry: &Entry) -> bool {
    entry.report.kind != ReportKind::Oom
}

fn files(files: &[Attachment]) -> Vec<ReportFile> {
    files
        .iter()
        .map(|file| ReportFile {
            name: file.name.clone(),
            text: (file.name != "tombstone.pb").then(|| file.content.clone()),
        })
        .collect()
}
