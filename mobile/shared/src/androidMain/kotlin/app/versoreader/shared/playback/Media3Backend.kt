package app.versoreader.shared.playback

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioManager
import android.media.audiofx.LoudnessEnhancer
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionParameters.AudioOffloadPreferences
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.RenderersFactory
import androidx.media3.exoplayer.audio.AudioRendererEventListener
import androidx.media3.exoplayer.audio.AudioTrackAudioOutputProvider
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink.AudioTrackBufferSizeProvider
import androidx.media3.exoplayer.audio.MediaCodecAudioRenderer
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.exoplayer.trackselection.ExoTrackSelection
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.extractor.flac.FlacExtractor
import androidx.media3.extractor.mp3.Mp3Extractor
import androidx.media3.extractor.mp4.FragmentedMp4Extractor
import androidx.media3.extractor.mp4.Mp4Extractor
import androidx.media3.extractor.ogg.OggExtractor
import androidx.media3.extractor.text.SubtitleParser
import androidx.media3.extractor.ts.AdtsExtractor
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.VersoLog
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * [AudioBackend] over ExoPlayer. ExoPlayer asks for the sound itself (speech, so another app's short
 * sound pauses it instead of playing over it) and stops when headphones are unplugged; this only
 * tells of it. It lives as long as the app, and [VersoAudioService] shows its [SessionPlayer] to the
 * system. The service is bound while a book is loaded, so it stays through a long pause, and Media3
 * makes it a foreground service while it plays.
 *
 * With [Sound.offload] the sound chip decodes a buffer of [OFFLOAD_BYTES] by itself, where the phone can do
 * that for the format and speed. ExoPlayer then sleeps and lets its wake lock go until the buffer needs more
 * ([Listener.onWoke][AudioBackend.Listener.onWoke]); meanwhile it reckons its position from the clock.
 *
 * [player] hears what the media controls ask for.
 */
@OptIn(UnstableApi::class)
class Media3Backend(private val context: Context, private val player: () -> AudioPlayer) : AudioBackend {
    override var listener: AudioBackend.Listener? = null

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var exo: ExoPlayer? = null
    private var session: SessionPlayer? = null
    private var service: VersoAudioService? = null
    private var bound = false
    private var enhancer: LoudnessEnhancer? = null

    /** What [exo] was last told. */
    private var sound: Sound? = null
    private var coverJob: Job? = null
    private var cover: ByteArray? = null
    private var coverSource: ByteArray? = null

    /** What the media controls show; null before the first. */
    internal var shown: NowPlaying? = null
        private set
    var loaded = false
        private set

    override val at: AudioPoint
        get() = exo?.let { AudioPoint(it.currentMediaItemIndex, it.currentPosition.coerceAtLeast(0)) } ?: AudioPoint(0, 0)

    override val durationMs: Long
        get() = exo?.duration?.takeIf { it != C.TIME_UNSET } ?: 0

    override fun load(tracks: List<AudioSource>, start: AudioPoint, sound: Sound) {
        val exo = exo()
        loaded = true
        exo.playWhenReady = false
        val sources = tracks.mapIndexed { index, track ->
            ProgressiveMediaSource.Factory(TrackDataSource.Factory(context, track), EXTRACTORS)
                // The source above knows what to open. The item, which controllers see, doesn't say it.
                .createMediaSource(MediaItem.Builder().setMediaId("$index").setUri("track:$index").build())
        }
        exo.setMediaSources(sources, start.track, start.positionMs)
        setSound(sound)
        exo.prepare()
        hold()
    }

    override fun play() {
        val exo = exo
        val interrupted = exo != null && exo.playWhenReady &&
            exo.playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE
        // Android puts off the sound until a phone call ends. ExoPlayer takes that for a yes, and the
        // book would go on unheard.
        val mode = context.getSystemService(AudioManager::class.java).mode
        if (mode == AudioManager.MODE_RINGTONE || mode == AudioManager.MODE_IN_CALL) {
            // One the call interrupted goes on after it.
            if (!interrupted) listener?.onStopped()
            return
        }
        hold()
        // ExoPlayer waits for the sound to come back, and asks for it only after a pause.
        if (interrupted) exo.pause()
        exo?.play()
    }

