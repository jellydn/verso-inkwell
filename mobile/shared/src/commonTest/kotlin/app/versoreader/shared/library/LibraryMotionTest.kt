package app.versoreader.shared.library

import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.layer.CompositingStrategy
import androidx.compose.ui.unit.IntSize
import app.versoreader.shared.core.BookItem
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
class LibraryMotionTest {
    /** Four 100 px tabs with 4 px gaps in a 250 px row: 162 px of scroll. */
    private val tabs = List(4) { TabBounds(it * 104f, 100f) }

    private fun scrollFor(index: Int, scroll: Int, viewport: Int = 250) =
        tabScrollTarget(tabs, index, viewport, scroll, peek = 30f, maxScroll = 412 - viewport)

    @Test
    fun theTabRowScrollsOnlyForAHiddenTabAndOnlyPastItToTheNext() {
        // Fully visible, at either end of the row.
        assertEquals(null, scrollFor(0, scroll = 0))
        assertEquals(null, scrollFor(1, scroll = 0))
        assertEquals(null, scrollFor(2, scroll = 108))
        // Cut off at the end: it and 30 px of the next.
        assertEquals(92, scrollFor(2, scroll = 0))
        assertEquals(162, scrollFor(3, scroll = 0))
        // Cut off at the start: 30 px of the one before.
        assertEquals(70, scrollFor(1, scroll = 162))
        assertEquals(0, scrollFor(0, scroll = 162))
        // No room for the peek: the tab's own start stays in.
        assertEquals(208, scrollFor(2, scroll = 0, viewport = 90))
    }

    @Test
    fun theHighlightTravelsBetweenTabsAndTurnsBackFromWhereItIs() {
        val uneven = listOf(TabBounds(0f, 100f), TabBounds(104f, 60f), TabBounds(168f, 80f))
        // Out to halfway, then back: each place depends only on the pager's.
        for ((position, expected) in listOf(
            0f to TabBounds(0f, 100f),
            0.5f to TabBounds(52f, 80f),
            0.25f to TabBounds(26f, 90f),
            2f to TabBounds(168f, 80f),
        )) {
            assertEquals(expected, tabHighlight(uneven, position), "at $position")
        }
        // Right to left the chips are placed from the right, and the highlight goes with them.
        val mirrored = listOf(TabBounds(148f, 100f), TabBounds(84f, 60f))
        assertEquals(TabBounds(116f, 80f), tabHighlight(mirrored, 0.5f))
    }

    @Test
    fun onlyAPageThatMayBeSeenFillsAtOnce() {
        fun atOnce(
            current: Int,
            selected: Int = 1,
            target: Int = current,
            offset: Float = 0f,
            dragging: Boolean = false,
            hidden: Boolean = false,
        ) = (0..6).filter { fillsAtOnce(it, selected, current, target, offset, dragging, hidden) }
        assertEquals(listOf(1), atOnce(current = 1))
        // Both pages of a slide, at either end of it, but not the one beyond.
        assertEquals(listOf(0, 1), atOnce(current = 0, offset = 0.2f))
        assertEquals(listOf(0, 1), atOnce(current = 1, offset = -0.2f))
        assertEquals(listOf(1), atOnce(current = 1, offset = 0.0001f))
        // TalkBack scrolls the pager before the tab changes.
        assertEquals(listOf(1, 2), atOnce(current = 1, target = 2))
        // A drag fills only the adjacent pages (current ± 1), never distant tabs.
        assertEquals(listOf(0, 1, 2), atOnce(current = 1, dragging = true))
        assertEquals(listOf(2, 3, 4), atOnce(current = 3, selected = 3, dragging = true))
        assertEquals(listOf(0, 1), atOnce(current = 0, selected = 0, dragging = true))
        assertEquals(emptyList(), atOnce(current = 1, dragging = true, hidden = true))
    }

    @Test
    fun warmOrderStartsAtActiveAndStepsOutward() {
        assertEquals(listOf(0, 1, 2, 3, 4, 5, 6), warmOrder(0))
        assertEquals(listOf(3, 4, 2, 5, 1, 6, 0), warmOrder(3))
        assertEquals(listOf(6, 5, 4, 3, 2, 1, 0), warmOrder(6))
    }

    @Test
    fun theHighlightSlidesOnlyOverATabJumpAndNeverWithReducedMotion() {
        assertTrue(highlightSnaps(shown = 1f, position = 1.4f, reduced = false))
        assertFalse(highlightSnaps(shown = 0f, position = 4f, reduced = false))
        // Turned back halfway through a slide: it still has a way to go.
        assertFalse(highlightSnaps(shown = 2.5f, position = 0f, reduced = false))
        assertTrue(highlightSnaps(shown = 0f, position = 4f, reduced = true))
    }

    @Test
    fun aTabJumpSlidesThePagesSideBySideTowardTheTabOpened() {
        for ((forward, rtl, side) in listOf(
            Triple(true, false, 1f),
            Triple(false, false, -1f),
            Triple(true, true, -1f),
            Triple(false, true, 1f),
        )) {
            val at = tabSlideOffsets(progress = 0.25f, width = 400f, forward, rtl)
            assertEquals(TabSlideOffsets(leaving = -100f * side, arriving = 300f * side), at, "forward $forward, rtl $rtl")
        }
    }

