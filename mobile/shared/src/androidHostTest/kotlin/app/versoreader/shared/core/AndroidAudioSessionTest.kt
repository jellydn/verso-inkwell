package app.versoreader.shared.core

import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import uniffi.verso_mobile.AudioBookmark as RustAudioBookmark
import uniffi.verso_mobile.AudioBookmarkChange as RustAudioBookmarkChange
import uniffi.verso_mobile.AudioEvent as RustAudioEvent
import uniffi.verso_mobile.AudioFailure as RustAudioFailure
import uniffi.verso_mobile.AudioHandoff as RustAudioHandoff
import uniffi.verso_mobile.AudioKind as RustAudioKind
import uniffi.verso_mobile.AudioOpened as RustAudioOpened
import uniffi.verso_mobile.AudioPoint as RustAudioPoint
import uniffi.verso_mobile.AudioSession as RustAudioSession
import uniffi.verso_mobile.AudioSource as RustAudioSource
import uniffi.verso_mobile.AudioTrack as RustAudioTrack
import uniffi.verso_mobile.FinishUndo as RustFinishUndo
import uniffi.verso_mobile.HandoffMatch as RustHandoffMatch
import uniffi.verso_mobile.NoHandle
import uniffi.verso_mobile.ReadaloudMode as RustReadaloudMode

class AndroidAudioSessionTest {
    /** Numbers its requests from 1, as Rust does, and answers them when the test says so. */
    private class FakeSession : RustAudioSession(NoHandle) {
        var requests: ULong = 0u
        var next: () -> List<RustAudioEvent> = { emptyList() }
        val heard = mutableListOf<Triple<UInt, ULong, ULong>>()

        override fun playing(track: UInt, positionMs: ULong, durationMs: ULong) {
            heard += Triple(track, positionMs, durationMs)
        }

        override fun paused(track: UInt, positionMs: ULong, durationMs: ULong): ULong = ++requests
        override fun flush(): ULong = ++requests
        override fun bookmarks(): ULong = ++requests
        override fun addBookmark(track: UInt, positionMs: ULong): ULong = ++requests
        override fun undoFinish() = true
        override fun requestHandoff(switching: Boolean): ULong = ++requests
        var closes = 0
        override fun closeBook() {
            closes++
        }
        override fun drain(): List<RustAudioEvent> = next().also { next = { emptyList() } }
        override fun close() = throw IllegalStateException("letting it go panicked too")
    }

    private val rust = FakeSession()
    private var ends = 0
    private val dispatcher = BridgeDispatcher {}
    private var scans = 0
    private val session = AndroidAudioSession("book", rust, dispatcher, { scans++ }) { ends++ }

    @AfterTest
    fun stop() = dispatcher.shutdown()

    private suspend fun drain(vararg events: RustAudioEvent) {
        dispatcher.call {
            rust.next = { events.toList() }
            session.drain()
        }
    }

