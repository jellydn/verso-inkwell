package app.versoreader.shared.core

import kotlinx.coroutines.flow.StateFlow

/**
 * Companions: an ebook and an audiobook that are the same book. Verso links the ones it is sure of
 * by itself and suggests others. Each change returns its own outcome, or null when it was refused
 * and changes nothing. It goes on when its caller leaves.
 */
interface Companions {
    /**
     * Every pair; null until they are read. Changes with each pair made, by hand or by Verso,
     * replaced, taken apart, or gone with a deleted book, and before the change that made it is
     * answered. A partner's title, cover and availability are in [Library.librarySnapshot].
     */
    val pairs: StateFlow<List<CompanionPair>?>

    /**
     * What there is to know about one book's companion, also while a book is open and the snapshot
     * is held back. A newer request supersedes an older one of the same [consumer] only, which gets
     * null; so does one the library's thread was lost with twice.
     */
    suspend fun companion(bookId: String, consumer: CompanionConsumer): CompanionInfo?

    /**
     * The books to choose a companion from, those with [query] in their title, author, series or
     * file name. None for a book that has one. Null as for [companion], of any book.
     */
    suspend fun candidates(bookId: String, query: String = ""): CompanionCandidates?

    /**
     * Links an ebook and an audiobook, in either order. The pairs either was in come apart
     * ([CompanionEditResult.removed]) and aren't linked again by themselves.
     */
    suspend fun link(bookId: String, other: String): CompanionEditResult?

    /** Takes a book and its companion apart; Verso doesn't link them again. */
    suspend fun unlink(bookId: String): CompanionEditResult?

    /** Never suggests one of the two for the other again. */
    suspend fun dismiss(bookId: String, other: String): CompanionEditResult?
}

/** The screens that ask about companions side by side. */
enum class CompanionConsumer { Details, Reader, Player }

data class CompanionPair(
    val ebookId: String,
    val audioId: String,
    /** Verso linked them by itself. */
    val auto: Boolean = false,
) {
    /** The other book's id; null for a book of another pair. */
    fun partnerOf(bookId: String): String? = when (bookId) {
        ebookId -> audioId
        audioId -> ebookId
        else -> null
    }
}

enum class CompanionSide { Ebook, Audio }

/** The other half of a book. */
data class CompanionBook(
    val pair: CompanionPair,
    /**
     * Null when the library has no trace of it, and other books are suggested again. One that is
     * only missing isn't [BookItem.available].
     */
    val book: BookItem?,
)

data class CompanionInfo(
    /** What this book is in a pair; null for one that can't have a companion, as a comic. */
    val side: CompanionSide? = null,
    val companion: CompanionBook? = null,
    /** The few books that are likely its other half, best first; empty while it has a companion. */
    val suggestions: List<BookItem> = emptyList(),
    /** Why nothing could be read. */
    val error: CompanionError? = null,
)

data class CompanionCandidate(
    /** Its status and progress aren't read. */
    val book: BookItem,
    /** Probably the same book; these come first. */
    val likely: Boolean,
)

data class CompanionCandidates(
    /** The likely ones, then the others by title; only the first hundred. */
    val books: List<CompanionCandidate> = emptyList(),
    /** How many there are in all. */
    val total: Int = 0,
    val error: CompanionError? = null,
)

data class CompanionEditResult(
    /** The pairs it took apart: two at most. */
    val removed: List<CompanionPair> = emptyList(),
    /** Null once it is saved. */
    val error: CompanionError? = null,
)

/** Why companions weren't read or changed. */
sealed interface CompanionError {
    /** Not an ebook and an audiobook. */
    data object NotAPair : CompanionError

    /** The book, or one of the two, isn't in the library any more. */
    data object Removed : CompanionError

    /** The links can't be read or saved, or a newer version of Verso wrote them; [detail] is for the log. */
    data class Failed(val detail: String) : CompanionError
}
