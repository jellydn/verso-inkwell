package app.versoreader.shared.core

import app.versoreader.shared.test.FakeAudioSession
import app.versoreader.shared.test.FakeStoryteller
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking

class StorytellerFakeTest {
    @Test
    fun fakeStorytellerSignOutClearsOffersAndAuthPaused() = runBlocking {
        val st = FakeStoryteller(StorytellerSetup("https://st.example", signedIn = true, serverId = "srv-1", syncEnabled = true))
        st.syncStatus.value = StorytellerSyncStatus(authPaused = true, pendingCount = 1, lastProblem = StorytellerProblem.LoginRejected)
        st.syncOffers.value = listOf(StorytellerSyncOffer("b1", "u1", 0.5, 1000L, "Ch 2"))

        assertEquals(StorytellerAnswer(null), st.signOut())
        assertEquals(1, st.signOutCalls)
        assertFalse(st.setup.value!!.signedIn)
        assertNull(st.setup.value!!.serverId)
        assertFalse(st.syncStatus.value.authPaused)
        assertTrue(st.syncOffers.value.isEmpty())
    }

    @Test
    fun fakeAudioSessionAcceptAndDismissSyncOffer() = runBlocking {
        val audio = FakeAudioSession("b1")
        audio.syncOffer.value = AudioSyncOffer(timestampMs = 5000L, chapter = "Ch 2", progress = 4000, at = AudioPoint(0, 24_000L))

        assertEquals(AudioPoint(0, 24_000L), audio.acceptSyncOffer())
        assertEquals(1, audio.syncOffersAccepted)
        assertNull(audio.syncOffer.value)

        audio.syncOffer.value = AudioSyncOffer(timestampMs = 6000L, chapter = "Ch 3", progress = 6000, at = AudioPoint(0, 36_000L))
        assertTrue(audio.dismissSyncOffer())
        assertEquals(1, audio.syncOffersDismissed)
        assertNull(audio.syncOffer.value)
    }
}