    @Test
    fun eachRequestGetsItsOwnAnswerAndTheRestShowsAsState() = runBlocking {
        withTimeout(5_000) {
            session.playing(-1, -5, 60_000)
            val pause = async(start = CoroutineStart.UNDISPATCHED) { session.paused(0, 1, 2) }
            val flush = async(start = CoroutineStart.UNDISPATCHED) { session.flush() }
            val list = async(start = CoroutineStart.UNDISPATCHED) { session.bookmarks() }
            val add = async(start = CoroutineStart.UNDISPATCHED) { session.addBookmark(0, 1) }
            val handoff = async(start = CoroutineStart.UNDISPATCHED) { session.handoff(switching = true) }
            val track = RustAudioTrack(RustAudioSource.Zip(100u, 50u, 60u, true, 42u), "a.mp3", "A", 9u)
            drain(
                RustAudioEvent.Opened(
                    RustAudioOpened(
                        kind = RustAudioKind.READALOUD,
                        epub = RustAudioSource.File("/a.epub"),
                        tracks = listOf(track),
                        durationMs = 9u,
                        place = RustAudioPoint(0u, 7u),
                        speed = 1.5f,
                        lastMode = RustReadaloudMode.LISTEN,
                    ),
                ),
                RustAudioEvent.Finished(RustFinishUndo("book", 8u, null)),
                RustAudioEvent.BookmarkChanged(4u, RustAudioBookmarkChange.Added("mark")),
                RustAudioEvent.Bookmarks(3u, listOf(RustAudioBookmark("m", 0u, 5u, "One", "Said.", null, "now"))),
                RustAudioEvent.Handoff(
                    5u,
                    RustAudioHandoff("ebook", RustHandoffMatch.CHAPTER_START, "Two", 2_500u, RustAudioPoint(1u, 6u)),
                ),
                RustAudioEvent.Flushed(2u, true),
                RustAudioEvent.Flushed(1u, false),
            )
            assertEquals(false to true, pause.await() to flush.await())
            assertEquals(listOf(AudioBookmark("m", 0, 5, "One", null, "now", "Said.")), list.await())
            assertEquals(AudioBookmarkChange.Added("mark"), add.await())
            assertEquals(
                AudioHandoff("ebook", HandoffMatch.ChapterStart, "Two", 2_500, AudioPoint(1, 6)),
                handoff.await(),
            )
            assertEquals(listOf(Triple(0u, 0uL, 60_000uL)), rust.heard)
            val opened = AudioOpened(
                kind = AudioKind.Readaloud,
                tracks = listOf(AudioTrack(AudioSource.Zip(AudioSource.File("/a.epub"), 100, 50, 60, true, 42), "a.mp3", "A", 9)),
                durationMs = 9,
                place = AudioPoint(0, 7),
                speed = 1.5f,
                lastMode = ReadaloudMode.Listen,
            )
            assertEquals(opened, session.opened.value)
            assertEquals(FinishUndo("book", 8), session.finish.value)
            assertEquals(true, session.undoFinish())
            assertEquals(null, session.finish.value)
        }
    }

    @Test
    fun onlyAChangedBookListsItsFolderAgain() = runBlocking {
        withTimeout(5_000) {
            drain(RustAudioEvent.OpenFailed(RustAudioFailure.ACCESS, ""))
            assertEquals(0, scans)
            drain(RustAudioEvent.OpenFailed(RustAudioFailure.CHANGED, "listed again"))
            assertEquals(1, scans)
        }
    }

    /** What every kind of request and the close answer once [last] ended the session. */
    private fun ended(last: () -> List<RustAudioEvent>): Pair<List<Any?>, List<AudioEvent>> = runBlocking {
        withTimeout(5_000) {
            val waiting = listOf<suspend () -> Any?>(
                { session.flush() },
                { session.bookmarks() },
                { session.addBookmark(0, 1) },
                { session.handoff(switching = false) },
                { session.close() },
            ).map { async(start = CoroutineStart.UNDISPATCHED) { it() } }
            dispatcher.post {
                rust.next = last
                session.drain()
                session.drain()
            }
            val answers = waiting.map { it.await() }
            assertEquals(1, ends)
            assertEquals(AudioBookmarkChange.Failed, session.addBookmark(0, 1), "nothing waits after the end")
            answers to session.events.toList()
        }
    }

    @Test
    fun aDeadWorkerAnswersWhatItLeftAndTheCloseSaysWhatWasSaved() {
        val (answers, events) = ended {
            listOf(RustAudioEvent.WorkerGone, RustAudioEvent.Flushed(1u, true), RustAudioEvent.Closed(true))
        }
        assertEquals(listOf(true, null, AudioBookmarkChange.Failed, null, true), answers)
        assertEquals(listOf(AudioEvent.WorkerGone, AudioEvent.Closed(true)), events)
    }

    @Test
    fun aSessionNobodyTookEndsWithItsClosedEvent() = runBlocking {
        withTimeout(5_000) {
            session.requestClose()
            drain()
            assertEquals(1 to 0, rust.closes to ends, "nothing waits for the save")
            drain(RustAudioEvent.Closed(true))
            assertEquals(1, ends)
        }
    }

    @Test
    fun aFailedDrainEndsTheSessionWithEveryAnswer() {
        val (answers, events) = ended { throw IllegalStateException("an event that can't be read") }
        assertEquals(listOf(false, null, AudioBookmarkChange.Failed, null, false), answers)
        assertEquals(listOf(AudioEvent.WorkerGone, AudioEvent.Closed(false)), events)
    }
}
