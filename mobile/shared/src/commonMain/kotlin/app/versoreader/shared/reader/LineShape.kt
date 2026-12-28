package app.versoreader.shared.reader

import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Path
import kotlin.math.abs
import kotlin.math.min

/** The corners of marked lines, in dp. */
internal const val LINE_CORNER_DP = 3f

/** What [LineShape] is made of. The parts overlap: together, and only filled as one, they are the shape. */
internal interface LineShapeParts {
    /** A box, with the radius of each corner. */
    fun box(
        left: Float, top: Float, right: Float, bottom: Float,
        topLeft: Float, topRight: Float, bottomRight: Float, bottomLeft: Float,
    )

    /**
     * Fills the inner corner at [x], [y] with a curve, from [dy] above or below it to [dx] beside it.
     * The two are equally long, and the shape goes on at least as far on the corner's other sides.
     */
    fun fillet(x: Float, y: Float, dx: Float, dy: Float)
}

/**
 * The boxes of a text's lines as one shape: round at its outer corners and, where one line is wider than the
 * next, at its inner ones. Lines that don't touch stay shapes of their own.
 *
 * A line keeps its own box, and what joins it to another one straightens the corners between them. How far
 * follows from how much the two touch, so that nothing jumps while the lines slide apart or over each other,
 * where the corners of their exact outline would come and go. Kept by its user: it makes nothing per frame.
 */
internal class LineShape {
    private var count = 0
    private var boxes = FloatArray(16 * 4)
    private var corners = FloatArray(16 * 4)

    fun clear() {
        count = 0
    }

    fun add(left: Float, top: Float, right: Float, bottom: Float) {
        if (right <= left || bottom <= top) return
        val at = count * 4
        if (at == boxes.size) {
            boxes = boxes.copyOf(at * 2)
            corners = FloatArray(at * 2)
        }
        boxes[at] = left
        boxes[at + 1] = top
        boxes[at + 2] = right
        boxes[at + 3] = bottom
        count++
    }

    fun build(radius: Float, parts: LineShapeParts) {
        // Low enough that what joins a line above and below never meets in its middle.
        var round = radius
        for (line in 0 until count) round = min(round, (bottom(line) - top(line)) / 4)
        for (line in 0 until count) corners.fill(ownCorner(line, round), line * 4, line * 4 + 4)
        for (one in 0 until count) {
            for (other in one + 1 until count) {
                if (top(one) <= top(other)) joinStacked(one, other, round, parts) else joinStacked(other, one, round, parts)
                if (left(one) <= left(other)) joinBeside(one, other, round) else joinBeside(other, one, round)
            }
        }
        for (line in 0 until count) {
            val at = line * 4
            parts.box(
                left(line), top(line), right(line), bottom(line),
                corners[at + TOP_LEFT], corners[at + TOP_RIGHT], corners[at + BOTTOM_RIGHT], corners[at + BOTTOM_LEFT],
            )
        }
    }

    private fun joinStacked(upper: Int, lower: Int, round: Float, parts: LineShapeParts) {
        val gap = (top(lower) - bottom(upper)).coerceAtLeast(0f)
        val left = maxOf(left(upper), left(lower))
        val right = minOf(right(upper), right(lower))
        val shared = right - left
        // How far each one's straight side reaches past the other: nothing while they nearly coincide.
        val apart = minOf(top(lower) - top(upper), bottom(lower) - bottom(upper)) - round
        if (gap >= round || shared <= 0f || apart <= 0f) return
        val small = min(ownCorner(upper, round), ownCorner(lower, round))
        val joined = min(shared / small, 1f) * min(apart / round, 1f) * (1f - gap / round)
        // Shrink the inner curve with the join, even as a subpixel gap opens during a slide.
        val fillet = minOf(round * (shared / small - 1f).coerceIn(0f, 1f), apart, shared) * (1f - gap / round)
        // Lines that only abut would show a seam while they lie between pixels.
        if (joined == 1f) {
            parts.box(left, top(lower) - round / 2, right, bottom(upper) + round / 2, 0f, 0f, 0f, 0f)
        }
        for (side in -1..1 step 2) {
            val onLeft = side < 0
            val lowerOut = if (onLeft) left(upper) - left(lower) else right(lower) - right(upper)
            val step = abs(lowerOut)
            val upperCorner = upper * 4 + if (onLeft) BOTTOM_LEFT else BOTTOM_RIGHT
            val lowerCorner = lower * 4 + if (onLeft) TOP_LEFT else TOP_RIGHT
            val lowerWider = lowerOut >= 0f
            val wide = if (lowerWider) lower else upper
            val own = ownCorner(wide, round)
            // A step too short for both curves is shared by them.
            val outer = own + (min(own, step / 2) - own) * joined
            narrowTo(if (lowerWider) lowerCorner else upperCorner, outer)
            val inner = if (lowerWider) upper else lower
            narrowTo(if (lowerWider) upperCorner else lowerCorner, ownCorner(inner, round) * (1f - joined))
            val curve = min(fillet, step - outer)
            if (curve > 0f) {
                parts.fillet(
                    x = if (onLeft) left else right,
                    y = if (lowerWider) top(lower) else bottom(upper),
                    dx = side * curve,
                    dy = if (lowerWider) -curve else curve,
                )
            }
        }
    }

