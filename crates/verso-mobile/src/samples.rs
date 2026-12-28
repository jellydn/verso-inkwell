//! Premade Readaloud sample catalog and downloader for Android onboarding
//! and empty Library.
//!
//! - **Strictly lazy.** Created only when Step 5 or empty Library asks for
//!   `App::samples()`. Its worker holds `store.worker_clone()` and
//!   `library_worker` (never a full `Store`, so no self-cycles).
//! - **Bridge never blocks or writes disk.** `snapshot()` and `drain()` read
//!   in-memory state and reconcile installed entries against
//!   `library_worker.current_nowait()`. All network I/O and `verso/samples.json`
//!   reads/writes run on the sample worker thread.
//! - **Non-blocking cancel & immediate retry.** Cancelling while reading from
//!   the socket releases `StrideReservation` immediately and abandons the
//!   blocked socket thread, while `PartFile` stays owned on that thread until
//!   it exits. An immediate retry starts on a fresh worker thread with a
//!   separate part file without waiting for the 20 s idle timeout or racing on
//!   truncation.
//!
//! Children: `types` (flat UniFFI records and enums), `catalog` (manifest
//! parsing and strict origin/URL/field validation), `tests`.

mod catalog;
#[cfg(test)]
mod tests;
mod types;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use verso_core::download::Pacer;
use verso_core::library::format::BookFormat;
use verso_core::library::intake::{self, StrideReservation};
use verso_core::library::worker::Worker as CoreLibraryWorker;
use verso_core::library::{LibraryIndex, fingerprint};
use verso_core::lock::MutexExt;
use verso_core::net::{Client, FetchError, SaveError, Timeouts};
use verso_core::store::{Store, atomic_bytes};

use crate::app::PhoneNetwork;
use crate::bridge::{self, Waker, dirty};
use crate::error::MobileError;

pub(crate) use catalog::SampleSource;
pub use types::{
    InstalledSample, SampleError, SampleFailure, SampleInfo, SampleStep, SampleWorking, SamplesEvent, SamplesSnapshot,
};

const SAMPLES_FILE: &str = "samples.json";
const SAMPLES_FILE_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SavedSample {
    book_id: String,
    fingerprint: String,
}

#[derive(Serialize, Deserialize)]
struct SavedFile {
    version: u32,
    #[serde(default)]
    installed: BTreeMap<String, SavedSample>,
}

enum Task {
    LoadSaved,
    Refresh,
    Download(Box<catalog::CatalogEntry>),
    #[cfg(test)]
    Die,
}

struct ReadingGuard {
    room: Arc<Mutex<StrideReservation>>,
}

struct Working {
    id: String,
    step: SampleStep,
    cancel: Arc<AtomicBool>,
    /// Held while reading from the socket so `cancel()` can release the
    /// reservation and abandon the thread immediately.
    reading: Option<ReadingGuard>,
}

#[derive(Default)]
struct WorkerState {
    queue: VecDeque<Task>,
    fetching: bool,
    catalog_error: Option<SampleError>,
    catalog: Vec<catalog::CatalogEntry>,
    working: Option<Working>,
    failed: Option<SampleFailure>,
    saved: BTreeMap<String, SavedSample>,
    saved_loaded: bool,
    /// Generation of the active worker thread; `None` when idle or abandoned.
    thread: Option<u64>,
    last_thread: u64,
    worker_gone: bool,
    revision: u64,
    pacer: Pacer,
}

struct Runner {
    store: Store,
    library: CoreLibraryWorker,
    network: Arc<PhoneNetwork>,
    source: SampleSource,
    timeouts: Timeouts,
    waker: Arc<dyn Waker>,
    state: Mutex<WorkerState>,
}

/// Premade Readaloud sample catalog and downloader for one [`App`](crate::App).
#[derive(uniffi::Object)]
pub struct Samples {
    runner: Arc<Runner>,
    /// Snapshot revision & reconciled state last emitted by `drain()`.
    told: Mutex<Option<ToldState>>,
    closed: AtomicBool,
}

#[derive(Clone, PartialEq, Eq)]
struct ToldState {
    worker_revision: u64,
    offline: bool,
    installed: Vec<InstalledSample>,
    snapshot_revision: u64,
}

