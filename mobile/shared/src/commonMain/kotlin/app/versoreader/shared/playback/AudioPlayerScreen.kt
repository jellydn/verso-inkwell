package app.versoreader.shared.playback

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout as MeasureLayout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.Library
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PhoneSettings
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.SleepTimer
import app.versoreader.shared.core.SleepTimerState
import app.versoreader.shared.core.Strings
import app.versoreader.shared.core.SyncOfferForm
import app.versoreader.shared.covers.PlayerCover
import app.versoreader.shared.covers.coverAspect
import app.versoreader.shared.design.DropdownMenuItem
import app.versoreader.shared.design.IconButton
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.design.VersoNoticeHost
import app.versoreader.shared.design.accentFill
import app.versoreader.shared.design.excludeSystemGestures
import app.versoreader.shared.design.onAccentFill
import app.versoreader.shared.design.showUndo
import app.versoreader.shared.i18n.LocalStrings
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.library.clock
import app.versoreader.shared.library.narratedBy
import app.versoreader.shared.library.timeLeft
import app.versoreader.shared.reader.OfferSource
import app.versoreader.shared.reader.PlaceOffer
import app.versoreader.shared.reader.ReaderReturnPill
import app.versoreader.shared.reader.SyncCardCopy
import app.versoreader.shared.reader.SyncOfferHost
import app.versoreader.shared.reader.handoffCopy
import app.versoreader.shared.reader.syncDeviceName
import app.versoreader.shared.reader.syncOfferAgo
import coil3.ImageLoader
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.distinctUntilChangedBy
import kotlinx.coroutines.flow.map
import kotlin.math.roundToInt
import kotlin.math.roundToLong

/** What the player writes of the open book; not its place, which changes twice a second. */
internal data class PlayerView(
    val bookId: String,
    /** Empty until the book is open. */
    val title: String,
    val authors: String,
    /** The chapter that plays; null in a book without chapters. */
    val chapter: String?,
    val chapterIndex: Int?,
    val active: Boolean,
    /** Its tracks are there, so there is somewhere to jump. */
    val ready: Boolean,
    val speed: Float,
    val problem: PlaybackProblem?,
    val saveFailed: Boolean,
)

internal fun playerView(state: PlaybackState): PlayerView {
    val chapter = state.chapter
    return PlayerView(
        bookId = state.bookId,
        title = state.title,
        authors = state.authors,
        chapter = chapter?.chapter?.title?.let(::safeDisplayName)?.ifBlank { null },
        chapterIndex = chapter?.index,
        active = state.active,
        ready = state.tracks.isNotEmpty(),
        speed = state.speed,
        problem = state.problem,
        saveFailed = state.saveFailed,
    )
}

