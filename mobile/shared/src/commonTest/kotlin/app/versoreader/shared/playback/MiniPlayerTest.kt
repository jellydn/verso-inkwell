package app.versoreader.shared.playback

import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.library.canListen
import app.versoreader.shared.library.playOrPause
import app.versoreader.shared.test.FakeAudioBackend
import app.versoreader.shared.test.FakeLanguagePlatform
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class MiniPlayerTest {
    private val backend = FakeAudioBackend()

    private fun TestScope.player() = SessionAudioPlayer(
        FakeVersoCore(), backend, FakeLanguagePlatform(),
        CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)),
    ) { currentTime }

    @Test
    fun itStaysFromTheFirstPlayUntilItIsClosedAlsoPausedOrFailed() = runTest {
        val player = player()
        assertNull(miniPlayerView(player.state.value))
        backend.slow = true
        player.play("a")
        assertEquals(true, miniPlayerView(player.state.value)?.active, "while it loads")
        backend.land()
        player.pause()
        assertEquals(false, miniPlayerView(player.state.value)?.active)
        backend.listener?.onProblem(PlaybackProblem.Damaged)
        assertEquals(PlaybackProblem.Damaged, miniPlayerView(player.state.value)?.problem)
        player.close()
        assertNull(miniPlayerView(player.state.value))
    }

    @Test
    fun aBooksButtonPausesItWhileItPlaysAndElseTakesOverFromAnotherBook() = runTest {
        val player = player()
        player.playOrPause("a")
        assertEquals("a" to PlaybackStatus.Playing, player.state.value?.let { it.bookId to it.status })
        player.playOrPause("a")
        assertEquals(PlaybackStatus.Paused, player.state.value?.status)
        player.playOrPause("a")
        player.playOrPause("b")
        assertEquals("b" to PlaybackStatus.Playing, player.state.value?.let { it.bookId to it.status })

        assertTrue(canListen(AudioKind.Audiobook))
        assertTrue(canListen(AudioKind.Readaloud))
        assertFalse(canListen(null))
    }

    @Test
    fun itNamesTheChapterOrElseTheAuthorsAndMeasuresTheWholeBook() {
        val state = PlaybackState(
            bookId = "a",
            authors = "Author",
            tracks = listOf(60_000L, 60_000L).map { AudioTrack(AudioSource.Document(listOf("content://a")), durationMs = it) },
            at = AudioPoint(1, 30_000),
        )
        assertEquals("Author", miniPlayerView(state)?.detail)
        val chapters = listOf("One", "Two").mapIndexed { track, title -> AudioChapter(track, 0, 60_000, title) }
        assertEquals("Two", miniPlayerView(state.copy(chapters = chapters))?.detail)
        assertEquals(0.75f, playedFraction(state))
        assertEquals(0f, playedFraction(state.copy(tracks = state.tracks.map { it.copy(durationMs = 0) })), "length unknown")
    }

    @Test
    fun onlyALoadThatTakesAMomentIsTold() = runTest {
        val state = MutableStateFlow<PlaybackState?>(PlaybackState("a"))
        val told = mutableListOf<Boolean>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { state.slowLoading().toList(told) }
        advanceTimeBy(300)
        state.value = PlaybackState(
            "a", status = PlaybackStatus.Playing, tracks = listOf(AudioTrack(AudioSource.File("/a.m4b"))),
        )
        advanceTimeBy(5_000)
        assertEquals(listOf(false), told)
        state.value = PlaybackState("a")
        advanceTimeBy(1_000)
        assertEquals(listOf(false, true), told)
    }

    @Test
    fun skipBackMakesRoomForTheTitleOnlyWhereItIsTight() {
        assertTrue(miniPlayerSkips(360.dp, 1f))
        assertFalse(miniPlayerSkips(320.dp, 1f))
        assertFalse(miniPlayerSkips(360.dp, 2f))
    }
}