impl Samples {
    pub(crate) fn open(
        store: Store,
        library: CoreLibraryWorker,
        network: Arc<PhoneNetwork>,
        source: SampleSource,
        waker: Arc<dyn Waker>,
    ) -> Result<Arc<Self>, MobileError> {
        Self::open_with_timeouts(store, library, network, source, Timeouts::default(), waker)
    }

    pub(crate) fn open_with_timeouts(
        store: Store,
        library: CoreLibraryWorker,
        network: Arc<PhoneNetwork>,
        source: SampleSource,
        timeouts: Timeouts,
        waker: Arc<dyn Waker>,
    ) -> Result<Arc<Self>, MobileError> {
        let runner = Arc::new(Runner {
            store,
            library,
            network,
            source,
            timeouts,
            waker,
            state: Mutex::new(WorkerState::default()),
        });
        // Load `verso/samples.json` off the bridge thread.
        runner.enqueue(Task::LoadSaved);
        Ok(Arc::new(Self { runner, told: Mutex::new(None), closed: AtomicBool::new(false) }))
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn kill_for_test(&self) {
        self.runner.enqueue(Task::Die);
    }

    fn guarded<T>(&self, what: &str, f: impl FnOnce() -> Result<T, MobileError>) -> Result<T, MobileError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(MobileError::Closed);
        }
        let result = bridge::call(what, f);
        if matches!(result, Err(MobileError::Panicked { .. })) {
            self.closed.store(true, Ordering::SeqCst);
        }
        result
    }

    fn snapshot_from_state(
        state: &WorkerState,
        revision: u64,
        offline: bool,
        installed: Vec<InstalledSample>,
    ) -> SamplesSnapshot {
        SamplesSnapshot {
            revision,
            fetching: state.fetching,
            offline,
            catalog_error: state.catalog_error.clone(),
            samples: state.catalog.iter().map(|entry| entry.info.clone()).collect(),
            working: state.working.as_ref().map(|w| SampleWorking { id: w.id.clone(), step: w.step }),
            installed,
            failed: state.failed.clone(),
        }
    }

    fn build_snapshot(&self, revision: u64) -> SamplesSnapshot {
        let state = self.runner.state.lock_unpoisoned();
        let offline = self.runner.network.is_off();
        let index = self.runner.library.current_nowait();
        let installed = reconcile_installed(&state.saved, &state.catalog, index.as_deref());
        Self::snapshot_from_state(&state, revision, offline, installed)
    }
}

impl Drop for Samples {
    fn drop(&mut self) {
        let mut state = self.runner.state.lock_unpoisoned();
        state.queue.clear();
        state.fetching = false;
        state.worker_gone = true;
        if let Some(working) = state.working.take() {
            working.cancel.store(true, Ordering::Relaxed);
            if let Some(reading) = working.reading {
                reading.room.lock_unpoisoned().release();
            }
        }
        state.thread = None;
    }
}

#[uniffi::export]
impl Samples {
    /// Latest catalog, download progress, installed status, and errors without waiting.
    pub fn snapshot(&self) -> Result<SamplesSnapshot, MobileError> {
        self.guarded("Samples::snapshot", || {
            let rev = self.told.lock_unpoisoned().as_ref().map_or(0, |t| t.snapshot_revision);
            Ok(self.build_snapshot(rev))
        })
    }

    /// Fetches `samples/catalog.json` on the worker thread.
    pub fn refresh(&self) -> Result<(), MobileError> {
        self.guarded("Samples::refresh", || {
            let mut state = self.runner.state.lock_unpoisoned();
            if state.worker_gone {
                return Err(MobileError::WorkerGone);
            }
            if state.fetching {
                return Ok(());
            }
            state.fetching = true;
            state.catalog_error = None;
            state.queue.push_back(Task::Refresh);
            self.runner.start(&mut state);
            self.runner.changed(state);
            Ok(())
        })
    }