    override fun pause() {
        exo?.pause()
    }

    override fun seekTo(at: AudioPoint) {
        exo?.seekTo(at.track, at.positionMs)
    }

    override fun setSound(sound: Sound) {
        val exo = exo ?: return
        // While it sleeps, ExoPlayer applies a change at the place where it fell asleep, maybe a minute
        // back. A jump to where it is now wakes it there.
        if (sound != this.sound && exo.isPlaying && exo.isSleepingForOffload) exo.seekTo(exo.currentPosition)
        this.sound = sound
        // Gone before ExoPlayer asks whether the sound chip can decode: an effect may rule that out.
        if (!sound.boost) dropEnhancer()
        // Before the boost, whose effect works only on sound decoded here.
        exo.trackSelectionParameters = exo.trackSelectionParameters.buildUpon()
            .setAudioOffloadPreferences(offloadPreferences(sound))
            .build()
        exo.setPlaybackSpeed(sound.speed)
        exo.skipSilenceEnabled = sound.skipSilence
        if (sound.boost && enhancer == null) try {
            enhancer = LoudnessEnhancer(exo.audioSessionId).apply {
                setTargetGain(BOOST_MILLIBELS)
                enabled = true
            }
        } catch (e: RuntimeException) {
            // Some phones have no such effect.
            VersoLog.w("Audio", "volume boost failed: $e")
        }
    }

    private fun dropEnhancer() {
        enhancer?.release()
        enhancer = null
    }

    override fun setVolume(volume: Float) {
        exo?.volume = volume
    }

    override fun show(playing: NowPlaying) {
        shown = playing
        if (playing.cover !== coverSource) {
            coverSource = playing.cover
            cover = null
            coverJob?.cancel()
            coverJob = playing.cover?.let { png ->
                scope.launch {
                    cover = withContext(Dispatchers.Default) { smallCover(png) }
                    showMetadata()
                }
            }
        }
        showMetadata()
        service?.onControls(playing.controls)
    }

    private fun showMetadata() {
        val playing = shown ?: return
        session?.metadata = MediaMetadata.Builder()
            .setTitle(playing.title)
            .setArtist(playing.subtitle)
            .setMediaType(MediaMetadata.MEDIA_TYPE_AUDIO_BOOK)
            .setArtworkData(cover, MediaMetadata.PICTURE_TYPE_FRONT_COVER)
            .build()
    }

    override fun unload() {
        loaded = false
        shown = null
        coverJob?.cancel()
        cover = null
        coverSource = null
        exo?.run {
            stop()
            clearMediaItems()
        }
        session?.metadata = MediaMetadata.EMPTY
        if (bound) context.unbindService(connection)
        bound = false
        if (service == null) release() else context.stopService(Intent(context, VersoAudioService::class.java))
    }

    /** The player for the service's media session. */
    internal fun attach(service: VersoAudioService): Player {
        this.service = service
        exo()
        return checkNotNull(session)
    }

    internal fun detach(service: VersoAudioService) {
        if (this.service !== service) return
        this.service = null
        if (!loaded) release()
    }

    private fun release() {
        dropEnhancer()
        exo?.release()
        exo = null
        sound = null
        session = null
    }

