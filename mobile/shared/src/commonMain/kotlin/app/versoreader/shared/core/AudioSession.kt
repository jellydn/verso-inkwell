package app.versoreader.shared.core

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow

/**
 * One audiobook, or one readaloud, open for listening, over Rust's session. The
 * player says what it played; Rust saves the place, the reading status and the time listened. Calls
 * run on the bridge dispatcher in the order they are made, and save nothing before [opened] is
 * there. Each call that returns an answer is made even if its caller is cancelled. Once [close] has
 * answered, or [AudioEvent.Closed] came, calls do nothing.
 */
interface AudioSession {
    val bookId: String

    /** The tracks and where to start; null until the book is open. */
    val opened: StateFlow<AudioOpened?>

    /** The chapters read so far; null before the first of them. */
    val chapters: StateFlow<AudioChapters?>

    /** The finish this session made, until it is taken back; still there once the book is closed. */
    val finish: StateFlow<FinishUndo?>

    /** Newer remote Storyteller position for this book; null once answered or cleared. */
    val syncOffer: StateFlow<AudioSyncOffer?>

    /** Everything else, kept in order for one collector; ends after [AudioEvent.Closed]. */
    val events: Flow<AudioEvent>

    /**
     * Audio is playing here: when sound starts (not when it is asked for), every few seconds while
     * it goes on, and at once when the next track starts. [durationMs] is the track's as the player
     * knows it, 0 when it doesn't.
     */
    fun playing(track: Int, positionMs: Long, durationMs: Long)

    /** The audio stopped here, whatever for; true once everything heard is written, as for all below. */
    suspend fun paused(track: Int, positionMs: Long, durationMs: Long): Boolean

    /** The player landed here after a jump, playing or not. A book never played stays unstarted. */
    suspend fun seeked(track: Int, positionMs: Long, durationMs: Long): Boolean

    /**
     * The last track played to its end: [finish] follows, unless the book was finished already. A
     * [paused] or [seeked] at that end may come before it.
     */
    suspend fun ended(durationMs: Long): Boolean

    /** The app leaves the screen, or may be stopped soon. Audio may play on. */
    suspend fun flush(): Boolean

    /** Saves this book's own speed; null follows the phone's setting. */
    fun setSpeed(speed: Float?)

    /** As [ReaderSession.undoFinish]; [BookActions.undoFinish] is for a closed book. */
    suspend fun undoFinish(): Boolean

    /**
     * Where the linked ebook is, when that is worth offering; null when it isn't, for a newer
     * request, or once the book is closed. Nothing moves: seek to [AudioHandoff.at] to take it.
     * [switching] is for a listener who comes from the ebook just now, and offers its place also
     * when it is behind; otherwise only one that is further on and newer is. Answers once the
     * chapters are read.
     */
    suspend fun handoff(switching: Boolean): AudioHandoff?

    /** The audio bookmarks in playing order; null when they can't be read. */
    suspend fun bookmarks(): List<AudioBookmark>?

    /** Adds a bookmark, unless one is at that second: the answer has its id either way. */
    suspend fun addBookmark(track: Int, positionMs: Long): AudioBookmarkChange

    /**
     * Adds a bookmark, or removes the ones at that second. One with a note is removed only when
     * [confirmed]; [AudioBookmarkChange.Confirm] asks for that.
     */
    suspend fun toggleBookmark(track: Int, positionMs: Long, confirmed: Boolean = false): AudioBookmarkChange

    /** Removes a bookmark, also one with a note. */
    suspend fun removeBookmark(id: String): AudioBookmarkChange

    /** Sets a bookmark's note; null takes it away. The bookmark gets a new id. */
    suspend fun setBookmarkNote(id: String, note: String?): AudioBookmarkChange

    /** Accepts the active Storyteller sync offer and returns the point to seek to; null if none. */
    suspend fun acceptSyncOffer(): AudioPoint?

    /** Dismisses the active Storyteller sync offer; false if none was shown. */
    suspend fun dismissSyncOffer(): Boolean

    /** Saves and closes the book; true once everything is written. */
    suspend fun close(): Boolean
}