/** The part of the audio the scrubber covers: the chapter, or the track where there are none. */
internal data class ScrubSpan(val track: Int, val startMs: Long, val positionMs: Long, /** 0 when unknown. */ val durationMs: Long) {
    val fraction: Float get() = if (durationMs > 0) (positionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f

    /** The place [fraction] of the way in. Its very end would already be the next chapter, or end the book. */
    fun at(fraction: Float): AudioPoint {
        val into = (durationMs * fraction.toDouble()).roundToLong()
        return AudioPoint(track, startMs + into.coerceIn(0, (durationMs - END_MS).coerceAtLeast(0)))
    }

    private companion object {
        const val END_MS = 1_000L
    }
}

internal fun scrubSpan(state: PlaybackState): ScrubSpan {
    val track = state.at.track
    state.chapter?.let { return ScrubSpan(track, it.chapter.startMs, it.positionMs, it.durationMs) }
    val end = state.chapters.firstOrNull { it.track == track && it.startMs > state.at.positionMs }?.startMs
        ?: state.trackDurationMs
    return ScrubSpan(track, 0, state.at.positionMs, end)
}

/** "1×", "1.25×" without the sign. */
internal fun speedText(speed: Float): String {
    val hundredths = (speed * 100).roundToInt()
    val rest = (hundredths % 100).toString().padStart(2, '0').trimEnd('0')
    return if (rest.isEmpty()) "${hundredths / 100}" else "${hundredths / 100}.$rest"
}

/** The linked ebook's place in the overlay's words: a time, as its page says nothing here. */
internal fun playerOffer(strings: Strings, handoff: PlayerHandoff) = PlaceOffer(
    source = OfferSource.Companion,
    id = handoff,
    copy = handoffCopy(
        strings,
        SyncOfferForm.Card,
        from = strings.t("handoff-ebook"),
        place = clock(handoff.place.chapterMs),
        matched = handoff.matched,
        chapter = handoff.place.chapterTitle,
    ),
)

/** A remote Storyteller listening position in the overlay's words. */
internal fun playerSyncOffer(strings: Strings, sync: PlayerSyncOffer): PlaceOffer {
    val device = syncDeviceName("Storyteller")
    val place = clock(sync.place.chapterMs)
    val chapter = sync.place.chapterTitle
        .ifBlank { safeDisplayName(sync.offer.chapter.trim()) }
        .takeIf { it.isNotBlank() }
        ?.let(::isolateBidi)
    val ago = syncOfferAgo(strings, sync.offer.timestampMs / 1000L)
    val details = listOfNotNull(place, chapter, ago).joinToString(" · ").ifEmpty { null }
    val title = listOfNotNull(device, details).joinToString(" · ").ifEmpty { strings.t("sync-offer-newer") }
    return PlaceOffer(
        source = OfferSource.Device,
        id = listOf(sync.offer.timestampMs, sync.offer.at, sync.offer.progress, sync.offer.chapter),
        copy = SyncCardCopy(
            device = device,
            details = details,
            here = null,
            title = title,
            announcement = title,
        ),
    )
}

/** What the player asks of the app. */
class AudioPlayerActions(
    val onCollapse: () -> Unit,
    val onDetails: () -> Unit,
    /** Leaves the audiobook for its ebook. */
    val onSwitch: () -> Unit,
    /** Shows a readaloud's pages, at the sentence that plays. */
    val onRead: () -> Unit,
    val onCoverColors: (Boolean) -> Unit,
    val onPlayOrPause: () -> Unit,
    val onJump: (AudioPoint) -> Unit,
    val onSkipBack: () -> Unit,
    val onSkipForward: () -> Unit,
    val onPreviousChapter: () -> Unit,
    val onNextChapter: () -> Unit,
    val onReturn: () -> Unit,
    val onDismissReturn: () -> Unit,
    /** Goes to the linked ebook's place, or stays at this one. */
    val onHandoffGo: () -> Unit,
    val onHandoffStay: () -> Unit,
    /** Goes to a remote Storyteller position, or stays at this one. */
    val onSyncGo: () -> Unit = {},
    val onSyncStay: () -> Unit = {},
    val onBookmark: () -> Unit,
    val onUndoBookmark: (String) -> Unit,
    val onNoticeShown: (Long) -> Unit,
    val onSheet: (PlayerSheet) -> Unit,
    val onAudioSettings: () -> Unit,
    val sheets: PlayerSheetActions,
)

/** The settings the player and its sheets show. */
internal data class PlayerOptions(
    val skipBackSecs: Int,
    val skipForwardSecs: Int,
    val coverColors: Boolean,
    val playbackSpeed: Float = 1f,
    val skipSilence: Boolean = false,
    val volumeBoost: Boolean = false,
    val shakeExtend: Boolean = false,
)

/** What the phone's settings say of them; the defaults until those are read. */
internal fun playerOptions(settings: PhoneSettings?) = PlayerOptions(
    skipBackSecs = settings?.skipBackSecs ?: 10,
    skipForwardSecs = settings?.skipForwardSecs ?: 10,
    coverColors = settings?.playerCoverColor == true,
    playbackSpeed = settings?.playbackSpeed ?: 1f,
    skipSilence = settings?.skipSilence == true,
    volumeBoost = settings?.volumeBoost == true,
    shakeExtend = settings?.sleepShakeExtend == true,
)

/** The open audiobook, whole screen. */
@Composable
internal fun AudioPlayerScreen(
    player: AudioPlayer,
    state: AudioPlayerUiState,
    library: Library,
    options: PlayerOptions,
    imageLoader: ImageLoader,
    timer: SleepTimer,
    actions: AudioPlayerActions,
) {
    val current by remember(player) { player.state.map { it?.let(::playerView) }.distinctUntilChanged() }
        .collectAsStateWithLifecycle(player.state.value?.let(::playerView))
    val view = current ?: return
    val book = rememberListedBook(library, view.bookId)
    val appScheme = MaterialTheme.colorScheme
    val coverColors = book?.audio?.colors
    val scheme = remember(appScheme, coverColors, options.coverColors) {
        if (options.coverColors) coverScheme(appScheme, coverColors) else appScheme
    }
    MaterialTheme(colorScheme = scheme, typography = MaterialTheme.typography, shapes = MaterialTheme.shapes) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            PlayerPage(player, view, book, state, options, imageLoader, timer, actions)
            PlayerSheetHost(
                player, state, options, timer, actions.sheets,
                notice = state.notice?.let { notice -> { PlayerNotices(notice, actions, Modifier.fillMaxWidth()) } },
            )
        }
    }
}

