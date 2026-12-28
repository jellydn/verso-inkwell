package app.versoreader

import android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_CACHED
import android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
import android.app.ApplicationExitInfo
import app.versoreader.shared.core.CapturedBuild
import app.versoreader.shared.core.ExitReport
import app.versoreader.shared.core.FeedbackPreviewResult
import app.versoreader.shared.core.PendingPrompt
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.core.Reports
import java.io.File
import java.io.IOException
import java.nio.file.Files
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private const val DAY = 86_400_000L
private const val NOW = 1_800_000_000_000L
private const val INSTALLED = NOW - DAY

class ReportCheckTest {
    private val dir = Files.createTempDirectory("verso-reports-test").toFile()
    private val running = CapturedBuild("2.0", "9:new")
    private val old = CapturedBuild("1.0", "8:old")
    private val reports = Recorder()
    private var exits = listOf<ProcessExit>()

    @After
    fun clean() {
        dir.deleteRecursively()
    }

    private class Recorder : Reports {
        var answer: (ExitReport) -> ReportResult? = { ReportResult.Done }
        val calls = mutableListOf<String>()
        val builds = mutableListOf<CapturedBuild?>()

        override suspend fun ingestExit(report: ExitReport, build: CapturedBuild?): ReportResult? {
            calls += when (report) {
                is ExitReport.Crash -> "crash ${time(report.exitJson)} ${report.tombstone?.size}"
                is ExitReport.Anr -> "anr ${time(report.exitJson)} ${report.trace?.length}"
                is ExitReport.Oom -> "oom ${time(report.exitJson)}"
                is ExitReport.Jvm -> "jvm ${report.stack.lines().last()}"
                is ExitReport.Panic -> "panic ${report.stack.lines().last()}"
            }
            builds += build
            return answer(report)
        }

        private fun time(json: String) = Regex("\"timestamp_ms\":(\\d+)").find(json)!!.groupValues[1].toLong() - NOW

        override fun flushIfEnabled() {
            calls += "flush"
        }

        override val pendingPrompt: StateFlow<PendingPrompt?> = MutableStateFlow(null)
        override suspend fun sendPending(promptId: String): ReportResult? = error("not here")
        override suspend fun dismissPending(promptId: String): ReportResult? = error("not here")
        override suspend fun previewFeedback(): FeedbackPreviewResult? = error("not here")
        override suspend fun sendFeedback(
            message: String,
            contact: String?,
            includeLogs: Boolean,
            previewId: Long?,
        ): ReportResult? = error("not here")
    }

    /** One launch's calls. */
    private fun launch(isolated: Boolean = false, now: Long = NOW): List<String> {
        reports.calls.clear()
        reports.builds.clear()
        runBlocking { ReportCheck(dir, isolated, running, INSTALLED, { exits }, {}, { now }).run(reports) }
        return reports.calls.toList()
    }

    private fun marker(name: String, text: String, at: Long) = File(dir, name).run {
        writeText(text)
        setLastModified(NOW + at)
    }

    private fun exit(
        reason: Int,
        at: Long,
        pid: Int = 1,
        importance: Int = IMPORTANCE_FOREGROUND,
        summary: ProcessSummary? = null,
        trace: (Int) -> ByteArray? = { null },
    ) = ProcessExit(reason, NOW + at, pid, importance = importance, summary = summary, trace = trace)

    @Test
    fun nothingLeftBehindMakesNoCall() {
        exits = listOf(
            exit(ApplicationExitInfo.REASON_USER_REQUESTED, -5_000),
            exit(ApplicationExitInfo.REASON_LOW_MEMORY, -6_000, importance = IMPORTANCE_CACHED),
            exit(ApplicationExitInfo.REASON_ANR, -8 * DAY),
            exit(ApplicationExitInfo.REASON_ANR, -5_000, summary = ProcessSummary(old, isolated = true)),
        )
        File(dir, "queue").mkdirs()
        File(dir, "queue/1.gz.tmp").writeText("")
        assertEquals(emptyList<String>(), launch())
        File(dir, "queue/1.gz").writeText("queued")
        assertEquals(listOf("flush"), launch())

        // A scenario takes only its own.
        File(dir, "queue").deleteRecursively()
        assertEquals(listOf("anr -5000 null", "flush"), launch(isolated = true))
    }

