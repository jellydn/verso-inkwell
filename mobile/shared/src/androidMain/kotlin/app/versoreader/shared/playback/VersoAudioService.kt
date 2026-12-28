package app.versoreader.shared.playback

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Binder
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.view.KeyEvent
import androidx.annotation.DrawableRes
import androidx.annotation.OptIn
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.IntentCompat
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.CommandButton
import androidx.media3.session.DefaultMediaNotificationProvider
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSession.ConnectionResult
import androidx.media3.session.MediaSessionService
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.VersoLog
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** What the service needs from the application, which implements this. */
interface AudioPlaybackHost {
    val audioPlayer: AudioPlayer
    val audioBackend: Media3Backend

    @get:DrawableRes
    val notificationIcon: Int

    /** Opens the app from the media controls. */
    val openApp: PendingIntent
}

/**
 * Shows the playing book to the system: the notification, the lock screen, headsets and watches. The
 * player lives in [Media3Backend]; this only lends it a media session and keeps the app running while
 * it plays.
 *
 * The service isn't exported. The system's controls and headsets reach the media session through the
 * platform, not by binding, and only [trusted][MediaSession.ControllerInfo.isTrusted] ones may
 * connect: Android itself, and apps the user lets control media or read notifications.
 *
 * A play button pressed while nothing is open (a headset, after Android ended the app) starts this
 * through [MediaButtonReceiver][androidx.media3.session.MediaButtonReceiver]. It then has a few
 * seconds to show a notification, less than a book may take to open, so it shows a plain one first.
 */
@OptIn(UnstableApi::class)
class VersoAudioService : MediaSessionService() {
    private val host get() = application as AudioPlaybackHost
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var session: MediaSession? = null
    private var controls: ControlTexts? = null

    override fun onCreate() {
        super.onCreate()
        setMediaNotificationProvider(NotificationProvider(this).apply { setSmallIcon(host.notificationIcon) })
        setListener(object : Listener {
            override fun onForegroundServiceStartNotAllowedException() {
                // Without the service Android would silence it.
                VersoLog.w("Audio", "Android didn't let the playback service start")
                host.audioPlayer.pause()
            }
        })
        val session = MediaSession.Builder(this, host.audioBackend.attach(this))
            .setSessionActivity(host.openApp)
            .setCallback(Callback())
            .build()
        this.session = session
        host.audioBackend.shown?.let { onControls(it.controls) }
        addSession(session)
    }

    /** The texts, or the skip steps, may be new. */
    internal fun onControls(controls: ControlTexts) {
        if (controls == this.controls) return
        this.controls = controls
        channel(controls.channel)
        session?.setMediaButtonPreferences(
            listOf(
                CommandButton.Builder(skipBackIcon(controls.skipBackSecs))
                    .setPlayerCommand(Player.COMMAND_SEEK_BACK)
                    .setDisplayName(controls.skipBack)
                    .setSlots(CommandButton.SLOT_BACK)
                    .build(),
                CommandButton.Builder(skipForwardIcon(controls.skipForwardSecs))
                    .setPlayerCommand(Player.COMMAND_SEEK_FORWARD)
                    .setDisplayName(controls.skipForward)
                    .setSlots(CommandButton.SLOT_FORWARD)
                    .build(),
            ),
        )
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? = session

    /** The app itself only keeps the service alive. */
    override fun onBind(intent: Intent?): IBinder? =
        if (intent?.action == null) Binder().also { super.onBind(intent) } else super.onBind(intent)

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (host.audioBackend.loaded) {
            // After a long pause it isn't in the foreground, and Android ends the app when a play button
            // doesn't bring it back there, also when the book can't play.
            val promoted = intent?.asksToPlay() == true && host.audioPlayer.state.value?.active != true && promote()
            super.onStartCommand(intent, flags, startId)
            // Behind the play it posted: without sound, the service leaves the foreground again.
            if (promoted) Handler(mainLooper).post(::triggerNotificationUpdate)
        } else if (!promote()) {
            stopSelf()
        } else if (intent?.action == Intent.ACTION_MEDIA_BUTTON && intent.asksToPlay()) {
            scope.launch { if (!host.audioPlayer.playLast()) leave() }
        } else {
            leave()
        }
        // Started again without a book, it would have nothing to play.
        return START_NOT_STICKY
    }

    private fun Intent.asksToPlay(): Boolean {
        val key = IntentCompat.getParcelableExtra(this, Intent.EXTRA_KEY_EVENT, KeyEvent::class.java)?.keyCode
        return key == KeyEvent.KEYCODE_MEDIA_PLAY || key == KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE ||
            key == KeyEvent.KEYCODE_HEADSETHOOK
    }

