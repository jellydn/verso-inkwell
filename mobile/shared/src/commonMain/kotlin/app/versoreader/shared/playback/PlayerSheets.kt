package app.versoreader.shared.playback

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.AudioBookmark
import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.SleepTimer
import app.versoreader.shared.core.SleepTimerState
import app.versoreader.shared.core.chapterLength
import app.versoreader.shared.design.DropdownMenuItem
import app.versoreader.shared.design.IconButton
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.TextButton
import app.versoreader.shared.design.VersoButton
import app.versoreader.shared.design.VersoChip
import app.versoreader.shared.design.VersoChoices
import app.versoreader.shared.design.VersoConfirmation
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.design.VersoRange
import app.versoreader.shared.design.VersoSheet
import app.versoreader.shared.design.VersoToggle
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.library.clock
import app.versoreader.shared.notes.NoteEditorSheet
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlin.math.roundToInt

/** A line of the chapter list. */
internal data class ChapterRow(
    val title: String,
    /** 0 when unknown. */
    val durationMs: Long,
    val start: AudioPoint,
)

internal fun chapterRows(chapters: List<AudioChapter>, tracks: List<AudioTrack>): List<ChapterRow> =
    chapters.mapIndexed { index, it ->
        ChapterRow(safeDisplayName(it.title), chapterLength(chapters, tracks, index), AudioPoint(it.track, it.startMs))
    }

/** The speeds offered beside the slider. */
internal val SPEED_PRESETS = listOf(0.75f, 1f, 1.25f, 1.5f, 1.75f, 2f)

/** The sleep timer's offered times, in minutes. */
internal val SLEEP_PRESETS = listOf(5, 10, 15, 30, 45, 60)

private const val SLOWEST = 0.5f
private const val FASTEST = 3f
private const val SPEED_STEP = 0.05f

/** A speed on the slider's steps, without the float's tail. */
internal fun snapSpeed(speed: Float): Float =
    ((speed / SPEED_STEP).roundToInt() * 5).coerceIn((SLOWEST * 100).toInt(), (FASTEST * 100).toInt()) / 100f

/** The minutes typed for the timer; null until they are a time it takes. */
internal fun sleepMinutes(typed: String): Int? = typed.toIntOrNull()?.takeIf { it in 1..SleepTimer.MAX_MINUTES }

/** What the sheets ask of the app. */
class PlayerSheetActions(
    val onDismiss: () -> Unit,
    val onJump: (AudioPoint) -> Unit,
    val onEditNote: (AudioBookmark) -> Unit,
    val onCloseNote: () -> Unit,
    val onSetNote: (String) -> Unit,
    val onRemoveBookmark: (String) -> Unit,
    val capNote: (String) -> String,
    val sound: SoundActions,
)

/** What [SpeedControls] and [SleepControls] change, in the player's sheets and in the reader's. */
class SoundActions(
    val onSpeed: (Float) -> Unit,
    val onOwnSpeed: (Boolean) -> Unit,
    val onSkipSilence: (Boolean) -> Unit,
    val onVolumeBoost: (Boolean) -> Unit,
    val onShakeExtend: (Boolean) -> Unit,
)

/**
 * The one place the player's quick sheets are drawn, over the player and in its colors. The bottom
 * bar, and a tap on the chapter's title, choose [ui]'s sheet.
 */
@Composable
internal fun PlayerSheetHost(
    player: AudioPlayer,
    ui: AudioPlayerUiState,
    options: PlayerOptions,
    timer: SleepTimer,
    actions: PlayerSheetActions,
    /** The player's notice, which the open sheet would hide; null without one. */
    notice: (@Composable () -> Unit)?,
) {
    // As a sheet's footer it stays in view below what scrolls.
    val footer: (@Composable ColumnScope.() -> Unit)? = notice?.let { show -> { show() } }
    when (ui.sheet) {
        null -> Unit
        PlayerSheet.Chapters, PlayerSheet.Bookmarks -> ListsSheet(player, ui, ui.sheet, actions, notice)
        PlayerSheet.Speed -> VersoSheet(tr("player-speed-title"), tr("common-close"), actions.onDismiss, footer = footer) {
            SpeedControls(player, options, actions.sound)
        }
        PlayerSheet.SleepTimer -> VersoSheet(tr("player-sleep-timer"), tr("common-close"), actions.onDismiss, footer = footer) {
            SleepControls(player, options, timer, actions.sound)
        }
    }
}

