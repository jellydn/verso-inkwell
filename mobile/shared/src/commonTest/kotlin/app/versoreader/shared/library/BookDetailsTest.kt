package app.versoreader.shared.library

import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.BookAudio
import app.versoreader.shared.core.BookDetails
import app.versoreader.shared.core.BookFolder
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.BookLink
import app.versoreader.shared.core.BookStatus
import app.versoreader.shared.core.LibraryBrowse
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.Strings
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class BookDetailsTest {
    private fun book() = BookItem(
        id = "dune",
        title = "Dune",
        authors = "Frank Herbert",
        series = "Dune",
        seriesIndex = "1",
        seriesNumber = "1",
        format = "EPUB",
        coverKey = null,
        available = true,
    )

    @Test
    fun minimalMetadataHasNoDetailsLinksOrEmptyRows() {
        val details = BookDetails(
            book = book(),
            status = BookStatus.Unread,
            progress = 0,
            lastOpened = 0,
            finished = false,
            synopsis = "   ",
        )
        assertNull(detailsSynopsis(details))
        assertTrue(detailsGenres(details).isEmpty())
        assertTrue(detailsGroupLinks(book(), details).isEmpty())
        assertEquals("", details.fileName)
        assertEquals(0L, details.fileSize)
        assertEquals("", details.language)
        assertEquals("", details.addedDay)
    }

    @Test
    fun theListenButtonSaysWhatReadingWouldAndFollowsOnlyItsOwnBook() {
        assertEquals("book-listen", listenLabelId(BookStatus.Unread, 0))
        assertEquals("book-continue-listening", listenLabelId(BookStatus.Reading, 4_000))
        assertEquals("book-listen-again", listenLabelId(BookStatus.Finished, 10_000))
        val playing = PlaybackState("dune", status = PlaybackStatus.Playing)
        assertEquals(ListenState(active = true), listenState(playing, "dune"))
        assertEquals(ListenState(), listenState(playing, "other"))
        val failed = playing.copy(status = PlaybackStatus.Failed, problem = PlaybackProblem.Missing)
        assertEquals(ListenState(problem = PlaybackProblem.Missing), listenState(failed, "dune"))
    }

    @Test
    fun detailsLinksNameTheirLibraryGroupsAndRouteToTheirPath() {
        val item = book()
        val details = BookDetails(
            book = item,
            status = BookStatus.Reading,
            progress = 5000,
            lastOpened = 10,
            finished = false,
            synopsis = "  A desert planet.  ",
            authors = listOf(BookLink("frank", "Frank Herbert"), BookLink("", "Unknown author")),
            series = BookLink("dune-series", "Dune"),
            genres = listOf(BookLink("sf", "Science fiction"), BookLink("", "")),
            folder = BookFolder(
                name = "Fiction › Science fiction",
                segments = listOf(
                    BookLink("/books/Fiction", "Fiction"),
                    BookLink("/books/Fiction/Science fiction", "Science fiction"),
                ),
            ),
            fileName = "dune.epub",
            fileSize = 2_202_009,
            language = "en",
            addedDay = "2026-12-20",
        )
        assertEquals("A desert planet.", detailsSynopsis(details))
        assertEquals(listOf("sf"), detailsGenres(details).map { it.key })
        val links = detailsGroupLinks(item, details)
        assertEquals(
            listOf(DetailsLinkKind.Author, DetailsLinkKind.Series, DetailsLinkKind.Folder),
            links.map { it.kind },
        )
        assertEquals(LibraryBrowse.Authors, links[0].browse)
        assertEquals(listOf(LibrarySegment("frank", "Frank Herbert")), links[0].path)
        assertEquals(LibraryBrowse.Series, links[1].browse)
        assertEquals(listOf(LibrarySegment("dune-series", "Dune")), links[1].path)
        assertEquals(LibraryBrowse.Folders, links[2].browse)
        assertEquals(
            listOf(
                LibrarySegment("/books/Fiction", "Fiction"),
                LibrarySegment("/books/Fiction/Science fiction", "Science fiction"),
            ),
            links[2].path,
        )
        assertEquals("2.1", fileSizeNumber(details.fileSize))
    }

    @Test
    fun timeLeftShowsOnceItReadsShorterThanTheWholeBookAndNoneWithoutALength() {
        val strings = object : Strings {
            override val code = "en"
            override val name = "English"
            override fun t(id: String) = when (id) {
                "book-time-left" -> "{duration} left"
                "stats-duration-min" -> "{minutes} min"
                else -> id
            }
            override fun fmt(id: String, args: Map<String, String>) =
                args.entries.fold(t(id)) { text, (key, value) -> text.replace("{$key}", value) }
            override fun count(id: String, count: Long) = id
        }
        fun time(length: Long, left: Long) =
            strings.audioTime(BookAudio(AudioKind.Audiobook, durationMs = length, timeLeftMs = left), BookStatus.Reading)
        // A few seconds in, rounding must not leave more, or as much, as the length.
        assertEquals("5 min", time(length = 300_100, left = 295_000))
        assertEquals("4 min left", time(length = 300_100, left = 240_000))
        assertNull(time(length = 0, left = 0))
    }
}