    /** Media3 replaces this notification with its own once the book is loaded. One that already shows is kept. */
    private fun promote(): Boolean {
        // The app's language isn't read yet. The channel gets its name with the book.
        if (manager().getNotificationChannel(CHANNEL) == null) {
            channel(applicationInfo.loadLabel(packageManager).toString())
        }
        val shown = manager().activeNotifications.firstOrNull { it.id == NOTIFICATION }?.notification
        val notification: Notification = shown ?: NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(host.notificationIcon)
            .setContentIntent(host.openApp)
            .setSilent(true)
            .build()
        val type = if (Build.VERSION.SDK_INT >= 29) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0
        return try {
            ServiceCompat.startForeground(this, NOTIFICATION, notification, type)
            true
        } catch (e: IllegalStateException) {
            VersoLog.w("Audio", "Android didn't let the playback service start: $e")
            false
        }
    }

    private fun leave() {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    /** Playing goes on without the app's window. A paused book closes, and its place is saved. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        if (host.audioPlayer.state.value?.active != true) scope.launch { host.audioPlayer.close() }
    }

    override fun onDestroy() {
        scope.cancel()
        session?.release()
        session = null
        host.audioBackend.detach(this)
        manager().cancel(NOTIFICATION)
        super.onDestroy()
    }

    private fun manager() = getSystemService(NotificationManager::class.java)

    /** Making it again only renames it. */
    private fun channel(name: String) =
        manager().createNotificationChannel(NotificationChannel(CHANNEL, name, NotificationManager.IMPORTANCE_LOW))

    private inner class Callback : MediaSession.Callback {
        override fun onConnectAsync(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
        ): ListenableFuture<ConnectionResult> {
            // Before Android 9 the platform doesn't say who it is, but lets only such apps have the session.
            val unnamed = Build.VERSION.SDK_INT < 28 &&
                controller.packageName == MediaSession.ControllerInfo.LEGACY_CONTROLLER_PACKAGE_NAME
            val result = when {
                session.isMediaNotificationController(controller) || controller.isTrusted ->
                    ConnectionResult.AcceptedResultBuilder(session, controller).build()
                unnamed -> ConnectionResult.AcceptedResultBuilder(session, controller)
                    .setAvailablePlayerCommands(ConnectionResult.DEFAULT_PLAYER_COMMANDS)
                    .build()
                else -> ConnectionResult.reject()
            }
            return Futures.immediateFuture(result)
        }
    }

    /** Media3's notification, with the play button named in the app's language. */
    private inner class NotificationProvider(context: Context) : DefaultMediaNotificationProvider(
        context, { NOTIFICATION }, CHANNEL, DEFAULT_CHANNEL_NAME_RESOURCE_ID,
    ) {
        override fun getMediaButtons(
            session: MediaSession,
            playerCommands: Player.Commands,
            mediaButtonPreferences: ImmutableList<CommandButton>,
            showPauseButton: Boolean,
        ): ImmutableList<CommandButton> {
            val buttons = super.getMediaButtons(session, playerCommands, mediaButtonPreferences, showPauseButton)
            val texts = controls ?: return buttons
            return ImmutableList.copyOf(
                buttons.map {
                    if (it.playerCommand != Player.COMMAND_PLAY_PAUSE) return@map it
                    CommandButton.Builder(if (showPauseButton) CommandButton.ICON_PAUSE else CommandButton.ICON_PLAY)
                        .setPlayerCommand(Player.COMMAND_PLAY_PAUSE)
                        .setDisplayName(if (showPauseButton) texts.pause else texts.play)
                        .build()
                },
            )
        }
    }

    companion object {
        const val NOTIFICATION = 1001
        const val CHANNEL = "audio"
    }
}

@OptIn(UnstableApi::class)
private fun skipBackIcon(seconds: Int) = when (seconds) {
    5 -> CommandButton.ICON_SKIP_BACK_5
    10 -> CommandButton.ICON_SKIP_BACK_10
    15 -> CommandButton.ICON_SKIP_BACK_15
    30 -> CommandButton.ICON_SKIP_BACK_30
    else -> CommandButton.ICON_SKIP_BACK
}

@OptIn(UnstableApi::class)
private fun skipForwardIcon(seconds: Int) = when (seconds) {
    5 -> CommandButton.ICON_SKIP_FORWARD_5
    10 -> CommandButton.ICON_SKIP_FORWARD_10
    15 -> CommandButton.ICON_SKIP_FORWARD_15
    30 -> CommandButton.ICON_SKIP_FORWARD_30
    else -> CommandButton.ICON_SKIP_FORWARD
}