private data class Chapters(val rows: List<ChapterRow>, val current: Int?)

/** What the rows are made of. */
private data class ChapterSource(val chapters: List<AudioChapter>, val tracks: List<AudioTrack>)

private fun chapterSource(state: PlaybackState?) = ChapterSource(state?.chapters.orEmpty(), state?.tracks.orEmpty())

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ListsSheet(
    player: AudioPlayer,
    ui: AudioPlayerUiState,
    initial: PlayerSheet,
    actions: PlayerSheetActions,
    notice: (@Composable () -> Unit)?,
) {
    var tab by rememberSaveable { mutableStateOf(initial) }
    // A book may have thousands: the rows are made anew only when the chapters change, not with the place.
    val source by remember(player) { player.state.map(::chapterSource).distinctUntilChanged() }
        .collectAsState(chapterSource(player.state.value))
    val rows = remember(source) { chapterRows(source.chapters, source.tracks) }
    val current by remember(player) { player.state.map { it?.chapter?.index }.distinctUntilChanged() }
        .collectAsState(player.state.value?.chapter?.index)
    val chapters = Chapters(rows, current)
    ModalBottomSheet(
        onDismissRequest = actions.onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        sheetMaxWidth = 540.dp,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(Modifier.fillMaxWidth().padding(bottom = Space.s)) {
            Row(Modifier.fillMaxWidth().padding(horizontal = Space.l), verticalAlignment = Alignment.CenterVertically) {
                PrimaryTabRow(
                    selectedTabIndex = if (tab == PlayerSheet.Chapters) 0 else 1,
                    modifier = Modifier.weight(1f),
                    containerColor = Color.Transparent,
                ) {
                    for ((each, name) in listOf(PlayerSheet.Chapters to "player-chapters", PlayerSheet.Bookmarks to "player-bookmarks")) {
                        Tab(
                            selected = tab == each,
                            onClick = { tab = each },
                            text = { Text(tr(name), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        )
                    }
                }
                IconButton(onClick = actions.onDismiss) { Icon(VersoIcons.Close, tr("common-close")) }
            }
            if (tab == PlayerSheet.Chapters) {
                ChapterList(chapters, actions.onJump)
            } else {
                BookmarkList(ui.bookmarks, ui.bookmarksFailed, actions)
            }
            // The note's editor lies over this sheet and shows it itself.
            if (ui.editing == null) notice?.invoke()
        }
    }
    ui.editing?.let { mark ->
        NoteEditorSheet(
            note = mark.note,
            capNote = actions.capNote,
            onDismiss = actions.onCloseNote,
            onSave = actions.onSetNote,
            notice = { notice?.invoke() },
        )
    }
}

@Composable
private fun ColumnScope.ChapterList(chapters: Chapters, onJump: (AudioPoint) -> Unit) {
    if (chapters.rows.isEmpty()) return SheetNotice(tr("player-no-chapters"))
    // Opens with the one that plays in view, and a couple before it.
    val list = rememberLazyListState((chapters.current?.minus(2) ?: 0).coerceAtLeast(0))
    LazyColumn(state = list, modifier = Modifier.fillMaxWidth().weight(1f, fill = false)) {
        itemsIndexed(chapters.rows) { index, row ->
            val current = index == chapters.current
            Row(
                Modifier.fillMaxWidth().heightIn(min = 52.dp)
                    .background(if (current) MaterialTheme.colorScheme.primaryContainer else Color.Transparent)
                    .clickable(role = Role.Button) { onJump(row.start) }
                    .semantics { selected = current }
                    .padding(horizontal = Space.xl, vertical = Space.s),
                horizontalArrangement = Arrangement.spacedBy(Space.m),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(16.dp)) {
                    if (current) Icon(VersoIcons.Play, null, Modifier.size(16.dp), MaterialTheme.colorScheme.primary)
                }
                Text(
                    row.title,
                    Modifier.weight(1f),
                    color = if (current) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = if (current) FontWeight.Bold else null,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
                if (row.durationMs > 0) {
                    Text(
                        clock(row.durationMs),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
    }
}

@Composable
private fun SheetNotice(text: String) {
    Text(
        text,
        Modifier.fillMaxWidth().padding(horizontal = Space.xl, vertical = Space.xl),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        style = MaterialTheme.typography.bodyLarge,
        textAlign = TextAlign.Center,
    )
}

@Composable
private fun ColumnScope.BookmarkList(bookmarks: List<AudioBookmark>?, failed: Boolean, actions: PlayerSheetActions) {
    if (failed) return SheetNotice(tr("player-bookmarks-failed"))
    if (bookmarks == null) return SheetNotice(tr("audio-loading"))
    if (bookmarks.isEmpty()) return SheetNotice(tr("player-no-bookmarks"))
    var removing by remember { mutableStateOf<AudioBookmark?>(null) }
    LazyColumn(Modifier.fillMaxWidth().weight(1f, fill = false)) {
        itemsIndexed(bookmarks, key = { _, it -> it.id }) { _, mark ->
            BookmarkRow(
                mark,
                onJump = { actions.onJump(AudioPoint(mark.track, mark.positionMs)) },
                onEdit = { actions.onEditNote(mark) },
                onRemove = { if (mark.note.isNullOrBlank()) actions.onRemoveBookmark(mark.id) else removing = mark },
            )
        }
    }
    removing?.let { mark ->
        VersoConfirmation(
            title = tr("reader-bookmark-confirm-title"),
            message = tr("reader-bookmark-confirm-body"),
            confirmLabel = tr("reader-bookmark-confirm-remove"),
            cancelLabel = tr("common-cancel"),
            onDismiss = { removing = null },
            onConfirm = {
                removing = null
                actions.onRemoveBookmark(mark.id)
            },
        )
    }
}

@Composable
private fun BookmarkRow(mark: AudioBookmark, onJump: () -> Unit, onEdit: () -> Unit, onRemove: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val chapter = safeDisplayName(mark.chapter)
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onJump)
            .padding(start = Space.xl, end = Space.s, top = Space.s, bottom = Space.s),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            // The place as Notes says it.
            val time = clock(mark.positionMs)
            Text(
                if (chapter.isBlank()) time else "$time · ${isolateBidi(chapter)}",
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (mark.spoken.isNotBlank()) {
                Text(
                    mark.spoken,
                    style = MaterialTheme.typography.bodyMedium,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            mark.note?.takeIf { it.isNotBlank() }?.let {
                Text(
                    it,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Box {
            IconButton(onClick = { menu = true }) { Icon(VersoIcons.More, tr("notes-entry-actions")) }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text(tr(if (mark.note.isNullOrBlank()) "reader-bookmark-add-note" else "reader-highlight-edit-note")) },
                    onClick = {
                        menu = false
                        onEdit()
                    },
                )
                DropdownMenuItem(
                    text = { Text(tr("reader-highlight-delete")) },
                    onClick = {
                        menu = false
                        onRemove()
                    },
                )
            }
        }
    }
}

private data class Speed(val value: Float, val own: Boolean, val canSetOwn: Boolean)

private fun speedOf(state: PlaybackState?) =
    Speed(state?.speed ?: 1f, state?.ownSpeed == true, state?.canSetOwnSpeed == true)

/** The open book's speed, and what else changes how it sounds. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ColumnScope.SpeedControls(player: AudioPlayer, options: PlayerOptions, actions: SoundActions) {
    val speed by remember(player) { player.state.map(::speedOf).distinctUntilChanged() }
        .collectAsState(speedOf(player.state.value))
    // The book's own speed waits until it is loaded; the phone's doesn't.
    val settable = !speed.own || speed.canSetOwn
    VersoRange(
        label = tr("settings-audio-speed"),
        value = speed.value,
        valueRange = SLOWEST..FASTEST,
        step = 0,
        valueText = { tr("player-speed-value", mapOf("speed" to speedText(snapSpeed(it)))) },
        onChange = { actions.onSpeed(snapSpeed(it)) },
        enabled = settable,
    )
    FlowRow(horizontalArrangement = Arrangement.spacedBy(Space.s)) {
        SPEED_PRESETS.forEach { preset ->
            VersoChip(
                tr("player-speed-value", mapOf("speed" to speedText(preset))),
                selected = snapSpeed(speed.value) == preset,
                enabled = settable,
            ) { actions.onSpeed(preset) }
        }
    }
    Column {
        val thisBook = tr("player-speed-this-book")
        val allBooks = tr("player-speed-all")
        VersoChoices(
            options = listOf(true, false),
            selected = speed.own,
            label = { if (it) thisBook else allBooks },
            onSelect = actions.onOwnSpeed,
            enabled = speed.canSetOwn,
        )
        Text(
            if (speed.own) {
                tr("player-speed-own-hint", mapOf("speed" to speedText(options.playbackSpeed)))
            } else {
                tr("player-speed-all-hint")
            },
            Modifier.padding(top = Space.xs),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            style = MaterialTheme.typography.bodySmall,
        )
    }
    Column {
        VersoToggle(
            tr("settings-audio-skip-silence"), options.skipSilence,
            hint = tr("settings-audio-skip-silence-hint"), onChange = actions.onSkipSilence,
        )
        VersoToggle(
            tr("settings-audio-volume-boost"), options.volumeBoost,
            hint = tr("settings-audio-volume-boost-hint"), onChange = actions.onVolumeBoost,
        )
    }
}

/** The sleep timer: what runs, and the times to start it with. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ColumnScope.SleepControls(
    player: AudioPlayer,
    options: PlayerOptions,
    timer: SleepTimer,
    actions: SoundActions,
) {
    val state by timer.state.collectAsState()
    val ended by remember(player) {
        player.state.map { it?.status == PlaybackStatus.Ended }.distinctUntilChanged()
    }.collectAsState(player.state.value?.status == PlaybackStatus.Ended)
    val chapters by remember(player) {
        player.state.map { it?.chapters?.isNotEmpty() == true }.distinctUntilChanged()
    }.collectAsState(player.state.value?.chapters?.isNotEmpty() == true)
    when (val now = state) {
        SleepTimerState.Off -> Unit
        is SleepTimerState.Running -> {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                now.leftSecs?.let {
                    Text(
                        clock(it * 1_000L),
                        style = MaterialTheme.typography.displaySmall,
                        fontWeight = FontWeight.Bold,
                    )
                }
                Text(
                    tr(
                        when {
                            now.fading -> "player-sleep-fading"
                            now.chapterEnd -> if (chapters) "player-sleep-until-chapter" else "player-sleep-until-track"
                            else -> "player-sleep-left"
                        },
                    ),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            if (now.canExtend) VersoButton(tr("player-sleep-extend"), onClick = timer::extend)
            VersoButton(tr("player-sleep-off"), secondary = true, onClick = timer::cancel)
        }
        SleepTimerState.JustPaused -> {
            Text(tr("player-sleep-paused"), Modifier.fillMaxWidth(), textAlign = TextAlign.Center)
            VersoButton(tr("player-sleep-keep-playing"), onClick = timer::extend)
        }
    }
    Column {
        Text(
            tr(if (state == SleepTimerState.Off) "player-sleep-after" else "player-sleep-instead"),
            Modifier.padding(bottom = Space.xs).semantics { heading() },
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.primary,
        )
        if (ended) {
            Text(
                tr("player-sleep-ended"),
                Modifier.padding(bottom = Space.xs),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(Space.s)) {
            SLEEP_PRESETS.forEach { minutes ->
                VersoChip(
                    tr("player-sleep-minutes", mapOf("minutes" to minutes.toString())),
                    selected = false,
                    enabled = !ended,
                ) {
                    timer.start(minutes)
                }
            }
            VersoChip(
                tr(if (chapters) "player-sleep-end-chapter" else "player-sleep-end-track"),
                selected = (state as? SleepTimerState.Running)?.chapterEnd == true,
                enabled = !ended,
            ) { timer.startAtChapterEnd() }
        }
    }
    CustomTime(timer, enabled = !ended)
    VersoToggle(
        tr("settings-audio-shake"), options.shakeExtend,
        hint = tr("settings-audio-shake-hint"), onChange = actions.onShakeExtend,
    )
}

@Composable
private fun CustomTime(timer: SleepTimer, enabled: Boolean) {
    var typed by rememberSaveable { mutableStateOf("") }
    val minutes = sleepMinutes(typed)
    val start = { minutes?.takeIf { enabled }?.let(timer::start) ?: Unit }
    Row(horizontalArrangement = Arrangement.spacedBy(Space.m), verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(
            value = typed,
            onValueChange = { typed = it.filter(Char::isDigit).take(3) },
            modifier = Modifier.weight(1f),
            enabled = enabled,
            shape = Layout.controlShape,
            label = { Text(tr("player-sleep-custom")) },
            singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { start() }),
        )
        TextButton(onClick = start, enabled = enabled && minutes != null, shape = Layout.controlShape) {
            Text(tr("player-sleep-start"))
        }
    }
}
