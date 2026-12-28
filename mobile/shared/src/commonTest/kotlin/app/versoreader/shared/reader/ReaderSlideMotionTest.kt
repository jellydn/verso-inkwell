package app.versoreader.shared.reader

import androidx.compose.animation.core.AnimationConstants
import androidx.compose.runtime.BroadcastFrameClock
import app.versoreader.shared.core.FixedLayout
import app.versoreader.shared.core.FixedPageView
import app.versoreader.shared.core.ReaderLayout
import app.versoreader.shared.core.ReaderPage
import app.versoreader.shared.test.FakeImageBitmap
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
class ReaderSlideMotionTest {
    private val clock = BroadcastFrameClock()

    private fun TestScope.frame(ms: Long) {
        runCurrent()
        clock.sendFrame(ms * 1_000_000)
        runCurrent()
    }

    /** Where a slide from [start] is after each of its first frames, 8 ms apart from 108 ms on. */
    private fun TestScope.slide(start: Float, liftFrame: Long): List<Float> {
        var progress = start
        val shownAfter = mutableListOf<Int>()
        val places = mutableListOf<Float>()
        val motion = launch(clock) { slidePage(start, liftFrame, { shownAfter += places.size }) { progress = it } }
        runCurrent()
        assertEquals(start, progress, "the frame that first shows it")
        for (step in 0L until 4L) {
            frame(108 + step * 8)
            places += progress
        }
        assertEquals(listOf(0), shownAfter, "told once, when the first frame was drawn")
        frame(1_000)
        assertEquals(1f, progress)
        assertTrue(motion.isCompleted)
        return places
    }

    @Test
    fun aDraggedPageGoesOnInTheNextFrameAndATappedOneStandsStillForTwo() = runTest {
        val dragged = slide(0.4f, liftFrame = 100_000_000)
        assertTrue(dragged.first() > 0.4f, "dragged: $dragged")
        assertEquals(dragged.sorted().distinct(), dragged, "it moves in every frame")

        val tapped = slide(0f, AnimationConstants.UnspecifiedTime)
        assertEquals(listOf(0f, 0f), tapped.take(2))
        assertTrue(tapped[2] > 0f, "tapped: $tapped")

        // A slide that came too late to count from the lift doesn't jump ahead.
        val late = slide(0.4f, AnimationConstants.UnspecifiedTime)
        assertEquals(0.4f, late.first())
        assertTrue(late[1] > 0.4f, "late: $late")
    }

    @Test
    fun theFramesAfterALiftAreForgottenWhenNoSlideComes() = runTest {
        val frames = LiftFrames()
        for (cancelled in listOf(false, true)) {
            val following = launch(clock) { frames.follow(600) }
            frame(100)
            frame(108)
            assertEquals(108_000_000, frames.last)
            if (cancelled) following.cancel() else advanceTimeBy(600)
            runCurrent()
            assertTrue(following.isCompleted)
            assertEquals(AnimationConstants.UnspecifiedTime, frames.last, "cancelled $cancelled")
        }
    }

    @Test
    fun neighboursAreWarmedOnlyUnderAShownPageAndNotInContinuous() {
        fun page(number: Int, drawn: Boolean) =
            ReaderPageImage(ReaderPage(1L, 1L, number, 0, 1, 0, 0), if (drawn) FakeImageBitmap() else null)
        val previous = page(0, drawn = true)
        val next = page(2, drawn = true)
        val neighbours = ReaderNeighbours().apply { show(previous, next) }
        fun warmed(state: ReaderUiState) = buildList { neighbours.forEachToWarm(state) { add(it) } }

        val layout = ReaderLayout(1L, "", "", 10, 1, fixed = false, rtl = false, textColor = 0, backgroundColor = 0)
        val shown = ReaderUiState(layout = layout, page = page(1, drawn = true))
        assertEquals(listOf(previous.bitmap, next.bitmap), warmed(shown))
        assertEquals(emptyList(), warmed(shown.copy(page = null)), "loading")
        assertEquals(emptyList(), warmed(shown.copy(page = page(1, drawn = false))), "no picture yet")
        val scrolled = layout.copy(fixed = true, fixedView = FixedPageView(layout = FixedLayout.Continuous))
        assertEquals(emptyList(), warmed(shown.copy(layout = scrolled)), "Continuous")
        neighbours.show(page(0, drawn = false), next)
        assertEquals(listOf(next.bitmap), warmed(shown), "one not copied yet")
    }
}