@Composable
private fun PlayerPage(
    player: AudioPlayer,
    view: PlayerView,
    book: BookItem?,
    state: AudioPlayerUiState,
    options: PlayerOptions,
    imageLoader: ImageLoader,
    timer: SleepTimer,
    actions: AudioPlayerActions,
) {
    val title = view.title.ifBlank { safeDisplayName(book?.title.orEmpty()) }
    val cover: @Composable () -> Unit = { CoverPane(view, book, title, state, imageLoader, actions) }
    val place: @Composable () -> Unit = { PlayerPlace(player, view, book, title, actions) }
    // Never scrolled away: a short window or large text leaves less of the rest.
    val controls: @Composable () -> Unit = {
        Column(Modifier.widthIn(max = MAX_CONTROLS_WIDTH)) {
            PlayerTransport(view, options, actions)
            PlayerTools(view.speed, timer, actions.onSheet)
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
        val gutter = Layout.gutter(maxWidth)
        val sideBySide = maxWidth > maxHeight && maxWidth >= SIDE_BY_SIDE_WIDTH
        Column(Modifier.fillMaxSize()) {
            PlayerTopBar(
                // The heading under the cover says it in a book without chapters.
                title = title.takeIf { view.chapter != null }.orEmpty(),
                canBookmark = view.ready && view.problem == null,
                hasEbook = state.ebook != null,
                hasText = book?.audio?.kind == AudioKind.Readaloud,
                coverColors = options.coverColors,
                hasCoverColors = book?.audio?.colors != null,
                gutter = gutter,
                actions = actions,
            )
            if (sideBySide) {
                Row(
                    Modifier.weight(1f).fillMaxWidth().padding(horizontal = gutter),
                    horizontalArrangement = Arrangement.spacedBy(Space.xl),
                ) {
                    Box(Modifier.weight(0.75f).fillMaxHeight()) {
                        cover()
                        PlayerOverlay(state, actions, Modifier.align(Alignment.TopCenter))
                    }
                    Column(Modifier.weight(1f).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
                        Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                            Box(Modifier.verticalScroll(rememberScrollState())) { place() }
                        }
                        controls()
                    }
                }
            } else {
                Box(Modifier.weight(1f).fillMaxWidth().padding(horizontal = gutter)) {
                    CoverOverPlace(cover, place, Modifier.fillMaxSize())
                    PlayerOverlay(state, actions, Modifier.align(Alignment.TopCenter))
                }
                Box(Modifier.align(Alignment.CenterHorizontally).padding(horizontal = gutter)) { controls() }
            }
        }
    }
}

/** The ebook's place and the notices, at the top of the cover: a card may be higher than a small cover. */
@Composable
private fun PlayerOverlay(state: AudioPlayerUiState, actions: AudioPlayerActions, modifier: Modifier) {
    val strings = LocalStrings.current
    val hasSync = state.syncOffer != null
    Column(modifier.padding(vertical = Space.s), horizontalAlignment = Alignment.CenterHorizontally) {
        SyncOfferHost(
            offer = state.syncOffer?.let { playerSyncOffer(strings, it) }
                ?: state.handoff?.let { playerOffer(strings, it) },
            onAccept = if (hasSync) actions.onSyncGo else actions.onHandoffGo,
            onStay = if (hasSync) actions.onSyncStay else actions.onHandoffStay,
        )
        // An open sheet shows it instead.
        PlayerNotices(state.notice.takeIf { state.sheet == null }, actions, Modifier)
    }
}

