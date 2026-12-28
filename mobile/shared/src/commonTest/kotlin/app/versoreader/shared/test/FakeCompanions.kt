package app.versoreader.shared.test

import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.CompanionBook
import app.versoreader.shared.core.CompanionCandidates
import app.versoreader.shared.core.CompanionConsumer
import app.versoreader.shared.core.CompanionEditResult
import app.versoreader.shared.core.CompanionError
import app.versoreader.shared.core.CompanionInfo
import app.versoreader.shared.core.CompanionPair
import app.versoreader.shared.core.CompanionSide
import app.versoreader.shared.core.Companions
import kotlinx.coroutines.flow.MutableStateFlow

/** In-memory [Companions]: edits change [pairs] at once, before they are answered. */
class FakeCompanions : Companions {
    override val pairs = MutableStateFlow<List<CompanionPair>?>(emptyList())

    /** What is known of a book by id, but for its pair, which comes from [pairs]. */
    val infos = mutableMapOf<String, CompanionInfo>()

    /** The partners' own items, by id. */
    val books = mutableMapOf<String, BookItem>()

    /** The picker's list by query. */
    var onCandidates: suspend (bookId: String, query: String) -> CompanionCandidates? = { _, _ -> CompanionCandidates() }
    val dismissed = mutableListOf<Pair<String, String>>()

    /** False refuses every call. */
    var available = true

    /** When set, edits fail with it and change nothing. */
    var editError: CompanionError? = null

    override suspend fun companion(bookId: String, consumer: CompanionConsumer): CompanionInfo? {
        if (!available) return null
        val info = infos[bookId] ?: CompanionInfo(error = CompanionError.Removed)
        val pair = pairOf(bookId) ?: return info
        val partner = CompanionBook(pair, books[pair.partnerOf(bookId)])
        return info.copy(companion = partner, suggestions = emptyList())
    }

    override suspend fun candidates(bookId: String, query: String): CompanionCandidates? =
        if (available) onCandidates(bookId, query) else null

    override suspend fun link(bookId: String, other: String): CompanionEditResult? = edit {
        val sides = listOf(bookId, other).associateBy { infos[it]?.side }
        val ebook = sides[CompanionSide.Ebook]
        val audio = sides[CompanionSide.Audio]
        if (ebook == null || audio == null) return@edit CompanionEditResult(error = CompanionError.NotAPair)
        val removed = listOfNotNull(pairOf(ebook), pairOf(audio)).distinct()
        pairs.value = pairs.value.orEmpty() - removed.toSet() + CompanionPair(ebook, audio)
        CompanionEditResult(removed)
    }

    override suspend fun unlink(bookId: String): CompanionEditResult? = edit {
        val removed = listOfNotNull(pairOf(bookId))
        pairs.value = pairs.value.orEmpty() - removed.toSet()
        CompanionEditResult(removed)
    }

    override suspend fun dismiss(bookId: String, other: String): CompanionEditResult? = edit {
        dismissed += bookId to other
        CompanionEditResult()
    }

    private fun pairOf(bookId: String) = pairs.value?.firstOrNull { it.partnerOf(bookId) != null }

    private inline fun edit(change: () -> CompanionEditResult): CompanionEditResult? = when {
        !available -> null
        editError != null -> CompanionEditResult(error = editError)
        else -> change()
    }
}
