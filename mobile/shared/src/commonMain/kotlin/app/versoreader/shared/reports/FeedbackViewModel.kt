package app.versoreader.shared.reports

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.FeedbackPreview
import app.versoreader.shared.core.FeedbackPreviewResult
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.core.Reports
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** The most characters of each field, counted as Rust counts them (verso-core's `report` module). */
internal const val FEEDBACK_MESSAGE_LIMIT = 4000
internal const val FEEDBACK_CONTACT_LIMIT = 200

/** What the last send or preview came to. */
enum class FeedbackNote(val messageId: String) {
    Sent("feedback-sent"),
    NotSent("feedback-not-sent"),
    Failed("feedback-failed"),
    Rejected("feedback-rejected"),
    Lost("feedback-lost"),
    LogsUnavailable("feedback-logs-unavailable"),
    LogsChanged("feedback-logs-changed"),
    PreviewFailed("feedback-preview-failed"),
}

data class FeedbackState(
    val message: String = "",
    val contact: String = "",
    val includeLogs: Boolean = true,
    val sending: Boolean = false,
    val previewing: Boolean = false,
    /** The logs the preview sheet shows; null while it is closed. */
    val preview: FeedbackPreview? = null,
    val note: FeedbackNote? = null,
) {
    val busy: Boolean get() = sending || previewing

    /** Rust refuses a message of only spaces and control characters. */
    val canSend: Boolean get() = !busy && !message.all { it.isWhitespace() || it.isISOControl() }
}

/**
 * The feedback draft. It lives as long as the app's screens do, not the Feedback screen, and is
 * never written to disk. The reports worker starts only with [preview] or [send].
 *
 * [open] says whether the Feedback page is the open one, which a rotation doesn't change.
 */
class FeedbackViewModel(private val reports: Reports, open: Flow<Boolean>) : ViewModel() {
    private val _state = MutableStateFlow(FeedbackState())
    val state: StateFlow<FeedbackState> = _state.asStateFlow()

    /** The preview the reader last saw, to send exactly those logs. */
    private var seen: Long? = null
    private var previewJob: Job? = null

    init {
        viewModelScope.launch { open.collect { if (!it) forgetPreview() } }
    }

    /** Whoever left to make a problem happen again wants to send the logs of that, not those seen before. */
    private fun forgetPreview() {
        previewJob?.cancel()
        seen = null
        _state.update { it.copy(previewing = false, preview = null) }
    }

    fun setMessage(text: String) = edit { it.copy(message = text.takeCodePoints(FEEDBACK_MESSAGE_LIMIT)) }

    fun setContact(text: String) = edit { it.copy(contact = text.takeCodePoints(FEEDBACK_CONTACT_LIMIT)) }

    /** A note about the logs no longer applies once the choice changes. */
    fun setIncludeLogs(include: Boolean) = edit { it.copy(includeLogs = include, note = null) }

    fun closePreview() = _state.update { it.copy(preview = null) }

    fun preview() {
        if (_state.value.busy) return
        _state.update { it.copy(previewing = true, note = null) }
        previewJob = viewModelScope.launch {
            val result = reports.previewFeedback()
            val shown = (result as? FeedbackPreviewResult.Ready)?.preview
            // No id from before a lost worker can be sent.
            if (shown != null || result == FeedbackPreviewResult.Lost) seen = shown?.id
            _state.update {
                it.copy(
                    previewing = false,
                    preview = shown,
                    note = when (result) {
                        is FeedbackPreviewResult.Ready -> null
                        FeedbackPreviewResult.Failed -> FeedbackNote.LogsUnavailable
                        FeedbackPreviewResult.Lost, null -> FeedbackNote.PreviewFailed
                    },
                )
            }
        }
    }

    fun send() {
        val draft = _state.value
        if (!draft.canSend) return
        val previewId = seen.takeIf { draft.includeLogs }
        _state.update { it.copy(sending = true, note = null) }
        viewModelScope.launch {
            val contact = draft.contact.trim().ifEmpty { null }
            val result = reports.sendFeedback(draft.message, contact, draft.includeLogs, previewId)
            // A sent or refused id is used up; after a failure the same logs can still go.
            if (result == ReportResult.Done || result == ReportResult.Stale || result == ReportResult.Lost) seen = null
            val note = when (result) {
                ReportResult.Done -> FeedbackNote.Sent
                ReportResult.Failed -> FeedbackNote.Failed
                ReportResult.LogsUnavailable -> FeedbackNote.LogsUnavailable
                ReportResult.Stale -> FeedbackNote.LogsChanged
                ReportResult.Rejected -> FeedbackNote.Rejected
                ReportResult.Lost -> FeedbackNote.Lost
                null -> FeedbackNote.NotSent
            }
            _state.update {
                if (result == ReportResult.Done) FeedbackState(note = note) else it.copy(sending = false, note = note)
            }
        }
    }

    fun sendWithoutLogs() {
        if (_state.value.busy) return
        setIncludeLogs(false)
        send()
    }

    /** The fields wait while a send is in flight: what was sent is what gets cleared. */
    private fun edit(change: (FeedbackState) -> FeedbackState) = _state.update {
        if (it.sending) return@update it
        val next = change(it)
        // "Sent" is about the last message, not the one now being written.
        if (next.note == FeedbackNote.Sent) next.copy(note = null) else next
    }
}

/** How many code points this is, which is what Rust calls a character. */
internal fun String.codePointLength(): Int =
    length - indices.count { it > 0 && this[it].isLowSurrogate() && this[it - 1].isHighSurrogate() }

/** The first [limit] code points. */
internal fun String.takeCodePoints(limit: Int): String {
    if (length <= limit) return this
    var end = 0
    var count = 0
    while (end < length && count < limit) {
        end += if (this[end].isHighSurrogate() && end + 1 < length && this[end + 1].isLowSurrogate()) 2 else 1
        count++
    }
    return substring(0, end)
}
