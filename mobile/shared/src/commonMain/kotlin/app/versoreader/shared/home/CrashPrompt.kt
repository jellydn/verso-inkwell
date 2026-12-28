package app.versoreader.shared.home

import app.versoreader.shared.core.PendingPrompt
import app.versoreader.shared.core.PhoneSettings
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.core.Reports
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** Home's offer to send the report of an earlier crash. */
data class CrashPromptState(
    /** Null when there is nothing to offer. */
    val prompt: PendingPrompt? = null,
    /** A send or a dismiss is in flight. */
    val busy: Boolean = false,
    val sending: Boolean = false,
    /** Why the last answer left the prompt up. */
    val noteId: String? = null,
    /** How the prompt ended, to be shown once. */
    val notice: CrashNotice? = null,
)

data class CrashNotice(val id: Long, val messageId: String)

/**
 * The prompt shows while crash reports are off, after first launch. Its actions live in Home's view
 * model, so an answer that arrives while another screen shows isn't lost.
 */
class CrashPrompt(
    private val reports: Reports,
    settings: Flow<PhoneSettings?>,
    private val scope: CoroutineScope,
) {
    private data class Answers(
        /** Whether the call in flight is a send; null when none is. */
        val sending: Boolean? = null,
        val note: Pair<String, String>? = null,
        /** The prompt that is over, also should the core still hold it. */
        val ended: String? = null,
        val notice: CrashNotice? = null,
    )

    private val answers = MutableStateFlow(Answers())
    private var notices = 0L

    val state: StateFlow<CrashPromptState> = combine(
        reports.pendingPrompt,
        settings.map { it != null && it.firstLaunchDone && !it.crashReports }.distinctUntilChanged(),
        answers,
    ) { pending, offered, answer ->
        val prompt = pending?.takeIf { offered && it.id != answer.ended }
        CrashPromptState(
            prompt = prompt,
            busy = answer.sending != null,
            sending = answer.sending == true,
            noteId = answer.note?.takeIf { it.first == prompt?.id }?.second,
            notice = answer.notice,
        )
    }.stateIn(scope, SharingStarted.Eagerly, CrashPromptState())

    fun send(promptId: String) = answer(promptId, sending = true) { reports.sendPending(promptId) }

    fun dismiss(promptId: String) = answer(promptId, sending = false) { reports.dismissPending(promptId) }

    fun noticeShown(id: Long) {
        answers.update { if (it.notice?.id == id) it.copy(notice = null) else it }
    }

    private fun answer(promptId: String, sending: Boolean, call: suspend () -> ReportResult?) {
        if (answers.value.sending != null) return
        answers.update { it.copy(sending = sending, note = null) }
        scope.launch {
            val result = call()
            answers.update { current ->
                val idle = current.copy(sending = null)
                when (result) {
                    ReportResult.Done, ReportResult.Rejected, ReportResult.Stale -> idle.copy(
                        ended = promptId,
                        notice = when {
                            !sending || result == ReportResult.Stale -> null
                            result == ReportResult.Done -> CrashNotice(++notices, "home-crash-sent")
                            else -> CrashNotice(++notices, "home-crash-rejected")
                        },
                    )
                    ReportResult.Failed, ReportResult.LogsUnavailable -> idle.copy(
                        note = promptId to when {
                            !sending -> "home-crash-dismiss-failed"
                            result == ReportResult.Failed -> "home-crash-send-failed"
                            else -> "home-crash-logins"
                        },
                    )
                    // Whatever the core now holds says whether it is still to be answered.
                    ReportResult.Lost, null -> idle
                }
            }
        }
    }
}