private val SIDE_BY_SIDE_WIDTH = 540.dp
private val MIN_COVER_ROOM = 72.dp
private val MAX_COVER = 440.dp
private val MAX_CONTROLS_WIDTH = 560.dp

/** The cover takes what the text and the scrubber leave; where that is too little, all of it scrolls. */
@Composable
private fun CoverOverPlace(cover: @Composable () -> Unit, place: @Composable () -> Unit, modifier: Modifier) {
    BoxWithConstraints(modifier) {
        val room = constraints.maxHeight
        MeasureLayout(
            contents = listOf(cover, place),
            modifier = Modifier.verticalScroll(rememberScrollState()),
        ) { (coverPart, placePart), limits ->
            val width = limits.maxWidth
            val panel = placePart.first().measure(Constraints.fixedWidth(width))
            val coverHeight = maxOf(MIN_COVER_ROOM.roundToPx(), room - panel.height)
            val art = coverPart.first().measure(Constraints.fixed(width, coverHeight))
            layout(width, coverHeight + panel.height) {
                art.place(0, 0)
                panel.place(0, coverHeight)
            }
        }
    }
}

@Composable
private fun PlayerTopBar(
    title: String,
    canBookmark: Boolean,
    hasEbook: Boolean,
    /** The book has its own pages. */
    hasText: Boolean,
    coverColors: Boolean,
    hasCoverColors: Boolean,
    gutter: Dp,
    actions: AudioPlayerActions,
) {
    var menu by remember { mutableStateOf(false) }
    Row(
        // The icons' edges, not their touch targets, line up with the page.
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = (gutter - Space.m).coerceAtLeast(0.dp)),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = actions.onCollapse, modifier = Modifier.size(Layout.touchTarget)) {
            Icon(VersoIcons.ChevronDown, contentDescription = tr("player-collapse"))
        }
        Text(
            text = title,
            modifier = Modifier.weight(1f).padding(horizontal = Space.xs),
            style = MaterialTheme.typography.titleSmall,
            textAlign = TextAlign.Center,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (hasText) {
            IconButton(onClick = actions.onRead, modifier = Modifier.size(Layout.touchTarget)) {
                Icon(VersoIcons.BookOpen, contentDescription = tr("player-read-along"))
            }
        }
        IconButton(onClick = actions.onBookmark, enabled = canBookmark, modifier = Modifier.size(Layout.touchTarget)) {
            Icon(VersoIcons.BookmarkAdd, contentDescription = tr("reader-bookmark-add"))
        }
        Box {
            IconButton(onClick = { menu = true }, modifier = Modifier.size(Layout.touchTarget)) {
                Icon(VersoIcons.More, contentDescription = tr("player-more"))
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text(tr("book-action-details")) },
                    onClick = {
                        menu = false
                        actions.onDetails()
                    },
                )
                if (hasEbook) {
                    DropdownMenuItem(
                        text = { Text(tr("player-switch-ebook")) },
                        onClick = {
                            menu = false
                            actions.onSwitch()
                        },
                    )
                }
                DropdownMenuItem(
                    text = { Text(tr("player-cover-colors")) },
                    onClick = {
                        menu = false
                        actions.onCoverColors(!coverColors)
                    },
                    // Off limits only where turning it on would change nothing.
                    enabled = hasCoverColors || coverColors,
                    trailingIcon = { if (coverColors) Icon(VersoIcons.Check, contentDescription = null) },
                    modifier = Modifier.semantics {
                        role = Role.Checkbox
                        toggleableState = ToggleableState(coverColors)
                    },
                )
                DropdownMenuItem(
                    text = { Text(tr("player-audio-settings")) },
                    onClick = {
                        menu = false
                        actions.onAudioSettings()
                    },
                )
            }
        }
    }
}

