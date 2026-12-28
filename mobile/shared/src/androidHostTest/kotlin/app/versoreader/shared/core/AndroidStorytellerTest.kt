package app.versoreader.shared.core

import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import uniffi.verso_mobile.App
import uniffi.verso_mobile.AudioEvent as RustAudioEvent
import uniffi.verso_mobile.AudioPoint as RustAudioPoint
import uniffi.verso_mobile.AudioSession as RustAudioSession
import uniffi.verso_mobile.AudioSyncOffer as RustAudioSyncOffer
import uniffi.verso_mobile.BookItem as RustBookItem
import uniffi.verso_mobile.BookStatus as RustBookStatus
import uniffi.verso_mobile.BookStoryteller as RustBookStoryteller
import uniffi.verso_mobile.MobileException
import uniffi.verso_mobile.NoHandle
import uniffi.verso_mobile.Storyteller as RustStoryteller
import uniffi.verso_mobile.StorytellerDownload as RustStorytellerDownload
import uniffi.verso_mobile.StorytellerEdition as RustStorytellerEdition
import uniffi.verso_mobile.StorytellerEvent as RustStorytellerEvent
import uniffi.verso_mobile.StorytellerProblem as RustStorytellerProblem
import uniffi.verso_mobile.StorytellerSetup as RustStorytellerSetup
import uniffi.verso_mobile.StorytellerSyncOffer as RustStorytellerSyncOffer
import uniffi.verso_mobile.StorytellerSyncStatus as RustStorytellerSyncStatus

class AndroidStorytellerTest {
    private class FakeRustStoryteller : RustStoryteller(NoHandle) {
        var signedIn = true
        var serverId: String? = "srv-123"
        var syncEnabled = true
        var authPaused = false
        var pendingCount = 0u
        var lastProblem: RustStorytellerProblem? = null
        var offers = listOf<RustStorytellerSyncOffer>()
        var events = listOf<RustStorytellerEvent>()
        var fails = false
        var nextId = 1uL
        var returnedCount = 0

        override fun setup() = RustStorytellerSetup(
            address = "https://storyteller.example",
            signedIn = signedIn,
            serverId = serverId,
            syncEnabled = syncEnabled,
        )

        override fun syncStatus() = RustStorytellerSyncStatus(
            authPaused = authPaused,
            pendingCount = pendingCount,
            lastProblem = lastProblem,
        )

        override fun syncOffers(): List<RustStorytellerSyncOffer> = offers
        override fun downloads(): List<RustStorytellerDownload> = emptyList()

        override fun setSyncEnabled(enabled: Boolean): ULong {
            syncEnabled = enabled
            return nextId++
        }

        override fun syncNow(): ULong = nextId++

        override fun signOut(): ULong {
            signedIn = false
            serverId = null
            offers = emptyList()
            authPaused = false
            pendingCount = 0u
            lastProblem = null
            return nextId++
        }

        override fun returned() {
            returnedCount++
        }

        override fun drain(): List<RustStorytellerEvent> {
            if (fails) throw IllegalStateException("test")
            return events.also { events = emptyList() }
        }
    }

    private val opened = mutableListOf<FakeRustStoryteller>()
    private var ready = false
    private val app = object : App(NoHandle) {
        override fun storyteller(): RustStoryteller {
            if (!ready) throw MobileException.NotReady()
            return FakeRustStoryteller().also { opened += it }
        }
    }
    private val dispatcher = BridgeDispatcher {}
    private val storyteller = AndroidStoryteller(dispatcher) { app }

    @AfterTest
    fun stop() = dispatcher.shutdown()

    @Test
    fun syncRequestsAuthPausedSignOutAndRecovery() = runBlocking {
        withTimeout(5_000) {
            assertEquals(StorytellerAnswer(StorytellerProblem.Storage), storyteller.syncNow())
            assertNull(storyteller.setup.value)

            ready = true
            val toggle = async(start = CoroutineStart.UNDISPATCHED) { storyteller.setSyncEnabled(false) }
            val manual = async(start = CoroutineStart.UNDISPATCHED) { storyteller.syncNow() }
            dispatcher.post {
                val rust = opened.single()
                rust.authPaused = true
                rust.pendingCount = 2u
                rust.lastProblem = RustStorytellerProblem.LoginRejected
                rust.offers = listOf(
                    RustStorytellerSyncOffer("book-1", "uuid-1", 0.42, 1_700_000_000_000uL, "Chapter 4"),
                )
                rust.events = listOf(
                    RustStorytellerEvent.Answered(1uL, null),
                    RustStorytellerEvent.SyncNowDone(2uL, RustStorytellerProblem.LoginRejected),
                    RustStorytellerEvent.AuthPaused,
                )
                storyteller.drain()
            }
            assertEquals(StorytellerAnswer(null), toggle.await())
            assertEquals(StorytellerAnswer(StorytellerProblem.LoginRejected), manual.await())
            assertEquals(false, storyteller.setup.value?.syncEnabled)
            assertTrue(storyteller.syncStatus.value.authPaused)
            assertEquals(2, storyteller.syncStatus.value.pendingCount)
            assertEquals(StorytellerProblem.LoginRejected, storyteller.syncStatus.value.lastProblem)
            assertEquals(1, storyteller.syncOffers.value.size)
            assertEquals("book-1", storyteller.syncOffers.value.single().bookId)

            // Sign-out clears offers and authPaused.
            val signOut = async(start = CoroutineStart.UNDISPATCHED) { storyteller.signOut() }
            dispatcher.post {
                val rust = opened.single()
                rust.events = listOf(RustStorytellerEvent.Answered(3uL, null))
                storyteller.drain()
            }
            assertEquals(StorytellerAnswer(null), signOut.await())
            assertFalse(storyteller.setup.value?.signedIn ?: true)
            assertFalse(storyteller.syncStatus.value.authPaused)
            assertTrue(storyteller.syncOffers.value.isEmpty())

            // Failure closes the handle and fails waiting requests, then reopens cleanly.
            val lost = async(start = CoroutineStart.UNDISPATCHED) { storyteller.syncNow() }
            dispatcher.post {
                opened.single().fails = true
                storyteller.drain()
            }
            assertEquals(StorytellerAnswer(StorytellerProblem.Storage), lost.await())
            storyteller.returned()
            assertEquals(2, opened.size)
            assertEquals(1, opened.last().returnedCount)
        }
    }

