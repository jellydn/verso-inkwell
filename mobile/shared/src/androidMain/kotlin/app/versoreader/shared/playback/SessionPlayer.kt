package app.versoreader.shared.playback

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.ForwardingSimpleBasePlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.common.util.UnstableApi
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.AudioPoint
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/**
 * ExoPlayer as the system's media controls see it. What they ask goes to [commands], so a pause from
 * the lock screen follows the same rules as one in the app. They can't choose what is played, and
 * "next" and "previous" (a headset's double press) skip by the settings' steps: a jump of a whole
 * chapter by accident loses the place.
 */
@OptIn(UnstableApi::class)
internal class SessionPlayer(player: Player, private val commands: () -> AudioPlayer) :
    ForwardingSimpleBasePlayer(player) {
    /** In place of what the file's tags say. */
    var metadata: MediaMetadata = MediaMetadata.EMPTY
        set(value) {
            field = value
            invalidateState()
        }

    override fun getState(): State {
        val state = super.getState().buildUpon()
            .setAvailableCommands(COMMANDS)
            .setPlaylist(player.currentTimeline, Tracks.EMPTY, metadata)
        // As paused, or the notification would go, and with it what went wrong and the way to try again.
        if (player.playerError != null && !player.currentTimeline.isEmpty) {
            state.setPlayerError(null).setPlaybackState(Player.STATE_READY).setIsLoading(false)
        }
        return state.build()
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> = done {
        if (playWhenReady) commands().play() else commands().pause()
    }

    /** The notification was swiped away, or a remote control pressed stop. */
    override fun handleStop(): ListenableFuture<*> = done {
        CoroutineScope(Dispatchers.Main.immediate).launch { commands().close() }
    }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> = done {
        when (seekCommand) {
            Player.COMMAND_SEEK_BACK, Player.COMMAND_SEEK_TO_PREVIOUS -> commands().skipBack()
            Player.COMMAND_SEEK_FORWARD, Player.COMMAND_SEEK_TO_NEXT -> commands().skipForward()
            Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM ->
                if (positionMs != C.TIME_UNSET) commands().seekTo(AudioPoint(player.currentMediaItemIndex, positionMs))
        }
    }

    // A play command does all of this itself.
    override fun handlePrepare(): ListenableFuture<*> = done {}

    override fun handleSetMediaItems(
        mediaItems: List<MediaItem>,
        startIndex: Int,
        startPositionMs: Long,
    ): ListenableFuture<*> = done {}

    private inline fun done(block: () -> Unit): ListenableFuture<*> {
        block()
        return Futures.immediateVoidFuture()
    }

    private companion object {
        val COMMANDS: Player.Commands = Player.Commands.Builder()
            .addAll(
                Player.COMMAND_PLAY_PAUSE,
                Player.COMMAND_STOP,
                Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                Player.COMMAND_SEEK_BACK,
                Player.COMMAND_SEEK_FORWARD,
                Player.COMMAND_SEEK_TO_PREVIOUS,
                Player.COMMAND_SEEK_TO_NEXT,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM,
                Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_METADATA,
                Player.COMMAND_GET_AUDIO_ATTRIBUTES,
            )
            .build()
    }
}