    /// Starts downloading and importing sample `id` on the worker thread.
    /// Duplicate calls while `id` is already active or queued are ignored.
    pub fn download(&self, id: String) -> Result<(), MobileError> {
        self.guarded("Samples::download", || {
            if !catalog::is_valid_sample_id(&id) {
                return Err(MobileError::InvalidInput { message: "invalid sample id".into() });
            }
            let mut state = self.runner.state.lock_unpoisoned();
            if state.worker_gone {
                return Err(MobileError::WorkerGone);
            }
            // Ignore duplicate download(id) while active or queued.
            let active = state.working.as_ref().is_some_and(|w| w.id == id && !w.cancel.load(Ordering::Relaxed));
            let queued = state.queue.iter().any(|task| matches!(task, Task::Download(entry) if entry.info.id == id));
            if active || queued {
                return Ok(());
            }
            let Some(entry) = state.catalog.iter().find(|entry| entry.info.id == id).cloned() else {
                state.failed = Some(SampleFailure { sample_id: id, error: SampleError::NotFound });
                self.runner.changed(state);
                return Ok(());
            };
            if state.failed.as_ref().is_some_and(|f| f.sample_id == id) {
                state.failed = None;
            }
            state.queue.push_back(Task::Download(Box::new(entry)));
            self.runner.start(&mut state);
            self.runner.changed(state);
            Ok(())
        })
    }

    /// Cancels an active or queued download for `id`. Releases its space
    /// reservation immediately and abandons the blocked socket thread so a
    /// retry does not stall.
    pub fn cancel(&self, id: String) -> Result<(), MobileError> {
        self.guarded("Samples::cancel", || {
            if !catalog::is_valid_sample_id(&id) {
                return Err(MobileError::InvalidInput { message: "invalid sample id".into() });
            }
            let mut state = self.runner.state.lock_unpoisoned();
            let before_len = state.queue.len();
            state.queue.retain(|task| !matches!(task, Task::Download(entry) if entry.info.id == id));
            let mut cancelled = state.queue.len() != before_len;

            if let Some(working) = state.working.take_if(|w| w.id == id) {
                working.cancel.store(true, Ordering::Relaxed);
                if let Some(reading) = working.reading {
                    // Release reservation immediately and abandon the blocked
                    // socket thread; its local PartFile stays on that thread
                    // until exit so an immediate retry gets a distinct part file.
                    reading.room.lock_unpoisoned().release();
                    state.thread = None;
                    cancelled = true;
                } else {
                    // Already in Preparing or Finishing; leave `working` in
                    // place so the worker finishes its check and reports.
                    state.working = Some(working);
                }
            }
            if cancelled {
                state.failed = Some(SampleFailure { sample_id: id, error: SampleError::Cancelled });
                self.runner.start(&mut state);
                self.runner.changed(state);
            }
            Ok(())
        })
    }

    /// Emits a new snapshot when worker state, connectivity, or library
    /// reconciliation changed, and `WorkerGone` if the worker died.
    pub fn drain(&self) -> Result<Vec<SamplesEvent>, MobileError> {
        self.guarded("Samples::drain", || {
            let mut events = Vec::new();
            let mut told = self.told.lock_unpoisoned();
            let state = self.runner.state.lock_unpoisoned();
            let worker_revision = state.revision;
            let worker_gone = state.worker_gone;
            let offline = self.runner.network.is_off();
            let index = self.runner.library.current_nowait();
            let installed = reconcile_installed(&state.saved, &state.catalog, index.as_deref());

            let changed = match told.as_ref() {
                None => true,
                Some(prev) => {
                    prev.worker_revision != worker_revision || prev.offline != offline || prev.installed != installed
                }
            };
            if changed {
                let next_rev = told.as_ref().map_or(1, |t| t.snapshot_revision + 1);
                let snapshot = Self::snapshot_from_state(&state, next_rev, offline, installed.clone());
                *told = Some(ToldState { worker_revision, offline, installed, snapshot_revision: next_rev });
                events.push(SamplesEvent::Snapshot { snapshot });
            }
            drop(state);
            drop(told);
            if worker_gone {
                self.closed.store(true, Ordering::SeqCst);
                events.push(SamplesEvent::WorkerGone);
            }
            Ok(events)
        })
    }
}

