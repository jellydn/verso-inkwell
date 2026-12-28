package app.versoreader.shared.core

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

private const val POLL_INTERVAL_MS = 50L

/** Thin wrapper over Android's MediaPlayer for host-testable lifecycle control. */
internal interface DemoMediaHandle {
    val currentPosition: Int
    fun seekTo(positionMs: Int)
    fun start()
    fun pause()
    fun release()
}

/** Platform audio focus, noisy-output broadcast, and asset playback host. */
internal interface DemoPlaybackHost {
    fun open(assetPath: String, onCompletion: () -> Unit, onError: () -> Unit): DemoMediaHandle?
    fun requestFocus(onFocusChange: (Int) -> Unit): Boolean
    fun abandonFocus()
    fun registerNoisy(onNoisy: () -> Unit)
    fun unregisterNoisy()
}

internal class AndroidDemoPlaybackHost(context: Context) : DemoPlaybackHost {
    private val appContext = context.applicationContext
    private val audioManager = appContext.getSystemService(AudioManager::class.java)
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()

    private var focusRequest: AudioFocusRequest? = null
    private var noisyReceiver: BroadcastReceiver? = null

    override fun open(assetPath: String, onCompletion: () -> Unit, onError: () -> Unit): DemoMediaHandle? {
        val player = MediaPlayer()
        return try {
            player.setAudioAttributes(attributes)
            appContext.assets.openFd(assetPath).use { afd ->
                player.setDataSource(afd.fileDescriptor, afd.startOffset, afd.length)
            }
            player.setOnCompletionListener { onCompletion() }
            player.setOnErrorListener { _, _, _ ->
                onError()
                true
            }
            player.prepare()
            object : DemoMediaHandle {
                override val currentPosition: Int
                    get() = runCatching { player.currentPosition }.getOrDefault(0)

                override fun seekTo(positionMs: Int) = ignoring { player.seekTo(positionMs) }

                override fun start() = ignoring { player.start() }

                override fun pause() = ignoring { if (player.isPlaying) player.pause() }

                override fun release() {
                    ignoring { player.setOnCompletionListener(null) }
                    ignoring { player.setOnErrorListener(null) }
                    ignoring { player.release() }
                }
            }
        } catch (_: Exception) {
            ignoring { player.release() }
            null
        }
    }

    override fun requestFocus(onFocusChange: (Int) -> Unit): Boolean {
        val manager = audioManager ?: return true
        val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(attributes)
            .setOnAudioFocusChangeListener(onFocusChange)
            .build()
        val result = manager.requestAudioFocus(request)
        if (result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            focusRequest = request
            return true
        }
        return false
    }

    override fun abandonFocus() {
        val request = focusRequest ?: return
        focusRequest = null
        audioManager?.abandonAudioFocusRequest(request)
    }

    override fun registerNoisy(onNoisy: () -> Unit) {
        if (noisyReceiver != null) return
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                if (intent?.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) {
                    onNoisy()
                }
            }
        }
        val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
        ignoring {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                appContext.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                @Suppress("UnspecifiedRegisterReceiverFlag")
                appContext.registerReceiver(receiver, filter)
            }
            noisyReceiver = receiver
        }
    }

    override fun unregisterNoisy() {
        val receiver = noisyReceiver ?: return
        noisyReceiver = null
        ignoring { appContext.unregisterReceiver(receiver) }
    }
}

private inline fun ignoring(block: () -> Unit) {
    try {
        block()
    } catch (_: Exception) {
    }
}

/**
 * Android [DemoAudioPlayer] backed by [MediaPlayer] and [AssetManager.openFd].
 * Plays only when asked, polls position only while playing, and releases native resources
 * on dispose, ON_STOP, step leave, error, or audio focus loss.
 */