/** The cover, with the way back from a jump over it, where it hides no control. */
@Composable
private fun CoverPane(
    view: PlayerView,
    book: BookItem?,
    title: String,
    state: AudioPlayerUiState,
    imageLoader: ImageLoader,
    actions: AudioPlayerActions,
) {
    BoxWithConstraints(Modifier.fillMaxSize().padding(vertical = Space.s), contentAlignment = Alignment.Center) {
        val aspect = book?.coverAspect ?: 1f
        val coverHeight = minOf(maxHeight, maxWidth / aspect, MAX_COVER)
        // As high as the cover but as wide as the page, so what floats keeps its room over a small cover.
        Box(Modifier.fillMaxWidth().height(coverHeight), contentAlignment = Alignment.Center) {
            PlayerCover(
                view.bookId, book?.coverKey, title, imageLoader,
                Modifier.fillMaxHeight().aspectRatio(aspect, matchHeightConstraintsFirst = true),
            )
            state.returnTo?.let { place ->
                val time = clock(place.chapterMs)
                ReaderReturnPill(
                    label = if (place.chapterIndex == view.chapterIndex || place.chapterTitle.isBlank()) {
                        tr("player-return", mapOf("time" to time))
                    } else {
                        tr("player-return-chapter", mapOf("time" to time, "chapter" to isolateBidi(place.chapterTitle)))
                    },
                    onReturn = actions.onReturn,
                    onClose = actions.onDismissReturn,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(horizontal = Space.m, vertical = Space.s),
                    closeLabel = tr("player-return-close"),
                )
            }
        }
    }
}

@Composable
private fun PlayerNotices(notice: PlayerNotice?, actions: AudioPlayerActions, modifier: Modifier) {
    val host = remember { SnackbarHostState() }
    val strings = LocalStrings.current
    LaunchedEffect(notice?.id) {
        if (notice == null) return@LaunchedEffect
        val message = strings.t(notice.messageId)
        if (notice.bookmark == null) {
            host.showSnackbar(message, duration = SnackbarDuration.Short)
        } else if (host.showUndo(message, strings.t("common-undo"))) {
            actions.onUndoBookmark(notice.bookmark)
        }
        actions.onNoticeShown(notice.id)
    }
    VersoNoticeHost(host, modifier)
}

