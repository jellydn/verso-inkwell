package app.versoreader.shared.playback

import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.AudioBookmark
import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioChapters
import app.versoreader.shared.core.AudioHandoff
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioOpened
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioSyncOffer
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.CompanionPair
import app.versoreader.shared.core.HandoffMatch
import app.versoreader.shared.core.LibrarySnapshot
import app.versoreader.shared.core.OpenAudioResult
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.StorytellerSetup
import app.versoreader.shared.test.FakeAudioBackend
import app.versoreader.shared.test.FakeAudioSession
import app.versoreader.shared.test.FakeLanguagePlatform
import app.versoreader.shared.test.FakeReaderSession
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class AudioPlayerViewModelTest {
    private val dispatcher = UnconfinedTestDispatcher()
    private val core = FakeVersoCore()
    private val backend = FakeAudioBackend()

    @BeforeTest
    fun setUp() = Dispatchers.setMain(dispatcher)

    @AfterTest
    fun tearDown() = Dispatchers.resetMain()

    private fun TestScope.player() = SessionAudioPlayer(
        core, backend, FakeLanguagePlatform(),
        CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)),
    ) { currentTime }

    /** Runs [body] with a view model over a real player, and ends its scope. */
    private fun screen(body: suspend TestScope.(SessionAudioPlayer, AudioPlayerViewModel) -> Unit) = runTest(dispatcher) {
        val player = player()
        val viewModel = AudioPlayerViewModel(core, player)
        body(player, viewModel)
        viewModel.viewModelScope.cancel()
    }

    /** A track of a minute with chapters at 0 and 30 seconds. */
    private fun chaptered() = FakeAudioSession("a").also {
        it.opened.value = AudioOpened(
            AudioKind.Audiobook, listOf(AudioTrack(AudioSource.File("/a.m4b"), durationMs = 60_000)), 60_000,
        )
        it.chapters.value = AudioChapters(
            listOf(AudioChapter(0, 0, 30_000, "One"), AudioChapter(0, 30_000, 30_000, "Two")), complete = true,
        )
        core.openAudioResult = OpenAudioResult.Opened(it)
        core.audio.value = it
    }

    private fun snapshot(revision: Long, vararg ids: String) {
        core.library.librarySnapshot.value = LibrarySnapshot(
            revision, partial = false, cached = false,
            books = ids.map {
                BookItem(
                    id = it, title = it, authors = "", series = "", seriesIndex = "", seriesNumber = "",
                    format = "M4B", coverKey = null, available = true,
                )
            },
        )
    }

    @Test
    fun openingABookDoesNotPlayItAndCollapsingLeavesItOpen() = screen { player, viewModel ->
        viewModel.show()
        assertFalse(viewModel.state.value.visible, "there is no book to show")
        viewModel.open("a")
        assertEquals("a", viewModel.shownBookId)
        assertEquals(PlaybackStatus.Paused, player.state.value?.status)
        viewModel.playOrPause()
        viewModel.collapse()
        assertNull(viewModel.shownBookId)
        assertEquals(PlaybackStatus.Playing, player.state.value?.status)
        viewModel.show()
        viewModel.showDetails()
        viewModel.play("a")
        assertFalse(viewModel.state.value.showsDetails, "listening from its details comes back to the player")
    }

    @Test
    fun itClosesWithItsBookAlsoWithAFailedOneThatIsDeleted() = screen { player, viewModel ->
        viewModel.play("a")
        player.close()
        assertFalse(viewModel.state.value.visible, "closed from the notification")

        snapshot(1, "a", "b")
        viewModel.play("a")
        backend.fail(PlaybackProblem.Damaged)
        snapshot(2, "a")
        assertTrue(viewModel.state.value.visible, "another book was deleted")
        snapshot(3)
        assertFalse(viewModel.state.value.visible)
        assertNull(player.state.value)
    }

    @Test
    fun afterARestartItShowsItsBookPausedOrTheOneOpenedSince() = screen { player, viewModel ->
        viewModel.restore(null)
        assertFalse(viewModel.state.value.visible)
        viewModel.restore("a")
        assertEquals("a" to PlaybackStatus.Paused, player.state.value?.let { it.bookId to it.status })
        assertTrue(viewModel.state.value.visible)
        player.play("b")
        viewModel.collapse()
        viewModel.restore("a")
        assertEquals("b", viewModel.shownBookId)
    }

    @Test
    fun aJumpOffersTheWayBackToWhereTheListeningWas() = screen { player, viewModel ->
        chaptered()
        viewModel.play("a", AudioPoint(0, 12_000))
        viewModel.jumpTo(AudioPoint(0, 15_000))
        assertNull(viewModel.state.value.returnTo, "too near")
        viewModel.nextChapter()
        viewModel.jumpTo(AudioPoint(0, 50_000))
        val place = assertNotNull(viewModel.state.value.returnTo)
        assertEquals(AudioPoint(0, 15_000), place.at, "where it was before the first of the jumps")
        assertEquals(Triple(0, "One", 15_000L), Triple(place.chapterIndex, place.chapterTitle, place.chapterMs))
        viewModel.goBack()
        assertEquals(AudioPoint(0, 15_000), player.position())
        assertNull(viewModel.state.value.returnTo)

        viewModel.nextChapter()
        viewModel.previousChapter()
        assertNotNull(viewModel.state.value.returnTo, "the chapter's start is 15 seconds before the place")
        viewModel.jumpTo(AudioPoint(0, 14_000))
        assertNull(viewModel.state.value.returnTo, "back there by itself")
    }

    @Test
    fun theWayBackGoesOnceListeningWentOnAMinuteAndWithItsBook() = screen { player, viewModel ->
        chaptered()
        viewModel.play("a", AudioPoint(0, 5_000))
        viewModel.nextChapter()
        advanceTimeBy(40_000)
        player.pause()
        advanceTimeBy(600_000)
        assertNotNull(viewModel.state.value.returnTo, "a pause isn't listening on")
        player.play()
        advanceTimeBy(60_100)
        assertNull(viewModel.state.value.returnTo)

        viewModel.previousChapter()
        viewModel.previousChapter()
        assertNotNull(viewModel.state.value.returnTo)
        player.play("b")
        assertNull(viewModel.state.value.returnTo)
    }

    /** [chaptered] with its ebook at 40 seconds. */
    private fun linked() = chaptered().also {
        it.handoffOffer = AudioHandoff("ebook", HandoffMatch.Chapter, "Two", 6_600, AudioPoint(0, 40_000))
    }

    @Test
    fun theEbooksPlaceIsOfferedAndOnlyTakenWhenAskedWithAWayBack() = screen { player, viewModel ->
        val session = linked()
        viewModel.open("a")
        assertEquals(listOf(false), session.handoffAsks)
        val place = assertNotNull(viewModel.state.value.handoff).place
        assertEquals(Triple(1, "Two", 10_000L), Triple(place.chapterIndex, place.chapterTitle, place.chapterMs))
        assertEquals(AudioPoint(0, 0), player.position(), "nothing moved")
        viewModel.dismissHandoff()
        assertEquals(AudioPoint(0, 0) to null, player.position() to viewModel.state.value.returnTo)

        viewModel.jumpTo(AudioPoint(0, 15_000))
        player.play()
        assertTrue(player.state.value!!.active)
        viewModel.switchTo("a")
        assertFalse(player.state.value!!.active)
        assertEquals(listOf(false, true), session.handoffAsks, "it is open already")
        viewModel.goToHandoff()
        assertEquals(AudioPoint(0, 40_000), player.position())
        assertNull(viewModel.state.value.handoff)
        viewModel.goBack()
        assertEquals(AudioPoint(0, 15_000), player.position())
    }

    @Test
    fun listeningOnOrGoingSomewhereAnswersTheEbooksPlace() = screen { player, viewModel ->
        val session = linked()
        viewModel.switchTo("a")
        assertEquals(listOf(true), session.handoffAsks)
        player.play()
        advanceTimeBy(59_000)
        assertNotNull(viewModel.state.value.handoff)
        advanceTimeBy(1_100)
        assertNull(viewModel.state.value.handoff)
        assertTrue(session.seeks.isEmpty())

        session.beforeHandoff = { delay(100) }
        viewModel.switchTo("a")
        viewModel.nextChapter()
        advanceTimeBy(200)
        assertNull(viewModel.state.value.handoff)
    }

    @Test
    fun readingTheEbookMeanwhileAsksAgainWhenThePlayerIsShown() = screen { _, viewModel ->
        val session = linked()
        core.companions.books["ebook"] = BookItem(
            id = "ebook", title = "", authors = "", series = "", seriesIndex = "", seriesNumber = "",
            format = "EPUB", coverKey = null, available = true,
        )
        core.companions.pairs.value = listOf(CompanionPair("ebook", "a", auto = true))
        viewModel.open("a")
        assertEquals("ebook", viewModel.state.value.ebook)
        viewModel.collapse()
        viewModel.show()
        assertEquals(1, session.handoffAsks.size, "nothing was read")

        viewModel.collapse()
        core.reader.value = FakeReaderSession("ebook")
        assertNull(viewModel.state.value.handoff, "it is old now")
        viewModel.show()
        assertEquals(listOf(false, false), session.handoffAsks)
        assertNotNull(viewModel.state.value.handoff)
        core.companions.unlink("a")
        assertNull(viewModel.state.value.handoff)
    }

    @Test
    fun aPlaceTheListenerChoseAsksForNoOther() = screen { _, viewModel ->
        val session = linked()
        viewModel.play("a", AudioPoint(0, 12_000))
        assertEquals(emptyList(), session.handoffAsks)
    }

    @Test
    fun aBookmarkIsToldWithUndoOnlyWhenItIsNewAndAFailureIsTold() = screen { _, viewModel ->
        val session = chaptered()
        fun notice() = viewModel.state.value.notice?.let { it.messageId to it.bookmark }
        viewModel.addBookmark()
        assertEquals("reader-error-bookmark-failed" to null, notice(), "no book is open")

        session.marks += AudioBookmark("old", 0, 12_300, note = "keep")
        viewModel.play("a", AudioPoint(0, 12_000))
        viewModel.addBookmark()
        assertEquals("reader-bookmark-added" to null, notice(), "Undo would delete the old one with its note")
        viewModel.jumpTo(AudioPoint(0, 40_000))
        viewModel.addBookmark()
        val added = session.marks.last()
        assertEquals(AudioPoint(0, 40_000), AudioPoint(added.track, added.positionMs))
        assertEquals("reader-bookmark-added" to added.id, notice())
        viewModel.openSheet(PlayerSheet.Bookmarks)
        viewModel.undoBookmark(added.id)
        assertEquals(listOf("old"), session.marks.map { it.id })
        assertEquals(listOf("old"), viewModel.state.value.bookmarks?.map { it.id }, "Undo is offered over the list too")
        viewModel.closeSheet()
        viewModel.addBookmark()
        viewModel.collapse()
        assertNull(notice(), "it would show again over the next book")

        core.openAudioResult = null
        session.beforeAdding = {
            viewModel.open("b")
            delay(1_000)
        }
        viewModel.addBookmark()
        advanceTimeBy(1_001)
        assertNull(notice(), "the player shows another book by now")
        core.audio.value?.close()
        viewModel.addBookmark()
        assertEquals("reader-error-bookmark-failed" to null, notice())
    }

    @Test
    fun theFinishPageWaitsUnderACollapsedPlayerAndIsFilledOnceTheFinishIsSaved() = screen { _, viewModel ->
        val session = chaptered()
        viewModel.play("a")
        viewModel.collapse()
        backend.end()
        assertFalse(viewModel.state.value.visible, "nothing is taken over")
        assertNotNull(viewModel.state.value.finish)
        assertEquals(1, session.flushCalls)
        core.stats.reads.answer(null)
        val finish = assertNotNull(viewModel.state.value.finish)
        assertTrue(finish.readLoaded && finish.nextLoaded)
        assertEquals(listOf("a"), core.library.nextBookIds)
        assertEquals(60_000L, finish.listening?.lengthMs)
        viewModel.show()
        assertNotNull(viewModel.state.value.finish)
        viewModel.undoFinish()
        assertNull(viewModel.state.value.finish)
        assertNull(session.finish.value)
        assertEquals("finish-listening-undone", viewModel.state.value.notice?.messageId)
    }

    @Test
    fun theBookmarkListJumpsAndEditsAndDeletesItsEntries() = screen { player, viewModel ->
        val session = chaptered()
        session.marks += AudioBookmark("old", 0, 40_000, note = "keep")
        viewModel.play("a")
        viewModel.openSheet(PlayerSheet.Bookmarks)
        assertEquals(listOf("old"), viewModel.state.value.bookmarks?.map { it.id })
        viewModel.jumpFromSheet(AudioPoint(0, 40_000))
        assertNull(viewModel.state.value.sheet)
        assertEquals(AudioPoint(0, 40_000), player.position())
        assertNotNull(viewModel.state.value.returnTo)

        viewModel.openSheet(PlayerSheet.Bookmarks)
        viewModel.editNote(session.marks.single())
        session.saves = false
        viewModel.setBookmarkNote(" new ")
        assertEquals("notes-edit-failed", viewModel.state.value.notice?.messageId)
        assertEquals("old", viewModel.state.value.editing?.id, "the draft stays")
        viewModel.leaveForSettings()
        assertNull(viewModel.state.value.notice, "it would show again on return")
        viewModel.openSheet(PlayerSheet.Bookmarks)
        viewModel.editNote(session.marks.single())
        session.saves = true
        viewModel.setBookmarkNote(" new ")
        assertNull(viewModel.state.value.editing)
        val noted = session.marks.single()
        assertEquals("new", noted.note)
        assertEquals(listOf(noted), viewModel.state.value.bookmarks)
        viewModel.removeBookmark(noted.id)
        assertEquals(emptyList(), viewModel.state.value.bookmarks)
    }

    @Test
    fun aSpeedChangesThePhonesOrTheBooksOwn() = screen { player, viewModel ->
        val session = chaptered()
        viewModel.play("a")
        viewModel.setSpeed(1.5f)
        assertEquals(1.5f, core.settings.phoneSettings.playbackSpeed)
        assertEquals(1.5f, player.state.value?.speed)
        assertTrue(session.speeds.isEmpty())
        viewModel.setOwnSpeed(true)
        viewModel.setSpeed(2f)
        assertEquals(listOf<Float?>(1.5f, 2f), session.speeds)
        assertEquals(1.5f, core.settings.phoneSettings.playbackSpeed, "the others keep theirs")
        viewModel.setOwnSpeed(false)
        assertEquals(1.5f, player.state.value?.speed)
        assertNull(session.speeds.last())
    }

    @Test
    fun storytellerSyncOfferPrioritizesOverHandoffSeeksWithReturnPillAndCancelsOnSignOut() = screen { player, viewModel ->
        core.storyteller.setup.value = StorytellerSetup(address = "https://st.example", signedIn = true)
        val session = chaptered()
        session.handoffOffer = AudioHandoff("ebook", HandoffMatch.Chapter, "Two", 6_600, AudioPoint(0, 50_000))
        viewModel.play("a")
        assertNotNull(viewModel.state.value.handoff)

        // Incoming Storyteller sync offer takes priority over companion handoff.
        val offer = AudioSyncOffer(
            timestampMs = 1_700_000_005_000L,
            chapter = "Two",
            progress = 7_500,
            at = AudioPoint(0, 45_000),
        )
        session.syncOffer.value = offer
        assertEquals(offer, viewModel.state.value.syncOffer?.offer)
        assertNull(viewModel.state.value.handoff, "sync offer takes priority over handoff")

        // Accepting seeks the player and pushes the previous spot to ReaderReturnPill.
        val before = player.position()
        viewModel.goToSyncOffer()
        assertEquals(1, session.syncOffersAccepted)
        assertNull(viewModel.state.value.syncOffer)
        assertEquals(AudioPoint(0, 45_000), player.position())
        assertEquals(before, viewModel.state.value.returnTo?.at)

        // Dismissing clears the sync offer without moving playback.
        val second = AudioSyncOffer(
            timestampMs = 1_700_000_010_000L,
            chapter = "Two",
            progress = 9_000,
            at = AudioPoint(0, 55_000),
        )
        session.syncOffer.value = second
        assertEquals(second, viewModel.state.value.syncOffer?.offer)
        viewModel.dismissSyncOffer()
        assertEquals(1, session.syncOffersDismissed)
        assertNull(viewModel.state.value.syncOffer)
        assertEquals(AudioPoint(0, 45_000), player.position())

        // Sign-out cancels any in-flight Storyteller sync offer.
        session.syncOffer.value = second
        assertEquals(second, viewModel.state.value.syncOffer?.offer)
        core.storyteller.signOut()
        assertNull(viewModel.state.value.syncOffer)
    }

    @Test
    fun storytellerSyncOfferRemapsOnceChaptersLoad() = screen { _, viewModel ->
        core.storyteller.setup.value = StorytellerSetup(address = "https://st.example", signedIn = true)
        val session = FakeAudioSession("a").also {
            it.opened.value = AudioOpened(
                AudioKind.Audiobook, listOf(AudioTrack(AudioSource.File("/a.m4b"), durationMs = 60_000)), 60_000,
            )
            it.chapters.value = null
            core.openAudioResult = OpenAudioResult.Opened(it)
            core.audio.value = it
        }
        viewModel.play("a")

        val offer = AudioSyncOffer(
            timestampMs = 1_700_000_005_000L,
            chapter = "Two",
            progress = 7_500,
            at = AudioPoint(0, 45_000),
        )
        session.syncOffer.value = offer
        val beforeChapters = assertNotNull(viewModel.state.value.syncOffer)
        assertNull(beforeChapters.place.chapterIndex)
        assertEquals(45_000L, beforeChapters.place.chapterMs)

        // Chapters arrive after the remembered sync offer: place remaps to chapter-relative time.
        session.chapters.value = AudioChapters(
            listOf(AudioChapter(0, 0, 30_000, "One"), AudioChapter(0, 30_000, 30_000, "Two")), complete = true,
        )
        val afterChapters = assertNotNull(viewModel.state.value.syncOffer)
        assertEquals(1, afterChapters.place.chapterIndex)
        assertEquals(15_000L, afterChapters.place.chapterMs)
        assertEquals("Two", afterChapters.place.chapterTitle)
    }
}
