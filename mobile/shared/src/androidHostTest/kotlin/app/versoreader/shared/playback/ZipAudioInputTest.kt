package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioSource
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.file.Files
import java.util.zip.CRC32
import java.util.zip.Deflater
import java.util.zip.DeflaterOutputStream
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class ZipAudioInputTest {
    private val dir = Files.createTempDirectory("epub").toFile()
    private val archive = File(dir, "book.epub").apply { writeText("header") }
    private val cache = File(dir, "cache")

    @AfterTest
    fun clean() {
        dir.deleteRecursively()
    }

    private fun entry(text: String, deflated: Boolean = true): AudioSource.Zip {
        val offset = archive.length()
        val bytes = text.toByteArray()
        if (deflated) {
            val deflater = Deflater(6, true)
            try {
                DeflaterOutputStream(java.io.FileOutputStream(archive, true), deflater).use { it.write(bytes) }
            } finally {
                deflater.end()
            }
        } else {
            archive.appendBytes(bytes)
        }
        val size = archive.length() - offset
        archive.appendText("next entry")
        return AudioSource.Zip(
            AudioSource.File(archive.path), offset, size, bytes.size.toLong(), deflated, CRC32().apply { update(bytes) }.value,
        )
    }

    private fun AudioSource.Zip.open(position: Long = 0, length: Long = -1) =
        ZipAudioInput.open(archive.inputStream(), this, cache, position, length, cacheLimit = 8)

    private fun ZipAudioInput.text(): String = use {
        val bytes = ByteArray(128)
        val n = read(bytes, 0, bytes.size)
        assertEquals(-1, read(bytes, 0, 1))
        String(bytes, 0, n.coerceAtLeast(0))
    }

    @Test
    fun storedSeeksStayInTheEntryAfterTheReaderCloses() {
        val track = entry("speech", deflated = false)
        val playing = archive.inputStream().use { reader ->
            reader.channel.position(1)
            track.open(2).also { assertEquals(1L, reader.channel.position()) }
        }
        assertEquals("eech", playing.text())
        assertEquals("spe", track.open(0, 3).text())
        assertEquals("", track.open(6).text())
        assertFalse(cache.exists())
        assertFailsWith<IOException> { track.open(7) }
        assertFailsWith<IOException> { track.copy(offset = Long.MAX_VALUE).open() }
        assertFailsWith<IOException> { track.copy(size = 8).open() }
        val open = track.open()
        RandomAccessFile(archive, "rw").use { it.setLength(track.offset) }
        assertFailsWith<IOException> { open.text() }
        assertFailsWith<IOException> { track.open() }
    }

    @Test
    fun cacheHitsRefreshRecencyAndEvictionLeavesPlayingDescriptorsReadable() {
        val a = entry("aaaa")
        val b = entry("bbbb")
        val c = entry("cccc")
        assertEquals("aa", a.open(2).text())
        val first = cache.listFiles()!!.single()
        val playing = b.open()
        val second = cache.listFiles()!!.single { it != first }
        first.setLastModified(1000)
        second.setLastModified(2000)
        assertEquals("aaaa", a.open().text())
        assertEquals("cccc", c.open().text())
        assertTrue(first.exists())
        assertFalse(second.exists())
        assertEquals("bbbb", playing.text())
        assertEquals("oversized", entry("oversized").open().text())
        assertEquals(8L, cache.listFiles()!!.sumOf { it.length() })
        RandomAccessFile(archive, "rw").use { it.setLength(a.offset) }
        assertFailsWith<IOException> { a.open() }
    }

    @Test
    fun extractionRejectsBombsTruncationAndWrongChecksumsWithoutPublishingPartialFiles() {
        val track = entry("x".repeat(150_000))
        val bomb = track.copy(size = (512L shl 20) + 1)
        assertFailsWith<IOException> { bomb.open() }
        assertFalse(cache.exists(), "reject before starting extraction")
        for (bad in listOf(
            track.copy(size = 5),
            track.copy(size = track.size + 1),
            track.copy(compressedSize = track.compressedSize - 1),
            track.copy(compressedSize = track.compressedSize + 1),
            track.copy(crc32 = 0),
        )) {
            assertFailsWith<IOException> { bad.open() }
            assertTrue(cache.listFiles().isNullOrEmpty())
        }
    }
}