    private fun hold() {
        if (bound) return
        bound = context.bindService(Intent(context, VersoAudioService::class.java), connection, Context.BIND_AUTO_CREATE)
        if (!bound) VersoLog.e("Audio", "the playback service can't be bound")
    }

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) = Unit
        override fun onServiceDisconnected(name: ComponentName?) = Unit
    }

    private fun exo(): ExoPlayer = exo ?: ExoPlayer.Builder(context, audioOnly())
        .setLooper(Looper.getMainLooper())
        .setLoadControl(ReadAhead())
        .setAudioAttributes(
            AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_SPEECH).build(),
            /* handleAudioFocus = */ true,
        )
        .setHandleAudioBecomingNoisy(true)
        .setWakeMode(C.WAKE_MODE_LOCAL)
        .build()
        .also {
            // Set once, so the volume boost stays on the sound when tracks change.
            it.audioSessionId = Util.generateAudioSessionId(context)
            it.addListener(events)
            exo = it
            session = SessionPlayer(it, player)
        }

    private val events = object : Player.Listener {
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            listener?.onSound(isPlaying)
        }

        override fun onPlaybackStateChanged(playbackState: Int) {
            if (playbackState == Player.STATE_READY) listener?.onReady()
            // Also said when the last item is taken away.
            if (playbackState == Player.STATE_ENDED && loaded) listener?.onEnd()
        }

        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            if (reason == Player.MEDIA_ITEM_TRANSITION_REASON_AUTO) listener?.onNextTrack()
        }

        override fun onPlaybackSuppressionReasonChanged(playbackSuppressionReason: Int) {
            listener?.onInterrupted(playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE)
        }

        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            if (!playWhenReady && reason != Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST) listener?.onStopped()
        }

        override fun onPlayerError(error: PlaybackException) {
            VersoLog.w("Audio", "track ${at.track} stopped: ${error.errorCodeName}: ${error.cause}")
            exo?.pause()
            listener?.onProblem(error.toProblem())
        }
    }

    /** No other kind of track is read, so a cover or a video in the file costs nothing. */
    private fun audioOnly() = RenderersFactory { handler, _, audio, _, _ ->
        arrayOf(AudioRenderer(handler, audio))
    }

    private inner class AudioRenderer(handler: Handler, events: AudioRendererEventListener) : MediaCodecAudioRenderer(
        context, MediaCodecSelector.DEFAULT, handler, events,
        DefaultAudioSink.Builder(context)
            .setAudioOutputProvider(
                AudioTrackAudioOutputProvider.Builder(context).setAudioTrackBufferSizeProvider(BUFFER_SIZES).build(),
            )
            .build(),
    ) {
        /** ExoPlayer's own listener isn't told of a wake that only fills the buffer again. */
        override fun handleMessage(messageType: Int, message: Any?) {
            if (messageType != Renderer.MSG_SET_WAKEUP_LISTENER) return super.handleMessage(messageType, message)
            val wakeup = message as Renderer.WakeupListener
            super.handleMessage(
                messageType,
                object : Renderer.WakeupListener {
                    override fun onSleep() = wakeup.onSleep()
                    override fun onWakeup() {
                        wakeup.onWakeup()
                        scope.launch { listener?.onWoke() }
                    }
                },
            )
        }
    }

    internal companion object {
        /** About a minute at 64 kbit/s: a place saved only on waking is late by no more than this buffer. */
        private const val OFFLOAD_BYTES = 512 * 1024

        /**
         * Media3's own offload buffer is sized for 50 s at the format's highest bitrate and at 8x speed,
         * 40 MB for AAC: the bitrate of speech would never fill it.
         */
        private val BUFFER_SIZES = AudioTrackBufferSizeProvider { least, encoding, mode, frame, rate, bitrate, speed ->
            if (mode == DefaultAudioSink.OUTPUT_MODE_OFFLOAD) {
                maxOf(least, OFFLOAD_BYTES)
            } else {
                AudioTrackBufferSizeProvider.DEFAULT
                    .getBufferSizeInBytes(least, encoding, mode, frame, rate, bitrate, speed)
            }
        }

        /** Loud enough for quiet recordings; the effect keeps loud ones from distorting. */
        private const val BOOST_MILLIBELS = 900

        /** The kinds of files the core takes for audiobooks. Pictures in the tags stay unread. */
        internal val EXTRACTORS = ExtractorsFactory {
            arrayOf<Extractor>(
                CompactMp4Extractor(),
                Mp4Extractor(SubtitleParser.Factory.UNSUPPORTED, Mp4Extractor.FLAG_DISABLE_ARTWORK_METADATA),
                FragmentedMp4Extractor(SubtitleParser.Factory.UNSUPPORTED),
                FlacExtractor(FlacExtractor.FLAG_DISABLE_ARTWORK_METADATA),
                OggExtractor(),
                Mp3Extractor(
                    Mp3Extractor.FLAG_ENABLE_CONSTANT_BITRATE_SEEKING or Mp3Extractor.FLAG_DISABLE_ARTWORK_METADATA,
                ),
                AdtsExtractor(AdtsExtractor.FLAG_ENABLE_CONSTANT_BITRATE_SEEKING),
            )
        }
    }
}

