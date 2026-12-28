package app.versoreader

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Color
import android.os.ParcelFileDescriptor
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.versoreader.shared.core.AndroidVersoCore
import app.versoreader.shared.core.ImportResult
import app.versoreader.shared.core.LentPixels
import app.versoreader.shared.core.OpenReaderResult
import app.versoreader.shared.core.ReaderScreen
import app.versoreader.shared.reader.AndroidPageDecoder
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Kotlin over the real Rust library: events reach a flow, and a lent page is read in place. */
@RunWith(AndroidJUnit4::class)
class BridgeTest {
    @Test
    fun eventsFromABackgroundRustThreadReachAStateFlow() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val root = File(context.cacheDir, "bridge-test-${System.nanoTime()}")
        val core = AndroidVersoCore(
            filesDir = File(root, "files").absolutePath,
            cacheDir = File(root, "cache").absolutePath,
            assets = context.assets,
            engineMarker = "bridge-test",
        )
        try {
            val snapshot = runBlocking {
                withTimeout(15_000) { core.library.librarySnapshot.filterNotNull().first() }
            }
            assertTrue("an empty library snapshot reaches the StateFlow", snapshot.books.isEmpty())
        } finally {
            core.close()
            root.deleteRecursively()
        }
    }

    @Test
    fun aLentPageIsCopiedIntoABitmapAlsoAfterTheReaderClosed() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val root = File(context.cacheDir, "lent-page-test-${System.nanoTime()}")
        val core = AndroidVersoCore(
            filesDir = File(root, "files").absolutePath,
            cacheDir = File(root, "cache").absolutePath,
            assets = context.assets,
            engineMarker = "bridge-test",
        )
        val decoder = AndroidPageDecoder(context)
        fun copy(pixels: LentPixels): IntArray {
            val bitmap = runBlocking { decoder.loadPage(pixels) }!!.bitmap!!.asAndroidBitmap()
            assertEquals(WIDTH to HEIGHT, bitmap.width to bitmap.height)
            return bitmap.pixels()
        }
        try {
            val text = File(root.apply { mkdirs() }, "lent.txt").apply { writeText("A page to lend. ".repeat(400)) }
            val fd = ParcelFileDescriptor.open(text, ParcelFileDescriptor.MODE_READ_ONLY).detachFd()
            runBlocking {
                withTimeout(60_000) {
                    core.library.librarySnapshot.filterNotNull().first()
                    val book = (core.library.importBook(fd, "lent.txt", "text/plain") as ImportResult.Imported).book
                    val opened = core.openReader(book.id, ReaderScreen(WIDTH, HEIGHT, 440)) as OpenReaderResult.Opened
                    val page = opened.session.page.filterNotNull().first()
                    val pixels = opened.session.pixels(page)!!
                    val before = copy(pixels)
                    assertTrue("text on a page", before.toSet().size > 2)
                    assertTrue("opaque", before.all { it ushr 24 == 0xFF })

                    assertTrue(opened.session.close())
                    assertNull("the reader closed", opened.session.pixels(page))
                    assertArrayEquals("still there", before, copy(pixels))
                    pixels.close()
                    assertNull("closed, so never read again", decoder.loadPage(pixels))
                }
            }
        } finally {
            core.close()
            root.deleteRecursively()
        }
    }

    @Test
    fun aPageIsAHardwareBitmapCopiedThroughOneKeptBitmap() {
        val kept = mutableListOf<Bitmap>()
        var hardware = true
        val decoder = AndroidPageDecoder(ApplicationProvider.getApplicationContext()) {
            kept += it
            if (hardware) it.copy(Bitmap.Config.HARDWARE, false) else null
        }
        suspend fun page(color: Int, height: Int = 600) =
            decoder.loadPage(PlainPixels(400, height, color))!!.bitmap!!.asAndroidBitmap()

        fun assertPage(color: Int, page: Bitmap, height: Int = 600, config: Bitmap.Config = Bitmap.Config.HARDWARE) {
            assertEquals(config, page.config)
            assertEquals(400 to height, page.width to page.height)
            assertEquals(setOf(color), page.pixels().toSet())
        }
        runBlocking {
            // Together, as when a turn meets a neighbour being copied.
            val pages = COLORS.map { color -> async(Dispatchers.Default) { page(color) } }.awaitAll()
            COLORS.zip(pages).forEach { (color, page) -> assertPage(color, page) }
            assertEquals("one bitmap for them all", 1, kept.distinctBy(System::identityHashCode).size)

            assertPage(Color.RED, page(Color.RED, height = 500), height = 500)
            assertPage(Color.BLUE, page(Color.BLUE), height = 600)

            // The page takes the kept bitmap itself, so the next page must not be copied into it.
            hardware = false
            val software = page(Color.GREEN)
            hardware = true
            assertPage(Color.RED, page(Color.RED))
            assertPage(Color.GREEN, software, config = Bitmap.Config.ARGB_8888)

            page(Color.RED)
            assertSame("kept", kept[kept.size - 2], kept.last())
            decoder.onMemoryLow()
            page(Color.RED)
            assertNotSame("dropped when memory is low", kept[kept.size - 2], kept.last())
            decoder.onHidden(true)
            repeat(2) { page(Color.RED) }
            assertEquals("none kept out of sight", 3, kept.takeLast(3).distinctBy(System::identityHashCode).size)
        }
    }

    /** A page's pixels, which a hardware bitmap gives only to a copy. */
    private fun Bitmap.pixels(): IntArray {
        val readable = if (config == Bitmap.Config.HARDWARE) copy(Bitmap.Config.ARGB_8888, false) else this
        return IntArray(width * height).also { readable.getPixels(it, 0, width, 0, 0, width, height) }
    }

    private class PlainPixels(override val width: Int, override val height: Int, private val color: Int) : LentPixels {
        override fun copyTo(bitmap: ImageBitmap, firstRow: Int) = bitmap.asAndroidBitmap().eraseColor(color)
        override fun close() = Unit
    }

    private companion object {
        val COLORS = List(8) { Color.rgb(30 * it, 255 - 30 * it, 90) }

        const val WIDTH = 1080
        const val HEIGHT = 2200
    }
}