/** A newer remote Storyteller position in this audiobook or readaloud. */
data class AudioSyncOffer(
    val timestampMs: Long,
    val chapter: String = "",
    /** Basis points of the playing time (0..=10000). */
    val progress: Int,
    val at: AudioPoint,
)

/** What a book opens with for listening. */
data class AudioOpened(
    val kind: AudioKind,
    /** In playing order. */
    val tracks: List<AudioTrack>,
    /** Of the whole book; 0 when unknown. */
    val durationMs: Long = 0,
    /** Where to start; null for the beginning. */
    val place: AudioPoint? = null,
    /** The book's own speed; null follows the phone's setting. */
    val speed: Float? = null,
    /** How a readaloud was last used; null for an audiobook, or when it never was listened to. */
    val lastMode: ReadaloudMode? = null,
)

enum class ReadaloudMode { Read, Listen }

/** Where the player finds a track. */
sealed interface AudioSource {
    sealed interface Location : AudioSource

    data class File(val path: String) : Location

    /** A document of a chosen folder, at a content URI. More than one when several folders reach it. */
    data class Document(val uris: List<String>) : Location

    data class Zip(
        val epub: Location,
        val offset: Long,
        val compressedSize: Long,
        val size: Long,
        val deflated: Boolean,
        val crc32: Long,
    ) : AudioSource
}

data class AudioTrack(
    val source: AudioSource,
    /** The folder filename or EPUB entry path. Empty for a single file. */
    val name: String = "",
    /** From the file's tags; may be empty. */
    val title: String = "",
    /** 0 when unknown. */
    val durationMs: Long = 0,
)

/** A place in the audio: an index in [AudioOpened.tracks] and the time into that track. */
data class AudioPoint(val track: Int, val positionMs: Long)

/** The book's chapters, none for a single file without any. */
data class AudioChapters(
    val list: List<AudioChapter>,
    /** False while files are still read; one not read yet counts as one chapter. */
    val complete: Boolean,
)

data class AudioChapter(
    val track: Int,
    val startMs: Long,
    /** 0 when unknown. */
    val durationMs: Long,
    /** Never empty. */
    val title: String,
)

data class AudioBookmark(
    val id: String,
    val track: Int,
    val positionMs: Long,
    /** As it was called when the bookmark was made; empty without chapters. */
    val chapter: String = "",
    val note: String? = null,
    /** Local time, to the minute. */
    val created: String = "",
    /** The sentence a readaloud speaks there; empty without one. */
    val spoken: String = "",
)

/** What became of a bookmark request. */
sealed interface AudioBookmarkChange {
    data class Added(val id: String) : AudioBookmarkChange
    data object Removed : AudioBookmarkChange
    data object Edited : AudioBookmarkChange

    /** One there has a note: ask, then toggle confirmed. */
    data object Confirm : AudioBookmarkChange

    /** It couldn't be saved, or no answer came. */
    data object Failed : AudioBookmarkChange
}

enum class AudioFailure {
    Missing,
    StateUnreadable,

    /** The permission for its chosen folder is gone. */
    Access,

    /** Its files aren't the listed ones; the folder is being listed again. */
    Changed,

    /** Its storage or cloud app didn't answer, or failed. */
    Unavailable,
}

sealed interface AudioEvent {
    /** The book didn't open; [Closed] follows. */
    data class OpenFailed(val reason: AudioFailure, val detail: String) : AudioEvent
    data class SaveFailed(val detail: String) : AudioEvent
    data object SaveRecovered : AudioEvent

    /** Something in Rust died; the session ends. */
    data object WorkerGone : AudioEvent

    /**
     * The last event. Also comes unasked: when the same book opened in the reader, another one for
     * listening, or when the book was deleted ([saved] is false then).
     */
    data class Closed(val saved: Boolean) : AudioEvent
}

/** Whether a book opened for listening. */
sealed interface OpenAudioResult {
    /** The book is opening; one that can't be read says so in [AudioEvent.OpenFailed]. */
    data class Opened(val session: AudioSession) : OpenAudioResult

    /** The library isn't ready yet or the app is closing. */
    data object NotReady : OpenAudioResult
    data object UnknownBook : OpenAudioResult

    /** Also for a book without audio. */
    data class Failed(val detail: String) : OpenAudioResult
}
