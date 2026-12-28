package app.versoreader.shared.core

import java.util.concurrent.CountDownLatch
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import uniffi.verso_mobile.BookItem as RustBookItem
import uniffi.verso_mobile.BookStatus as RustBookStatus
import uniffi.verso_mobile.CompanionBook as RustCompanionBook
import uniffi.verso_mobile.CompanionCandidate as RustCompanionCandidate
import uniffi.verso_mobile.CompanionCandidates as RustCompanionCandidates
import uniffi.verso_mobile.CompanionError as RustCompanionError
import uniffi.verso_mobile.CompanionInfo as RustCompanionInfo
import uniffi.verso_mobile.CompanionPair as RustCompanionPair
import uniffi.verso_mobile.CompanionSide as RustCompanionSide
import uniffi.verso_mobile.LibraryEvent as RustLibraryEvent
import uniffi.verso_mobile.LibraryHandle
import uniffi.verso_mobile.LibraryWorker as RustLibraryWorker
import uniffi.verso_mobile.NoHandle

class AndroidCompanionsTest {
    /** Numbers its requests from 1, as Rust does. */
    private class FakeLibrary : LibraryHandle(NoHandle) {
        val asked = mutableListOf<String>()
        var reloads = 0
        var events: List<RustLibraryEvent> = emptyList()

        private fun ask(what: String): ULong = asked.apply { add(what) }.size.toULong()
        override fun requestCompanion(id: String) = ask("companion $id")
        override fun requestCompanionCandidates(id: String, query: String) = ask("candidates $id $query")
        override fun linkCompanion(id: String, other: String) = ask("link $id $other")
        override fun unlinkCompanion(id: String) = ask("unlink $id")
        override fun dismissCompanion(id: String, other: String) = ask("dismiss $id $other")
        override fun reloadCompanions() {
            reloads++
        }

        override fun drain(): List<RustLibraryEvent> = events.also { events = emptyList() }
    }

    private val rust = FakeLibrary()
    private val dispatcher = BridgeDispatcher {}
    private val library = AndroidLibrary(dispatcher, tree = null) { false }.apply { open(rust) }
    private val companions = library.companions

    @AfterTest
    fun stop() = dispatcher.shutdown()

    private fun test(block: suspend CoroutineScope.() -> Unit) = runBlocking { withTimeout(5_000) { block() } }

    /** Starts [call]; its request is out when this returns. */
    private fun <T> CoroutineScope.ask(call: suspend () -> T): Deferred<T> =
        async(start = CoroutineStart.UNDISPATCHED) { call() }.also { onDispatcher {} }

    private fun onDispatcher(block: () -> Unit) {
        val done = CountDownLatch(1)
        dispatcher.post { block().also { done.countDown() } }
        done.await()
    }

    private fun drain(vararg events: RustLibraryEvent) = onDispatcher {
        rust.events = events.toList()
        library.drain()
    }

    private val pair = RustCompanionPair("ebook", "audio", auto = true)

    private fun item(id: String, available: Boolean = true) = RustBookItem(
        id = id, title = id, authors = "", series = "", seriesIndex = "", seriesNumber = "",
        format = "epub", coverKey = null, available = available, status = RustBookStatus.UNREAD,
        progress = 0u, linked = false, pinned = false, hidden = false, audio = null, storyteller = null,
    )

    @Test
    fun aMissingPartnerAndTheListsArriveAsAnswered() = test {
        val info = ask { companions.companion("ebook", CompanionConsumer.Details) }
        val list = ask { companions.candidates("ebook", "du") }
        val books = listOf(RustCompanionCandidate(item("b"), true), RustCompanionCandidate(item("c"), false))
        drain(
            RustLibraryEvent.CompanionCandidates(2uL, RustCompanionCandidates(books, 200u, null)),
            RustLibraryEvent.CompanionRead(
                1uL,
                RustCompanionInfo(
                    RustCompanionSide.EBOOK,
                    RustCompanionBook(pair, item("audio", available = false)),
                    listOf(item("d")),
                    null,
                ),
            ),
        )
        val found = info.await()!!
        assertEquals(CompanionSide.Ebook, found.side)
        assertEquals(CompanionPair("ebook", "audio", auto = true), found.companion?.pair)
        assertEquals(false, found.companion?.book?.available)
        assertEquals(listOf("d"), found.suggestions.map { it.id })
        assertEquals(listOf("b" to true, "c" to false), list.await()?.books?.map { it.book.id to it.likely })
        assertEquals(200, list.await()?.total)
    }

    @Test
    fun anEditIsAnsweredWithThePairsAlreadyChanged() = test {
        assertNull(companions.pairs.value, "not read yet")
        val link = ask { companions.link("ebook", "other").also { assertEquals("other", companions.pairs.value?.single()?.audioId) } }
        val dismiss = ask { companions.dismiss("ebook", "audio") }
        drain(
            RustLibraryEvent.Companions(listOf(RustCompanionPair("ebook", "other", auto = false))),
            RustLibraryEvent.CompanionEdited(1uL, listOf(pair), null),
            RustLibraryEvent.CompanionEdited(2uL, emptyList(), RustCompanionError.Failed("disk full")),
        )
        assertEquals(CompanionEditResult(listOf(CompanionPair("ebook", "audio", auto = true))), link.await())
        assertEquals(CompanionError.Failed("disk full"), dismiss.await()?.error)
    }

    @Test
    fun aLostThreadFailsEditsAsksTheRestOnceMoreAndReadsThePairsAgain() = test {
        val unlink = ask { companions.unlink("ebook") }
        val info = ask { companions.companion("ebook", CompanionConsumer.Player) }
        val list = ask { companions.candidates("ebook") }
        val gone = RustLibraryEvent.WorkerGone(RustLibraryWorker.JOB)
        drain(gone)
        assertTrue(unlink.await()?.error is CompanionError.Failed)
        assertEquals(listOf("companion ebook", "candidates ebook "), rust.asked.drop(3))
        assertEquals(1, rust.reloads)

        drain(gone)
        assertNull(info.await())
        assertNull(list.await())
        assertEquals(5, rust.asked.size)
        assertEquals(1, rust.reloads, "pairs that can't be read aren't asked for in a loop")
        drain(RustLibraryEvent.Companions(emptyList()))
        drain(gone)
        assertEquals(2, rust.reloads)
    }
}
