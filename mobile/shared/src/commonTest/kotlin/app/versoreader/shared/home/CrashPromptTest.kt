package app.versoreader.shared.home

import app.versoreader.shared.core.PendingPrompt
import app.versoreader.shared.core.PhoneSettings
import app.versoreader.shared.core.ReportFile
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.test.FakeReports
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

@OptIn(ExperimentalCoroutinesApi::class)
class CrashPromptTest {
    private val off = FakeVersoCore().settings.phoneSettings.copy(firstLaunchDone = true, crashReports = false)
    private val waiting = PendingPrompt("one", 1, listOf(ReportFile("crash.txt", "trace")))

    private class Fixture(scope: TestScope, initial: PhoneSettings?) {
        val reports = FakeReports()
        val settings = MutableStateFlow(initial)
        val crash = CrashPrompt(reports, settings, scope.backgroundScope)
    }

    @Test
    fun offeredOnlyWithCrashReportsOffAndFirstLaunchDone() = runTest {
        val fixture = Fixture(this, null)
        fixture.reports.pendingPrompt.value = waiting
        for ((settings, shown) in listOf(
            null to false,
            off.copy(firstLaunchDone = false) to false,
            off to true,
            // Turned on in Settings, it goes at once, before the core has cleared it.
            off.copy(crashReports = true) to false,
        )) {
            fixture.settings.value = settings
            runCurrent()
            assertEquals(waiting.takeIf { shown }, fixture.crash.state.value.prompt, "$settings")
        }
    }

    @Test
    fun eachAnswerEndsThePromptOrKeepsItWithItsReason() = runTest {
        data class Case(
            val send: Boolean,
            val result: ReportResult?,
            val shown: Boolean,
            val note: String? = null,
            val notice: String? = null,
        )
        for (case in listOf(
            Case(true, ReportResult.Done, false, notice = "home-crash-sent"),
            Case(true, ReportResult.Rejected, false, notice = "home-crash-rejected"),
            Case(true, ReportResult.Stale, false),
            Case(true, ReportResult.Failed, true, note = "home-crash-send-failed"),
            Case(true, ReportResult.LogsUnavailable, true, note = "home-crash-logins"),
            // These two leave it to what the core holds, which the fake hasn't changed or has cleared.
            Case(true, ReportResult.Lost, false),
            Case(true, null, true),
            Case(false, ReportResult.Done, false),
            Case(false, ReportResult.Failed, true, note = "home-crash-dismiss-failed"),
        )) {
            val fixture = Fixture(this, off)
            fixture.reports.pendingPrompt.value = waiting
            fixture.reports.result = case.result
            runCurrent()
            if (case.send) fixture.crash.send("one") else fixture.crash.dismiss("one")
            runCurrent()
            val state = fixture.crash.state.value
            assertEquals(case.shown, state.prompt != null, "$case")
            assertEquals(case.note, state.noteId, "$case")
            assertEquals(case.notice, state.notice?.messageId, "$case")
            assertEquals(false, state.busy, "$case")
            state.notice?.let { fixture.crash.noticeShown(it.id) }
            runCurrent()
            assertNull(fixture.crash.state.value.notice)
        }
    }

    @Test
    fun aSecondTapDoesNothingWhileACallIsInFlight() = runTest {
        val fixture = Fixture(this, off)
        fixture.reports.pendingPrompt.value = waiting
        val gate = CompletableDeferred<Unit>()
        fixture.reports.gate = gate
        fixture.crash.send("one")
        fixture.crash.send("one")
        fixture.crash.dismiss("one")
        runCurrent()
        assertEquals(true, fixture.crash.state.value.sending)
        assertEquals(listOf("one"), fixture.reports.sent)
        assertEquals(emptyList(), fixture.reports.dismissed)
        gate.complete(Unit)
        runCurrent()
        assertNull(fixture.crash.state.value.prompt)
    }
}
