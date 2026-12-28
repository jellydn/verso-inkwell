package app.versoreader.shared.reports

import app.versoreader.shared.core.FeedbackPreviewResult
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.test.FakeReports
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class FeedbackViewModelTest {
    private val dispatcher = StandardTestDispatcher()

    @BeforeTest
    fun setUp() = Dispatchers.setMain(dispatcher)

    @AfterTest
    fun tearDown() = Dispatchers.resetMain()

    private val reports = FakeReports()
    private val open = MutableStateFlow(true)
    // Not before setUp: it starts a coroutine.
    private val model by lazy { FeedbackViewModel(reports, open) }
    private val state get() = model.state.value

    private fun written() {
        model.setMessage("Pages skip")
        model.setContact("  me@example.org ")
    }

    @Test
    fun limitsCountCodePointsAndABlankMessageCannotBeSent() {
        for (blank in listOf("", " \n\t", 7.toChar() + " ")) {
            model.setMessage(blank)
            assertFalse(state.canSend, "'$blank'")
        }
        // Each of these is two UTF-16 units and one of Rust's characters.
        model.setMessage("📚".repeat(FEEDBACK_MESSAGE_LIMIT + 5))
        model.setContact("é📚".repeat(FEEDBACK_CONTACT_LIMIT))
        assertEquals("📚".repeat(FEEDBACK_MESSAGE_LIMIT), state.message)
        assertEquals(FEEDBACK_CONTACT_LIMIT, state.contact.codePointLength())
        assertTrue(state.canSend)
        // Writing a draft starts nothing in the core.
        assertEquals(0, reports.previews + reports.feedback.size + reports.flushes)
    }

    @Test
    fun onlySuccessClearsTheDraft() = runTest(dispatcher) {
        for ((result, note) in listOf(
            ReportResult.Failed to FeedbackNote.Failed,
            ReportResult.LogsUnavailable to FeedbackNote.LogsUnavailable,
            ReportResult.Rejected to FeedbackNote.Rejected,
            ReportResult.Lost to FeedbackNote.Lost,
            null to FeedbackNote.NotSent,
            ReportResult.Done to FeedbackNote.Sent,
        )) {
            written()
            reports.result = result
            model.send()
            runCurrent()
            assertEquals(note, state.note, "$result")
            assertEquals(if (result == ReportResult.Done) "" else "Pages skip", state.message, "$result")
            assertFalse(state.busy)
        }
        assertEquals("", state.contact)
        assertEquals("me@example.org", reports.feedback.last().contact)
        model.setMessage("Another")
        assertNull(state.note)
    }

    @Test
    fun theSeenPreviewGoesWithTheMessageUntilItIsStale() = runTest(dispatcher) {
        written()
        model.send()
        runCurrent()
        written()
        model.preview()
        runCurrent()
        val seen = state.preview!!.id
        model.closePreview()
        // A failure keeps it; without logs no id goes.
        reports.result = ReportResult.Failed
        model.send()
        runCurrent()
        model.setIncludeLogs(false)
        model.send()
        runCurrent()
        model.setIncludeLogs(true)
        reports.result = ReportResult.Stale
        model.send()
        runCurrent()
        assertEquals(FeedbackNote.LogsChanged, state.note)
        reports.result = ReportResult.Done
        model.send()
        runCurrent()
        assertEquals(
            listOf(true to null, true to seen, false to null, true to seen, true to null),
            reports.feedback.map { it.includeLogs to it.previewId },
        )
        assertEquals(1, reports.previews)

        // A lost worker took its preview along.
        written()
        model.preview()
        runCurrent()
        reports.result = ReportResult.Lost
        model.send()
        runCurrent()
        reports.result = ReportResult.Done
        model.send()
        runCurrent()
        assertEquals(FeedbackNote.Sent, state.note)
    }

    @Test
    fun leavingThePageForgetsThePreviewAndKeepsTheDraft() = runTest(dispatcher) {
        written()
        model.preview()
        runCurrent()
        // The second time the logs are still being read.
        for (previews in 1L..2L) {
            open.value = false
            runCurrent()
            assertNull(state.preview)
            assertFalse(state.busy)
            assertEquals("Pages skip", state.message)
            open.value = true
            runCurrent()
            assertNull(state.preview)
            assertEquals(previews, reports.previews)
            if (previews == 1L) {
                reports.gate = CompletableDeferred()
                model.preview()
                runCurrent()
                assertTrue(state.previewing)
            }
        }
        reports.gate = null
        model.send()
        runCurrent()
        assertNull(reports.feedback.single().previewId)
    }

    @Test
    fun unavailableLogsOfferSendingWithoutThem() = runTest(dispatcher) {
        written()
        reports.previewResult = FeedbackPreviewResult.Failed
        model.preview()
        runCurrent()
        assertEquals(FeedbackNote.LogsUnavailable, state.note)
        assertNull(state.preview)
        assertEquals("Pages skip", state.message)
        model.sendWithoutLogs()
        runCurrent()
        assertFalse(reports.feedback.single().includeLogs)
        assertEquals(FeedbackNote.Sent, state.note)

        written()
        reports.previewResult = FeedbackPreviewResult.Lost
        model.preview()
        runCurrent()
        assertEquals(FeedbackNote.PreviewFailed, state.note)
        assertEquals("Pages skip", state.message)
    }

    @Test
    fun nothingElseStartsWhileASendIsInFlight() = runTest(dispatcher) {
        val gate = CompletableDeferred<Unit>()
        reports.gate = gate
        written()
        model.send()
        model.send()
        runCurrent()
        model.preview()
        model.sendWithoutLogs()
        model.setMessage("changed")
        runCurrent()
        assertTrue(state.sending)
        assertEquals("Pages skip", state.message)
        assertEquals(1, reports.feedback.size)
        assertEquals(0, reports.previews)
        gate.complete(Unit)
        runCurrent()
        assertEquals("", state.message)
    }
}
