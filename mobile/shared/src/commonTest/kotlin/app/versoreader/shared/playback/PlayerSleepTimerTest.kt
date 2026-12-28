package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioChapters
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioOpened
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.EnglishLanguagePlatform
import app.versoreader.shared.core.OpenAudioResult
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.SleepTimerState
import app.versoreader.shared.test.FakeAudioBackend
import app.versoreader.shared.test.FakeAudioSession
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class PlayerSleepTimerTest {
    private val core = FakeVersoCore()
    private val backend = FakeAudioBackend()
    private val shakes = FakeShakes()
    private lateinit var player: SessionAudioPlayer
    private lateinit var timer: PlayerSleepTimer

    private class FakeShakes : ShakeSource {
        var heard: (() -> Unit)? = null
        override fun start(onShake: () -> Unit) {
            heard = onShake
        }

        override fun stop() {
            heard = null
        }
    }

    /** Plays a book of three tracks, the last of unknown length, with two chapters in the first. */
    private suspend fun TestScope.open(speed: Float? = null, shake: Boolean = false, offload: Boolean = false) {
        backend.clock = { currentTime }
        core.settings.load()
        core.settings.update(
            core.settings.phoneSettings.copy(sleepShakeExtend = shake, autoRewindSecs = 0, audioOffload = offload),
        )
        fun scope() = CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler))
        player = SessionAudioPlayer(core, backend, EnglishLanguagePlatform, scope()) { currentTime }
        timer = PlayerSleepTimer(player, core.settings.current, shakes, scope(), { currentTime }) { player.timed = it }
        val session = FakeAudioSession("book")
        session.opened.value = AudioOpened(
            kind = AudioKind.Audiobook,
            tracks = listOf(60_000L, 60_000L, 0L).mapIndexed { index, duration ->
                AudioTrack(AudioSource.File("/$index"), durationMs = duration)
            },
            speed = speed,
        )
        session.chapters.value = AudioChapters(
            listOf(
                AudioChapter(0, 0, 40_000, "One"), AudioChapter(0, 40_000, 20_000, "Two"),
                AudioChapter(1, 0, 60_000, "Three"), AudioChapter(2, 0, 0, "Four"),
            ),
            complete = true,
        )
        core.openAudioResult = OpenAudioResult.Opened(session)
        backend.durationMs = 0
        player.play("book")
    }

    private fun TestScope.pass(ms: Long) {
        advanceTimeBy(ms)
        runCurrent()
    }

    private val running get() = timer.state.value as SleepTimerState.Running
    private val status get() = player.state.value?.status

    @Test
    fun theTimeFadesOutAndPausesTheBook() = runTest {
        open(speed = 2f)
        timer.start(1)
        assertEquals(SleepTimerState.Running(60, chapterEnd = false), timer.state.value)
        pass(49_000)
        assertEquals(1f, backend.volume)
        pass(6_000)
        assertEquals(0.5f, backend.volume, 0.01f, "on the clock, not in the book's time")
        assertEquals(SleepTimerState.Running(5, chapterEnd = false, fading = true), timer.state.value)
        pass(4_950)
        assertEquals(0f, backend.volume, 0.01f)
        assertEquals(PlaybackStatus.Playing, status)
        pass(50)
        assertEquals(PlaybackStatus.Paused, status)
        assertEquals(1f, backend.volume)
        assertEquals(SleepTimerState.JustPaused, timer.state.value)
        pass(20_000)
        assertEquals(SleepTimerState.Off, timer.state.value)
        assertNull(shakes.heard, "the setting is off")
    }

    @Test
    fun theTimeHoldsWhileNothingPlays() = runTest {
        open()
        timer.start(1)
        pass(20_000)
        player.pause()
        pass(600_000)
        assertEquals(40, running.leftSecs)
        player.play()
        pass(35_000)
        assertEquals(0.5f, backend.volume, 0.01f)

        // A call during the fade: the sound comes back by itself, and no louder.
        backend.interrupt(true)
        pass(3_600_000)
        assertEquals(5, running.leftSecs)
        assertEquals(0.5f, backend.volume, 0.01f)
        backend.interrupt(false)
        pass(2_500)
        assertEquals(0.25f, backend.volume, 0.01f)
        pass(2_500)
        assertEquals(PlaybackStatus.Paused, status)

        // The night after, the timer of the night before is gone.
        player.play()
        timer.start(1)
        player.pause()
        pass(30 * 60_000)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun whateverEndsTheTimerDuringTheFadeBringsTheSoundBack() = runTest {
        open()
        fun faded(end: () -> Unit) {
            timer.start(1)
            pass(55_000)
            assertEquals(0.5f, backend.volume, 0.01f)
            end()
            assertEquals(1f, backend.volume)
        }
        faded { timer.cancel() }
        assertEquals(PlaybackStatus.Playing, status)
        assertEquals(SleepTimerState.Off, timer.state.value)

        faded { timer.start(5) }
        assertEquals(300, running.leftSecs)

        faded { player.pause() }
        player.play()
        assertEquals(SleepTimerState.Off, timer.state.value, "playing on is a new wish")

        faded { backend.end() }
        assertEquals(SleepTimerState.Off, timer.state.value)
        player.play()

        core.openAudioResult = null
        faded { player.play("other") }
        assertEquals(SleepTimerState.Off, timer.state.value)
        assertEquals("other", player.state.value?.bookId)

        // Before the fade it goes on with another book, and ends with the session.
        timer.start(1)
        pass(20_000)
        player.play("third")
        assertEquals(40, running.leftSecs)
        core.audio.value?.close()
        pass(1)
        assertEquals(SleepTimerState.Off, timer.state.value)
        timer.start(1)
        assertEquals(SleepTimerState.Off, timer.state.value, "nothing to pause")
    }

    @Test
    fun offTheScreenTheTimerStillPausesOnTime() = runTest {
        open()
        player.visible = false
        timer.visible = false
        timer.start(1)
        pass(20_000)
        assertEquals(60, running.leftSecs, "nobody sees it")
        timer.visible = true
        assertEquals(40, running.leftSecs)
        timer.visible = false
        pass(35_000)
        assertEquals(0.5f, backend.volume, 0.01f)
        pass(5_000)
        assertEquals(PlaybackStatus.Paused, status)

        player.seekTo(AudioPoint(0, 0))
        player.play()
        timer.startAtChapterEnd()
        pass(39_999)
        assertEquals(PlaybackStatus.Playing, status)
        pass(1)
        assertEquals(PlaybackStatus.Paused, status)
        assertEquals(AudioPoint(0, 40_000), player.position())
    }

    @Test
    fun thePhoneStaysAwakeUntilTheTimerIsOver() = runTest {
        open(offload = true)
        assertEquals(true, backend.sound?.offload)
        timer.startAtChapterEnd()
        assertEquals(false, backend.sound?.offload)
        pass(40_000)
        assertEquals(SleepTimerState.JustPaused, timer.state.value)
        timer.extend()
        assertEquals(false, backend.sound?.offload)
        timer.cancel()
        player.pause()
        player.play()
        assertEquals(true, backend.sound?.offload)
    }

    @Test
    fun aChapterPausesAtItsEndAtAnySpeed() = runTest {
        open(speed = 2f)
        timer.startAtChapterEnd()
        assertEquals(SleepTimerState.Running(20, chapterEnd = true), timer.state.value)
        pass(10_000)
        player.setSpeed(1f)
        assertEquals(20, running.leftSecs)
        pass(15_000)
        assertEquals(0.5f, backend.volume, 0.01f)
        // Half the time is left now, so the sound goes down faster, without a step.
        player.setSpeed(2f)
        assertEquals(0.5f, backend.volume, 0.01f)
        pass(1_250)
        assertEquals(0.25f, backend.volume, 0.02f)
        pass(1_250)
        assertEquals(PlaybackStatus.Paused, status)
        assertEquals(AudioPoint(0, 40_000), player.position())

        // The next one ends with its track.
        player.setSpeed(1f)
        player.play()
        timer.startAtChapterEnd()
        pass(20_000)
        assertEquals(PlaybackStatus.Paused, status)
        assertEquals(AudioPoint(0, 60_000), player.position())

        // The next track had begun before the timer looked.
        player.seekTo(AudioPoint(0, 30_000))
        player.play()
        player.seekTo(AudioPoint(0, 50_000))
        timer.startAtChapterEnd()
        pass(9_975)
        backend.nextTrack()
        assertEquals(PlaybackStatus.Paused, status)
        assertEquals(AudioPoint(1, 0), player.position())
    }

    @Test
    fun aChapterEndFollowsJumpsAndTheLastOnePlaysOut() = runTest {
        open()
        player.seekTo(AudioPoint(0, 45_000))
        timer.startAtChapterEnd()
        assertEquals(15, running.leftSecs)
        player.skipBack()
        assertEquals(25, running.leftSecs, "a step over the chapter's start keeps its end")
        player.seekTo(AudioPoint(1, 10_000))
        assertEquals(50, running.leftSecs)
        player.seekTo(AudioPoint(0, 1_000))
        assertEquals(119, running.leftSecs, "less than a minute before that chapter")
        player.seekTo(AudioPoint(1, 59_000))
        player.nextChapter()
        assertNull(running.leftSecs, "its duration isn't known yet")
        assertFalse(running.canExtend, "nothing comes after the last chapter")
        backend.durationMs = 30_000
        pass(500)
        assertEquals(30, running.leftSecs)
        pass(29_500)
        assertEquals(1f, backend.volume)
        assertEquals(PlaybackStatus.Playing, status, "the player ends the book")
        backend.end()
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun aShakeExtendsNearTheEndAndPlaysOnAfterThePause() = runTest {
        open(shake = true)
        timer.start(1)
        pass(29_000)
        assertNull(shakes.heard)
        pass(26_000)
        val shake = assertNotNull(shakes.heard)
        shake()
        assertEquals(1f, backend.volume)
        assertEquals(60, running.leftSecs)
        assertNull(shakes.heard)
        shake()
        assertEquals(60, running.leftSecs, "the same shake")

        pass(60_000)
        assertEquals(PlaybackStatus.Paused, status)
        pass(19_000)
        assertNotNull(shakes.heard)()
        assertEquals(PlaybackStatus.Playing, status)
        assertEquals(60, running.leftSecs)
        pass(60_000)
        pass(20_000)
        assertNull(shakes.heard)
        assertEquals(PlaybackStatus.Paused, status)

        // By the button, there is no timer any more.
        player.play()
        timer.start(1)
        pass(60_000)
        player.play()
        assertEquals(SleepTimerState.Off, timer.state.value)
        assertNull(shakes.heard)

        // Not while a call or a pause holds the timer.
        timer.start(1)
        pass(35_000)
        player.pause()
        assertNull(shakes.heard)
        player.play()
        assertNotNull(shakes.heard)
        timer.dispose()
        assertNull(shakes.heard)
    }

    @Test
    fun extendingAChapterGoesOnToTheNextOnesEnd() = runTest {
        open()
        timer.startAtChapterEnd()
        assertTrue(running.canExtend)
        timer.extend()
        assertEquals(60, running.leftSecs)
        pass(60_000)
        assertEquals(SleepTimerState.JustPaused, timer.state.value)
        timer.extend()
        assertEquals(PlaybackStatus.Playing, status)
        assertEquals(60, running.leftSecs)
        assertTrue(running.chapterEnd)
    }

    @Test
    fun aShakeIsStrongForAWhile() {
        fun shaken(vararg strengths: Float): Boolean {
            val detector = ShakeDetector()
            return strengths.withIndex().any { (index, g) -> detector.add(0f, g, 0f, index * 50_000_000L) }
        }
        val rest = 9.8f
        assertFalse(shaken(*FloatArray(40) { rest }))
        assertFalse(shaken(rest, rest, rest, 30f, 30f, rest, rest, rest, rest), "a knock")
        assertTrue(shaken(rest, rest, 20f, -25f, 20f, rest, -25f, 20f, -25f, 20f, -25f, 20f))
    }
}