/** What plays, and where in it. */
@Composable
private fun PlayerPlace(
    player: AudioPlayer,
    view: PlayerView,
    book: BookItem?,
    title: String,
    actions: AudioPlayerActions,
) {
    val loading by remember(player) { player.state.slowLoading() }.collectAsStateWithLifecycle(false)
    val strings = LocalStrings.current
    Column(
        Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        PlayerHeading(view.chapter ?: title, chapters = view.chapter != null) { actions.onSheet(PlayerSheet.Chapters) }
        val authors = view.authors.ifBlank { safeDisplayName(book?.authors.orEmpty()) }
        val people = listOfNotNull(authors.ifBlank { null }?.let(::isolateBidi), strings.narratedBy(book?.audio))
        if (people.isNotEmpty()) {
            Text(
                text = people.joinToString(" · "),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        val problem = view.problem?.messageId ?: "reader-error-save-failed".takeIf { view.saveFailed }
        if (problem != null) {
            Text(
                text = tr(problem),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.error,
                textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = Space.s).semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        Column(Modifier.widthIn(max = MAX_CONTROLS_WIDTH)) {
            PlayerProgress(player, loading, actions.onJump)
        }
    }
}

/** The chapter's title, which opens the list of chapters, or the book's own where there are none. */
@Composable
private fun PlayerHeading(text: String, chapters: Boolean, onClick: () -> Unit) {
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    Row(
        Modifier.heightIn(min = Layout.touchTarget)
            .then(if (chapters) Modifier.clickable(onClickLabel = tr("player-chapters"), role = Role.Button, onClick = onClick) else Modifier)
            .padding(horizontal = Space.s),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = text,
            modifier = Modifier.weight(1f, fill = false).semantics { heading() },
            style = MaterialTheme.typography.titleLarge,
            textAlign = TextAlign.Center,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (chapters) {
            Icon(
                VersoIcons.ChevronRight,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = Space.xs).size(18.dp).graphicsLayer { scaleX = if (rtl) -1f else 1f },
            )
        }
    }
}

/** Passes on a change of the place only when a time shown changes with it, and every other change at once. */
internal fun Flow<PlaybackState?>.wholeSeconds(): Flow<PlaybackState?> = distinctUntilChangedBy { state ->
    state?.let {
        val span = scrubSpan(it)
        it.copy(at = AudioPoint(it.at.track, 0)) to span.copy(positionMs = span.positionMs / 1_000)
    }
}

/** The scrubber with its times, and how far the whole book is. A drag moves it at once. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PlayerProgress(player: AudioPlayer, loading: Boolean, onJump: (AudioPoint) -> Unit) {
    val current by remember(player) { player.state.wholeSeconds() }.collectAsStateWithLifecycle(player.state.value)
    val state = current ?: return
    // Held from the touch on, so a chapter that ends under the finger doesn't move the jump.
    var dragged by remember(state.bookId) { mutableStateOf<Pair<ScrubSpan, Float>?>(null) }
    val span = dragged?.first ?: scrubSpan(state)
    val fraction = dragged?.second ?: span.fraction
    val shownMs = if (dragged != null) span.at(fraction).positionMs - span.startMs else span.positionMs
    val label = tr("player-position")
    // Screen readers tell every change of the control they are on, so while it plays only each minute.
    val spokenMs = if (state.status == PlaybackStatus.Playing && dragged == null) shownMs / 60_000 * 60_000 else shownMs
    val spoken = tr("player-position-value", mapOf("time" to clock(spokenMs), "total" to clock(span.durationMs)))
    val accent = MaterialTheme.colorScheme.primary
    val rest = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.16f)
    // Tape runs from left to right in every language, as Material asks of media controls.
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
        Slider(
            value = fraction,
            onValueChange = { dragged = span to it },
            onValueChangeFinished = {
                dragged?.let { (part, to) -> onJump(part.at(to)) }
                dragged = null
            },
            enabled = span.durationMs > 0,
            thumb = { Box(Modifier.size(16.dp).background(accent, CircleShape)) },
            track = { slider ->
                Canvas(Modifier.fillMaxWidth().height(6.dp)) {
                    val corners = CornerRadius(size.height / 2)
                    drawRoundRect(rest, cornerRadius = corners)
                    drawRoundRect(accent, size = Size(size.width * slider.value, size.height), cornerRadius = corners)
                }
            },
            modifier = Modifier.fillMaxWidth().height(Layout.touchTarget).excludeSystemGestures().semantics {
                contentDescription = label
                if (span.durationMs > 0) stateDescription = spoken
            },
        )
    }
    val strings = LocalStrings.current
    val left = state.timeLeftMs
    val total = when {
        loading -> strings.t("audio-loading")
        left == null -> ""
        else -> listOfNotNull(
            strings.fmt("reading-progress", mapOf("percent" to (playedFraction(state) * 100).toInt().toString())),
            left.takeIf { it > 0 }?.let(strings::timeLeft),
        ).joinToString(" · ")
    }
    // Between the times, or under them where large text leaves it no room there.
    val between = LocalDensity.current.fontScale <= 1.3f
    val direction = LocalLayoutDirection.current
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            // A book that couldn't be opened has no place to tell.
            if (state.tracks.isNotEmpty()) PlayerTime(clock(shownMs))
            Box(Modifier.weight(1f)) {
                if (between) CompositionLocalProvider(LocalLayoutDirection provides direction) { PlayerTotal(total) }
            }
            if (span.durationMs > 0) PlayerTime("-" + clock(span.durationMs - shownMs))
        }
    }
    if (!between) PlayerTotal(total)
}

@Composable
private fun PlayerTotal(text: String) = Text(
    text = text,
    style = MaterialTheme.typography.bodySmall,
    color = MaterialTheme.colorScheme.onSurfaceVariant,
    textAlign = TextAlign.Center,
    modifier = Modifier.fillMaxWidth().padding(horizontal = Space.xs),
)

/** One of the scrubber's times, which screen readers have from the scrubber. */
@Composable
private fun PlayerTime(text: String) = Text(
    text = text,
    style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"),
    color = MaterialTheme.colorScheme.onSurfaceVariant,
    modifier = Modifier.clearAndSetSemantics {},
)

@Composable
private fun PlayerTransport(view: PlayerView, options: PlayerOptions, actions: AudioPlayerActions) {
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
        Row(
            Modifier.fillMaxWidth().padding(top = Space.s),
            horizontalArrangement = Arrangement.SpaceEvenly,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ChapterButton(VersoIcons.PreviousChapter, tr("reader-chapter-previous"), view.ready, actions.onPreviousChapter)
            SkipButton(
                VersoIcons.SkipBack, options.skipBackSecs, tr("audio-skip-back", options.skipBackSecs.toLong()),
                view.ready, actions.onSkipBack,
            )
            IconButton(
                onClick = actions.onPlayOrPause,
                modifier = Modifier.size(72.dp),
                colors = IconButtonDefaults.iconButtonColors(
                    containerColor = MaterialTheme.colorScheme.accentFill,
                    contentColor = MaterialTheme.colorScheme.onAccentFill,
                ),
            ) {
                Icon(
                    if (view.active) VersoIcons.Pause else VersoIcons.Play,
                    contentDescription = tr(if (view.active) "audio-pause" else "audio-play"),
                    modifier = Modifier.size(32.dp),
                )
            }
            SkipButton(
                VersoIcons.SkipForward, options.skipForwardSecs, tr("audio-skip-forward", options.skipForwardSecs.toLong()),
                view.ready, actions.onSkipForward,
            )
            ChapterButton(VersoIcons.NextChapter, tr("reader-chapter-next"), view.ready, actions.onNextChapter)
        }
    }
}

@Composable
private fun ChapterButton(icon: ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(Layout.touchTarget)) {
        Icon(icon, contentDescription = label, modifier = Modifier.size(24.dp))
    }
}

