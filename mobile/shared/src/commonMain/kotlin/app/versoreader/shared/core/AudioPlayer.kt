package app.versoreader.shared.core

import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * Plays one audiobook at a time and keeps its place through its [AudioSession]. The same rules run
 * over every platform's output. For the main thread only; nothing here waits for the disk, the
 * bridge or the output, and commands without an open book do nothing.
 */
interface AudioPlayer {
    /** The book that is open for listening; null when none is. */
    val state: StateFlow<PlaybackState?>

    /**
     * The id of a book each time everything heard of it so far was written: after a pause, a jump,
     * the end, [flush] and the close.
     */
    val saves: SharedFlow<String>

    /**
     * Opens a book and plays it from [at], or from its saved place. The book playing before it is
     * saved and closed first; when it is this one, it goes on from [at] or where it is.
     */
    fun play(bookId: String, at: AudioPoint? = null)

    /**
     * Opens a book at its saved place without playing it. The book open before it is saved and
     * closed first; when it is this one, it stays as it is, playing or not.
     */
    fun open(bookId: String)

    /**
     * Goes on after a pause, a little earlier when it was long; starts over after the end, and tries again
     * after a problem. While another app has the sound for a moment, it asks for it back.
     */
    fun play()

    fun pause()

    /** Jumps within the open book, playing or not. One that failed opens anew there, and plays if it did. */
    fun seekTo(at: AudioPoint)

    /** Jumps by the steps of the settings, also into the track before or after. */
    fun skipBack()
    fun skipForward()

    /** To the start of the chapter, or of the one before it when that start has only just passed. */
    fun previousChapter()
    fun nextChapter()

    /** Gives the open book its own speed; null follows the phone's setting. */
    fun setSpeed(speed: Float?)

    /** How loud to play within the phone's volume, 0 to 1. It stays until it is set again. */
    fun setVolume(volume: Float)

    /**
     * The open book's latest finish, from the moment its last track played out until it was looked
     * at ([dismissFinish]) or listening went on. It waits, so a finish made while the app was away
     * or another screen showed isn't lost.
     */
    val finished: StateFlow<AudioFinish?>

    fun dismissFinish()

    /** Takes [finished] back and forgets it; false when it couldn't be. */
    suspend fun undoFinish(): Boolean

    /** Where the audio is right now; [state] has it only every half second. */
    fun position(): AudioPoint?

    /**
     * Opens the audiobook or readaloud last listened to and plays it, for a play button pressed while nothing is
     * open. False when there is none in progress or it can't be opened.
     */
    suspend fun playLast(): Boolean

    /** The app leaves the screen: writes what was heard, and audio plays on. True once it is written. */
    suspend fun flush(): Boolean

    /** Stops, saves and closes the book; true once everything is written. */
    suspend fun close(): Boolean
}

/** A finish listening made: the book, and what takes it back. */
data class AudioFinish(val bookId: String, val undo: FinishUndo)

enum class PlaybackStatus {
    /** Asked to play, without sound yet: the book opens or its file is being read. */
    Loading,
    Playing,

    /** Another app needs the sound for a moment (a call, a spoken direction). It goes on by itself. */
    Interrupted,
    Paused,

    /** The last track played out. */
    Ended,

    /** [PlaybackState.problem] stopped it. */
    Failed,
}

/** Why a book doesn't play; [messageId] has the text to show. */
enum class PlaybackProblem(val messageId: String) {
    Missing("audio-error-missing"),
    StateUnreadable("audio-error-state-unreadable"),
    Access("audio-error-access"),

    /** Its files aren't the listed ones. The folder is being listed again. */
    Changed("audio-error-changed"),
    Unavailable("audio-error-unavailable"),
    Damaged("audio-error-damaged"),

    /** It has no tracks to play. */
    Unsupported("audio-error-unsupported"),
    Failed("audio-error-failed"),
}

/** The open book and where it is. */
data class PlaybackState(
    val bookId: String,
    val title: String = "",
    val authors: String = "",
    val status: PlaybackStatus = PlaybackStatus.Loading,
    /** Empty until the book is open. A duration the player found out replaces an unknown one. */
    val tracks: List<AudioTrack> = emptyList(),
    val at: AudioPoint = AudioPoint(0, 0),
    val chapters: List<AudioChapter> = emptyList(),
    val speed: Float = 1f,
    /** Silence is jumped over, which [jumps] doesn't count, so the place can run ahead of [speed]. */
    val skipsSilence: Boolean = false,
    /** The speed is this book's own. */
    val ownSpeed: Boolean = false,
    /** The book is loaded, so [AudioPlayer.setSpeed] can give it a speed of its own. */
    val canSetOwnSpeed: Boolean = false,
    val problem: PlaybackProblem? = null,
    /** The place couldn't be written; Verso keeps trying. */
    val saveFailed: Boolean = false,
    /** Counts the jumps since the book opened, to tell one from playing on. */
    val jumps: Int = 0,
) {
    /** It plays or is about to, so the button shows pause. */
    val active: Boolean
        get() = status == PlaybackStatus.Loading || status == PlaybackStatus.Playing || status == PlaybackStatus.Interrupted

    /** Of the current track; 0 when unknown. */
    val trackDurationMs: Long get() = tracks.getOrNull(at.track)?.durationMs ?: 0

    val chapter: ChapterPosition? get() = chapterAt(chapters, tracks, at)

    /** Of the whole book; 0 while any track's is unknown. */
    val durationMs: Long get() = if (tracks.any { it.durationMs <= 0 }) 0 else tracks.sumOf { it.durationMs }

    /** Into the whole book; null while an earlier track's duration is unknown. */
    val positionMs: Long?
        get() {
            val before = tracks.take(at.track)
            return if (before.any { it.durationMs <= 0 }) null else before.sumOf { it.durationMs } + at.positionMs
        }

    /** How long the rest of the book takes at this speed; null while a duration is unknown. */
    val timeLeftMs: Long?
        get() = positionMs?.takeIf { durationMs > 0 }?.let { atSpeed(durationMs - it, speed) }
}

/** The chapter that plays and the time into it. */
data class ChapterPosition(
    val index: Int,
    val chapter: AudioChapter,
    val positionMs: Long,
    /** 0 when unknown. */
    val durationMs: Long,
) {
    /** How long the rest takes at [speed]; null when the duration is unknown. */
    fun timeLeftMs(speed: Float): Long? = if (durationMs > 0) atSpeed(durationMs - positionMs, speed) else null
}

private fun atSpeed(ms: Long, speed: Float): Long = (ms.coerceAtLeast(0) / speed).toLong()

internal fun chapterAt(chapters: List<AudioChapter>, tracks: List<AudioTrack>, at: AudioPoint): ChapterPosition? {
    val index = chapters.indexOfLast { it.track < at.track || (it.track == at.track && it.startMs <= at.positionMs) }
    val chapter = chapters.getOrNull(index)?.takeIf { it.track == at.track } ?: return null
    return ChapterPosition(index, chapter, at.positionMs - chapter.startMs, chapterLength(chapters, tracks, index))
}

/** How long the chapter at [index] is: to the next one, as a chapter read from tags may say otherwise. 0 when unknown. */
internal fun chapterLength(chapters: List<AudioChapter>, tracks: List<AudioTrack>, index: Int): Long {
    val chapter = chapters[index]
    val end = chapters.getOrNull(index + 1)?.takeIf { it.track == chapter.track }?.startMs
        ?: tracks.getOrNull(chapter.track)?.durationMs ?: 0
    return if (end > chapter.startMs) end - chapter.startMs else chapter.durationMs
}
