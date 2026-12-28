package app.versoreader.shared.library

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.BookStatus
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.design.VersoButton
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.i18n.tr
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

/** Whether a book has playable audio. */
internal fun canListen(kind: AudioKind?): Boolean = kind != null

/** What the button that starts listening says, as "Start reading" and "Resume" do for reading. */
internal fun listenLabelId(status: BookStatus, progress: Int): String = when {
    status == BookStatus.Finished -> "book-listen-again"
    progress > 0 -> "book-continue-listening"
    else -> "book-listen"
}

/** What the player is doing with one book. */
internal data class ListenState(val active: Boolean = false, val problem: PlaybackProblem? = null)

internal fun listenState(state: PlaybackState?, bookId: String): ListenState =
    state?.takeIf { it.bookId == bookId }?.let { ListenState(it.active, it.problem) } ?: ListenState()

/** Plays the book from where it stands, or pauses it while it plays or is about to. */
internal fun AudioPlayer.playOrPause(bookId: String) {
    if (listenState(state.value, bookId).active) pause() else play(bookId)
}

/** The player's state changes twice a second; this only with what is drawn of one book. */
@Composable
internal fun rememberListenState(player: AudioPlayer, bookId: String): State<ListenState> =
    remember(player, bookId) {
        player.state.map { listenState(it, bookId) }.distinctUntilChanged()
    }.collectAsState(listenState(player.state.value, bookId))

/** Plays the book through [onPlay], or pauses it while it plays, with why it can't under the button. */
@Composable
internal fun ListenButton(
    bookId: String,
    status: BookStatus,
    progress: Int,
    player: AudioPlayer,
    onPlay: () -> Unit,
    secondary: Boolean = false,
) {
    val state by rememberListenState(player, bookId)
    VersoButton(
        label = tr(if (state.active) "audio-pause" else listenLabelId(status, progress)),
        icon = if (state.active) VersoIcons.Pause else VersoIcons.Play,
        secondary = secondary,
        onClick = { if (state.active) player.pause() else onPlay() },
    )
    state.problem?.let {
        Text(
            text = tr(it.messageId),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.error,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
}
