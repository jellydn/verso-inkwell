package app.versoreader.shared.core

import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import uniffi.verso_mobile.CapturedBuild as RustCapturedBuild
import uniffi.verso_mobile.ExitReport as RustExitReport
import uniffi.verso_mobile.MobileException
import uniffi.verso_mobile.NoHandle
import uniffi.verso_mobile.PendingPrompt as RustPendingPrompt
import uniffi.verso_mobile.ReportFailure
import uniffi.verso_mobile.ReportFile as RustReportFile
import uniffi.verso_mobile.Reports as RustReports
import uniffi.verso_mobile.ReportsEvent as Event

class AndroidReportsTest {
    /** Numbers its requests on from the object before it, and refuses calls once its worker is gone, as Rust does. */
    private class Worker(var next: ULong) : RustReports(NoHandle) {
        val calls = mutableListOf<String>()
        var ready = emptyList<Event>()
        var prompt: RustPendingPrompt? = null
        var promptReads = 0
        private var gone = false

        private fun request(call: String): ULong {
            if (gone) throw MobileException.Closed()
            calls += call
            return next++
        }

        override fun ingestExit(report: RustExitReport, build: RustCapturedBuild?) = request(
            when (report) {
                is RustExitReport.Crash -> "crash ${report.exitJson} ${report.tombstone?.size}"
                else -> "$report"
            } + " ${build?.appVersion} ${build?.buildId}",
        )
        override fun flushIfEnabled() {
            calls += "flush"
        }
        override fun pendingPromptId() = if (gone) throw MobileException.Closed() else prompt?.id
        override fun pendingPrompt() = prompt.also { promptReads++ }
        override fun sendPending(promptId: String) = request("send $promptId")
        override fun dismissPending(promptId: String) = request("dismiss $promptId")
        override fun previewFeedback() = request("preview")
        override fun sendFeedback(message: String, contact: String?, includeLogs: Boolean, previewId: ULong?) =
            request("feedback $message $contact $includeLogs $previewId")

        override fun drain(): List<Event> {
            gone = gone || Event.WorkerGone in ready
            return ready.also { ready = emptyList() }
        }
    }

    private val dispatcher = BridgeDispatcher {}
    private val opened = mutableListOf<Worker>()
    private val reports = AndroidReports(dispatcher) { Worker(opened.lastOrNull()?.next ?: 1u).also { opened += it } }

    @AfterTest
    fun stop() = dispatcher.shutdown()

    /** Sends a request and returns once it was handed over. */
    private suspend fun <T> CoroutineScope.ask(call: suspend () -> T) =
        async(start = CoroutineStart.UNDISPATCHED) { call() }.also { dispatcher.call {} }

    private suspend fun drain(vararg events: Event, change: Worker.() -> Unit = {}) {
        dispatcher.call {
            opened.last().change()
            opened.last().ready = events.toList()
            reports.drain()
        }
    }

    private val rustPrompt = RustPendingPrompt("a", 7, listOf(RustReportFile("tombstone.pb", null)))
    private val prompt = PendingPrompt("a", 7, listOf(ReportFile("tombstone.pb", null)))

