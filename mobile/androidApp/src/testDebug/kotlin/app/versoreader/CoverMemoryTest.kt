package app.versoreader

import android.content.ComponentCallbacks2
import android.graphics.Canvas
import coil3.Image
import coil3.memory.MemoryCache
import org.junit.Assert.assertEquals
import org.junit.Test

class CoverMemoryTest {
    @Suppress("DEPRECATION")
    @Test
    fun hiddenOrLowMemoryDropsCachedCovers() {
        val cache = MemoryCache.Builder().maxSizeBytes(1024).build()
        val cover = object : Image {
            override val size = 100L
            override val width = 5
            override val height = 5
            override val shareable = true
            override fun draw(canvas: Canvas) = Unit
        }
        for (level in listOf(ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN, ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)) {
            cache[MemoryCache.Key("cover")] = MemoryCache.Value(cover)
            assertEquals(100L, cache.size)
            cache.trimCovers(level)
            assertEquals(0L, cache.size)
        }
    }
}
