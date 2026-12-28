package app.versoreader.shared.reader

import androidx.compose.ui.geometry.Rect
import kotlin.math.ceil
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

private const val RADIUS = 8f

class LineShapeTest {
    @Test
    fun linesOfOneWidthAreOneRoundedBox() {
        val whole = Shape(listOf(Rect(10f, 10f, 110f, 130f)))
        assertSame(whole, Shape(listOf(Rect(10f, 10f, 110f, 50f), Rect(10f, 50f, 110f, 90f), Rect(10f, 90f, 110f, 130f))))
        // As the dimmed page's areas, which are grown into each other.
        assertSame(whole, Shape(listOf(Rect(10f, 10f, 110f, 55f), Rect(10f, 45f, 110f, 95f), Rect(10f, 85f, 110f, 130f))))
        // One line in two parts.
        assertSame(Shape(listOf(Rect(10f, 10f, 110f, 50f))), Shape(listOf(Rect(10f, 10f, 60f, 50f), Rect(60f, 10f, 110f, 50f))))
    }

    @Test
    fun aStepIsRoundInsideAndOutside() {
        // The upper line is the narrower one on the left, and the lower one on the right.
        val shape = Shape(listOf(Rect(50f, 10f, 150f, 50f), Rect(10f, 50f, 110f, 90f)))
        for ((x, y) in listOf(50f to 50f, 110f to 50f)) assertTrue(shape.contains(x, y), "no notch at $x, $y")
        assertTrue(shape.contains(49f, 49f) && shape.contains(111f, 51f), "the inner corners are filled")
        assertTrue(!shape.contains(43f, 43f) && !shape.contains(117f, 57f), "only by a curve")
        assertTrue(!shape.contains(11f, 51f) && !shape.contains(149f, 49f), "the outer corners are cut")

        // Too short a step for two whole curves is an S, from one line's side to the other's.
        val short = Shape(listOf(Rect(14f, 10f, 110f, 50f), Rect(10f, 50f, 110f, 90f)))
        assertTrue(short.contains(13.8f, 49.8f) && !short.contains(10.2f, 50.2f))
        assertTrue(short.contains(10.2f, 52.2f) && !short.contains(13.8f, 47.8f))
    }

    @Test
    fun linesThatDoNotTouchKeepTheirOwnCorners() {
        val first = Rect(100f, 10f, 200f, 50f)
        for (second in listOf(Rect(100f, 60f, 200f, 100f), Rect(10f, 50f, 90f, 90f), Rect(10f, 50f, 100f, 90f))) {
            val apart = listOf(Shape(listOf(first)), Shape(listOf(second)))
            assertSame({ x, y -> apart.any { it.contains(x, y) } }, Shape(listOf(first, second)), "$second")
        }
    }

    @Test
    fun nothingJumpsWhileLinesSlide() {
        val one = listOf(Rect(60f, 10f, 160f, 50f))
        val three = listOf(Rect(100f, 50f, 200f, 90f), Rect(10f, 90f, 200f, 130f), Rect(10f, 130f, 70f, 170f))
        val two = listOf(Rect(80f, 130f, 200f, 170f), Rect(10f, 170f, 74f, 210f))
        val touching = listOf(Rect(10f, 10f, 150f, 50f), Rect(10f, 50f, 110f, 90f))
        val separated = listOf(Rect(10f, 90f, 150f, 130f), Rect(10f, 131f, 110f, 171f))
        for ((from, to) in listOf(one to three, three to one, three to two, two to two.reversed(), touching to separated)) {
            var before = Shape(from)
            // The areas move by less than half a pixel each time.
            for (step in 1..STEPS) {
                val now = Shape(slidAreas(from, to, step.toFloat() / STEPS))
                assertNear(before, now, "$step of $from to $to")
                assertNear(now, before, "$step of $from to $to")
                before = now
            }
        }
    }

    /** Whatever [one] covers is covered by [other], or lies within a pixel or so of it. */
    private fun assertNear(one: Shape, other: Shape, message: String) {
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                if (!one.at(x, y) || other.at(x, y)) continue
                assertTrue((-1..1).any { dy -> (-1..1).any { dx -> other.at(x + dx, y + dy) } }, "$x, $y at $message")
            }
        }
    }

    private fun assertSame(expected: Shape, actual: Shape) = assertSame(expected::contains, actual, "")

    private fun assertSame(expected: (Float, Float) -> Boolean, actual: Shape, message: String) {
        for (y in 0 until SIZE) {
            for (x in 0 until SIZE) {
                assertEquals(expected(x + 0.5f, y + 0.5f), actual.at(x, y), "$x, $y $message")
            }
        }
    }

    private companion object {
        const val SIZE = 220
        const val STEPS = 320
    }

    /** The parts of a shape, asked for single points instead of painted. */
    private class Shape(lines: List<Rect>) : LineShapeParts {
        private val covered = BooleanArray(SIZE * SIZE)
        private val parts = mutableListOf<(Float, Float) -> Boolean>()

        init {
            val shape = LineShape()
            lines.forEach { shape.add(it.left, it.top, it.right, it.bottom) }
            shape.build(RADIUS, this)
        }

        fun contains(x: Float, y: Float) = parts.any { it(x, y) }

        fun at(x: Int, y: Int) = x in 0 until SIZE && y in 0 until SIZE && covered[y * SIZE + x]

        private fun add(left: Float, top: Float, right: Float, bottom: Float, part: (Float, Float) -> Boolean) {
            parts += { x, y -> x in left..right && y in top..bottom && part(x, y) }
            for (y in top.toInt() until ceil(bottom).toInt()) {
                for (x in left.toInt() until ceil(right).toInt()) {
                    if (parts.last()(x + 0.5f, y + 0.5f)) covered[y * SIZE + x] = true
                }
            }
        }

        override fun box(
            left: Float, top: Float, right: Float, bottom: Float,
            topLeft: Float, topRight: Float, bottomRight: Float, bottomLeft: Float,
        ) = add(left, top, right, bottom) { x, y ->
            fun cut(radius: Float, fromSide: Float, fromEnd: Float) =
                fromSide < radius && fromEnd < radius && !inCircle(radius - fromSide, radius - fromEnd, radius)
            !cut(topLeft, x - left, y - top) && !cut(topRight, right - x, y - top) &&
                !cut(bottomRight, right - x, bottom - y) && !cut(bottomLeft, x - left, bottom - y)
        }

        override fun fillet(x: Float, y: Float, dx: Float, dy: Float) =
            add(minOf(x, x + dx), minOf(y, y + dy), maxOf(x, x + dx), maxOf(y, y + dy)) { px, py ->
                !inCircle(px - x - dx, py - y - dy, kotlin.math.abs(dx))
            }

        private fun inCircle(x: Float, y: Float, radius: Float) = x * x + y * y <= radius * radius
    }
}
