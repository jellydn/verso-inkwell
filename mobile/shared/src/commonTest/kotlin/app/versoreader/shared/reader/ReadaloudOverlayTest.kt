package app.versoreader.shared.reader

import androidx.compose.runtime.MonotonicFrameClock
import androidx.compose.ui.geometry.Rect
import app.versoreader.shared.core.CueEnds
import app.versoreader.shared.core.CueGeometry
import app.versoreader.shared.core.CueLine
import app.versoreader.shared.core.ReadaloudHighlight
import app.versoreader.shared.core.SelectionRect
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.test.runTest
import kotlin.coroutines.resume
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class ReadaloudOverlayTest {
    @Test
    fun aTintIsPaddedAtLineEndsAndTheUnderlineStaysClearOfASavedOne() {
        val shape = CueGeometry(
            listOf(0),
            listOf(SelectionRect(10, 20, 100, 30), SelectionRect(10, 60, 50, 30)),
            listOf(CueLine(baseline = 40, xHeight = 10, underline = 3), null),
            // It starts after another sentence and ends before the next.
            listOf(CueEnds(left = false, right = true), CueEnds(left = true, right = false)),
        )
        val areas = listOf(Rect(10f, 20f, 110f, 50f), Rect(10f, 60f, 60f, 90f))
        for (style in listOf(ReadaloudHighlight.Text, ReadaloudHighlight.Dim)) {
            assertEquals(areas, narrationMark(shape, style, 2f, 6f).areas)
        }
        assertEquals(
            listOf(Rect(10f, 20f, 116f, 50f), Rect(4f, 60f, 60f, 90f)),
            narrationMark(shape, ReadaloudHighlight.Tint, 2f, 6f).areas,
        )
        assertEquals(
            listOf(Rect(10f, 45f, 110f, 47f), Rect(10f, 88f, 60f, 90f)),
            narrationMark(shape, ReadaloudHighlight.Underline, 2f, 6f).areas,
        )
    }

    @Test
    fun theMarkSlidesOnlyToWhatIsReadNext() {
        fun mark(cue: Int, top: Float, style: ReadaloudHighlight = ReadaloudHighlight.Tint) =
            NarrationMark(listOf(cue), style, listOf(Rect(0f, top, 100f, top + 30f)))
        val from = mark(4, 200f)
        for ((to, slides) in listOf(
            mark(5, 240f) to true,
            mark(5, 200f) to true, // On the same line.
            mark(5, 20f) to false, // The next column.
            mark(3, 160f) to false,
            mark(9, 400f) to false,
            mark(5, 240f, ReadaloudHighlight.Dim) to false,
        )) assertEquals(slides, slidesTo(from, to), "$to")
    }

    @Test
    fun linesWithoutACounterpartGrowFromTheLastOne() {
        val one = listOf(Rect(0f, 0f, 100f, 20f))
        val two = listOf(Rect(0f, 40f, 200f, 60f), Rect(0f, 80f, 60f, 100f))
        assertEquals(listOf(Rect(0f, 20f, 150f, 40f), Rect(0f, 40f, 80f, 60f)), slidAreas(one, two, 0.5f))
        assertEquals(listOf(Rect(0f, 20f, 150f, 40f), Rect(0f, 40f, 80f, 60f)), slidAreas(two, one, 0.5f))
    }

    @Test
    fun motionVisitsStillSlidingAndInterruptedAreasForEveryStyle() = runTest {
        fun NarrationMotion.visited(): List<Rect> = buildList {
            forEachArea { l, t, r, b -> add(Rect(l, t, r, b)) }
        }
        val clock = StepFrameClock()
        for (style in listOf(ReadaloudHighlight.Tint, ReadaloudHighlight.Underline, ReadaloudHighlight.Dim)) {
            val motion = NarrationMotion()
            assertNull(motion.style)
            assertEquals(emptyList(), motion.visited())
            val first = NarrationMark(listOf(1), style, listOf(Rect(0f, 0f, 100f, 20f)))
            val second = NarrationMark(listOf(2), style, listOf(Rect(0f, 40f, 200f, 60f), Rect(0f, 80f, 60f, 100f)))
            val third = NarrationMark(listOf(3), style, listOf(Rect(0f, 120f, 140f, 140f)))
            // Still: first mark appears immediately.
            motion.show(first, 200)
            assertEquals(style, motion.style)
            assertEquals(first.areas, motion.visited())
            // Slide from first to second, then interrupt mid-slide toward third.
            val slide1 = launch(clock) { motion.show(second, 200) }
            testScheduler.runCurrent()
            clock.frame(0L)
            testScheduler.runCurrent()
            clock.frame(100_000_000L)
            testScheduler.runCurrent()
            val mid = motion.visited()
            assertEquals(motion.shown?.areas, mid)
            assertTrue(mid.size == 2 && mid[0].top > first.areas[0].top && mid[0].top < second.areas[0].top)
            slide1.cancel()
            val slide2 = launch(clock) { motion.show(third, 200) }
            testScheduler.runCurrent()
            // Interrupting starts from the mid-slide position, not from first or second.
            assertEquals(mid, motion.visited())
            clock.frame(200_000_000L)
            testScheduler.runCurrent()
            clock.frame(400_000_000L)
            testScheduler.runCurrent()
            assertEquals(third.areas, motion.visited())
            slide2.join()
            // Clearing removes the mark.
            motion.show(null, 200)
            assertNull(motion.style)
            assertEquals(emptyList(), motion.visited())
        }
    }

    private class StepFrameClock : MonotonicFrameClock {
        private var waiter: CancellableContinuation<Long>? = null
        override suspend fun <R> withFrameNanos(onFrame: (Long) -> R): R =
            onFrame(suspendCancellableCoroutine { waiter = it })
        fun frame(nanos: Long) {
            val next = waiter ?: return
            waiter = null
            next.resume(nanos)
        }
    }
}
