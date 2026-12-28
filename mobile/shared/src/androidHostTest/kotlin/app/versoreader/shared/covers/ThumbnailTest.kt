package app.versoreader.shared.covers

import app.versoreader.shared.test.FakeVersoCore
import kotlin.io.path.createTempDirectory
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlinx.coroutines.test.runTest
import okio.FileSystem
import okio.Path.Companion.toOkioPath

class ThumbnailTest {
    @Test
    fun cachedFilesGoStraightToCoilAndOnlyMissesAskTheCore() = runTest {
        val core = FakeVersoCore()
        val loader = CoverLoader(core)
        val dir = createTempDirectory().toFile()
        try {
            val root = dir.toOkioPath()
            val fs = FileSystem.SYSTEM
            for ((cover, file) in listOf(
                CoverKey("aB", false) to "verso/covers/aB/aB.png",
                CoverKey("0abc", true) to "verso/covers/0a/0abc-s.png",
            )) {
                val path = root / file
                fs.createDirectories(path.parent!!)
                fs.write(path) { writeUtf8("thumbnail") }
                loader.thumbnail(cover, root, fs).use { assertEquals(path, it?.fileOrNull()) }
            }
            assertEquals(0L, core.library.nextCoverRequest)
            assertNull(loader.thumbnail(CoverKey("0abc", false), root, fs))
            assertEquals(1L, core.library.nextCoverRequest)
            val bytes = "small thumbnail".encodeToByteArray()
            core.library.covers["aB" to true] = bytes
            loader.thumbnail(CoverKey("aB", true), root, fs).use {
                assertContentEquals(bytes, it?.source()?.readByteArray())
            }
            assertEquals(2L, core.library.nextCoverRequest)
        } finally {
            dir.deleteRecursively()
        }
    }
}
