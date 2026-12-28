package app.versoreader.shared.core

import kotlinx.coroutines.flow.StateFlow

/**
 * Premade Readaloud sample catalog and downloader.
 *
 * Opened lazily on first use. Catalog state, download progress, installed
 * status, and terminal errors are published together in [snapshot].
 */
interface Samples {
    /** The latest sample catalog, download progress, installed status, and errors; null until started. */
    val snapshot: StateFlow<SamplesSnapshot?>

    /** Starts the samples object if needed and fetches the catalog. */
    suspend fun refresh()

    /** Starts downloading and importing sample [id]. Duplicate calls while active are ignored. */
    suspend fun download(id: String)

    /** Cancels an active or queued download for [id]. */
    suspend fun cancel(id: String)
}

/** One validated sample book offered by the catalog. */
data class SampleInfo(
    val id: String,
    val title: String,
    val author: String,
    val description: String,
    val language: String,
    val durationSeconds: Long,
    val sizeBytes: Long,
    val filename: String,
    val sha256: String,
)

/** Progress phase of an active sample download. */
sealed interface SampleStep {
    data object Preparing : SampleStep
    data class Downloading(val done: Long, val total: Long) : SampleStep
    data object Finishing : SampleStep
}

/** The sample currently being downloaded or imported. */
data class SampleWorking(val id: String, val step: SampleStep)

/** A sample that is currently present in the user's library. */
data class InstalledSample(val sampleId: String, val bookId: String)

/** Terminal failure of a sample download. */
data class SampleFailure(val sampleId: String, val error: SampleError)

/** Why a sample catalog fetch or download failed. */
sealed interface SampleError {
    data object Offline : SampleError
    data object Timeout : SampleError
    data object Unreachable : SampleError
    data object Tls : SampleError
    data class HttpStatus(val status: Int) : SampleError
    data object BadResponse : SampleError
    data class CatalogInvalid(val detail: String) : SampleError
    data object NotFound : SampleError
    data object SpaceFull : SampleError
    data object TooLarge : SampleError
    data object IntegrityMismatch : SampleError
    data class InvalidBook(val detail: String) : SampleError
    data object Frozen : SampleError
    data class Storage(val detail: String) : SampleError
    data object Cancelled : SampleError
    data class Other(val detail: String) : SampleError
}

/** Full state published on every change. */
data class SamplesSnapshot(
    val revision: Long,
    val fetching: Boolean,
    val offline: Boolean,
    val catalogError: SampleError?,
    val samples: List<SampleInfo>,
    val working: SampleWorking?,
    val installed: List<InstalledSample>,
    val failed: SampleFailure?,
)
