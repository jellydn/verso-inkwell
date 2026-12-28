package app.versoreader.shared.covers

import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.BookAudio
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import okio.FileSystem
import okio.Path.Companion.toPath

class BookCoverTest {
    @Test
    fun coverCacheUsesTenPercentOfTheHeapUpTo24MiB() {
        val mib = 1024L * 1024
        assertEquals(128 * mib / 10, coverCacheBytes(128))
        assertEquals(24 * mib, coverCacheBytes(256))
    }

    @Test
    fun missingOrBlankTitleUsesTheFirstLetterOrQuestionMark() {
        assertEquals("D", coverPlaceholderInitial("Dune"))
        assertEquals("D", coverPlaceholderInitial("  dune"))
        assertEquals("Ж", coverPlaceholderInitial("Жизнь"))
        assertEquals("?", coverPlaceholderInitial(""))
        assertEquals("?", coverPlaceholderInitial("   "))
    }

    @Test
    fun squareCoversAreAnAudiobooksAndANearSquareReadalouds() {
        fun book(audio: BookAudio?) = BookItem("b", "T", "A", "", "", "", "EPUB", coverKey = null, available = true, audio = audio)
        val square = listOf(BookAudio(AudioKind.Audiobook, squareCover = true), BookAudio(AudioKind.Readaloud, squareCover = true))
        for (audio in square) assertEquals(1f, book(audio).coverAspect)
        assertEquals(2f / 3f, book(BookAudio(AudioKind.Readaloud)).coverAspect)
        assertEquals(2f / 3f, book(null).coverAspect)
    }

    @Test
    fun invalidKeysNeverReachTheFilesystemOrCore() = runTest {
        val core = FakeVersoCore()
        val loader = CoverLoader(core)
        val root = "/files".toPath()
        for (key in listOf("", "0", "..", "../ab", "ab/../ff", "ab\\ff", "ab.png", "zz", "１２", "ab ")) {
            val cover = CoverKey(key, small = false)
            assertNull(cover.pathIn(root))
            assertNull(loader.thumbnail(cover, root, FileSystem.SYSTEM))
        }
        assertEquals(0L, core.library.nextCoverRequest)
    }

    @Test
    fun storytellerCoverCacheKeyIncludesCoverHash() {
        val a = storytellerCacheKey(StorytellerCoverKey("u1", false, 320, "srv-1", "sha-a"))
        val b = storytellerCacheKey(StorytellerCoverKey("u1", false, 320, "srv-1", "sha-b"))
        assertEquals(false, a == b)
    }
}
