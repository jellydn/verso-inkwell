package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.PlaybackState
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class PlaybackMathTest {
    private fun tracks(vararg durations: Long) = durations.map { AudioTrack(AudioSource.File("/a"), durationMs = it) }

    @Test
    fun aLongerPauseGoesBackFurtherUpToTheSetting() {
        val table = listOf(
            Triple(15_000L, 15, 0L),
            Triple(16_000L, 15, 2_000L),
            Triple(100_000L, 15, 5_000L),
            Triple(300_000L, 15, 15_000L),
            Triple(Long.MAX_VALUE, 15, 15_000L),
            Triple(300_000L, 5, 5_000L),
            Triple(Long.MAX_VALUE, 0, 0L),
        )
        for ((paused, most, back) in table) assertEquals(back, rewindMs(paused, most), "after $paused, at most $most")
    }

    @Test
    fun skipsCrossTracksOfKnownDuration() {
        val known = tracks(10_000, 20_000, 30_000)
        val unknown = tracks(0, 0)
        val table = listOf(
            Triple(AudioPoint(1, 5_000) to -15_000L, known, AudioPoint(0, 0)),
            Triple(AudioPoint(1, 5_000) to -7_000L, known, AudioPoint(0, 8_000)),
            Triple(AudioPoint(0, 5_000) to 30_000L, known, AudioPoint(2, 5_000)),
            Triple(AudioPoint(2, 25_000) to 30_000L, known, AudioPoint(2, 30_000)),
            Triple(AudioPoint(1, 5_000) to -15_000L, unknown, AudioPoint(1, 0)),
            Triple(AudioPoint(0, 5_000) to 30_000L, unknown, AudioPoint(0, 35_000)),
        )
        for ((move, tracks, to) in table) assertEquals(to, moved(move.first, move.second, tracks), "$move")
    }

    @Test
    fun chapterJumpsUseTracksWhereThereAreNoChapters() {
        val tracks = tracks(60_000, 60_000)
        val chapters = listOf(AudioChapter(0, 0, 30_000, "One"), AudioChapter(0, 30_000, 30_000, "Two"), AudioChapter(1, 0, 60_000, "Three"))
        assertEquals(AudioPoint(0, 30_000), previousStart(AudioPoint(0, 40_000), chapters, tracks))
        assertEquals(AudioPoint(0, 0), previousStart(AudioPoint(0, 31_000), chapters, tracks), "it only just began")
        assertEquals(AudioPoint(0, 30_000), previousStart(AudioPoint(1, 1_000), chapters, tracks))
        assertEquals(AudioPoint(1, 0), nextStart(AudioPoint(0, 40_000), chapters, tracks))
        assertNull(nextStart(AudioPoint(1, 40_000), chapters, tracks))
        assertEquals(AudioPoint(0, 0), previousStart(AudioPoint(1, 1_000), emptyList(), tracks))
        assertEquals(AudioPoint(1, 0), nextStart(AudioPoint(0, 40_000), emptyList(), tracks))
    }

    @Test
    fun theTimeLeftFollowsTheSpeedAndIsUnknownWithoutADuration() {
        val state = PlaybackState(
            bookId = "a",
            tracks = tracks(60_000, 60_000),
            at = AudioPoint(1, 20_000),
            chapters = listOf(AudioChapter(0, 0, 60_000, "One"), AudioChapter(1, 10_000, 0, "Two")),
            speed = 2f,
        )
        assertEquals(20_000, state.timeLeftMs)
        assertEquals("Two", state.chapter?.chapter?.title)
        assertEquals(10_000, state.chapter?.positionMs)
        assertEquals(20_000, state.chapter?.timeLeftMs(state.speed))
        assertNull(state.copy(tracks = tracks(0, 60_000)).timeLeftMs)
        assertNull(state.copy(at = AudioPoint(1, 5_000)).chapter, "before the first chapter of the track")
    }
}