/** The arrow around its number of seconds. */
@Composable
private fun SkipButton(icon: ImageVector, seconds: Int, label: String, enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(56.dp)) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = label, modifier = Modifier.size(40.dp))
            Text(
                text = seconds.toString(),
                // Part of the drawing, so it keeps its size with larger text.
                fontSize = (11 / LocalDensity.current.fontScale).sp,
                lineHeight = (12 / LocalDensity.current.fontScale).sp,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.clearAndSetSemantics {},
            )
        }
    }
}

/** What the bottom bar writes under the moon while a timer runs; null when none does. */
internal fun timerText(state: SleepTimerState): String? = when (state) {
    is SleepTimerState.Running -> state.leftSecs?.let { clock(it * 1_000L) }.orEmpty()
    SleepTimerState.Off, SleepTimerState.JustPaused -> null
}

/** The bottom bar: each tool opens its sheet. */
@Composable
private fun PlayerTools(speed: Float, timer: SleepTimer, onSheet: (PlayerSheet) -> Unit) {
    val shown = speedText(speed)
    val state by timer.state.collectAsState()
    val running = timerText(state)
    Row(Modifier.fillMaxWidth().padding(vertical = Space.xs)) {
        PlayerTool(VersoIcons.List, tr("player-chapters")) { onSheet(PlayerSheet.Chapters) }
        PlayerTool(
            VersoIcons.Speed, tr("player-speed-value", mapOf("speed" to shown)),
            description = tr("player-speed-button", mapOf("speed" to shown)),
        ) { onSheet(PlayerSheet.Speed) }
        PlayerTool(
            VersoIcons.Moon,
            running?.ifEmpty { tr("player-sleep-on") } ?: tr("player-sleep-timer"),
            description = when {
                running == null -> tr("player-sleep-timer")
                running.isEmpty() -> tr("player-sleep-button-on")
                else -> tr("player-sleep-button-running", mapOf("time" to running))
            },
            on = running != null,
        ) { onSheet(PlayerSheet.SleepTimer) }
        PlayerTool(VersoIcons.Bookmark, tr("player-bookmarks")) { onSheet(PlayerSheet.Bookmarks) }
    }
}

@Composable
private fun RowScope.PlayerTool(
    icon: ImageVector,
    label: String,
    description: String = label,
    /** Something runs: the tool stands out, also where large text leaves no names. */
    on: Boolean = false,
    onClick: () -> Unit,
) {
    // Large text has no room for four names in a row; the icons then say them to screen readers.
    val named = LocalDensity.current.fontScale <= 1.3f
    val tint = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    Column(
        Modifier.weight(1f).heightIn(min = 56.dp).clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = description },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
    ) {
        Box(
            Modifier.background(
                if (on) MaterialTheme.colorScheme.primaryContainer else Color.Transparent, CircleShape,
            ).padding(horizontal = Space.m, vertical = 2.dp),
        ) {
            Icon(icon, contentDescription = null, tint = tint)
        }
        if (named) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = tint,
                fontWeight = if (on) FontWeight.Bold else null,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.clearAndSetSemantics {},
            )
        }
    }
}
