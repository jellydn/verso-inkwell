package app.versoreader.shared.library

import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.unit.LayoutDirection
import app.versoreader.shared.core.CollectionPreviews
import app.versoreader.shared.covers.coverCacheKey
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class GroupCoverArtTest {
    private val tileSize = Size(240f, 200f)

    @Test
    fun mosaicGeometryLtrAndRtlCoversOneToThreeSlots() {
        assertEquals(emptyList(), mosaicSlots(0, tileSize, LayoutDirection.Ltr))
        assertEquals(3, mosaicSlots(6, tileSize, LayoutDirection.Ltr).size)

        for (count in 1..3) {
            val ltr = mosaicSlots(count, tileSize, LayoutDirection.Ltr)
            val rtl = mosaicSlots(count, tileSize, LayoutDirection.Rtl)
            assertEquals(count, ltr.size)
            assertEquals(count, rtl.size)

            val expectedSmall = count > 2
            for (i in 0 until count) {
                assertEquals(i, ltr[i].coverIndex)
                assertEquals(i, rtl[i].coverIndex)
                assertEquals(0f, ltr[i].rotation)
                assertEquals(0f, rtl[i].rotation)
                assertEquals(expectedSmall, ltr[i].small)
                assertEquals(expectedSmall, rtl[i].small)
                // Every slot stays within the tile bounds and mirrors horizontally in RTL.
                assertTrue(ltr[i].rect.left >= 0f && ltr[i].rect.right <= tileSize.width)
                assertTrue(ltr[i].rect.top >= 0f && ltr[i].rect.bottom <= tileSize.height)
                assertNear(tileSize.width - ltr[i].rect.right, rtl[i].rect.left)
                assertNear(tileSize.width - ltr[i].rect.left, rtl[i].rect.right)
                assertNear(ltr[i].rect.top, rtl[i].rect.top)
                assertNear(ltr[i].rect.bottom, rtl[i].rect.bottom)
            }
            // No two slots overlap.
            for (a in 0 until count) {
                for (b in a + 1 until count) {
                    assertFalse(ltr[a].rect.overlaps(ltr[b].rect), "count=$count slots $a and $b overlap")
                }
            }
        }

        // Verify 2-cover and 3-cover ordering flips horizontally in RTL.
        val twoLtr = mosaicSlots(2, tileSize, LayoutDirection.Ltr)
        val twoRtl = mosaicSlots(2, tileSize, LayoutDirection.Rtl)
        assertTrue(twoLtr[0].rect.left < twoLtr[1].rect.left)
        assertTrue(twoRtl[0].rect.left > twoRtl[1].rect.left)

        val threeLtr = mosaicSlots(3, tileSize, LayoutDirection.Ltr)
        val threeRtl = mosaicSlots(3, tileSize, LayoutDirection.Rtl)
        assertTrue(threeLtr[0].rect.left < threeLtr[1].rect.left)
        assertTrue(threeRtl[0].rect.left > threeRtl[1].rect.left)
        assertNear(threeLtr[1].rect.left, threeLtr[2].rect.left)
        assertTrue(threeLtr[1].rect.bottom < threeLtr[2].rect.top)
    }

    @Test
    fun stackGeometryLtrAndRtlOrdersBackToFrontAndMirrorsLean() {
        assertEquals(emptyList(), stackSlots(0, tileSize, LayoutDirection.Ltr))
        assertEquals(3, stackSlots(5, tileSize, LayoutDirection.Ltr).size)

        for (count in 1..3) {
            val ltr = stackSlots(count, tileSize, LayoutDirection.Ltr)
            val rtl = stackSlots(count, tileSize, LayoutDirection.Rtl)
            assertEquals(count, ltr.size)
            assertEquals(count, rtl.size)
            // Back to front: coverIndex 0 is drawn last (on top).
            assertEquals((count - 1 downTo 0).toList(), ltr.map { it.coverIndex })
            assertEquals(ltr.map { it.coverIndex }, rtl.map { it.coverIndex })

            for (i in 0 until count) {
                val expectedSmall = ltr[i].coverIndex != 0
                assertEquals(expectedSmall, ltr[i].small)
                assertEquals(expectedSmall, rtl[i].small)
                // Every stacked jacket has a 2:3 aspect ratio.
                assertNear(DEFAULT_COVER_ASPECT, ltr[i].rect.width / ltr[i].rect.height)
                assertNear(DEFAULT_COVER_ASPECT, rtl[i].rect.width / rtl[i].rect.height)
                // RTL mirrors center X and negates rotation.
                assertNear(tileSize.width - ltr[i].rect.center.x, rtl[i].rect.center.x)
                assertNear(ltr[i].rect.center.y, rtl[i].rect.center.y)
                assertNear(-ltr[i].rotation, rtl[i].rotation)
            }
        }
    }

    @Test
    fun squareCoversKeepTheirShapeOnTheBaselineOfTallOnes() {
        for (count in 1..3) {
            val squares = List(count) { true }
            val mosaic = mosaicSlots(count, tileSize, LayoutDirection.Ltr, squares)
            val tallMosaic = mosaicSlots(count, tileSize, LayoutDirection.Ltr)
            val stack = stackSlots(count, tileSize, LayoutDirection.Ltr, squares)
            val tallStack = stackSlots(count, tileSize, LayoutDirection.Ltr)
            for ((slots, tall) in listOf(mosaic to tallMosaic, stack to tallStack)) {
                slots.zip(tall).forEach { (square, was) ->
                    assertNear(square.rect.width, square.rect.height)
                    assertNear(was.rect.bottom, square.rect.bottom)
                    assertNear(was.rect.center.x, square.rect.center.x)
                    assertTrue(square.rect.height <= tileSize.height)
                }
            }
        }
        // Alone, a square is wider than a tall cover; a tall one beside it keeps its slot.
        assertTrue(mosaicSlots(1, tileSize, LayoutDirection.Ltr, listOf(true))[0].rect.width >
            mosaicSlots(1, tileSize, LayoutDirection.Ltr)[0].rect.width)
        assertEquals(
            mosaicSlots(2, tileSize, LayoutDirection.Ltr)[1].rect,
            mosaicSlots(2, tileSize, LayoutDirection.Ltr, listOf(true, false))[1].rect,
        )
    }

    @Test
    fun cacheKeyAndSmallFlagParityWithBookCover() {
        assertEquals("verso-cover:false:book-1", coverCacheKey("book-1", small = false))
        assertEquals("verso-cover:true:book-1", coverCacheKey("book-1", small = true))

        // Mosaic: 1–2 covers use small=false; 3 covers use small=true.
        assertFalse(groupCoverSmall(CollectionPreviews.Mosaics, count = 1, coverIndex = 0))
        assertFalse(groupCoverSmall(CollectionPreviews.Mosaics, count = 2, coverIndex = 0))
        assertFalse(groupCoverSmall(CollectionPreviews.Mosaics, count = 2, coverIndex = 1))
        assertTrue(groupCoverSmall(CollectionPreviews.Mosaics, count = 3, coverIndex = 0))

        // Stack: front cover (index 0) uses small=false; back covers use small=true.
        assertFalse(groupCoverSmall(CollectionPreviews.Stacks, count = 1, coverIndex = 0))
        assertFalse(groupCoverSmall(CollectionPreviews.Stacks, count = 2, coverIndex = 0))
        assertTrue(groupCoverSmall(CollectionPreviews.Stacks, count = 2, coverIndex = 1))
        assertFalse(groupCoverSmall(CollectionPreviews.Stacks, count = 3, coverIndex = 0))
        assertTrue(groupCoverSmall(CollectionPreviews.Stacks, count = 3, coverIndex = 1))
        assertTrue(groupCoverSmall(CollectionPreviews.Stacks, count = 3, coverIndex = 2))
    }

    private fun assertNear(expected: Float, actual: Float, tolerance: Float = 0.01f) {
        assertTrue(
            abs(expected - actual) <= tolerance,
            "expected $expected (+/- $tolerance), got $actual",
        )
    }
}