/// Reconciles persisted sample records and catalog entries against the live
/// library index with zero disk I/O. Deleting the book from the library removes
/// it from the installed list so the sample resets to downloadable, and
/// pre-existing fingerprinted copies show as installed immediately.
fn reconcile_installed(
    saved: &BTreeMap<String, SavedSample>,
    catalog: &[catalog::CatalogEntry],
    index: Option<&LibraryIndex>,
) -> Vec<InstalledSample> {
    let Some(index) = index else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (sample_id, record) in saved {
        let found = index.books.iter().find(|book| {
            book.available
                && (book.id == record.book_id
                    || (!record.fingerprint.is_empty() && book.fingerprint == record.fingerprint))
        });
        if let Some(book) = found {
            out.push(InstalledSample { sample_id: sample_id.clone(), book_id: book.id.clone() });
        }
    }
    for entry in catalog {
        if out.iter().any(|item| item.sample_id == entry.info.id) {
            continue;
        }
        let found = index
            .books
            .iter()
            .find(|book| book.available && !book.fingerprint.is_empty() && book.fingerprint == entry.info.sha256);
        if let Some(book) = found {
            out.push(InstalledSample { sample_id: entry.info.id.clone(), book_id: book.id.clone() });
        }
    }
    out
}

/// Finds an existing available book matching `sha256` (or `fingerprint`),
/// hashing an un-fingerprinted book of matching size on demand.
fn find_existing_book(
    index: &LibraryIndex,
    fingerprint: &str,
    size_bytes: u64,
    cancel: &AtomicBool,
) -> Option<(String, String)> {
    index
        .books
        .iter()
        .filter(|book| book.available)
        .find(|book| {
            if book.fingerprint.is_empty() {
                book.audio.is_none()
                    && book.stamp.size == size_bytes
                    && fingerprint::of_file(&book.path, book.format(), &index.books, &|| cancel.load(Ordering::Relaxed))
                        .is_ok_and(|existing| existing == fingerprint)
            } else {
                book.fingerprint == fingerprint
            }
        })
        .map(|book| (book.id.clone(), fingerprint.to_owned()))
}

impl Runner {
    fn enqueue(self: &Arc<Self>, task: Task) {
        let mut state = self.state.lock_unpoisoned();
        if state.worker_gone {
            return;
        }
        state.queue.push_back(task);
        self.start(&mut state);
    }

    fn start(self: &Arc<Self>, state: &mut WorkerState) {
        if state.thread.is_some() || state.queue.is_empty() || state.worker_gone {
            return;
        }
        state.last_thread += 1;
        let (this, number) = (self.clone(), state.last_thread);
        match std::thread::Builder::new().name("verso-mobile-samples".into()).spawn(move || this.work(number)) {
            Ok(_) => state.thread = Some(number),
            Err(e) => {
                log::error!("starting samples worker: {e}");
                state.fetching = false;
                state.queue.clear();
                state.worker_gone = true;
            }
        }
    }

    fn changed(&self, mut state: MutexGuard<'_, WorkerState>) {
        state.revision += 1;
        drop(state);
        self.waker.wake(dirty::SAMPLES);
    }

