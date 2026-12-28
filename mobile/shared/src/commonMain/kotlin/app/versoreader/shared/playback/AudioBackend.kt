package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.PlaybackProblem

/**
 * What a platform does for [SessionAudioPlayer]: it decodes tracks, plays them and shows the system's
 * media controls. It decides nothing. Both sides are used on the main thread only.
 */
interface AudioBackend {
    /** Who hears of changes; the player that loaded last. */
    var listener: Listener?

    /** Where the audio is now, or where a jump goes that is still being read. */
    val at: AudioPoint

    /** Of the track at [at]; 0 when unknown. */
    val durationMs: Long

    /** Replaces what was loaded. Reads only [tracks], and makes no sound before [play]. */
    fun load(tracks: List<AudioSource>, start: AudioPoint, sound: Sound)

    /** While another app has the sound for a moment, this takes it back, but not from a phone call. */
    fun play()
    fun pause()
    fun seekTo(at: AudioPoint)
    fun setSound(sound: Sound)

    /** 0 to 1. */
    fun setVolume(volume: Float)

    /** What the media controls show. */
    fun show(playing: NowPlaying)

    /** Stops, lets the files go and takes the media controls away. */
    fun unload()

    interface Listener {
        /** Sound started or stopped, for whatever reason. */
        fun onSound(on: Boolean)

        /** The track at [at] can play from there: after loading, and after each jump. */
        fun onReady()

        /**
         * The phone slept while the sound went on ([Sound.offload]) and woke for more of it. What
         * waited meanwhile is late, as waiting counts only the time awake.
         */
        fun onWoke()

        /** The next track started by itself. */
        fun onNextTrack()

        /** The last track is at its end, played out or by a jump. */
        fun onEnd()

        /** Another app took the sound for a moment, or gave it back: then it plays on by itself. */
        fun onInterrupted(on: Boolean)

        /** It stopped as [AudioBackend.pause] does: another app plays now, or the headphones are gone. */
        fun onStopped()

        /** It can't go on at [at]. */
        fun onProblem(problem: PlaybackProblem)
    }
}

/** How the audio sounds; changes apply while it plays. */
data class Sound(
    val speed: Float = 1f,
    val skipSilence: Boolean = false,
    val boost: Boolean = false,
    /**
     * The phone's sound chip may decode while the processor sleeps, if it can at this [speed]. Not with
     * [skipSilence] or [boost], which change the decoded sound. A change while it plays may leave a
     * short silence.
     */
    val offload: Boolean = false,
)

/** The media controls' texts, in the app's language, and the cover. */
class NowPlaying(
    val title: String,
    /** The chapter, the authors, or what went wrong. */
    val subtitle: String,
    /** A PNG of any size. */
    val cover: ByteArray?,
    val controls: ControlTexts,
)

data class ControlTexts(
    /** The name of the notifications in the system's settings. */
    val channel: String,
    val play: String,
    val pause: String,
    val skipBack: String,
    val skipForward: String,
    val skipBackSecs: Int,
    val skipForwardSecs: Int,
)
