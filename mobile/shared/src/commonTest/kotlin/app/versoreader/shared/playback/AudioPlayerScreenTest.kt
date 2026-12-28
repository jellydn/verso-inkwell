package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioSyncOffer
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.SleepTimerState
import app.versoreader.shared.core.Strings
import app.versoreader.shared.design.nowSeconds
import app.versoreader.shared.library.clock
import app.versoreader.shared.reader.OfferSource
import app.versoreader.shared.reader.SyncCardCopy
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class AudioPlayerScreenTest {
    private fun state(at: AudioPoint, vararg chapters: AudioChapter) = PlaybackState(
        "a",
        tracks = List(2) { AudioTrack(AudioSource.File("/$it.mp3"), durationMs = 60_000) },
        at = at, chapters = chapters.toList(),
    )

    @Test
    fun theScrubberCoversTheChapterOrElseTheTrackAndStaysInIt() {
        val two = AudioChapter(1, 20_000, 40_000, "Two")
        val chapter = scrubSpan(state(AudioPoint(1, 30_000), AudioChapter(0, 0, 60_000, "One"), two))
        assertEquals(ScrubSpan(1, 20_000, 10_000, 40_000), chapter)
        assertEquals(0.25f, chapter.fraction)
        assertEquals(AudioPoint(1, 40_000), chapter.at(0.5f))
        assertEquals(AudioPoint(1, 59_000), chapter.at(1f), "its very end would end the book")

        val plain = state(AudioPoint(1, 15_000))
        assertEquals(ScrubSpan(1, 0, 15_000, 60_000), scrubSpan(plain))
        assertNull(playerView(plain).chapter, "nothing to list")
        assertEquals(ScrubSpan(1, 0, 15_000, 20_000), scrubSpan(plain.copy(chapters = listOf(two))), "before the first one")

        val unknown = scrubSpan(plain.copy(tracks = plain.tracks.map { it.copy(durationMs = 0) }))
        assertEquals(0f to AudioPoint(1, 0), unknown.fraction to unknown.at(0.5f))
    }

    @Test
    fun theSheetsListChaptersToTheirEndsAndTellWhetherATimerRuns() {
        val tracks = state(AudioPoint(0, 0)).tracks
        val chapters = listOf(AudioChapter(0, 0, 0, "One"), AudioChapter(0, 20_000, 0, "Two"), AudioChapter(1, 0, 0, "Three"))
        assertEquals(
            listOf("One" to 20_000L, "Two" to 40_000L, "Three" to 60_000L),
            chapterRows(chapters, tracks).map { it.title to it.durationMs },
        )
        assertEquals(emptyList(), chapterRows(emptyList(), tracks))

        assertEquals(
            listOf(null, "2:05", "", null),
            listOf(
                SleepTimerState.Off, SleepTimerState.Running(125, chapterEnd = false),
                SleepTimerState.Running(null, chapterEnd = true), SleepTimerState.JustPaused,
            ).map(::timerText),
        )
        assertEquals(listOf(null, null, 1, 720, null), listOf("", "0", "1", "720", "721").map(::sleepMinutes))
    }

    @Test
    fun theScrubberHearsOfThePlaceOnlyWhenATimeShownChanges() = runTest {
        // The chapter starts inside a second of the track, so its own seconds count.
        val two = AudioChapter(0, 10_500, 40_000, "Two")
        fun at(ms: Long) = state(AudioPoint(0, ms), two)
        val states = listOf(at(10_600), at(11_100), at(11_600), at(11_600).copy(jumps = 1), at(10_400))
        assertEquals(listOf(states[0], states[2], states[3], states[4]), flowOf(*states.toTypedArray()).wholeSeconds().toList())
    }

    @Test
    fun timesAndSpeedsReadAsPlayersWriteThem() {
        assertEquals(listOf(0.5f, 1.25f, 3f), listOf(0.1f, 1.2400001f, 3.2f).map(::snapSpeed))
        assertEquals(listOf("0:05", "14:22", "1:02:05"), listOf(5_900L, 862_000L, 3_725_000L).map(::clock))
        assertEquals(listOf("1", "1.5", "1.25", "0.75", "3"), listOf(1f, 1.5f, 1.25f, 0.75f, 3f).map(::speedText))
    }

    @Test
    fun playerSyncOfferFormatsStorytellerPositionAndSanitizesChapter() {
        val strings = object : Strings {
            override val code = "en"
            override val name = "English"
            override fun t(id: String) = id
            override fun fmt(id: String, args: Map<String, String>) = id
            override fun count(id: String, count: Long) = when (id) {
                "sync-ago-minutes" -> "$count min ago"
                else -> "$id:$count"
            }
        }
        val fiveMinAgoMs = (nowSeconds() - 300) * 1000L
        val offer = PlayerSyncOffer(
            offer = AudioSyncOffer(
                timestampMs = fiveMinAgoMs,
                chapter = "Chapter\u0007 Two",
                progress = 5_000,
                at = AudioPoint(0, 85_000L),
            ),
            place = ReturnPlace(AudioPoint(0, 85_000L), chapterMs = 85_000L, chapterIndex = null, chapterTitle = ""),
        )
        val built = playerSyncOffer(strings, offer)
        assertEquals(OfferSource.Device, built.source)
        val card = built.copy as SyncCardCopy
        assertEquals("\u2068Storyteller\u2069", card.device)
        assertEquals("1:25 · \u2068Chapter Two\u2069 · 5 min ago", card.details)
        assertEquals("\u2068Storyteller\u2069 · 1:25 · \u2068Chapter Two\u2069 · 5 min ago", card.title)
    }
}
