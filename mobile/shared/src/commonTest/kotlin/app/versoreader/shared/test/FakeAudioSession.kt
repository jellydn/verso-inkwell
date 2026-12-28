package app.versoreader.shared.test

import app.versoreader.shared.core.AudioBookmark
import app.versoreader.shared.core.AudioBookmarkChange
import app.versoreader.shared.core.AudioChapters
import app.versoreader.shared.core.AudioEvent
import app.versoreader.shared.core.AudioHandoff
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioOpened
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSession
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioSyncOffer
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.FinishUndo
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.receiveAsFlow

/** An in-memory [AudioSession]: open at once, with one track of a minute. */
class FakeAudioSession(
    override val bookId: String,
    private val onEnded: () -> Unit = {},
) : AudioSession {
    override val opened = MutableStateFlow<AudioOpened?>(
        AudioOpened(
            kind = AudioKind.Audiobook,
            tracks = listOf(AudioTrack(AudioSource.File("/books/$bookId.m4b"), durationMs = 60_000)),
            durationMs = 60_000,
        ),
    )
    override val chapters = MutableStateFlow<AudioChapters?>(AudioChapters(emptyList(), complete = true))
    override val finish = MutableStateFlow<FinishUndo?>(null)
    override val syncOffer = MutableStateFlow<AudioSyncOffer?>(null)
    private val eventChannel = Channel<AudioEvent>(Channel.UNLIMITED)
    override val events = eventChannel.receiveAsFlow()

    /** What every flush and the close answer. */
    var saves = true
    val heard = mutableListOf<AudioPoint>()
    val pauses = mutableListOf<AudioPoint>()
    val seeks = mutableListOf<AudioPoint>()
    val speeds = mutableListOf<Float?>()
    var endings = 0
    var flushCalls = 0
    var closed = false
        private set
    val marks = mutableListOf<AudioBookmark>()
    private var markSequence = 0

    /** Runs before a bookmark is added, as something else may happen meanwhile. */
    var beforeAdding: suspend () -> Unit = {}

    fun emit(event: AudioEvent) {
        eventChannel.trySend(event)
    }

    override fun playing(track: Int, positionMs: Long, durationMs: Long) {
        heard += AudioPoint(track, positionMs)
    }

    override suspend fun paused(track: Int, positionMs: Long, durationMs: Long): Boolean {
        pauses += AudioPoint(track, positionMs)
        return saves
    }

    override suspend fun seeked(track: Int, positionMs: Long, durationMs: Long): Boolean {
        seeks += AudioPoint(track, positionMs)
        return saves
    }

    override suspend fun ended(durationMs: Long): Boolean {
        endings++
        if (finish.value == null) finish.value = FinishUndo(bookId, finishedAt = 1)
        return saves
    }

    override suspend fun flush(): Boolean {
        flushCalls++
        return saves
    }

    override fun setSpeed(speed: Float?) {
        speeds += speed
    }

    override suspend fun undoFinish(): Boolean {
        val undone = !closed && finish.value != null
        if (undone) finish.value = null
        return undone
    }

    /** What [handoff] answers, and how it was asked. */
    var handoffOffer: AudioHandoff? = null
    var beforeHandoff: suspend () -> Unit = {}
    val handoffAsks = mutableListOf<Boolean>()

    override suspend fun handoff(switching: Boolean): AudioHandoff? {
        handoffAsks += switching
        beforeHandoff()
        return handoffOffer.takeIf { !closed }
    }

    override suspend fun bookmarks(): List<AudioBookmark>? =
        if (closed) null else marks.sortedWith(compareBy({ it.track }, { it.positionMs }))

    private fun at(track: Int, positionMs: Long) =
        marks.filter { it.track == track && it.positionMs / 1000 == positionMs / 1000 }

    override suspend fun addBookmark(track: Int, positionMs: Long): AudioBookmarkChange {
        beforeAdding()
        if (closed) return AudioBookmarkChange.Failed
        val mark = at(track, positionMs).firstOrNull()
            ?: AudioBookmark("audio-${++markSequence}", track, positionMs).also { marks += it }
        return AudioBookmarkChange.Added(mark.id)
    }

    override suspend fun toggleBookmark(track: Int, positionMs: Long, confirmed: Boolean): AudioBookmarkChange {
        val there = at(track, positionMs)
        if (closed || there.isEmpty()) return addBookmark(track, positionMs)
        if (!confirmed && there.any { it.note != null }) return AudioBookmarkChange.Confirm
        marks -= there.toSet()
        return AudioBookmarkChange.Removed
    }

    override suspend fun removeBookmark(id: String): AudioBookmarkChange {
        if (closed) return AudioBookmarkChange.Failed
        marks.removeAll { it.id == id }
        return AudioBookmarkChange.Removed
    }

    override suspend fun setBookmarkNote(id: String, note: String?): AudioBookmarkChange {
        val index = marks.indexOfFirst { it.id == id }
        if (closed || !saves || index < 0) return AudioBookmarkChange.Failed
        marks[index] = marks[index].copy(id = "audio-${++markSequence}", note = note)
        return AudioBookmarkChange.Edited
    }

    var syncOffersAccepted = 0
    var syncOffersDismissed = 0

    override suspend fun acceptSyncOffer(): AudioPoint? {
        val offer = syncOffer.value.takeIf { !closed } ?: return null
        syncOffer.value = null
        syncOffersAccepted++
        return offer.at
    }

    override suspend fun dismissSyncOffer(): Boolean {
        if (closed || syncOffer.value == null) return false
        syncOffer.value = null
        syncOffersDismissed++
        return true
    }

    override suspend fun close(): Boolean {
        if (!closed) {
            closed = true
            onEnded()
            emit(AudioEvent.Closed(saves))
            eventChannel.close()
        }
        return saves
    }
}