    @Test
    fun aTabJumpIsStillSeenWhenThePageHoldsUpAFrame() = runTest {
        val clock = BroadcastFrameClock()
        var progress = 0f
        val motion = launch(clock) { animateTabJump { progress = it } }
        fun frame(ms: Long) {
            runCurrent()
            clock.sendFrame(ms * 1_000_000)
            runCurrent()
        }
        frame(0)
        frame(300)
        assertTrue(progress < 0.1f, "one late frame moved it to $progress")
        for (step in 1L..11L) frame(300 + step * 20)
        assertEquals(1f, progress)
        assertTrue(motion.isCompleted)
    }

    @Test
    fun searchSwapsWhenItOpensAndWhenResultsComeOrGoNotOnEachLetter() {
        val book = BookItem("1", "Emma", "Austen", "", "", "", "EPUB", coverKey = null, available = true)
        val listing = LibraryUiState(books = emptyList())
        assertEquals(LibrarySurface.Browse, librarySurface(listing))
        assertEquals(LibrarySurface.SearchLoading, librarySurface(LibraryUiState(searchActive = true)))
        assertEquals(LibrarySurface.SearchEmpty, librarySurface(listing.copy(searchActive = true, query = "a")))
        assertEquals(LibrarySurface.SearchEmpty, librarySurface(listing.copy(searchActive = true, query = "ab")))
        val found = listing.copy(books = listOf(book), searchActive = true)
        assertEquals(LibrarySurface.SearchResults, librarySurface(found))
        assertEquals(LibrarySurface.SearchResults, librarySurface(found.copy(query = "e")))
    }

    private class FakeTabSlideLayer(var size: IntSize = IntSize.Zero) : TabSlideLayer {
        private var stale = false
        override val hasContent: Boolean get() = !stale && size != IntSize.Zero
        override var compositingStrategy: CompositingStrategy = CompositingStrategy.Auto
        override fun invalidateContent() {
            stale = true
        }

        fun markDrawn(size: IntSize = IntSize(400, 800)) {
            this.size = size
            stale = false
        }

        override fun record(scope: ContentDrawScope) {
            stale = false
        }

        override fun draw(scope: DrawScope) = Unit
    }

    @Test
    fun tabSlideIsANoOpBeforeFirstDraw() {
        val first = FakeTabSlideLayer()
        val second = FakeTabSlideLayer()
        val slide = LibraryTabSlide(first, second)

        slide.start(forward = true)

        assertFalse(slide.running)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)
    }

    @Test
    fun tabSlideSwapsLayersSynchronouslyAndResetsCompositingOnCompletionAndCancellation() = runTest {
        val clock = BroadcastFrameClock()
        val first = FakeTabSlideLayer(IntSize(400, 800))
        val second = FakeTabSlideLayer()
        val slide = LibraryTabSlide(first, second)

        fun frame(ms: Long) {
            runCurrent()
            clock.sendFrame(ms * 1_000_000)
            runCurrent()
        }

        slide.start(forward = true)
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Offscreen, first.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)

        val firstRun = launch(clock) { slide.runCurrent() }
        for (step in 0L..12L) frame(step * 20)
        assertTrue(firstRun.isCompleted)
        assertFalse(slide.running)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)

        // Second layer is now active; once drawn, a new jump puts it into leaving and cancellation resets it.
        second.markDrawn()
        slide.start(forward = false)
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Offscreen, second.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)

        val cancelledRun = launch(clock) { slide.runCurrent() }
        frame(300)
        frame(320)
        cancelledRun.cancel()
        runCurrent()
        assertFalse(slide.running)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
    }

    @Test
    fun tabSlideHandlesMidSlideDistantJumpAndSameFrameDoubleJump() = runTest {
        val clock = BroadcastFrameClock()
        val first = FakeTabSlideLayer(IntSize(400, 800))
        val second = FakeTabSlideLayer()
        val slide = LibraryTabSlide(first, second)

        fun frame(ms: Long) {
            runCurrent()
            clock.sendFrame(ms * 1_000_000)
            runCurrent()
        }

        slide.start(forward = true)
        val firstRun = launch(clock) { slide.runCurrent() }
        frame(0)
        // Frame 1 drew the incoming page into the second layer.
        second.markDrawn()
        frame(20)
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Offscreen, first.compositingStrategy)

        // A second distant jump interrupts the slide in flight.
        slide.start(forward = false)
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
        assertEquals(CompositingStrategy.Offscreen, second.compositingStrategy)

        // The old LaunchedEffect cancelling must not clobber the new slide.
        firstRun.cancel()
        runCurrent()
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Offscreen, second.compositingStrategy)

        val secondRun = launch(clock) { slide.runCurrent() }
        // Frame 1 of the second slide records into the first layer.
        first.markDrawn()
        for (step in 2L..15L) frame(step * 20)
        assertTrue(secondRun.isCompleted)
        assertFalse(slide.running)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)

        // Same-frame double jump after both layers have non-zero size: the spare layer was not
        // re-recorded yet, so the second start resets leaving and stays idle instead of sliding
        // stale content from an earlier jump.
        slide.start(forward = true)
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Offscreen, first.compositingStrategy)

        slide.start(forward = false)
        assertFalse(slide.running)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)

        // Once the next draw records into the active layer, a later jump slides normally again.
        second.markDrawn()
        slide.start(forward = true)
        assertTrue(slide.running)
        assertEquals(CompositingStrategy.Offscreen, second.compositingStrategy)

        // Explicit cancel (e.g. adjacent tap or pager drag) ends the slide and resets compositing.
        slide.cancel()
        assertFalse(slide.running)
        assertEquals(CompositingStrategy.Auto, second.compositingStrategy)
        assertEquals(CompositingStrategy.Auto, first.compositingStrategy)
    }
}
