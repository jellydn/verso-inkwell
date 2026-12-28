//! Flat bridge types for the Android sample Readaloud catalog and downloader.

/// One validated sample book offered by the catalog.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SampleInfo {
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub language: String,
    pub duration_seconds: u64,
    pub size_bytes: u64,
    pub filename: String,
    pub sha256: String,
}

/// Progress phase of an active sample download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SampleStep {
    Preparing,
    Downloading { done: u64, total: u64 },
    Finishing,
}

/// The sample currently being downloaded or imported.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SampleWorking {
    pub id: String,
    pub step: SampleStep,
}

/// A sample that is currently present in the user's library.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct InstalledSample {
    pub sample_id: String,
    pub book_id: String,
}

/// Terminal failure of a sample download.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SampleFailure {
    pub sample_id: String,
    pub error: SampleError,
}

/// Why a sample catalog fetch or download failed.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SampleError {
    Offline,
    Timeout,
    Unreachable,
    Tls,
    HttpStatus { status: u16 },
    BadResponse,
    CatalogInvalid { detail: String },
    NotFound,
    SpaceFull,
    TooLarge,
    IntegrityMismatch,
    InvalidBook { detail: String },
    Frozen,
    Storage { detail: String },
    Cancelled,
    Other { detail: String },
}

/// Full state published to Kotlin on every change.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SamplesSnapshot {
    pub revision: u64,
    pub fetching: bool,
    pub offline: bool,
    pub catalog_error: Option<SampleError>,
    pub samples: Vec<SampleInfo>,
    pub working: Option<SampleWorking>,
    pub installed: Vec<InstalledSample>,
    pub failed: Option<SampleFailure>,
}

/// Events drained from [`Samples`](super::Samples).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SamplesEvent {
    Snapshot { snapshot: SamplesSnapshot },
    WorkerGone,
}
