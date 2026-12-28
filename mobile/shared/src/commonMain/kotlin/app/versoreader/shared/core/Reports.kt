package app.versoreader.shared.core

import kotlinx.coroutines.flow.StateFlow

/**
 * Crash reports and feedback. A call returns its own outcome, or null when it was refused and
 * changed nothing. The worker behind it starts on the first call, so make none on a start that
 * has nothing to report.
 */
interface Reports {
    /**
     * The crash to offer on Home while crash reports are off; null when there is none. A crash of
     * an earlier run shows up after [flushIfEnabled]. Once one was sent or dismissed, there is no
     * other until the next launch.
     */
    val pendingPrompt: StateFlow<PendingPrompt?>

    /**
     * Queues what an earlier run left. Only [ReportResult.Done] means it is on disk: until then
     * keep the marker and the exit watermark. Waits for the linked folders and for logins that can
     * be read, which may take the whole run. Leaving the call doesn't take the report back.
     * An [ExitReport.Oom] is also done, without being queued, while crash reports are off.
     *
     * [build] is the one that crashed; without it the report names the running one. A marker goes
     * in whole: the build in its first line is taken off, and counts before [build].
     */
    suspend fun ingestExit(report: ExitReport, build: CapturedBuild? = null): ReportResult?

    /** Sends the queue when crash reports are on, and looks for a [pendingPrompt] when they are off. */
    fun flushIfEnabled()

    /**
     * Sends the prompt with this id, and nothing else that waits. The prompt stays after
     * [ReportResult.Failed] and [ReportResult.LogsUnavailable].
     */
    suspend fun sendPending(promptId: String): ReportResult?

    /** Deletes the prompt with this id, and every other crash that waits for the reader's choice. */
    suspend fun dismissPending(promptId: String): ReportResult?

    /** Reads the redacted logs that feedback would attach. */
    suspend fun previewFeedback(): FeedbackPreviewResult?

    /**
     * Sends feedback, with logs when [includeLogs]. [previewId] sends exactly the logs of that
     * [FeedbackPreview]. Only the latest preview can be sent, once, and none from before a
     * [ReportResult.Lost]: any other is [ReportResult.Stale], and needs a new preview.
     */
    suspend fun sendFeedback(
        message: String,
        contact: String?,
        includeLogs: Boolean,
        previewId: Long? = null,
    ): ReportResult?
}

enum class ReportResult {
    Done,

    /** Offline, or something else that may work later. Nothing was lost. */
    Failed,

    /**
     * The logs can't be read, or can't be redacted while the saved logins are unreadable. Feedback
     * can be sent without them.
     */
    LogsUnavailable,

    /** The id is no longer the one in [Reports.pendingPrompt], or no longer the latest preview's. */
    Stale,

    /** Refused for good. A crash report is deleted. */
    Rejected,

    /** The worker stopped before it answered; it may be done all the same. */
    Lost,
}

/** The build that crashed, which an update may have replaced since. */
data class CapturedBuild(val appVersion: String, val buildId: String)

/** One process exit Android recorded, or one marker a crash left behind. */
sealed interface ExitReport {
    /** A crash Android recorded, with its raw tombstone when it was in native code. */
    class Crash(val exitJson: String, val tombstone: ByteArray?) : ExitReport
    data class Anr(val exitJson: String, val trace: String?) : ExitReport
    data class Oom(val exitJson: String) : ExitReport
    data class Jvm(val stack: String) : ExitReport
    data class Panic(val stack: String) : ExitReport
}

/** One attachment as it is sent; [text] is null for a binary one. */
data class ReportFile(val name: String, val text: String?)

/** A crash that waits for the reader's choice. [createdAtUnix] is when it was queued, not when it crashed. */
data class PendingPrompt(val id: String, val createdAtUnix: Long, val files: List<ReportFile>)

/** The logs that feedback attaches when it is sent with this [id]. */
data class FeedbackPreview(val id: Long, val files: List<ReportFile>)

sealed interface FeedbackPreviewResult {
    data class Ready(val preview: FeedbackPreview) : FeedbackPreviewResult

    /** The logs can't be read, or can't be redacted while the saved logins are unreadable. */
    data object Failed : FeedbackPreviewResult

    /** The worker stopped before it answered. */
    data object Lost : FeedbackPreviewResult
}
