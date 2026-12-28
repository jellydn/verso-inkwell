package app.versoreader.shared.reader

import android.content.Context
import android.content.pm.ApplicationInfo
import android.graphics.Bitmap
import android.os.Build
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import app.versoreader.shared.core.LentPixels
import app.versoreader.shared.core.PagePixels
import app.versoreader.shared.core.ReaderImage
import app.versoreader.shared.core.VersoLog
import app.versoreader.shared.traced
import java.nio.ByteBuffer
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.min
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** An area's bitmaps hold this many pixels squared: 4 MiB, and at most 4096 rows from 256 across. */
private const val STRIP_SIDE = 1024
private const val STRIP_PAUSE_MS = 8L

/**
 * Copies page pixels into bitmaps off the main thread; app-scoped and keeps no activity.
 *
 * A page becomes a hardware bitmap, which is only a texture: its pixels are copied into one bitmap
 * that is kept for the next page and never drawn, and [hardwareCopy] uploads that. Nothing may read a
 * page's pixels or draw it on a software canvas.
 *
 * Below Android 10 it stays a software bitmap: making a hardware one can crash the process there
 * when the app has no graphics context yet, or no longer, and a page may be copied before the first
 * frame or out of sight. Glide holds them back for the same reason (b/126573603).
 */
class AndroidPageDecoder(
    context: Context,
    private val hardwareCopy: (Bitmap) -> Bitmap? = {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) it.copy(Bitmap.Config.HARDWARE, false) else null
    },
) : PageDecoder {
    private val debug: Boolean =
        (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0

    private val onePage = Mutex()
    private val keptLock = Any()
    private var kept: Bitmap? = null
    private var keptDrops = 0

    // No cancellation cuts the copy short: withContext returns only after it, and then the caller
    // closes the pixels.
    override suspend fun loadPage(pixels: LentPixels): PageBitmap? = withContext(Dispatchers.Default) {
        onePage.withLock {
            try {
                traced("verso.picture.decode") { PageBitmap(copyPage(pixels).asImageBitmap()) }
            } catch (t: Throwable) {
                VersoLog.e("Reader", "copying a page failed: $t")
                null
            }
        }
    }

    private fun copyPage(pixels: LentPixels): Bitmap {
        val (spare, drops) = synchronized(keptLock) { kept.also { kept = null } to keptDrops }
        val copy = spare?.takeIf { it.width == pixels.width && it.height == pixels.height }
            ?: Bitmap.createBitmap(pixels.width, pixels.height, Bitmap.Config.ARGB_8888)
        pixels.copyTo(copy.asImageBitmap(), 0)
        val page = try {
            // Returns once uploaded, on a thread of its own.
            traced("verso.picture.upload") { hardwareCopy(copy) }
        } catch (t: Throwable) {
            VersoLog.e("Reader", "uploading a page failed: $t")
            null
        }
        if (page == null) {
            // The page takes this bitmap itself, so it can't be kept. Only queues its upload.
            copy.prepareToDraw()
            return copy
        }
        synchronized(keptLock) { if (drops == keptDrops && !_hidden.value) kept = copy }
        return page
    }

    // Also when a page is being copied: then it isn't kept afterwards.
    override fun dropKept() {
        synchronized(keptLock) {
            kept = null
            keptDrops++
        }
    }

    override suspend fun decodePreview(pixels: PagePixels): PageBitmap? =
        decode(pixels.width, pixels.height, pixels.rgba, "preview", "verso.picture.preview")

    override suspend fun decodeImage(image: ReaderImage): PageBitmap? =
        decode(image.width, image.height, image.rgba, "image", "verso.picture.image")

    private val _memoryLow = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    override val memoryLow: Flow<Unit> = _memoryLow

    fun onMemoryLow() {
        dropKept()
        _memoryLow.tryEmit(Unit)
    }

    private val _hidden = MutableStateFlow(false)
    override val hidden: StateFlow<Boolean> = _hidden.asStateFlow()

    fun onHidden(hidden: Boolean) {
        _hidden.value = hidden
        if (hidden) dropKept()
    }

    override suspend fun loadArea(pixels: LentPixels, reuse: AreaBitmap?): AreaBitmap? =
        withContext(Dispatchers.Default) {
            try {
                // Every strip has the same memory, which fits fewer rows of a wider area.
                val rows = STRIP_SIDE * STRIP_SIDE / pixels.width
                val spare = reuse?.strips.orEmpty()
                val strips = (0 until pixels.height step rows).mapIndexed { index, top ->
                    val image = spare.getOrNull(index)
                        ?: Bitmap.createBitmap(STRIP_SIDE, STRIP_SIDE, Bitmap.Config.ARGB_8888).asImageBitmap()
                    val bitmap = image.asAndroidBitmap()
                    bitmap.reconfigure(pixels.width, min(rows, pixels.height - top), Bitmap.Config.ARGB_8888)
                    pixels.copyTo(image, top)
                    // Uploads it as a texture between frames rather than in the one that shows it.
                    bitmap.prepareToDraw()
                    // With an area on the screen, one upload in each gap between frames.
                    if (reuse != null) delay(STRIP_PAUSE_MS)
                    image
                }
                // A narrower or shorter area needs fewer of them; the next may need them all.
                AreaBitmap(strips + spare.drop(strips.size), rows)
            } catch (e: CancellationException) {
                throw e
            } catch (t: Throwable) {
                VersoLog.e("Reader", "copying an area failed: $t")
                null
            }
        }

    private suspend fun decode(width: Int, height: Int, rgba: ByteArray, what: String, trace: String): PageBitmap? =
        withContext(Dispatchers.Default) {
            try {
                if (width <= 0 || height <= 0) return@withContext null
                val bytes = width.toLong() * height.toLong() * 4
                if (bytes > Int.MAX_VALUE || rgba.size < bytes.toInt()) return@withContext null
                traced(trace) {
                    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                    bitmap.copyPixelsFromBuffer(ByteBuffer.wrap(rgba))
                    PageBitmap(bitmap.asImageBitmap())
                }
            } catch (t: Throwable) {
                VersoLog.e("Reader", "decoding a $what failed: $t")
                null
            }
        }

    override fun releaseImage(bitmap: ImageBitmap?) {
        val image = bitmap ?: return
        try {
            image.asAndroidBitmap().recycle()
        } catch (t: Throwable) {
            VersoLog.e("Reader", "freeing a picture failed: $t")
        }
    }

    override fun logDebug(component: String, message: String) {
        if (!debug) return
        VersoLog.i(component, message)
    }
}
