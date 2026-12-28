package app.versoreader.shared.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.verso_mobile.InstalledSample as RustInstalledSample
import uniffi.verso_mobile.MobileException
import uniffi.verso_mobile.SampleError as RustSampleError
import uniffi.verso_mobile.SampleFailure as RustSampleFailure
import uniffi.verso_mobile.SampleInfo as RustSampleInfo
import uniffi.verso_mobile.SampleStep as RustSampleStep
import uniffi.verso_mobile.SampleWorking as RustSampleWorking
import uniffi.verso_mobile.Samples as RustSamples
import uniffi.verso_mobile.SamplesEvent as RustSamplesEvent
import uniffi.verso_mobile.SamplesSnapshot as RustSamplesSnapshot

/**
 * [Samples] over the one UniFFI object, which is made on first use and only
 * touched on the bridge dispatcher. [AndroidVersoCore] drains and closes it.
 */
internal class AndroidSamples(
    private val dispatcher: BridgeDispatcher,
    open: () -> RustSamples?,
) : Samples {
    private val handle: BridgeObject<RustSamples> = BridgeObject("samples", open) { onLost() }
    private val snapshotFlow = MutableStateFlow<SamplesSnapshot?>(null)
    override val snapshot: StateFlow<SamplesSnapshot?> = snapshotFlow.asStateFlow()

    override suspend fun refresh() {
        dispatcher.call { refreshNow() }
    }

    /** Starts a catalog fetch and publishes the snapshot with fetching active. */
    private fun refreshNow() {
        try {
            handle.use {
                it.refresh()
                snapshotFlow.value = it.snapshot().toModel()
            }
        } catch (e: MobileException) {
            VersoLog.e("VersoCore", "refresh samples failed: $e")
            if (e is MobileException.WorkerGone) drain()
        }
        if (handle.ifOpen {} == null) {
            settleSnapshot()
        }
    }

    override suspend fun download(id: String) {
        dispatcher.call {
            try {
                handle.use { it.download(id) }
            } catch (e: MobileException) {
                VersoLog.e("VersoCore", "download sample failed: $e")
            }
        }
    }

    override suspend fun cancel(id: String) {
        dispatcher.call {
            try {
                // Only an existing samples object has a download to cancel.
                handle.ifOpen { it.cancel(id) }
            } catch (e: MobileException) {
                VersoLog.e("VersoCore", "cancel sample failed: $e")
            }
        }
    }

    /** Hands out the answers that are ready; on the dispatcher. */
    fun drain() = handle.drain({ it.drain() }) { event ->
        when (event) {
            is RustSamplesEvent.Snapshot -> snapshotFlow.value = event.snapshot.toModel()
            RustSamplesEvent.WorkerGone -> handle.lose()
        }
    }

    private fun onLost() {
        val hadSnapshot = snapshotFlow.value != null
        settleSnapshot()
        // Reload on a fresh object in a turn of its own: this one may be inside the call that lost it.
        if (hadSnapshot) dispatcher.post { refreshNow() }
    }

    private fun settleSnapshot() {
        // Null means still loading. A replacement worker needs a fresh catalog before it can download.
        snapshotFlow.value = SamplesSnapshot(
            revision = snapshotFlow.value?.revision ?: 0,
            fetching = false,
            offline = false,
            catalogError = SampleError.Other("samples unavailable"),
            samples = emptyList(),
            working = null,
            installed = emptyList(),
            failed = null,
        )
    }

    /** Lets go of the object at the app's end; on the dispatcher. */
    fun close() {
        handle.close()
        snapshotFlow.value = null
    }
}

internal fun RustSamplesSnapshot.toModel() = SamplesSnapshot(
    revision = revision.toLong(),
    fetching = fetching,
    offline = offline,
    catalogError = catalogError?.toModel(),
    samples = samples.map { it.toModel() },
    working = working?.toModel(),
    installed = installed.map { it.toModel() },
    failed = failed?.toModel(),
)

private fun RustSampleInfo.toModel() = SampleInfo(
    id = id,
    title = title,
    author = author,
    description = description,
    language = language,
    durationSeconds = durationSeconds.toLong(),
    sizeBytes = sizeBytes.toLong(),
    filename = filename,
    sha256 = sha256,
)

private fun RustSampleWorking.toModel() = SampleWorking(id = id, step = step.toModel())

private fun RustSampleStep.toModel(): SampleStep = when (this) {
    RustSampleStep.Preparing -> SampleStep.Preparing
    is RustSampleStep.Downloading -> SampleStep.Downloading(done.toLong(), total.toLong())
    RustSampleStep.Finishing -> SampleStep.Finishing
}

private fun RustInstalledSample.toModel() = InstalledSample(sampleId = sampleId, bookId = bookId)

private fun RustSampleFailure.toModel() = SampleFailure(sampleId = sampleId, error = error.toModel())

private fun RustSampleError.toModel(): SampleError = when (this) {
    RustSampleError.Offline -> SampleError.Offline
    RustSampleError.Timeout -> SampleError.Timeout
    RustSampleError.Unreachable -> SampleError.Unreachable
    RustSampleError.Tls -> SampleError.Tls
    is RustSampleError.HttpStatus -> SampleError.HttpStatus(status.toInt())
    RustSampleError.BadResponse -> SampleError.BadResponse
    is RustSampleError.CatalogInvalid -> SampleError.CatalogInvalid(detail)
    RustSampleError.NotFound -> SampleError.NotFound
    RustSampleError.SpaceFull -> SampleError.SpaceFull
    RustSampleError.TooLarge -> SampleError.TooLarge
    RustSampleError.IntegrityMismatch -> SampleError.IntegrityMismatch
    is RustSampleError.InvalidBook -> SampleError.InvalidBook(detail)
    RustSampleError.Frozen -> SampleError.Frozen
    is RustSampleError.Storage -> SampleError.Storage(detail)
    RustSampleError.Cancelled -> SampleError.Cancelled
    is RustSampleError.Other -> SampleError.Other(detail)
}