    /** Two parts of one line, as text in both directions has them: their corners at the same height meet. */
    private fun joinBeside(first: Int, second: Int, round: Float) {
        val shared = right(first) - left(second)
        val ahead = min(left(second) - left(first), right(second) - right(first))
        if (shared <= -round || shared >= round * 3 || ahead <= 0f) return
        val near = min(if (shared < 0f) 1f + shared / round else 3f - shared / round, 1f) * min(ahead / round, 1f)
        val atTop = near * (1f - abs(top(first) - top(second)) / round).coerceAtLeast(0f)
        val atBottom = near * (1f - abs(bottom(first) - bottom(second)) / round).coerceAtLeast(0f)
        narrowTo(first * 4 + TOP_RIGHT, ownCorner(first, round) * (1f - atTop))
        narrowTo(second * 4 + TOP_LEFT, ownCorner(second, round) * (1f - atTop))
        narrowTo(first * 4 + BOTTOM_RIGHT, ownCorner(first, round) * (1f - atBottom))
        narrowTo(second * 4 + BOTTOM_LEFT, ownCorner(second, round) * (1f - atBottom))
    }

    private fun narrowTo(corner: Int, radius: Float) {
        corners[corner] = min(corners[corner], radius)
    }

    private fun ownCorner(line: Int, round: Float) = min(round, (right(line) - left(line)) / 2)

    private fun left(line: Int) = boxes[line * 4]
    private fun top(line: Int) = boxes[line * 4 + 1]
    private fun right(line: Int) = boxes[line * 4 + 2]
    private fun bottom(line: Int) = boxes[line * 4 + 3]

    private companion object {
        const val TOP_LEFT = 0
        const val TOP_RIGHT = 1
        const val BOTTOM_RIGHT = 2
        const val BOTTOM_LEFT = 3
    }
}

/** A [LineShape] and the path it is painted with, both used again for every frame. */
internal class LineShapePath : LineShapeParts {
    val lines = LineShape()
    private val path = Path()

    /** The path of [lines], good until the next call. */
    fun build(radius: Float): Path {
        path.reset()
        lines.build(radius, this)
        return path
    }

    // Every part runs the same way around, or two that overlap would cancel each other out.

    override fun box(
        left: Float, top: Float, right: Float, bottom: Float,
        topLeft: Float, topRight: Float, bottomRight: Float, bottomLeft: Float,
    ) {
        path.addRoundRect(
            RoundRect(
                left, top, right, bottom,
                CornerRadius(topLeft), CornerRadius(topRight), CornerRadius(bottomRight), CornerRadius(bottomLeft),
            ),
            Path.Direction.CounterClockwise,
        )
    }

    override fun fillet(x: Float, y: Float, dx: Float, dy: Float) {
        // Where a quarter circle's handles are, measured from the corner.
        val hx = dx * (1f - CIRCLE_HANDLE)
        val hy = dy * (1f - CIRCLE_HANDLE)
        if (dx * dy > 0f) {
            path.moveTo(x, y + dy)
            path.cubicTo(x, y + hy, x + hx, y, x + dx, y)
            path.lineTo(x + dx, y - dy)
            path.lineTo(x - dx, y - dy)
            path.lineTo(x - dx, y + dy)
        } else {
            path.moveTo(x + dx, y)
            path.cubicTo(x + hx, y, x, y + hy, x, y + dy)
            path.lineTo(x - dx, y + dy)
            path.lineTo(x - dx, y - dy)
            path.lineTo(x + dx, y - dy)
        }
        path.close()
    }
}

private const val CIRCLE_HANDLE = 0.5523f
