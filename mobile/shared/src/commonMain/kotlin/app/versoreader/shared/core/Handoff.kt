package app.versoreader.shared.core

/** How a companion's place was found in the other book. */
enum class HandoffMatch {
    /** As far into the same chapter. */
    Chapter,

    /** At the start of the same chapter. */
    ChapterStart,

    /** The same share of the book: a page or a few minutes off. */
    Progress,
}

/** Where the audiobook of the open ebook is, in the ebook ([ReaderSession.handoff]). */
data class ReaderHandoff(
    /** The audiobook's id. */
    val from: String,
    val matched: HandoffMatch,
    /** As the file names the chapter it is in; empty without one. */
    val chapter: String = "",
    /** Basis points of the main text. */
    val progress: Int,
    /** Its page in the phone's page numbering, give or take one; null while pages aren't numbered. */
    val label: String? = null,
    /** The page shown here; null as for [label]. */
    val fromLabel: String? = null,
)

/** Where the ebook of the open audiobook is, in the audio ([AudioSession.handoff]). */
data class AudioHandoff(
    /** The ebook's id. */
    val from: String,
    val matched: HandoffMatch,
    /** As the file names the chapter it is in; empty without one. */
    val chapter: String = "",
    /** Basis points of the playing time. */
    val progress: Int,
    val at: AudioPoint,
)