    @Test
    fun anUnreachableServerWithoutLocalNetworkAccessSaysSo() = runBlocking {
        withTimeout(5_000) {
            ready = true
            val asked = mutableListOf<String?>()
            val refused = AndroidStoryteller(dispatcher, { asked += it; false }) { app }
            dispatcher.post { refused.start() }
            refused.setup.first { it != null }
            // Only a request that didn't arrive is blamed on the permission.
            val cases = listOf(
                RustStorytellerProblem.Unreachable to StorytellerProblem.LocalNetworkDenied,
                RustStorytellerProblem.Offline to StorytellerProblem.Offline,
            )
            cases.forEachIndexed { index, (from, to) ->
                val manual = async(start = CoroutineStart.UNDISPATCHED) { refused.syncNow() }
                dispatcher.post {
                    opened.single().events = listOf(RustStorytellerEvent.SyncNowDone((index + 1).toULong(), from))
                    refused.drain()
                }
                assertEquals(StorytellerAnswer(to), manual.await())
            }
            assertEquals(List<String?>(2) { "https://storyteller.example" }, asked)
        }
    }

    @Test
    fun bookItemMapsStorytellerMetadata() {
        val rust = RustBookItem(
            id = "b1",
            title = "Dune",
            authors = "Frank Herbert",
            series = "",
            seriesIndex = "",
            seriesNumber = "",
            format = "EPUB",
            coverKey = null,
            available = true,
            status = RustBookStatus.READING,
            progress = 2500u,
            linked = false,
            pinned = false,
            hidden = false,
            audio = null,
            storyteller = RustBookStoryteller(
                serverId = "srv-1",
                bookUuid = "11111111-1111-1111-1111-111111111111",
                edition = RustStorytellerEdition.READALOUD,
            ),
        )
        val model = rust.toModel()
        assertEquals(
            BookStoryteller("srv-1", "11111111-1111-1111-1111-111111111111", StorytellerEdition.Readaloud),
            model.storyteller,
        )
    }

    @Test
    fun audioSessionSurfacesAcceptsAndDismissesSyncOffer() = runBlocking {
        withTimeout(5_000) {
            var accepted = false
            var dismissed = false
            var events = listOf<RustAudioEvent>(
                RustAudioEvent.SyncOffer(
                    RustAudioSyncOffer(
                        timestampMs = 1_700_000_000_000uL,
                        chapter = "Chapter 3",
                        progress = 3500u,
                        at = RustAudioPoint(1u, 45_000uL),
                    ),
                ),
            )
            val rust = object : RustAudioSession(NoHandle) {
                override fun drain(): List<RustAudioEvent> = events.also { events = emptyList() }
                override fun acceptSyncOffer(): RustAudioPoint? {
                    accepted = true
                    return RustAudioPoint(1u, 45_000uL)
                }

                override fun dismissSyncOffer(): Boolean {
                    dismissed = true
                    return true
                }

                override fun closeBook() {}
            }
            val session = AndroidAudioSession("book-1", rust, dispatcher, {}, {})
            dispatcher.post { session.drain() }
            val point = session.acceptSyncOffer()
            assertTrue(accepted)
            assertEquals(AudioPoint(1, 45_000L), point)
            assertNull(session.syncOffer.value)

            events = listOf(
                RustAudioEvent.SyncOffer(
                    RustAudioSyncOffer(1_700_000_005_000uL, "Chapter 4", 5000u, RustAudioPoint(2u, 10_000uL)),
                ),
            )
            dispatcher.post { session.drain() }
            assertTrue(session.dismissSyncOffer())
            assertTrue(dismissed)
            assertNull(session.syncOffer.value)
        }
    }
}
