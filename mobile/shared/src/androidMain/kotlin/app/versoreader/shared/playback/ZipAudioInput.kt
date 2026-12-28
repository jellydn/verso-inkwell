package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioSource
import java.io.Closeable
import java.io.EOFException
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.security.MessageDigest
import java.util.zip.CRC32
import java.util.zip.DataFormatException
import java.util.zip.Inflater

/** A seek in a stored track costs one file seek, regardless of its offset in the EPUB. */
internal class ZipAudioInput private constructor(private val stream: FileInputStream, length: Long) : Closeable {
    var remaining = length
        private set

    fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        if (remaining == 0L) return -1
        val count = stream.read(buffer, offset, minOf(remaining, length.toLong()).toInt())
        if (count < 0) throw EOFException("Truncated EPUB audio")
        remaining -= count
        return count
    }

    override fun close() = stream.close()

    companion object {
        /** Takes ownership of [epub], including on failure. Check the real descriptor even on a cache hit. */
        fun open(
            epub: FileInputStream,
            track: AudioSource.Zip,
            cache: File,
            position: Long,
            length: Long = -1,
            cacheLimit: Long = 256L shl 20,
        ): ZipAudioInput {
            var stream = epub
            try {
                if (track.offset < 0 || track.compressedSize <= 0 || track.size <= 0 ||
                    track.offset > epub.channel.size() - track.compressedSize ||
                    !track.deflated && track.size != track.compressedSize ||
                    position !in 0..track.size || length < -1
                ) throw IOException("Invalid ZIP audio range")
                val start = if (track.deflated) {
                    stream = extract(epub, track, cache, cacheLimit)
                    epub.close()
                    0L
                } else {
                    track.offset
                }
                stream.channel.position(start + position)
                val available = track.size - position
                return ZipAudioInput(stream, if (length < 0) available else minOf(length, available))
            } catch (e: Throwable) {
                stream.close()
                throw e
            }
        }

        // Serialize publication and eviction across Media3 loaders. An open descriptor keeps its
        // bytes after eviction, including oversized entries that never enter the retained cache.
        @Synchronized
        private fun extract(epub: FileInputStream, track: AudioSource.Zip, dir: File, limit: Long): FileInputStream {
            if (track.size > 512L shl 20) throw IOException("ZIP audio exceeds extraction limit")
            dir.mkdirs()
            val key = MessageDigest.getInstance("SHA-256").digest(track.toString().toByteArray())
                .joinToString("") { "%02x".format(it) }
            val file = File(dir, key)
            if (file.length() == track.size) {
                file.setLastModified(System.currentTimeMillis())
                return file.inputStream()
            }
            val temp = File(dir, "partial")
            try {
                epub.channel.position(track.offset)
                inflate(epub, track, temp)
                if (track.size > limit) return temp.inputStream()
                val files = dir.listFiles()?.filter { it != temp } ?: throw IOException("Cannot list audio cache")
                var total = files.sumOf { it.length() } + track.size
                for (old in files.sortedBy { it.lastModified() }) {
                    if (total <= limit) break
                    val size = old.length()
                    if (old.delete()) total -= size
                }
                if (total > limit || !temp.renameTo(file)) return temp.inputStream()
                return file.inputStream()
            } finally {
                temp.delete()
            }
        }

        /** ZIP contains raw DEFLATE. Constrain both input and output, including a lying size header. */
        private fun inflate(epub: FileInputStream, track: AudioSource.Zip, temp: File) {
            val compressed = ByteArray(64 * 1024)
            val bytes = ByteArray(compressed.size)
            val crc = CRC32()
            val inflater = Inflater(true)
            try {
                temp.outputStream().use { output ->
                    var left = track.compressedSize
                    while (!inflater.finished()) {
                        if (Thread.currentThread().isInterrupted) throw IOException("Extraction interrupted")
                        if (inflater.needsInput()) {
                            if (left == 0L) throw EOFException("Incomplete ZIP stream")
                            val n = epub.read(compressed, 0, minOf(left, compressed.size.toLong()).toInt())
                            if (n <= 0) throw EOFException("Truncated ZIP stream")
                            left -= n
                            inflater.setInput(compressed, 0, n)
                        }
                        val n = inflater.inflate(bytes)
                        if (inflater.bytesWritten > track.size || inflater.needsDictionary()) {
                            throw IOException("Invalid ZIP audio data")
                        }
                        output.write(bytes, 0, n)
                        crc.update(bytes, 0, n)
                    }
                    if (inflater.bytesRead != track.compressedSize || inflater.bytesWritten != track.size ||
                        crc.value != track.crc32
                    ) throw IOException("ZIP audio length or checksum mismatch")
                }
            } catch (e: DataFormatException) {
                throw IOException("Damaged compressed ZIP audio", e)
            } finally {
                inflater.end()
            }
        }
    }
}
