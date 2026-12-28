package app.versoreader.shared.core

import android.net.Uri
import android.provider.DocumentsContract
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import uniffi.verso_mobile.AudioBookmark as RustAudioBookmark
import uniffi.verso_mobile.AudioBookmarkChange as RustAudioBookmarkChange
import uniffi.verso_mobile.AudioChapter as RustAudioChapter
import uniffi.verso_mobile.AudioEvent as RustAudioEvent
import uniffi.verso_mobile.AudioFailure as RustAudioFailure
import uniffi.verso_mobile.AudioHandoff as RustAudioHandoff
import uniffi.verso_mobile.AudioOpened as RustAudioOpened
import uniffi.verso_mobile.AudioSession as RustAudioSession
import uniffi.verso_mobile.AudioSource as RustAudioSource
import uniffi.verso_mobile.AudioSyncOffer as RustAudioSyncOffer
import uniffi.verso_mobile.HandoffMatch as RustHandoffMatch
import uniffi.verso_mobile.ReadaloudMode as RustReadaloudMode

/**
 * [AudioSession] over the UniFFI object, which only the bridge dispatcher touches. [onEnded] runs
 * there once the Rust session is gone, [onChanged] when the book's files aren't the listed ones.
 */
internal class AndroidAudioSession(
    override val bookId: String,
    handle: RustAudioSession,
    private val dispatcher: BridgeDispatcher,
    private val onChanged: () -> Unit,
    private val onEnded: (AndroidAudioSession) -> Unit,
) : AudioSession {
    private var handle: RustAudioSession? = handle
    private val openedFlow = MutableStateFlow<AudioOpened?>(null)
    private val chaptersFlow = MutableStateFlow<AudioChapters?>(null)
    private val finishFlow = MutableStateFlow<FinishUndo?>(null)
    private val syncOfferFlow = MutableStateFlow<AudioSyncOffer?>(null)
    private val eventChannel = Channel<AudioEvent>(Channel.UNLIMITED)
    private val flushes = Pending(false)
    private val lists = Pending<List<AudioBookmark>?>(null)
    private val changes = Pending<AudioBookmarkChange>(AudioBookmarkChange.Failed)
    private val handoffs = Pending<AudioHandoff?>(null)
    private val closing = CompletableDeferred<Boolean>()

    override val opened: StateFlow<AudioOpened?> = openedFlow.asStateFlow()
    override val chapters: StateFlow<AudioChapters?> = chaptersFlow.asStateFlow()
    override val finish: StateFlow<FinishUndo?> = finishFlow.asStateFlow()
    override val syncOffer: StateFlow<AudioSyncOffer?> = syncOfferFlow.asStateFlow()
    override val events: Flow<AudioEvent> = eventChannel.receiveAsFlow()

    override fun playing(track: Int, positionMs: Long, durationMs: Long) =
        run("playing") { it.playing(track.toRust(), positionMs.toRust(), durationMs.toRust()) }

    override suspend fun paused(track: Int, positionMs: Long, durationMs: Long): Boolean =
        request("paused", flushes) { it.paused(track.toRust(), positionMs.toRust(), durationMs.toRust()) }

    override suspend fun seeked(track: Int, positionMs: Long, durationMs: Long): Boolean =
        request("seeked", flushes) { it.seeked(track.toRust(), positionMs.toRust(), durationMs.toRust()) }

    override suspend fun ended(durationMs: Long): Boolean =
        request("ended", flushes) { it.ended(durationMs.toRust()) }

    override suspend fun flush(): Boolean = request("flush", flushes) { it.flush() }

    override fun setSpeed(speed: Float?) = run("set_speed") { it.setSpeed(speed) }

    override suspend fun undoFinish(): Boolean {
        val answer = CompletableDeferred<Boolean>()
        val posted = dispatcher.post {
            // A finish still on its way would otherwise show up after it was taken back.
            drain()
            val undone = handle?.let { attempt("undo_finish", false) { it.undoFinish() } } ?: false
            if (undone) finishFlow.value = null
            answer.complete(undone)
        }
        return posted && answer.await()
    }

    override suspend fun handoff(switching: Boolean): AudioHandoff? =
        request("request_handoff", handoffs) { it.requestHandoff(switching) }

    override suspend fun bookmarks(): List<AudioBookmark>? = request("bookmarks", lists) { it.bookmarks() }

    override suspend fun addBookmark(track: Int, positionMs: Long): AudioBookmarkChange =
        request("add_bookmark", changes) { it.addBookmark(track.toRust(), positionMs.toRust()) }

    override suspend fun toggleBookmark(track: Int, positionMs: Long, confirmed: Boolean): AudioBookmarkChange =
        request("toggle_bookmark", changes) { it.toggleBookmark(track.toRust(), positionMs.toRust(), confirmed) }

    override suspend fun removeBookmark(id: String): AudioBookmarkChange =
        request("remove_bookmark", changes) { it.removeBookmark(id) }

    override suspend fun setBookmarkNote(id: String, note: String?): AudioBookmarkChange =
        request("set_bookmark_note", changes) { it.setBookmarkNote(id, note) }

    override suspend fun acceptSyncOffer(): AudioPoint? {
        val answer = CompletableDeferred<AudioPoint?>()
        val posted = dispatcher.post {
            drain()
            val point = handle?.let { attempt("accept_sync_offer", null) { it.acceptSyncOffer() } }
                ?.let { AudioPoint(it.track.toInt(), it.positionMs.toLong()) }
            if (point != null) syncOfferFlow.value = null
            answer.complete(point)
        }
        return if (posted) answer.await() else null
    }

    override suspend fun dismissSyncOffer(): Boolean {
        val answer = CompletableDeferred<Boolean>()
        val posted = dispatcher.post {
            drain()
            val dismissed = handle?.let { attempt("dismiss_sync_offer", false) { it.dismissSyncOffer() } } ?: false
            if (dismissed) syncOfferFlow.value = null
            answer.complete(dismissed)
        }
        return posted && answer.await()
    }

    override suspend fun close(): Boolean {
        // Nothing posted: the app is closing, which saves the book itself.
        val posted = dispatcher.post { handle?.let { attempt("close_book", Unit) { it.closeBook() } } }
        return (posted || closing.isCompleted) && closing.await()
    }

    /** As [close], for a session nobody took: its `Closed` ends it, so the dispatcher never waits. */
    fun requestClose() = run("close_book") { it.closeBook() }

    /** Publishes Rust's events; runs on the dispatcher for every wake of the player. */
    fun drain() {
        val handle = handle ?: return
        val events = try {
            handle.drain()
        } catch (t: Throwable) {
            VersoLog.e("AudioSession", "drain failed: $t")
            // Answers may be among the lost events, so nobody can wait for them. This saves the
            // book first, if Rust hasn't.
            emit(AudioEvent.WorkerGone)
            end(saved = false)
            return
        }
        // One event that can't be shown mustn't keep the answers after it.
        for (event in events) attempt("event", Unit) { deliver(event) }
    }

    private fun deliver(event: RustAudioEvent) {
        when (event) {
            is RustAudioEvent.Opened -> openedFlow.value = event.book.toModel()
            is RustAudioEvent.OpenFailed -> {
                emit(AudioEvent.OpenFailed(event.reason.toModel(), event.detail))
                if (event.reason == RustAudioFailure.CHANGED) onChanged()
            }
            is RustAudioEvent.Chapters ->
                chaptersFlow.value = AudioChapters(event.chapters.map { it.toModel() }, event.complete)
            is RustAudioEvent.Flushed -> flushes.answer(event.requestId, event.saved)
            is RustAudioEvent.Bookmarks ->
                lists.answer(event.requestId, event.bookmarks?.map { it.toModel() })
            is RustAudioEvent.BookmarkChanged -> changes.answer(event.requestId, event.change.toModel())
            is RustAudioEvent.Handoff -> handoffs.answer(event.requestId, event.offer?.toModel())
            is RustAudioEvent.SyncOffer -> syncOfferFlow.value = event.offer?.toModel()
            is RustAudioEvent.Finished -> finishFlow.value = event.undo.toModel()
            is RustAudioEvent.SaveFailed -> emit(AudioEvent.SaveFailed(event.detail))
            RustAudioEvent.SaveRecovered -> emit(AudioEvent.SaveRecovered)
            RustAudioEvent.WorkerGone -> emit(AudioEvent.WorkerGone)
            is RustAudioEvent.Closed -> end(event.saved)
        }
    }

    /**
     * Lets the Rust session go, on the dispatcher. One that isn't closed yet saves first, and this
     * waits for it.
     */
    fun end(saved: Boolean) {
        val handle = handle ?: return
        this.handle = null
        // After a panic, letting it go may panic too; whoever waits is still answered.
        attempt("letting go", Unit) { handle.close() }
        attempt("ending session", Unit) { onEnded(this) }
        flushes.lose()
        lists.lose()
        changes.lose()
        handoffs.lose()
        emit(AudioEvent.Closed(saved))
        eventChannel.close()
        closing.complete(saved)
    }

    private fun emit(event: AudioEvent) {
        eventChannel.trySend(event)
    }

    /** Runs [block] on the dispatcher, whatever becomes of the caller. */
    private fun run(what: String, block: (RustAudioSession) -> Unit) {
        dispatcher.post { handle?.let { attempt(what, Unit) { block(it) } } }
    }

    /** Makes [call] on the dispatcher, whatever becomes of the caller, and waits for its event. */
    private suspend fun <T> request(what: String, pending: Pending<T>, call: (RustAudioSession) -> ULong): T {
        val answer = CompletableDeferred<T>()
        val posted = dispatcher.post {
            val request = handle?.let { attempt(what, null) { call(it) } }
            if (request == null) answer.complete(pending.lost) else pending.add(request, answer)
        }
        return if (posted) answer.await() else pending.lost
    }

    private fun <T> attempt(what: String, none: T, block: () -> T): T = try {
        block()
    } catch (e: Throwable) {
        VersoLog.e("AudioSession", "$what failed: $e")
        none
    }
}