    @Test
    fun everyCallGetsItsOwnOutcomeAndSeesThePromptThatGoesWithIt() = runBlocking {
        withTimeout(5_000) {
            dispatcher.call { reports.drain() }
            assertTrue(opened.isEmpty(), "a wake alone doesn't start the worker")

            reports.flushIfEnabled()
            dispatcher.call {}
            drain { prompt = rustPrompt }
            drain()
            assertEquals(prompt, reports.pendingPrompt.value)
            assertEquals(1, opened.single().promptReads, "its logs are handed over once")

            val crash = ask { reports.ingestExit(ExitReport.Crash("{}", ByteArray(3))) }
            val jvm = ask { reports.ingestExit(ExitReport.Jvm("stack"), CapturedBuild("1.0", "7:abc")) }
            val send = ask { reports.sendPending("a") }
            val dismiss = ask { reports.dismissPending("a") to reports.pendingPrompt.value }
            val unread = ask { reports.previewFeedback() }
            val preview = ask { reports.previewFeedback() }
            // Out of order: an answer finds its caller by id.
            drain(
                Event.Preview(6u, listOf(RustReportFile("verso.log", "line"))),
                Event.Preview(5u, null),
                Event.Dismissed(4u, null),
                Event.Sent(3u, ReportFailure.RETRY),
                Event.Ingested(2u, false),
                Event.Ingested(1u, true),
            ) { prompt = null }
            assertEquals(
                listOf(ReportResult.Done, ReportResult.Failed, ReportResult.Failed),
                listOf(crash, jvm, send).awaitAll(),
            )
            assertEquals(ReportResult.Done to null, dismiss.await())
            assertEquals(FeedbackPreviewResult.Failed, unread.await())
            val logs = FeedbackPreview(6, listOf(ReportFile("verso.log", "line")))
            assertEquals(FeedbackPreviewResult.Ready(logs), preview.await())

            val feedback = ask { reports.sendFeedback("hi", null, includeLogs = true, previewId = logs.id) }
            drain(Event.Sent(7u, null))
            assertEquals(ReportResult.Done, feedback.await())
            assertEquals(
                listOf(
                    "flush", "crash {} 3 null null", "${RustExitReport.Jvm("stack")} 1.0 7:abc", "send a", "dismiss a", "preview", "preview",
                    "feedback hi null true 6",
                ),
                opened.single().calls,
            )

            val refused = List(3) { ask { reports.sendFeedback("hi", null, includeLogs = false) } }
            drain(
                Event.Sent(8u, ReportFailure.LOGS_UNAVAILABLE),
                Event.Sent(9u, ReportFailure.STALE),
                Event.Sent(10u, ReportFailure.REJECTED),
            )
            assertEquals(
                listOf(ReportResult.LogsUnavailable, ReportResult.Stale, ReportResult.Rejected),
                refused.awaitAll(),
            )
        }
    }

    @Test
    fun aLostWorkerSettlesItsCallsAndTheNextOneFindsThePromptAgain() = runBlocking {
        withTimeout(5_000) {
            val saved = ask { reports.ingestExit(ExitReport.Oom("{}")) }
            val send = ask { reports.sendPending("a") }
            val preview = ask { reports.previewFeedback() }
            drain { prompt = rustPrompt }
            drain(Event.Ingested(1u, true), Event.WorkerGone)
            assertEquals(ReportResult.Done, saved.await(), "it answered before the worker went")
            assertEquals(ReportResult.Lost, send.await())
            assertEquals(FeedbackPreviewResult.Lost, preview.await())
            assertNull(reports.pendingPrompt.value)

            dispatcher.call {}
            assertEquals(2, opened.size)
            assertEquals(listOf("flush"), opened.last().calls)
            drain { prompt = rustPrompt }
            assertEquals(prompt, reports.pendingPrompt.value)
            val again = ask { reports.sendPending("a") }
            drain(Event.Sent(4u, null))
            assertEquals(ReportResult.Done, again.await())
        }
    }

    @Test
    fun closingSettlesTheCallsAndLetsGoOfTheObject() = runBlocking {
        withTimeout(5_000) {
            val feedback = ask { reports.sendFeedback("hi", "me", includeLogs = false) }
            val preview = ask { reports.previewFeedback() }
            drain { prompt = rustPrompt }
            dispatcher.call { reports.close() }
            assertEquals(ReportResult.Lost, feedback.await())
            assertEquals(FeedbackPreviewResult.Lost, preview.await())
            assertNull(reports.pendingPrompt.value)
            dispatcher.call {}
            assertTrue(opened.single().uniffiIsDestroyed, "closing starts no other worker")
        }
    }
}
