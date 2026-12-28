package app.versoreader.shared.design

import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.os.Build
import androidx.compose.ui.text.font.FontFamily
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private val faceCache = mutableMapOf<String, BookFontFace?>()
private val faceLock = Any()

internal actual fun cachedBookFontFace(file: String, index: Int): BookFontFace? {
    val key = "$file#$index"
    return synchronized(faceLock) { faceCache[key] }
}

internal actual suspend fun loadBookFontFace(file: String, index: Int): BookFontFace? {
    val key = "$file#$index"
    synchronized(faceLock) {
        if (faceCache.containsKey(key)) return faceCache[key]
    }
    val loaded = withContext(Dispatchers.IO) {
        try {
            val source = File(file)
            if (!source.isFile) {
                null
            } else {
                Typeface.Builder(source).setTtcIndex(index).build()?.let(::bookFontFace)
            }
        } catch (_: Exception) {
            null
        }
    }
    synchronized(faceLock) { faceCache[key] = loaded }
    return loaded
}

private fun bookFontFace(typeface: Typeface): BookFontFace {
    val paint = Paint()
    paint.typeface = typeface
    paint.textSize = 1000f
    val metrics = paint.fontMetrics
    val x = Rect().also { paint.getTextBounds("x", 0, 1, it) }
    return BookFontFace(
        family = FontFamily(typeface),
        // Android leaves the font's line gap out of a line of text; the engine doesn't.
        lineHeight = (metrics.descent - metrics.ascent + metrics.leading) / paint.textSize,
        xHeight = -x.top / paint.textSize,
        // Android's is the line's top; the engine takes its middle.
        underline = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            (paint.underlinePosition + paint.underlineThickness / 2f) / paint.textSize
        } else {
            FALLBACK_UNDERLINE
        },
    )
}
