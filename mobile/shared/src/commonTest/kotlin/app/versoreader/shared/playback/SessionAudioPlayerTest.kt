package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioChapters
import app.versoreader.shared.core.AudioEvent
import app.versoreader.shared.core.AudioFailure
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioOpened
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.BookAudio
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.BookStatus
import app.versoreader.shared.core.FinishUndo
import app.versoreader.shared.core.LibraryListing
import app.versoreader.shared.core.LibraryQuerySource
import app.versoreader.shared.core.LibrarySnapshot
import app.versoreader.shared.core.LocaleInfo
import app.versoreader.shared.core.OpenAudioResult
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.ReaderScreen
import app.versoreader.shared.core.Strings
import app.versoreader.shared.test.FakeAudioBackend
import app.versoreader.shared.test.FakeAudioSession
import app.versoreader.shared.test.FakeLanguagePlatform
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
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
class SessionAudioPlayerTest {
    private val core = FakeVersoCore()
    private val backend = FakeAudioBackend()
    private val languages = FakeLanguagePlatform()

    private fun TestScope.player() =
        SessionAudioPlayer(
            core, backend, languages, CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)),
        ) { currentTime + slept }

    /** How long the phone slept: the clock went on, and what waited didn't. */
    private var slept = 0L

    private val session get() = core.audio.value as FakeAudioSession

    private val ids = object : Strings {
        override val code = "en"
        override val name = "English"
        override fun t(id: String) = id
        override fun fmt(id: String, args: Map<String, String>) = id
        override fun count(id: String, count: Long) = "$id $count"
    }

    /** Three linked tracks, the last of unknown duration, saved in the second. */
    private fun linkedBook(place: AudioPoint? = AudioPoint(1, 30_000), speed: Float? = null) = FakeAudioSession("linked").also {
        it.opened.value = AudioOpened(
            kind = AudioKind.Audiobook,
            tracks = listOf(60_000L, 60_000L, 0L).mapIndexed { index, duration ->
                AudioTrack(AudioSource.Document(listOf("content://$index")), durationMs = duration)
            },
            place = place,
            speed = speed,
        )
        core.openAudioResult = OpenAudioResult.Opened(it)
    }

    private fun item(id: String, kind: AudioKind, status: BookStatus = BookStatus.Reading, available: Boolean = true) = BookItem(
        id = id, title = "Title $id", authors = "Author", series = "", seriesIndex = "", seriesNumber = "",
        format = "M4B", coverKey = null, available = available, status = status, audio = BookAudio(kind),
    )

    @Test
    fun openingShowsABookAtItsPlaceWithoutPlayingItAndLeavesTheOpenOneAlone() = runTest {
        val session = linkedBook()
        val player = player()
        player.open("linked")
        assertEquals(PlaybackStatus.Paused, player.state.value?.status)
        assertEquals(AudioPoint(1, 15_000), player.state.value?.at)
        assertTrue(session.heard.isEmpty() && session.pauses.isEmpty(), "nothing was heard, so nothing is saved")
        player.play()
        player.open("linked")
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
    }

    @Test
    fun aBookPlaysFromALittleBeforeItsPlaceAndIsToldWhatPlayed() = runTest {
        val session = linkedBook()
        val player = player()
        backend.slow = true
        player.play("linked")
        assertEquals(PlaybackStatus.Loading, player.state.value?.status)
        assertTrue(session.heard.isEmpty(), "nothing sounds yet")

        backend.land()
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertEquals(listOf(AudioPoint(1, 15_000)), session.heard)
        backend.playTo(21_000)
        advanceTimeBy(5_001)
        assertEquals(AudioPoint(1, 21_000), session.heard.last())

        backend.durationMs = 90_000
        backend.nextTrack()
        assertEquals(AudioPoint(2, 0), session.heard.last(), "at once, not at the next report")
        assertEquals(90_000, player.state.value?.trackDurationMs, "found out by playing")
        assertTrue(session.pauses.isEmpty() && session.seeks.isEmpty())
    }

    @Test
    fun goingOnAfterALongPauseRewindsButNotAfterAJump() = runTest {
        linkedBook()
        val player = player()
        player.play("linked")
        backend.playTo(40_000)
        player.pause()
        assertEquals(listOf(AudioPoint(1, 40_000)), session().pauses)
        advanceTimeBy(10_000)
        player.play()
        assertTrue(backend.seeks.isEmpty(), "a short pause")

        player.pause()
        advanceTimeBy(100_000)
        player.play()
        assertEquals(listOf(AudioPoint(1, 35_000)), backend.seeks)
        assertTrue(session().seeks.isEmpty(), "not a jump of the listener's")

        player.pause()
        advanceTimeBy(100_000)
        player.seekTo(AudioPoint(0, 50_000))
        assertEquals(listOf(AudioPoint(0, 50_000)), session().seeks)
        player.play()
        assertEquals(AudioPoint(0, 50_000), backend.at)
    }

    private fun session() = (core.openAudioResult as OpenAudioResult.Opened).session as FakeAudioSession

    @Test
    fun anInterruptionEndsByItselfAndALostSoundWaits() = runTest {
        val player = player()
        player.play("a")
        backend.playTo(30_000)
        backend.interrupt(true)
        assertEquals(PlaybackStatus.Interrupted, player.state.value?.status)
        assertEquals(listOf(AudioPoint(0, 30_000)), session.pauses)
        advanceTimeBy(100_000)
        backend.interrupt(false)
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertEquals(AudioPoint(0, 25_000), session.heard.last(), "it went back as after a pause")

        // Whoever has the sound may keep it, so Play asks for it.
        backend.playTo(30_000)
        backend.interrupt(true)
        advanceTimeBy(100_000)
        player.play()
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertEquals(AudioPoint(0, 25_000), session.heard.last(), "once")

        backend.stop()
        assertEquals(PlaybackStatus.Paused, player.state.value?.status)
        assertEquals(3, session.pauses.size)
        assertFalse(backend.sounding)
    }

    @Test
    fun onlyAJumpThatArrivedIsTold() = runTest {
        val player = player()
        player.play("a")
        backend.playTo(10_000)
        advanceTimeBy(5_001)
        backend.slow = true
        player.skipForward()
        player.skipForward()
        assertTrue(session.seeks.isEmpty())
        player.pause()
        assertEquals(listOf(AudioPoint(0, 10_000)), session.pauses, "where it was heard last")
        backend.land()
        assertEquals(listOf(AudioPoint(0, 30_000)), session.seeks, "both steps, told once")
    }

    @Test
    fun waitingLongForTheFileIsNotListening() = runTest {
        val player = player()
        player.play("a")
        backend.playTo(10_000)
        backend.starve()
        advanceTimeBy(1_000)
        assertTrue(session.pauses.isEmpty())
        advanceTimeBy(1_500)
        assertEquals(listOf(AudioPoint(0, 10_000)), session.pauses)
        assertEquals(PlaybackStatus.Loading, player.state.value?.status)
        backend.land()
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
    }

    @Test
    fun theEndFinishesTheBookOnceAndPlayStartsItOver() = runTest {
        val player = player()
        player.play("a")
        backend.end()
        assertEquals(PlaybackStatus.Ended, player.state.value?.status)
        assertEquals(1, session.endings)
        assertTrue(session.pauses.isEmpty())

        player.play()
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertEquals(listOf(AudioPoint(0, 0)), session.seeks)

        // Dragged to the end while paused, it finishes only when played.
        player.pause()
        player.seekTo(AudioPoint(0, 60_000))
        backend.end()
        assertEquals(1, session.endings)
        assertEquals(PlaybackStatus.Paused, player.state.value?.status)
        player.play()
        assertEquals(2, session.endings)
    }

    @Test
    fun aFinishWaitsToBeLookedAtUntilListeningGoesOnOrItsBookCloses() = runTest {
        val player = player()
        player.play("a")
        // A jump to the end while paused finishes nothing.
        player.pause()
        player.seekTo(AudioPoint(0, 60_000))
        backend.end()
        assertNull(player.finished.value)
        player.play()
        assertEquals("a", player.finished.value?.bookId)
        player.open("a")
        assertNotNull(player.finished.value, "looking at the book keeps it")
        assertTrue(player.undoFinish())
        assertNull(player.finished.value)
        assertNull(session.finish.value)

        session.finish.value = FinishUndo("a", finishedAt = 2)
        player.seekTo(AudioPoint(0, 5_000))
        assertNull(player.finished.value, "listening goes on")
        session.finish.value = FinishUndo("a", finishedAt = 3)
        assertNull(player.finished.value, "told only after listening went on")
        player.close()
        assertNull(player.finished.value)

        core.openAudioResult = OpenAudioResult.Opened(FakeAudioSession("a"))
        player.open("a")
        assertNull(player.finished.value, "an ended book opened again made no finish")
    }

    @Test
    fun savesAreToldAndThePlaceIsWrittenWhenTheAppLeaves() = runTest {
        val player = player()
        val saved = mutableListOf<String>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { player.saves.collect { saved += it } }
        player.play("a")
        backend.playTo(20_000)
        assertTrue(player.flush())
        assertEquals(AudioPoint(0, 20_000), session.heard.last())
        assertEquals(listOf("a"), saved)
        assertTrue(backend.sounding, "it plays on")

        session.saves = false
        session.emit(AudioEvent.SaveFailed("full"))
        player.pause()
        assertEquals(listOf("a"), saved)
        assertEquals(true, player.state.value?.saveFailed)
        session.emit(AudioEvent.SaveRecovered)
        assertEquals(false, player.state.value?.saveFailed)

        session.saves = true
        val closing = session
        assertTrue(player.close())
        assertTrue(closing.closed)
        assertNull(player.state.value)
        assertNull(backend.tracks)
        assertEquals(listOf("a", "a"), saved)
    }

    @Test
    fun offTheScreenItWakesOnlyForAChapterOrAReport() = runTest {
        core.strings.value = ids
        val session = linkedBook(place = null)
        session.chapters.value =
            AudioChapters(listOf(AudioChapter(0, 0, 40_000, "One"), AudioChapter(0, 40_000, 20_000, "Two")), true)
        val player = player()
        backend.clock = { currentTime }
        player.play("linked")
        player.visible = false

        advanceTimeBy(29_999)
        assertEquals(AudioPoint(0, 0), player.state.value?.at)
        assertEquals(1, session.heard.size)
        advanceTimeBy(2)
        assertEquals(AudioPoint(0, 30_000), session.heard.last())
        advanceTimeBy(9_998)
        assertEquals("One", backend.shown?.subtitle)
        advanceTimeBy(2)
        assertEquals("Two", backend.shown?.subtitle, "the media controls name the chapter when it starts")
        assertEquals(2, session.heard.size)

        advanceTimeBy(4_999)
        player.visible = true
        assertEquals(AudioPoint(0, 45_000), player.state.value?.at, "at once")
        assertEquals(AudioPoint(0, 45_000), session.heard.last(), "also for a sync and the ebook")

        // A stop before a jump arrives tells where it played last, however long ago the report was.
        player.visible = false
        advanceTimeBy(5_000)
        backend.slow = true
        backend.durationMs = 0
        player.seekTo(AudioPoint(2, 10_000))
        player.pause()
        assertEquals(listOf(AudioPoint(0, 50_000)), session.pauses)

        // A track of unknown length is looked at until it is known.
        player.play()
        backend.land()
        backend.durationMs = 90_000
        advanceTimeBy(501)
        assertEquals(90_000, player.state.value?.trackDurationMs)
    }

    @Test
    fun wakingAfterASleepTellsWhatIsLate() = runTest {
        core.strings.value = ids
        val session = linkedBook(place = null)
        session.chapters.value =
            AudioChapters(listOf(AudioChapter(0, 0, 40_000, "One"), AudioChapter(0, 40_000, 20_000, "Two")), true)
        val player = player()
        backend.clock = { currentTime + slept }
        player.play("linked")
        player.visible = false
        slept = 45_000
        backend.wake()
        assertEquals(AudioPoint(0, 45_000), session.heard.last())
        assertEquals("Two", backend.shown?.subtitle)
        slept += 5_000
        backend.wake()
        assertEquals(2, session.heard.size, "not at every wake")
    }

    @Test
    fun thePhoneMaySleepOnlyWhileNothingNeedsTheSoundItself() = runTest {
        linkedBook()
        val player = player()
        player.play("linked")
        fun offload() = backend.sound?.offload
        assertEquals(false, offload(), "off by default")
        val settings = assertNotNull(core.settings.current.value).copy(audioOffload = true)
        core.settings.update(settings)
        assertEquals(false, offload(), "enabling mid-play waits for silence")
        player.pause()
        player.play()
        assertEquals(true, offload(), "enabled once opted in")
        val needs = listOf<Pair<String, suspend (Boolean) -> Unit>>(
            "offload turned off" to { on -> core.settings.update(settings.copy(audioOffload = !on)) },
            "skipped silence" to { on -> core.settings.update(settings.copy(skipSilence = on)) },
            "a boost" to { on -> core.settings.update(settings.copy(volumeBoost = on)) },
            "a sleep timer" to { on -> player.timed = on },
        )
        for ((name, need) in needs) {
            need(true)
            assertEquals(false, offload(), name)
            need(false)
            assertEquals(false, offload(), "$name: the change would be heard")
            player.pause()
            player.play()
            assertEquals(true, offload(), name)
        }
        player.timed = true
        player.timed = false
        player.skipForward()
        assertEquals(true, offload(), "a jump is silent anyway")
        player.visible = false
        player.visible = true
        assertEquals(true, offload(), "an audiobook plays on the same on and off the screen")

        // A readaloud marks its sentences on the screen.
        linkedBook().let { it.opened.value = it.opened.value?.copy(kind = AudioKind.Readaloud) }
        player.play("readaloud")
        assertEquals(false, offload())
        player.visible = false
        advanceTimeBy(29_999)
        assertEquals(false, offload(), "a short look elsewhere isn't heard")
        advanceTimeBy(2)
        assertEquals(true, offload())
        player.visible = true
        assertEquals(false, offload())
    }

    @Test
    fun anotherBookReplacesThisOneAfterItsPlaceIsWritten() = runTest {
        val player = player()
        player.play("a")
        val first = session
        backend.playTo(20_000)
        player.play("b")
        assertEquals(listOf(AudioPoint(0, 20_000)), first.pauses)
        assertTrue(first.closed)
        assertEquals("b", player.state.value?.bookId)
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertEquals(listOf<AudioSource>(AudioSource.File("/books/b.m4b")), backend.tracks)

        // The same one only goes there.
        val second = session
        player.play("b", AudioPoint(0, 40_000))
        assertFalse(second.closed)
        assertEquals(AudioPoint(0, 40_000), backend.at)
    }

    @Test
    fun readingKeepsPlaybackAliveUntilDeletion() = runTest {
        val player = player()
        player.play("a")
        core.openReader("other", ReaderScreen(1080, 1920, 420), false)
        assertTrue(backend.sounding)
        core.reader.value = null
        core.openReader("a", ReaderScreen(1080, 1920, 420), false)
        assertTrue(backend.sounding)
        session.close()
        runCurrent()
        assertFalse(backend.sounding)
        assertNull(backend.tracks)
        assertNull(player.state.value)
    }

    @Test
    fun aTrackThatFailsStopsWithItsProblemAndPlayOpensTheBookAnew() = runTest {
        val first = linkedBook(place = null)
        val player = player()
        player.play("linked")
        backend.nextTrack()
        backend.fail(PlaybackProblem.Missing)
        val failed = assertNotNull(player.state.value)
        assertEquals(PlaybackStatus.Failed, failed.status)
        assertEquals(PlaybackProblem.Changed, failed.problem, "the listing of its folder is old")
        assertEquals(AudioPoint(1, 0), failed.at)
        assertEquals(listOf(AudioPoint(1, 0)), first.pauses)
        assertEquals(listOf("linked"), core.linked.scannedAgain)
        val heard = first.heard.size
        assertTrue(player.flush())
        assertEquals(heard, first.heard.size, "leaving the app doesn't tell that it still plays")

        linkedBook(place = AudioPoint(1, 0))
        player.play()
        assertTrue(first.closed)
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)

        backend.fail(PlaybackProblem.Damaged)
        assertEquals(1, core.linked.scannedAgain.size, "listing it again wouldn't help")
    }

    @Test
    fun aJumpGetsAFailedBookPastADamagedTrack() = runTest {
        linkedBook(place = null)
        val player = player()
        player.play("linked")
        backend.nextTrack()
        backend.fail(PlaybackProblem.Damaged)

        val next = linkedBook(place = AudioPoint(1, 0))
        backend.slow = true
        player.nextChapter()
        assertEquals(PlaybackStatus.Loading, player.state.value?.status, "it played when it failed")
        assertEquals(AudioPoint(2, 0), backend.at)
        assertTrue(next.seeks.isEmpty(), "not reached yet")
        backend.land()
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertNull(player.state.value?.problem)
        assertEquals(listOf(AudioPoint(2, 0)), next.seeks)

        // Paused, it stays paused, and Play tries the place of the last jump again.
        player.pause()
        player.seekTo(AudioPoint(1, 5_000))
        backend.fail(PlaybackProblem.Damaged)
        val last = linkedBook(place = AudioPoint(2, 0))
        player.skipBack()
        assertEquals(PlaybackStatus.Paused, player.state.value?.status)
        backend.fail(PlaybackProblem.Damaged)
        assertEquals(AudioPoint(0, 55_000), player.state.value?.at)
        assertTrue(last.seeks.isEmpty() && last.pauses.isEmpty())
        linkedBook(place = AudioPoint(2, 0))
        player.play()
        backend.land()
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        assertEquals(AudioPoint(0, 55_000), backend.at)
    }

    @Test
    fun aFailedBookKeepsShowingItsPlaceWhenItFailsAgain() = runTest {
        linkedBook(place = null)
        val player = player()
        player.play("linked")
        backend.nextTrack()
        backend.playTo(20_000)
        backend.fail(PlaybackProblem.Missing)

        val again = linkedBook(place = AudioPoint(1, 20_000))
        again.opened.value = null
        player.play()
        assertEquals(AudioPoint(1, 20_000), player.state.value?.at, "also while it opens")
        again.emit(AudioEvent.OpenFailed(AudioFailure.Missing, ""))
        runCurrent()
        assertEquals(PlaybackStatus.Failed, player.state.value?.status)
        assertEquals(AudioPoint(1, 20_000), player.state.value?.at)
        assertTrue(again.heard.isEmpty() && again.pauses.isEmpty() && again.seeks.isEmpty(), "the saved one stays")
    }

    @Test
    fun aBookThatDoesNotOpenKeepsItsMessage() = runTest {
        val session = linkedBook()
        session.opened.value = null
        val player = player()
        player.play("linked")
        assertEquals(false, player.state.value?.canSetOwnSpeed, "not while it opens")
        session.emit(AudioEvent.OpenFailed(AudioFailure.Access, ""))
        runCurrent()
        assertEquals(PlaybackProblem.Access, player.state.value?.problem)
        assertNull(backend.tracks)
        assertEquals(false, player.state.value?.canSetOwnSpeed, "nor once it failed")

        // No playable tracks.
        linkedBook().let { it.opened.value = it.opened.value?.copy(kind = AudioKind.Readaloud, tracks = emptyList()) }
        player.play("linked")
        assertEquals(PlaybackProblem.Unsupported, player.state.value?.problem)
    }

    @Test
    fun settingsAndTheBooksOwnSpeedApplyWhilePlaying() = runTest {
        val session = linkedBook(speed = 1.5f)
        val player = player()
        player.setVolume(0.5f)
        player.play("linked")
        assertEquals(true, player.state.value?.canSetOwnSpeed)
        assertEquals(0.5f, backend.volume)
        assertEquals(Sound(1.5f), backend.sound)
        val settings = assertNotNull(core.settings.current.value)
        core.settings.update(settings.copy(playbackSpeed = 2f, skipSilence = true, volumeBoost = true, skipBackSecs = 5))
        assertEquals(Sound(1.5f, skipSilence = true, boost = true), backend.sound)
        player.setSpeed(null)
        assertEquals(2f, backend.sound?.speed)
        assertEquals(false, player.state.value?.ownSpeed)
        assertEquals(listOf<Float?>(null), session.speeds)
        player.skipBack()
        assertEquals(AudioPoint(1, 10_000), backend.at)
    }

    @Test
    fun theMediaControlsShowTheChapter() = runTest {
        core.library.librarySnapshot.value =
            LibrarySnapshot(1, partial = false, cached = false, books = listOf(item("linked", AudioKind.Audiobook)))
        core.library.playerCovers["linked"] = byteArrayOf(1)
        core.strings.value = ids
        val session = linkedBook(place = null)
        session.chapters.value = AudioChapters(listOf(AudioChapter(0, 0, 60_000, "One"), AudioChapter(1, 0, 60_000, "Two")), true)
        val player = player()
        player.play("linked")
        assertEquals("Title linked", backend.shown?.title)
        assertEquals("One", backend.shown?.subtitle)
        assertEquals(1, backend.shown?.cover?.size)
        assertEquals("audio-skip-forward 10", backend.shown?.controls?.skipForward)
        backend.nextTrack()
        assertEquals("Two", backend.shown?.subtitle)
        backend.fail(PlaybackProblem.Damaged)
        assertEquals("audio-error-damaged", backend.shown?.subtitle)

        // A book that doesn't open takes the texts away, and the next one brings its own, even the same.
        core.library.playerCovers.clear()
        linkedBook()
        player.play("linked")
        assertEquals("Author", backend.shown?.subtitle)
        core.openAudioResult = OpenAudioResult.UnknownBook
        player.play("gone")
        assertNull(backend.shown)
        linkedBook()
        player.play("linked")
        assertEquals("Author", backend.shown?.subtitle)
    }

    @Test
    fun aPlayButtonWithNothingOpenGoesOnWithTheLastAudiobook() = runTest {
        // The library isn't read yet right after a start.
        var asked = 0
        core.library.onLibraryListing = { _, source ->
            assertEquals(LibraryQuerySource.Player, source)
            LibraryListing(
                listOf(
                    item("gone", AudioKind.Audiobook, available = false),
                    item("done", AudioKind.Audiobook, BookStatus.Finished),
                    item("narrated", AudioKind.Readaloud),
                    item("last", AudioKind.Audiobook),
                ),
                emptyList(),
            ).takeIf { ++asked > 2 }
        }
        // Nor has a screen found out the language.
        core.locales += LocaleInfo("de", "Deutsch")
        languages.phoneTags = listOf("de-AT")
        val player = player()
        val played = async { player.playLast() }
        assertTrue(played.await())
        assertEquals("last", player.state.value?.bookId)
        assertEquals("de", core.appliedLanguages.last())
        assertTrue(backend.sounding)

        // One listened to since it was read has time left to play.
        player.close()
        val narrated = item("narrated", AudioKind.Readaloud).copy(audio = BookAudio(AudioKind.Readaloud, timeLeftMs = 1))
        core.library.onLibraryListing = { _, _ ->
            LibraryListing(listOf(narrated, item("last", AudioKind.Audiobook)), emptyList())
        }
        assertTrue(player.playLast())
        assertEquals("narrated", player.state.value?.bookId)

        player.close()
        core.library.onLibraryListing = { _, _ -> LibraryListing(emptyList(), emptyList()) }
        assertFalse(player.playLast())
        assertNull(player.state.value)
    }
}