/** More than [Media3Backend] gives the sound chip, or its buffer never fills and ExoPlayer never sleeps. */
private const val READ_AHEAD_BYTES = 2 * 1024 * 1024
private const val MOST_AHEAD_US = 10 * 60_000_000L

/** Read whatever its size: a lossless file's seconds are large, and pictures may lie between the sound. */
private const val LEAST_AHEAD_US = 20_000_000L

/** Whether to read on with [aheadUs] of sound and [bytes] of the file, pictures included, in memory. */
internal fun readsOn(aheadUs: Long, bytes: Int): Boolean =
    aheadUs < LEAST_AHEAD_US || aheadUs < MOST_AHEAD_US && bytes < READ_AHEAD_BYTES

/**
 * Reads ahead by size, which suits the sleep at any bitrate. ExoPlayer's own rule would take the made-up
 * addresses of the tracks for a network's, and read by time.
 */
@OptIn(UnstableApi::class)
private class ReadAhead : DefaultLoadControl() {
    override fun calculateTargetBufferBytes(
        parameters: LoadControl.Parameters,
        trackSelectionArray: Array<out ExoTrackSelection?>,
    ): Int = READ_AHEAD_BYTES

    override fun shouldContinueLoading(parameters: LoadControl.Parameters): Boolean =
        readsOn(parameters.bufferedDurationUs, getAllocator(parameters.playerId).totalBytesAllocated)
}

/** Without support for the speed it is decoded here, as a sound chip may play the wrong speed. */
@OptIn(UnstableApi::class)
internal fun offloadPreferences(sound: Sound): AudioOffloadPreferences = AudioOffloadPreferences.Builder()
    .setAudioOffloadMode(
        if (sound.offload) AudioOffloadPreferences.AUDIO_OFFLOAD_MODE_ENABLED
        else AudioOffloadPreferences.AUDIO_OFFLOAD_MODE_DISABLED,
    )
    .setIsSpeedChangeSupportRequired(sound.offload && sound.speed != 1f)
    .build()

private fun PlaybackException.toProblem() = when (errorCode) {
    PlaybackException.ERROR_CODE_IO_NO_PERMISSION -> PlaybackProblem.Access
    PlaybackException.ERROR_CODE_IO_FILE_NOT_FOUND -> PlaybackProblem.Missing
    in 2000..2999 -> PlaybackProblem.Unavailable
    in 3000..4999 -> PlaybackProblem.Damaged
    else -> PlaybackProblem.Failed
}

/** The system copies the cover between processes, so it gets a small JPEG. */
internal fun smallCover(png: ByteArray, side: Int = 512): ByteArray? = try {
    BitmapFactory.decodeByteArray(png, 0, png.size)?.let { full ->
        val scale = minOf(1f, side.toFloat() / maxOf(full.width, full.height))
        val width = (full.width * scale).toInt().coerceAtLeast(1)
        val height = (full.height * scale).toInt().coerceAtLeast(1)
        val small = Bitmap.createScaledBitmap(full, width, height, true)
        ByteArrayOutputStream().also { small.compress(Bitmap.CompressFormat.JPEG, 85, it) }.toByteArray()
    }
} catch (e: RuntimeException) {
    VersoLog.w("Audio", "cover for the media controls failed: $e")
    null
}