class AndroidDemoAudioPlayer internal constructor(
    private val assetPath: String,
    private val host: DemoPlaybackHost,
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
) : DemoAudioPlayer {
    constructor(context: Context, assetPath: String) : this(
        assetPath = assetPath,
        host = AndroidDemoPlaybackHost(context),
    )

    private val _state = MutableStateFlow(DemoAudioState())
    override val state: StateFlow<DemoAudioState> = _state.asStateFlow()

    private var handle: DemoMediaHandle? = null
    private var pollJob: Job? = null

    /**
     * Where playback last started. MediaPlayer seeks to the audio frame before the asked position, and
     * would report the end of the sentence before the tapped one.
     */
    private var startedAtMs = 0

    override fun play() {
        if (_state.value.playing) return
        if (!host.requestFocus(::onFocusChange)) return
        val media = ensureHandle()
        if (media == null) {
            host.abandonFocus()
            return
        }
        host.registerNoisy(::onNoisy)
        val startAt = _state.value.positionMs.coerceAtLeast(0)
        // Also to 0: a paused player still stands where it was paused.
        media.seekTo(startAt)
        startedAtMs = startAt
        media.start()
        _state.value = DemoAudioState(playing = true, positionMs = startAt)
        startPolling()
    }

    override fun pause() {
        stopPolling()
        val media = handle
        val pos = media?.currentPosition?.coerceAtLeast(startedAtMs) ?: _state.value.positionMs
        media?.pause()
        host.unregisterNoisy()
        host.abandonFocus()
        _state.value = DemoAudioState(playing = false, positionMs = pos)
    }

    override fun seekAndPlay(positionMs: Int) {
        val target = positionMs.coerceAtLeast(0)
        if (_state.value.playing) {
            val media = handle
            if (media != null) {
                media.seekTo(target)
                startedAtMs = target
                _state.value = DemoAudioState(playing = true, positionMs = target)
                startPolling()
                return
            }
        }
        _state.value = _state.value.copy(positionMs = target)
        play()
    }

    override fun release() {
        stopPolling()
        val media = handle
        handle = null
        media?.release()
        host.unregisterNoisy()
        host.abandonFocus()
        if (_state.value.playing) {
            _state.value = _state.value.copy(playing = false)
        }
    }

    private fun ensureHandle(): DemoMediaHandle? {
        handle?.let { return it }
        val opened = host.open(
            assetPath = assetPath,
            onCompletion = { scope.launch { onCompleted() } },
            onError = { scope.launch { onPlaybackError() } },
        )
        handle = opened
        return opened
    }

    private fun startPolling() {
        pollJob?.cancel()
        pollJob = scope.launch {
            while (isActive && _state.value.playing) {
                delay(POLL_INTERVAL_MS)
                val media = handle ?: break
                if (!_state.value.playing) break
                val pos = media.currentPosition.coerceAtLeast(startedAtMs)
                if (pos != _state.value.positionMs) {
                    _state.value = _state.value.copy(positionMs = pos)
                }
            }
        }
    }

    private fun stopPolling() {
        pollJob?.cancel()
        pollJob = null
    }

    private fun onCompleted() {
        stopPolling()
        handle?.seekTo(0)
        host.unregisterNoisy()
        host.abandonFocus()
        _state.value = DemoAudioState(playing = false, positionMs = 0)
    }

    private fun onPlaybackError() {
        stopPolling()
        val media = handle
        handle = null
        media?.release()
        host.unregisterNoisy()
        host.abandonFocus()
        _state.value = DemoAudioState(playing = false, positionMs = 0)
    }

    private fun onNoisy() {
        scope.launch {
            if (_state.value.playing) pause()
        }
    }

    private fun onFocusChange(focusChange: Int) {
        scope.launch {
            when (focusChange) {
                AudioManager.AUDIOFOCUS_LOSS,
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK,
                -> release()
            }
        }
    }
}

@Composable
internal actual fun rememberDemoAudioPlayer(assetPath: String): DemoAudioPlayer {
    val context = LocalContext.current
    return remember(context, assetPath) { AndroidDemoAudioPlayer(context, assetPath) }
}