private fun Int.toRust() = coerceAtLeast(0).toUInt()

private fun Long.toRust() = coerceAtLeast(0).toULong()

private fun RustAudioOpened.toModel(): AudioOpened {
    val container = epub?.location()
    return AudioOpened(
        kind = kind.toModel(),
        tracks = tracks.map {
            val source = when (val track = it.source) {
                is RustAudioSource.Zip -> AudioSource.Zip(
                    checkNotNull(container), track.offset.toLong(), track.compressedSize.toLong(),
                    track.size.toLong(), track.deflated, track.crc32.toLong(),
                )
                else -> track.location()
            }
            AudioTrack(source, name = it.name, title = it.title, durationMs = it.durationMs.toLong())
        },
        durationMs = durationMs.toLong(),
        place = place?.let { AudioPoint(it.track.toInt(), it.positionMs.toLong()) },
        speed = speed,
        lastMode = when (lastMode) {
            RustReadaloudMode.READ -> ReadaloudMode.Read
            RustReadaloudMode.LISTEN -> ReadaloudMode.Listen
            null -> null
        },
    )
}

private fun RustAudioSource.location(): AudioSource.Location = when (this) {
    is RustAudioSource.Zip -> error("nested ZIP entry")
    is RustAudioSource.File -> AudioSource.File(path)
    is RustAudioSource.Document -> AudioSource.Document(
        treeUris.map { DocumentsContract.buildDocumentUriUsingTree(Uri.parse(it), documentId).toString() },
    )
}