    fn work(&self, number: u64) {
        struct PanicGuard<'a> {
            runner: &'a Runner,
            number: u64,
            clean: bool,
        }
        impl Drop for PanicGuard<'_> {
            fn drop(&mut self) {
                if self.clean {
                    return;
                }
                let mut state = self.runner.state.lock_unpoisoned();
                if state.thread != Some(self.number) {
                    return; // Abandoned by cancel(); do not poison the new worker.
                }
                state.thread = None;
                state.working = None;
                state.fetching = false;
                state.queue.clear();
                state.worker_gone = true;
                self.runner.changed(state);
            }
        }

        let mut guard = PanicGuard { runner: self, number, clean: false };
        loop {
            let task = {
                let mut state = self.state.lock_unpoisoned();
                if state.thread != Some(number) {
                    guard.clean = true;
                    return;
                }
                let Some(task) = state.queue.pop_front() else {
                    state.thread = None;
                    guard.clean = true;
                    return;
                };
                task
            };
            match task {
                Task::LoadSaved => self.ensure_saved_loaded(number),
                Task::Refresh => {
                    self.ensure_saved_loaded(number);
                    self.run_refresh(number);
                }
                Task::Download(entry) => {
                    self.ensure_saved_loaded(number);
                    self.run_download(number, *entry);
                }
                #[cfg(test)]
                Task::Die => panic!("samples worker killed by test"),
            }
        }
    }

    fn samples_file_path(&self) -> PathBuf {
        self.store.paths().data.join(SAMPLES_FILE)
    }

    fn ensure_saved_loaded(&self, number: u64) {
        if self.state.lock_unpoisoned().saved_loaded {
            return;
        }
        let loaded = load_saved_file(&self.samples_file_path());
        let mut state = self.state.lock_unpoisoned();
        if state.thread != Some(number) {
            return;
        }
        if !state.saved_loaded {
            state.saved = loaded;
            state.saved_loaded = true;
            self.changed(state);
        }
    }

    fn persist_installed(&self, sample_id: &str, book_id: String, fingerprint: String) -> Result<(), SampleError> {
        let mut map = self.state.lock_unpoisoned().saved.clone();
        map.insert(sample_id.to_owned(), SavedSample { book_id, fingerprint });
        let file = SavedFile { version: SAMPLES_FILE_VERSION, installed: map.clone() };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| SampleError::Storage { detail: e.to_string() })?;
        atomic_bytes(&self.samples_file_path(), &bytes).map_err(|e| SampleError::Storage { detail: e.to_string() })?;
        let mut state = self.state.lock_unpoisoned();
        state.saved = map;
        state.saved_loaded = true;
        Ok(())
    }

    fn run_refresh(&self, number: u64) {
        let result = self.fetch_manifest();
        let mut state = self.state.lock_unpoisoned();
        if state.thread != Some(number) {
            return;
        }
        state.fetching = false;
        match result {
            Ok(entries) => {
                state.catalog = entries;
                state.catalog_error = None;
                // A fresh catalog satisfies the card's Retry even if the entry
                // is unchanged. Keep unrelated download failures visible.
                if state.failed.as_ref().is_some_and(|failure| {
                    matches!(
                        failure.error,
                        SampleError::HttpStatus { status: 404 | 410 }
                            | SampleError::IntegrityMismatch
                            | SampleError::TooLarge
                            | SampleError::NotFound
                    )
                }) {
                    state.failed = None;
                }
            }
            Err(err) => {
                state.catalog_error = Some(err);
            }
        }
        self.changed(state);
    }

    fn fetch_manifest(&self) -> Result<Vec<catalog::CatalogEntry>, SampleError> {
        if self.network.is_off() {
            return Err(SampleError::Offline);
        }
        let client = Client::new(self.timeouts.connect, self.timeouts.total, self.source.https_only);
        let answer = client
            .get_no_redirect(&self.source.manifest_url, &[("Accept", "application/json")], catalog::MAX_MANIFEST_BYTES)
            .map_err(|e| map_fetch_error(e, self.network.is_off()))?;
        if answer.status != 200 {
            return Err(SampleError::HttpStatus { status: answer.status });
        }
        catalog::parse_manifest(&answer.body, &self.source)
    }

    fn run_download(&self, number: u64, entry: catalog::CatalogEntry) {
        let cancel = Arc::new(AtomicBool::new(false));
        let sample_id = entry.info.id.clone();
        {
            let mut state = self.state.lock_unpoisoned();
            if state.thread != Some(number) {
                return;
            }
            if state.failed.as_ref().is_some_and(|f| f.sample_id == sample_id) {
                state.failed = None;
            }
            state.working = Some(Working {
                id: sample_id.clone(),
                step: SampleStep::Preparing,
                cancel: cancel.clone(),
                reading: None,
            });
            state.pacer = Pacer::default();
            self.changed(state);
        }

        let result = self.execute_download(number, &entry, &cancel);
        let mut state = self.state.lock_unpoisoned();
        if state.thread != Some(number) {
            return; // Abandoned by cancel(); outcome was already published.
        }
        state.working = None;
        match result {
            Ok(()) => {
                if state.failed.as_ref().is_some_and(|f| f.sample_id == sample_id) {
                    state.failed = None;
                }
            }
            Err(err) => {
                state.failed = Some(SampleFailure { sample_id, error: err });
            }
        }
        self.changed(state);
    }

    fn frozen(&self) -> bool {
        self.store.frozen() || self.store.live_data_edited()
    }

    fn target_dir(&self) -> Result<PathBuf, SampleError> {
        let paths = self.store.paths();
        let dir = paths
            .imports
            .as_ref()
            .or_else(|| paths.library_folders.first())
            .ok_or_else(|| SampleError::Storage { detail: "no books folder configured".into() })?;
        std::fs::create_dir_all(dir).map_err(|e| SampleError::Storage { detail: e.to_string() })?;
        Ok(dir.clone())
    }

    fn execute_download(
        &self,
        number: u64,
        entry: &catalog::CatalogEntry,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(), SampleError> {
        let check_cancel = || if cancel.load(Ordering::Relaxed) { Err(SampleError::Cancelled) } else { Ok(()) };

        check_cancel()?;
        if self.frozen() {
            return Err(SampleError::Frozen);
        }
        if self.library.is_stopped() {
            return Err(SampleError::Other { detail: "library worker stopped".into() });
        }
        // Pre-check existing available books against entry.sha256 before downloading.
        let index = self.library.current();
        if let Some((book_id, fp)) = find_existing_book(&index, &entry.info.sha256, entry.info.size_bytes, cancel) {
            self.persist_installed(&entry.info.id, book_id, fp)?;
            return Ok(());
        }
        check_cancel()?;
        if self.network.is_off() {
            return Err(SampleError::Offline);
        }

        let dir = self.target_dir()?;
        intake::sweep_stale_parts(&dir);
        let room = Arc::new(Mutex::new(
            StrideReservation::new(self.store.space(), &dir, entry.info.size_bytes).map_err(map_intake_error)?,
        ));
        let mut part_file = intake::create_part(&dir, intake::UPLOAD_PART)
            .map_err(|e| SampleError::Storage { detail: e.to_string() })?;

        // Enter the reading phase under lock so `cancel()` can release `room`
        // immediately; `part_file` stays owned on this thread until exit.
        {
            let mut state = self.state.lock_unpoisoned();
            if state.thread != Some(number) || cancel.load(Ordering::Relaxed) {
                room.lock_unpoisoned().release();
                return Err(SampleError::Cancelled);
            }
            if let Some(working) = &mut state.working {
                working.reading = Some(ReadingGuard { room: room.clone() });
            }
            state.pacer = Pacer::default();
        }

        let expected_size = entry.info.size_bytes;
        let cap = expected_size.min(catalog::MAX_SAMPLE_BYTES);
        let mut hasher = intake::Hasher::new();
        let mut head = Vec::with_capacity(intake::ZIP_HEADER.len());
        let mut written = 0u64;
        let mut oversize = false;
        let mut space_full = false;

        let client = Client::for_downloads(self.timeouts.connect, self.timeouts.idle, self.source.https_only);
        let saved = client.save_chunked(
            &entry.url,
            &[],
            part_file.path(),
            cap,
            &mut |bytes, next_total| {
                if cancel.load(Ordering::Relaxed) {
                    return false;
                }
                if next_total > catalog::MAX_SAMPLE_BYTES || next_total > expected_size {
                    oversize = true;
                    return false;
                }
                if room.lock_unpoisoned().cover(bytes.len() as u64).is_err() {
                    space_full = true;
                    return false;
                }
                let missing = intake::ZIP_HEADER.len().saturating_sub(head.len()).min(bytes.len());
                head.extend_from_slice(&bytes[..missing]);
                hasher.update(bytes);
                true
            },
            &mut |done| {
                let delta = done.saturating_sub(written);
                room.lock_unpoisoned().wrote(delta);
                written = done;
                self.report_progress(number, cancel, done, expected_size);
                !cancel.load(Ordering::Relaxed)
            },
        );
        room.lock_unpoisoned().release();
        check_cancel()?;

        let answer = match saved {
            Ok(answer) => answer,
            Err(SaveError::Cancelled) => return Err(SampleError::Cancelled),
            Err(SaveError::Stalled) => {
                return Err(if oversize {
                    SampleError::TooLarge
                } else if space_full {
                    SampleError::SpaceFull
                } else {
                    SampleError::BadResponse
                });
            }
            Err(SaveError::Fetch(FetchError::TooLarge(_))) => return Err(SampleError::TooLarge),
            Err(SaveError::Fetch(e)) => return Err(map_fetch_error(e, self.network.is_off())),
            Err(SaveError::Io(e)) => return Err(SampleError::Storage { detail: e.to_string() }),
        };
        if answer.status != 200 {
            return Err(SampleError::HttpStatus { status: answer.status });
        }

        // Transition to Finishing under lock.
        {
            let mut state = self.state.lock_unpoisoned();
            if state.thread != Some(number) || cancel.load(Ordering::Relaxed) {
                return Err(SampleError::Cancelled);
            }
            if let Some(working) = &mut state.working {
                working.step = SampleStep::Finishing;
                working.reading = None;
            }
            self.changed(state);
        }

        if written != expected_size {
            return Err(SampleError::IntegrityMismatch);
        }
        let digest = hasher.finish();
        if digest != entry.info.sha256 {
            return Err(SampleError::IntegrityMismatch);
        }

        check_cancel()?;
        if self.frozen() {
            return Err(SampleError::Frozen);
        }

        intake::sniff(BookFormat::Epub, &entry.info.filename, &head).map_err(map_intake_error)?;
        let metadata = intake::read_book_metadata(part_file.path(), BookFormat::Epub).map_err(map_intake_error)?;
        if metadata.drm_protected {
            return Err(SampleError::InvalidBook { detail: "DRM-protected EPUB".into() });
        }

        let index = self.library.current();
        let fp = fingerprint::of_stream(digest, part_file.path(), Some(BookFormat::Epub), &index.books)
            .map_err(|e| SampleError::Storage { detail: format!("{e:#}") })?;
        if let Some((book_id, existing_fp)) = find_existing_book(&index, &fp, expected_size, cancel) {
            // Existing matching book: drop part file without adding a second copy.
            drop(part_file);
            self.persist_installed(&entry.info.id, book_id, existing_fp)?;
            return Ok(());
        }

        check_cancel()?;
        if self.frozen() {
            return Err(SampleError::Frozen);
        }
        if self.library.is_stopped() {
            return Err(SampleError::Other { detail: "library worker stopped".into() });
        }

        let target = intake::finish_book_part(&mut part_file, &dir, &entry.info.filename)
            .map_err(|e| SampleError::Storage { detail: e.to_string() })?;
        let book = intake::library_book(&target, metadata, fp.clone()).map_err(map_intake_error)?;
        let added = self
            .library
            .add_book(book)
            .ok_or_else(|| SampleError::Other { detail: "library worker stopped".into() })?;
        self.persist_installed(&entry.info.id, added.id, fp)?;
        Ok(())
    }

    fn report_progress(&self, number: u64, cancel: &Arc<AtomicBool>, done: u64, total: u64) {
        let mut state = self.state.lock_unpoisoned();
        if state.thread != Some(number)
            || cancel.load(Ordering::Relaxed)
            || !state.pacer.due(Some((done, total)), Instant::now())
        {
            return;
        }
        if let Some(working) = &mut state.working {
            working.step = SampleStep::Downloading { done, total };
            self.changed(state);
        }
    }
}

