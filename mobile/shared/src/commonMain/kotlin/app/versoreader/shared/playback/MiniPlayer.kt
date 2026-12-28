package app.versoreader.shared.playback

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.Library
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.covers.BookCover
import app.versoreader.shared.covers.CoverSlot
import app.versoreader.shared.design.IconButton
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.library.playOrPause
import coil3.ImageLoader
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.transformLatest
import kotlinx.coroutines.launch

/** What the Mini-Player writes of the open book; not its place, which changes twice a second. */
internal data class MiniPlayerView(
    val bookId: String,
    /** Empty until the book is open. */
    val title: String,
    /** The chapter that plays, or the authors of a book without chapters. */
    val detail: String,
    val active: Boolean,
    val problem: PlaybackProblem?,
)

/** Null with no book open, which is when nothing shows. A paused, ended or failed book stays. */
internal fun miniPlayerView(state: PlaybackState?): MiniPlayerView? = state?.let {
    MiniPlayerView(
        bookId = it.bookId,
        title = it.title,
        detail = it.chapter?.chapter?.title?.let(::safeDisplayName)?.ifBlank { null } ?: it.authors,
        active = it.active,
        problem = it.problem,
    )
}

/** How much of the book has played, 0 to 1; 0 while its length is unknown. */
internal fun playedFraction(state: PlaybackState?): Float {
    val position = state?.positionMs ?: return 0f
    return if (state.durationMs > 0) (position.toFloat() / state.durationMs).coerceIn(0f, 1f) else 0f
}

/** Its tracks aren't there yet, also when it isn't to play. */
internal val PlaybackState.opening: Boolean get() = tracks.isEmpty() && problem == null

/** Whether to say that the book loads: only once it takes a moment, as most starts and jumps don't. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun Flow<PlaybackState?>.slowLoading(): Flow<Boolean> =
    map { it != null && (it.status == PlaybackStatus.Loading || it.opening) }.distinctUntilChanged().transformLatest { loading ->
        if (loading) delay(LOADING_SHOWN_MS)
        emit(loading)
    }

private const val LOADING_SHOWN_MS = 600L

/** Skip back gives its room to the title where that would be cut to a few letters. */
internal fun miniPlayerSkips(width: Dp, fontScale: Float): Boolean =
    width - Layout.gutter(width) * 2 - CoverSize - Space.m - Layout.touchTarget * 3 >= 100.dp * fontScale

private val CoverSize = 44.dp
private val BarHeight = 3.dp

/**
 * The open audiobook over the tab bar, while there is one. [onOpen] opens the player's screen and [onHeight]
 * hears the room taken, 0 when it goes.
 */
@Composable
internal fun MiniPlayer(
    player: AudioPlayer,
    library: Library,
    skipBackSecs: Int,
    imageLoader: ImageLoader,
    onOpen: () -> Unit,
    onHeight: (Dp) -> Unit,
    modifier: Modifier = Modifier,
) {
    val current by remember(player) { player.state.map(::miniPlayerView).distinctUntilChanged() }
        .collectAsStateWithLifecycle(miniPlayerView(player.state.value))
    val view = current ?: return
    val loading by remember(player) { player.state.slowLoading() }.collectAsStateWithLifecycle(false)
    val book = rememberListedBook(library, view.bookId)
    val title = view.title.ifBlank { safeDisplayName(book?.title.orEmpty()) }
    val scope = rememberCoroutineScope()
    val density = LocalDensity.current
    DisposableEffect(Unit) { onDispose { onHeight(0.dp) } }
    Column(
        modifier.fillMaxWidth().background(MaterialTheme.colorScheme.background)
            .onSizeChanged { onHeight(with(density) { it.height.toDp() }) },
    ) {
        PlayedBar(player)
        BoxWithConstraints(
            Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Horizontal)),
        ) {
            val gutter = Layout.gutter(maxWidth)
            val skips = miniPlayerSkips(maxWidth, density.fontScale)
            Column(Modifier.fillMaxWidth()) {
                Row(
                    // The last icon's edge, not its touch target, lines up with the page.
                    Modifier.fillMaxWidth().padding(start = gutter, end = (gutter - Space.m).coerceAtLeast(0.dp)),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        Modifier.weight(1f)
                            .clickable(role = Role.Button, onClick = onOpen)
                            .padding(vertical = Space.s),
                        horizontalArrangement = Arrangement.spacedBy(Space.m),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        MiniCover(book, title, imageLoader)
                        Column(Modifier.weight(1f)) {
                            Text(
                                text = title,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onBackground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            val detail = if (loading) tr("audio-loading") else view.detail
                            if (detail.isNotBlank()) {
                                Text(
                                    text = detail,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                    if (skips) {
                        IconButton(onClick = player::skipBack, modifier = Modifier.size(Layout.touchTarget)) {
                            Icon(VersoIcons.SkipBack, contentDescription = tr("audio-skip-back", skipBackSecs.toLong()))
                        }
                    }
                    IconButton(
                        onClick = { player.playOrPause(view.bookId) },
                        modifier = Modifier.size(Layout.touchTarget),
                    ) {
                        Icon(
                            if (view.active) VersoIcons.Pause else VersoIcons.Play,
                            contentDescription = tr(if (view.active) "audio-pause" else "audio-play"),
                            tint = MaterialTheme.colorScheme.primary,
                        )
                    }
                    // The player saves and closes in its own scope, which outlives this row.
                    IconButton(
                        onClick = { scope.launch { player.close() } },
                        modifier = Modifier.size(Layout.touchTarget),
                    ) {
                        Icon(
                            VersoIcons.Close,
                            contentDescription = tr("audio-close"),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                view.problem?.let {
                    Text(
                        text = tr(it.messageId),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.padding(horizontal = gutter).padding(bottom = Space.s)
                            .semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            }
        }
    }
}

/** The book as the library or Home lists it: Home knows its own before the library's list is read. */
internal fun Library.listedBook(bookId: String): BookItem? =
    librarySnapshot.value?.books?.firstOrNull { it.id == bookId }
        ?: homeSnapshot.value?.let { listOfNotNull(it.current) + it.others }?.firstOrNull { it.book.id == bookId }?.book

@Composable
internal fun rememberListedBook(library: Library, bookId: String): BookItem? {
    val books by library.librarySnapshot.collectAsState()
    val home by library.homeSnapshot.collectAsState()
    return remember(library, bookId, books, home) { library.listedBook(bookId) }
}

/** Fills from the side reading starts on, as the bar on Home's card does. */
@Composable
private fun PlayedBar(player: AudioPlayer) {
    val state = player.state.collectAsStateWithLifecycle()
    val track = MaterialTheme.colorScheme.outlineVariant
    val fill = MaterialTheme.colorScheme.primary
    Spacer(
        // Read while drawing, so the place moves without composing anything again.
        Modifier.fillMaxWidth().height(BarHeight).background(track).drawBehind {
            val width = size.width * playedFraction(state.value)
            val start = if (layoutDirection == LayoutDirection.Rtl) size.width - width else 0f
            drawRect(fill, Offset(start, 0f), Size(width, size.height))
        },
    )
}

@Composable
private fun MiniCover(book: BookItem?, title: String, imageLoader: ImageLoader) {
    if (book == null) {
        BookCover(null, title, imageLoader, Modifier.size(CoverSize), small = true, elevation = 0.dp)
        return
    }
    CoverSlot(book, Modifier.size(CoverSize), Alignment.Center, square = true) {
        BookCover(book.coverKey, book.title, imageLoader, Modifier.fillMaxSize(), small = true, elevation = 0.dp)
    }
}
