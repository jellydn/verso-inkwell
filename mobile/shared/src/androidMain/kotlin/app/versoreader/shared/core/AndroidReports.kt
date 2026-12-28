package app.versoreader.shared.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.verso_mobile.CapturedBuild as RustCapturedBuild
import uniffi.verso_mobile.ExitReport as RustExitReport
import uniffi.verso_mobile.MobileException
import uniffi.verso_mobile.PendingPrompt as RustPendingPrompt
import uniffi.verso_mobile.ReportFailure as RustReportFailure
import uniffi.verso_mobile.ReportFile as RustReportFile
import uniffi.verso_mobile.Reports as RustReports
import uniffi.verso_mobile.ReportsEvent as RustReportsEvent

/**
 * [Reports] over the one UniFFI object, which is made on first use and only touched on the bridge
 * dispatcher. [AndroidVersoCore] drains and closes it.
 */
internal class AndroidReports(
    private val dispatcher: BridgeDispatcher,
    open: () -> RustReports?,
) : Reports {
    private val handle: BridgeObject<RustReports> = BridgeObject("reports", open) { onLost() }
    private val operations =
        Operations<RustReports, ReportResult>(dispatcher, { call -> handle.use(call) }, ReportResult.Lost)
    private val previews = Operations<RustReports, FeedbackPreviewResult>(
        dispatcher,
        { call -> handle.use(call) },
        FeedbackPreviewResult.Lost,
    )
    private val promptFlow = MutableStateFlow<PendingPrompt?>(null)
    override val pendingPrompt: StateFlow<PendingPrompt?> = promptFlow.asStateFlow()

    override suspend fun ingestExit(report: ExitReport, build: CapturedBuild?): ReportResult? =
        operations.request("ingest_exit") {
            it.ingestExit(report.toRust(), build?.let { b -> RustCapturedBuild(b.appVersion, b.buildId) })
        }

    override fun flushIfEnabled() {
        dispatcher.post {
            try {
                handle.use { it.flushIfEnabled() }
            } catch (e: MobileException) {
                VersoLog.w("VersoCore", "flush_if_enabled failed: $e")
            }
        }
    }

    override suspend fun sendPending(promptId: String): ReportResult? =
        operations.request("send_pending") { it.sendPending(promptId) }

    override suspend fun dismissPending(promptId: String): ReportResult? =
        operations.request("dismiss_pending") { it.dismissPending(promptId) }

    override suspend fun previewFeedback(): FeedbackPreviewResult? =
        previews.request("preview_feedback") { it.previewFeedback() }

    override suspend fun sendFeedback(
        message: String,
        contact: String?,
        includeLogs: Boolean,
        previewId: Long?,
    ): ReportResult? = operations.request("send_feedback") {
        it.sendFeedback(message, contact, includeLogs, previewId?.toULong())
    }

    /** Hands out the answers that are ready; on the dispatcher. */
    fun drain() = handle.drain(::take) { event ->
        when (event) {
            is RustReportsEvent.Ingested -> answer(event.requestId, if (event.saved) ReportResult.Done else ReportResult.Failed)
            is RustReportsEvent.Sent -> answer(event.requestId, event.failure.toResult())
            is RustReportsEvent.Dismissed -> answer(event.requestId, event.failure.toResult())
            is RustReportsEvent.Preview -> {
                val id = event.requestId.toLong()
                val files = event.files?.map { it.toModel() }
                previews.answer(
                    id,
                    if (files == null) FeedbackPreviewResult.Failed
                    else FeedbackPreviewResult.Ready(FeedbackPreview(id, files)),
                )
            }
            RustReportsEvent.WorkerGone -> handle.lose()
        }
    }

    /**
     * The events, with the prompt read after them: Rust changes it before it answers, so whoever
     * gets an answer sees the prompt that goes with it. An object whose worker is gone refuses the
     * read, which would lose the answers that came before. Every book that opens or closes drains
     * this too, so the prompt with its logs is only handed over when it is another one.
     */
    private fun take(reports: RustReports): List<RustReportsEvent> {
        val events = reports.drain()
        if (events.none { it is RustReportsEvent.WorkerGone } && reports.pendingPromptId() != promptFlow.value?.id) {
            promptFlow.value = reports.pendingPrompt()?.toModel()
        }
        return events
    }

    private fun answer(request: ULong, result: ReportResult) = operations.answer(request.toLong(), result)

    private fun onLost() {
        val prompted = promptFlow.value != null
        settle()
        // The report is still queued, and the next object finds it again.
        if (prompted) flushIfEnabled()
    }

    /** Ends what a lost object will never answer. Its prompt goes too: the next one would refuse it. */
    private fun settle() {
        promptFlow.value = null
        operations.lose()
        previews.lose()
    }

    /** Lets go of the object at the app's end; on the dispatcher. */
    fun close() {
        handle.close()
        settle()
    }
}

private fun ExitReport.toRust(): RustExitReport = when (this) {
    is ExitReport.Crash -> RustExitReport.Crash(exitJson, tombstone)
    is ExitReport.Anr -> RustExitReport.Anr(exitJson, trace)
    is ExitReport.Oom -> RustExitReport.Oom(exitJson)
    is ExitReport.Jvm -> RustExitReport.Jvm(stack)
    is ExitReport.Panic -> RustExitReport.Panic(stack)
}

private fun RustReportFailure?.toResult(): ReportResult = when (this) {
    null -> ReportResult.Done
    RustReportFailure.RETRY -> ReportResult.Failed
    RustReportFailure.LOGS_UNAVAILABLE -> ReportResult.LogsUnavailable
    RustReportFailure.STALE -> ReportResult.Stale
    RustReportFailure.REJECTED -> ReportResult.Rejected
}

private fun RustPendingPrompt.toModel() = PendingPrompt(id, createdAtUnix, files.map { it.toModel() })

private fun RustReportFile.toModel() = ReportFile(name, text)
