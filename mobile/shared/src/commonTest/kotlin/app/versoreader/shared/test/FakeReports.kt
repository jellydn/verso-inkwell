package app.versoreader.shared.test

import app.versoreader.shared.core.CapturedBuild
import app.versoreader.shared.core.ExitReport
import app.versoreader.shared.core.FeedbackPreview
import app.versoreader.shared.core.FeedbackPreviewResult
import app.versoreader.shared.core.PendingPrompt
import app.versoreader.shared.core.ReportFile
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.core.Reports
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow

/** Records every call and answers with success, unless [result] or [previewResult] says otherwise. */
class FakeReports : Reports {
    data class Ingested(val report: ExitReport, val build: CapturedBuild?)

    data class SentFeedback(val message: String, val contact: String?, val includeLogs: Boolean, val previewId: Long?)

    override val pendingPrompt = MutableStateFlow<PendingPrompt?>(null)

    /** When set, a preview, sending and dismissing answer only once it completes. */
    var gate: CompletableDeferred<Unit>? = null

    /** The outcome of everything but a preview; null refuses. */
    var result: ReportResult? = ReportResult.Done

    /** The files of the next preview. */
    var previewFiles = listOf(ReportFile("verso.log", "a log line"))

    /** When set, [previewFeedback] answers this instead of [previewFiles]. */
    var previewResult: FeedbackPreviewResult? = null

    val ingested = mutableListOf<Ingested>()
    val sent = mutableListOf<String>()
    val dismissed = mutableListOf<String>()
    val feedback = mutableListOf<SentFeedback>()
    var flushes = 0
    var previews = 0L

    /** The preview that can still be sent. */
    private var preview: Long? = null

    override suspend fun ingestExit(report: ExitReport, build: CapturedBuild?): ReportResult? {
        ingested += Ingested(report, build)
        return result
    }

    override fun flushIfEnabled() {
        flushes++
    }

    override suspend fun sendPending(promptId: String): ReportResult? {
        sent += promptId
        gate?.await()
        return resolve(promptId)
    }

    override suspend fun dismissPending(promptId: String): ReportResult? {
        dismissed += promptId
        gate?.await()
        return resolve(promptId)
    }

    /** An id that isn't the prompt's is stale, and only some outcomes end the prompt, as in Rust. */
    private fun resolve(promptId: String): ReportResult? {
        if (result == null) return null
        if (pendingPrompt.value?.id != promptId) return ReportResult.Stale
        if (result != ReportResult.Failed && result != ReportResult.LogsUnavailable) pendingPrompt.value = null
        return result
    }

    override suspend fun previewFeedback(): FeedbackPreviewResult {
        previews++
        gate?.await()
        previewResult?.let { return it }
        preview = previews
        return FeedbackPreviewResult.Ready(FeedbackPreview(previews, previewFiles))
    }

    override suspend fun sendFeedback(
        message: String,
        contact: String?,
        includeLogs: Boolean,
        previewId: Long?,
    ): ReportResult? {
        feedback += SentFeedback(message, contact, includeLogs, previewId)
        gate?.await()
        // A lost worker takes its preview with it.
        if (result == ReportResult.Lost) preview = null
        if (result != ReportResult.Done) return result
        if (includeLogs && previewId != null && previewId != preview) return ReportResult.Stale
        preview = null
        return result
    }
}