    @Test
    fun eachIsHandedOverOnceFromTheOldestWithTheBuildThatCrashed() {
        val kept = ProcessSummary(old, isolated = false)
        exits = listOf(
            exit(ApplicationExitInfo.REASON_LOW_MEMORY, -1_000),
            exit(ApplicationExitInfo.REASON_CRASH, -2_000, pid = 5, summary = kept),
            exit(ApplicationExitInfo.REASON_CRASH, -4_000, pid = 6),
            exit(ApplicationExitInfo.REASON_CRASH, -59_000, pid = 5, summary = kept),
            exit(ApplicationExitInfo.REASON_CRASH_NATIVE, -5_000, summary = kept) { limit -> ByteArray(limit) },
            exit(ApplicationExitInfo.REASON_ANR, -2 * DAY, summary = kept) { throw IOException() },
            // From before this build, and it names none.
            exit(ApplicationExitInfo.REASON_CRASH, -DAY - 1),
        )
        // Process 5 left its own stack, up to a crash dialog earlier.
        marker(JVM_MARKER, "verso-build 1.0 8:old\nPID: 5\nstack", -60_000)
        marker("pending-panic.txt", "a panic", -DAY - 1)
        assertEquals(
            listOf(
                "anr ${-2 * DAY} null", "panic a panic", "crash -5000 $TOMBSTONE_LIMIT", "crash -4000 null", "jvm stack",
                "oom -1000", "flush",
            ),
            launch(),
        )
        assertEquals(listOf(old, CapturedBuild("unknown", "unknown"), old, running, old, running), reports.builds)
        assertEquals(listOf("last-exit-ts"), dir.list()!!.toList())
        assertEquals(emptyList<String>(), launch())
    }

    @Test
    fun aFailureStopsUntilItHappenedInThreeLaunches() {
        exits = listOf(exit(ApplicationExitInfo.REASON_CRASH, -1_000), exit(ApplicationExitInfo.REASON_ANR, -3_000))
        marker(JVM_MARKER, "verso-build 1.0 8:old\nPID: 9\nfirst", -2_000)
        // Not reaching the worker doesn't count.
        reports.answer = { null }
        repeat(4) { assertEquals(listOf("anr -3000 null", "flush"), launch()) }

        reports.answer = { if (it is ExitReport.Anr) ReportResult.Lost else ReportResult.Failed }
        repeat(3) { assertEquals(listOf("anr -3000 null", "flush"), launch()) }
        assertEquals(listOf("jvm first", "flush"), launch())

        // The next crash waits beside the one that was taken, which stays as it was.
        marker(JVM_MARKER, "verso-build 1.0 8:old\nPID: 9\nsecond", -2_000)
        repeat(2) { assertEquals(listOf("jvm first", "flush"), launch()) }
        reports.answer = { ReportResult.Done }
        assertEquals(listOf("jvm second", "crash -1000 null", "flush"), launch())
        assertEquals(emptyList<String>(), launch())
    }

    @Test
    fun aCrashDuringTheHandoverIsKeptForTheNextLaunch() {
        marker("pending-panic.txt", "first", -2_000)
        reports.answer = {
            marker("pending-panic.txt", "second", -1_000)
            ReportResult.Done
        }
        assertEquals(listOf("panic first", "flush"), launch())
        reports.answer = { ReportResult.Done }
        assertEquals(listOf("panic second", "flush"), launch())
    }

    @Test
    fun aClockSetBackHidesNoNewCrash() {
        exits = listOf(exit(ApplicationExitInfo.REASON_ANR, DAY - 1))
        assertEquals(listOf("anr ${DAY - 1} null", "flush"), launch(now = NOW + DAY))
        assertEquals(emptyList<String>(), launch())
        exits = listOf(exit(ApplicationExitInfo.REASON_ANR, 1_000)) + exits
        assertEquals(listOf("anr 1000 null", "flush"), launch(now = NOW + 2_000))
    }

    @Test
    fun readsAreCappedAndACutTraceEndsAtAWholeLine() {
        var asked = 0
        exits = listOf(
            exit(ApplicationExitInfo.REASON_ANR, -1_000) { limit ->
                asked = limit
                ("whole line\n" + "x".repeat(limit)).byteInputStream().readAtMost(limit)
            },
        )
        marker("pending-panic.txt", "y".repeat(MARKER_LIMIT + 1), -2_000)
        assertEquals(listOf("panic ${"y".repeat(MARKER_LIMIT)}", "anr -1000 10", "flush"), launch())
        assertEquals(ANR_LIMIT, asked)
        assertEquals(3, "abc".byteInputStream().readAtMost(100_000).size)
    }

    @Test
    fun markersExpireAndOnlyTheNewestFiveWait() {
        reports.answer = { null }
        for (n in 1..7) {
            marker("pending-panic.txt", "p$n", -10_000L + n)
            launch()
        }
        assertEquals(5, dir.list()!!.size)
        assertEquals(listOf("panic p3", "flush"), launch())
        assertEquals(emptyList<String>(), launch(now = NOW + 8 * DAY))
        assertFalse(dir.list()!!.any { it.startsWith("taken") })
        assertTrue(dir.isDirectory)
    }
}