private fun RustAudioChapter.toModel() = AudioChapter(
    track = track.toInt(),
    startMs = startMs.toLong(),
    durationMs = durationMs.toLong(),
    title = title,
)

private fun RustAudioHandoff.toModel() = AudioHandoff(
    from = from,
    matched = matched.toModel(),
    chapter = chapter,
    progress = progress.toInt(),
    at = AudioPoint(at.track.toInt(), at.positionMs.toLong()),
)

private fun RustAudioSyncOffer.toModel() = AudioSyncOffer(
    timestampMs = timestampMs.toLong(),
    chapter = chapter,
    progress = progress.toInt(),
    at = AudioPoint(at.track.toInt(), at.positionMs.toLong()),
)

internal fun RustHandoffMatch.toModel() = when (this) {
    RustHandoffMatch.CHAPTER -> HandoffMatch.Chapter
    RustHandoffMatch.CHAPTER_START -> HandoffMatch.ChapterStart
    RustHandoffMatch.PROGRESS -> HandoffMatch.Progress
}

private fun RustAudioBookmark.toModel() = AudioBookmark(
    id = id,
    track = track.toInt(),
    positionMs = positionMs.toLong(),
    chapter = chapter,
    note = note,
    created = created,
    spoken = spoken,
)

private fun RustAudioBookmarkChange.toModel(): AudioBookmarkChange = when (this) {
    is RustAudioBookmarkChange.Added -> AudioBookmarkChange.Added(id)
    RustAudioBookmarkChange.Removed -> AudioBookmarkChange.Removed
    RustAudioBookmarkChange.Edited -> AudioBookmarkChange.Edited
    RustAudioBookmarkChange.Confirm -> AudioBookmarkChange.Confirm
    RustAudioBookmarkChange.Failed -> AudioBookmarkChange.Failed
}

private fun RustAudioFailure.toModel() = when (this) {
    RustAudioFailure.MISSING -> AudioFailure.Missing
    RustAudioFailure.STATE_UNREADABLE -> AudioFailure.StateUnreadable
    RustAudioFailure.ACCESS -> AudioFailure.Access
    RustAudioFailure.CHANGED -> AudioFailure.Changed
    RustAudioFailure.UNAVAILABLE -> AudioFailure.Unavailable
}