fn load_saved_file(path: &Path) -> BTreeMap<String, SavedSample> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(e) => {
            log::warn!("reading {}: {e}", path.display());
            return BTreeMap::new();
        }
    };
    match serde_json::from_slice::<SavedFile>(&bytes) {
        Ok(file) if file.version == SAMPLES_FILE_VERSION => file.installed,
        Ok(file) => {
            log::warn!("ignoring {} with unsupported version {}", path.display(), file.version);
            BTreeMap::new()
        }
        Err(e) => {
            log::warn!("ignoring corrupt {}: {e}", path.display());
            BTreeMap::new()
        }
    }
}

fn map_fetch_error(error: FetchError, offline: bool) -> SampleError {
    if offline {
        return SampleError::Offline;
    }
    match error {
        FetchError::Timeout => SampleError::Timeout,
        FetchError::Unreachable(_) => SampleError::Unreachable,
        FetchError::Tls(_) => SampleError::Tls,
        FetchError::Status(status) => SampleError::HttpStatus { status },
        FetchError::TooLarge(_) | FetchError::Insecure(_) => SampleError::BadResponse,
        FetchError::Other(detail) => SampleError::Other { detail },
    }
}

fn map_intake_error(error: intake::Error) -> SampleError {
    match error {
        intake::Error::SpaceFull => SampleError::SpaceFull,
        intake::Error::TooLarge(_) => SampleError::TooLarge,
        intake::Error::SpaceUnreadable(e) | intake::Error::Io { error: e, .. } => {
            SampleError::Storage { detail: e.to_string() }
        }
        intake::Error::Name(p) => SampleError::InvalidBook { detail: format!("{p:?}") },
        intake::Error::Invalid(f) => SampleError::InvalidBook { detail: format!("{f:?}") },
        intake::Error::Metadata { detail, .. } => SampleError::InvalidBook { detail },
        other => SampleError::Other { detail: other.to_string() },
    }
}
