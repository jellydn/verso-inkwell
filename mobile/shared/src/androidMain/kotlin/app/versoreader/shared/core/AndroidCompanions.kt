package app.versoreader.shared.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.verso_mobile.CompanionCandidates as RustCompanionCandidates
import uniffi.verso_mobile.CompanionError as RustCompanionError
import uniffi.verso_mobile.CompanionInfo as RustCompanionInfo
import uniffi.verso_mobile.CompanionPair as RustCompanionPair
import uniffi.verso_mobile.CompanionSide as RustCompanionSide
import uniffi.verso_mobile.LibraryEvent as RustLibraryEvent
import uniffi.verso_mobile.LibraryHandle

/**
 * [Companions] over the library's UniFFI object. [AndroidLibrary] owns and drains it, and hands its
 * events to [deliver].
 */
internal class AndroidCompanions(
    dispatcher: BridgeDispatcher,
    private val library: () -> LibraryHandle?,
) : Companions {
    private val pairsFlow = MutableStateFlow<List<CompanionPair>?>(null)
    override val pairs: StateFlow<List<CompanionPair>?> = pairsFlow.asStateFlow()
    private val reads = Slots<CompanionConsumer, CompanionInfo>(dispatcher)
    private val lists = Slots<Unit, CompanionCandidates>(dispatcher)
    private val edits = Operations<LibraryHandle, CompanionEditResult>(
        dispatcher,
        { call -> library()?.let(call) },
        CompanionEditResult(error = CompanionError.Failed("the library stopped before it answered")),
    )

    /** Whether lost pairs were asked for again and haven't come: ones that can't be read mustn't loop. */
    private var askedAgain = false

    override suspend fun companion(bookId: String, consumer: CompanionConsumer): CompanionInfo? =
        reads.latest(consumer, "request_companion", retry = true) { library()?.requestCompanion(bookId) }

    override suspend fun candidates(bookId: String, query: String): CompanionCandidates? =
        lists.latest(Unit, "request_companion_candidates", retry = true) {
            library()?.requestCompanionCandidates(bookId, query)
        }

    override suspend fun link(bookId: String, other: String): CompanionEditResult? =
        edits.request("link_companion") { it.linkCompanion(bookId, other) }

    override suspend fun unlink(bookId: String): CompanionEditResult? =
        edits.request("unlink_companion") { it.unlinkCompanion(bookId) }

    override suspend fun dismiss(bookId: String, other: String): CompanionEditResult? =
        edits.request("dismiss_companion") { it.dismissCompanion(bookId, other) }

    /** Takes [event] if it is about companions; on the dispatcher, as all below. */
    fun deliver(event: RustLibraryEvent): Boolean {
        when (event) {
            is RustLibraryEvent.Companions -> {
                askedAgain = false
                pairsFlow.value = event.pairs.map { it.toModel() }
            }
            is RustLibraryEvent.CompanionRead -> reads.answer(event.requestId.toLong(), event.info.toModel())
            is RustLibraryEvent.CompanionCandidates ->
                lists.answer(event.requestId.toLong(), event.candidates.toModel())
            is RustLibraryEvent.CompanionEdited -> edits.answer(
                event.requestId.toLong(),
                CompanionEditResult(event.removed.map { it.toModel() }, event.error?.toModel()),
            )
            else -> return false
        }
        return true
    }

    /**
     * The library's thread died, or a drain failed. A change that was waiting may be saved all the
     * same, so the pairs are read again too.
     */
    fun lose() {
        edits.lose()
        reads.sendAgain()
        lists.sendAgain()
        if (askedAgain) return
        try {
            library()?.reloadCompanions()
            askedAgain = true
        } catch (t: Throwable) {
            VersoLog.e("VersoCore", "reading the companions again failed: $t")
        }
    }

    /** Fails every request at the app's end. */
    fun settle() {
        edits.lose()
        reads.settle()
        lists.settle()
    }
}

private fun RustCompanionPair.toModel() = CompanionPair(ebookId, audioId, auto)

private fun RustCompanionInfo.toModel() = CompanionInfo(
    side = when (side) {
        RustCompanionSide.EBOOK -> CompanionSide.Ebook
        RustCompanionSide.AUDIO -> CompanionSide.Audio
        null -> null
    },
    companion = companion?.let { CompanionBook(it.pair.toModel(), it.book?.toModel()) },
    suggestions = suggestions.map { it.toModel() },
    error = error?.toModel(),
)

private fun RustCompanionCandidates.toModel() = CompanionCandidates(
    books = books.map { CompanionCandidate(it.book.toModel(), it.likely) },
    total = total.toInt(),
    error = error?.toModel(),
)

private fun RustCompanionError.toModel(): CompanionError = when (this) {
    is RustCompanionError.NotAPair -> CompanionError.NotAPair
    is RustCompanionError.Removed -> CompanionError.Removed
    is RustCompanionError.Failed -> CompanionError.Failed(message)
}
