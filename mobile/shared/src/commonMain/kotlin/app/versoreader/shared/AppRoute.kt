package app.versoreader.shared

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import app.versoreader.shared.core.FirstLaunchStep
import app.versoreader.shared.core.Rotation
import app.versoreader.shared.dictionaries.DictionariesViewModel
import app.versoreader.shared.firstlaunch.FirstLaunchViewModel
import app.versoreader.shared.home.HomeViewModel
import app.versoreader.shared.imports.ImportViewModel
import app.versoreader.shared.library.BookActionsViewModel
import app.versoreader.shared.library.LibraryViewModel
import app.versoreader.shared.notes.NotesViewModel
import app.versoreader.shared.playback.AudioPlayerViewModel
import app.versoreader.shared.reader.ReaderDisplay
import app.versoreader.shared.reader.ReaderViewModel
import app.versoreader.shared.reader.isLight
import app.versoreader.shared.reader.paper
import app.versoreader.shared.reader.volumeButtonsTurn
import app.versoreader.shared.settings.SettingsPage
import app.versoreader.shared.settings.SettingsViewModel
import app.versoreader.shared.stats.StatsViewModel
import app.versoreader.shared.storyteller.StorytellerBrowserViewModel
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

/*
 * What decides which screen shows. The whole app recomposes with it, so it takes only the few values
 * it needs from the view models' states; the screens' hosts collect the states themselves.
 */

/**
 * What [part] takes from this state; other changes don't recompose its reader. The first [part] is
 * kept, so it must not use anything that changes.
 */
@Composable
internal fun <T, R> StateFlow<T>.collectPart(part: (T) -> R): State<R> =
    remember(this) { map(part).distinctUntilChanged() }.collectAsState(part(value))

/** The screen on top and what lies over it. Nothing here changes with a page turn. */
internal data class AppRoute(
    val target: NavTarget,
    val settingsPath: List<SettingsPage>,
    val homeSearchActive: Boolean,
    val readerVisible: Boolean,
    val playerVisible: Boolean,
    /** Whether first launch shows; null until that is known. */
    val firstLaunch: Boolean?,
    val firstLaunchStep: FirstLaunchStep,
    val importing: Boolean,
    /** A dialog or sheet of the app's own is up. */
    val modal: Boolean,
) {
    /** First launch makes way for an import's dialogs. */
    val showsFirstLaunch: Boolean get() = firstLaunch == true && !importing

    /** Something of the app's own lies over an open reader. */
    val covered: Boolean
        get() = modal || firstLaunch != false || playerVisible || target.destination.isSettings ||
            target.destination == Destination.Dictionaries || target.destination == Destination.DictionaryGroup ||
            (target.destination == Destination.NotesBook && readerVisible)
}

@Composable
internal fun rememberAppRoute(
    tab: Tab,
    homeViewModel: HomeViewModel,
    libraryViewModel: LibraryViewModel,
    statsViewModel: StatsViewModel,
    notesViewModel: NotesViewModel,
    dictionariesViewModel: DictionariesViewModel,
    bookActionsViewModel: BookActionsViewModel,
    importViewModel: ImportViewModel,
    firstLaunchViewModel: FirstLaunchViewModel,
    readerViewModel: ReaderViewModel,
    playerViewModel: AudioPlayerViewModel,
    settingsViewModel: SettingsViewModel,
    storytellerBrowserViewModel: StorytellerBrowserViewModel,
): AppRoute {
    val homeSearchActive by homeViewModel.state.collectPart { it.search.active }
    val (libraryDepth, librarySearch, details) = libraryViewModel.state
        .collectPart { Triple(it.path.size, it.searchActive, it.detailsBook != null) }.value
    val (stats, bookStats) = statsViewModel.state.collectPart { it.visible to (it.bookPage != null) }.value
    // Null without one book's Notes open.
    val notesBookOnTop by notesViewModel.state.collectPart { it.scoped?.onTop }
    val (dictionaries, dictionariesGroup) = dictionariesViewModel.state
        .collectPart { it.visible to it.editingGroupId }.value
    val settingsPath by settingsViewModel.state.collectPart { it.path }
    val (readerVisible, readerFailed) = readerViewModel.state.collectPart { it.visible to (it.failure != null) }.value
    val (playerVisible, playerDetails) = playerViewModel.state.collectPart { it.visible to it.showsDetails }.value
    val storytellerBrowser by storytellerBrowserViewModel.state.collectPart { it.visible }
    val actionsSheet by bookActionsViewModel.state.collectPart { it.sheet != null }
    val importing by importViewModel.state.collectPart {
        it.progress != null || it.summary != null || it.notice != null || it.reconnect != null
    }
    val (firstLaunch, firstLaunchStep) = firstLaunchViewModel.state.collectPart { it.show to it.step }.value
    val settingsPage = settingsPath.lastOrNull()
    return AppRoute(
        target = navTarget(
            destination(
                tab, libraryDepth > 0, librarySearch, stats, details, readerVisible, dictionaries, settingsPage,
                homeSearch = tab == Tab.Home && homeSearchActive,
                notesBook = notesBookOnTop != null,
                notesBookOnTop = notesBookOnTop == true,
                dictionariesGroup = dictionariesGroup,
                bookStats = bookStats,
                player = playerVisible,
                playerDetails = playerVisible && playerDetails && details,
                storytellerBrowser = storytellerBrowser,
            ),
            settingsPage,
            settingsPath.size,
            libraryDepth,
            dictionariesGroup,
        ),
        settingsPath = settingsPath,
        homeSearchActive = homeSearchActive,
        readerVisible = readerVisible,
        playerVisible = playerVisible,
        firstLaunch = firstLaunch,
        firstLaunchStep = firstLaunchStep,
        importing = importing,
        modal = importing || readerFailed || actionsSheet,
    )
}

/** What the reader and the screen on top ask of the window: the system bars, rotation and the volume buttons. */
@Composable
internal fun ReaderWindowEffects(
    display: ReaderDisplay,
    route: AppRoute,
    dark: Boolean,
    readerViewModel: ReaderViewModel,
    settingsViewModel: SettingsViewModel,
) {
    val readerOnTop = route.target.destination == Destination.Reader
    val reading = readerOnTop && !route.covered
    val (finished, lightPaper, barsVisible) = readerViewModel.state
        .collectPart { Triple(it.finish != null, it.paper.isLight, it.barsVisible) }.value
    display.systemBarAppearance(
        lightBackground = when {
            route.showsFirstLaunch && route.firstLaunchStep == FirstLaunchStep.Welcome -> true
            readerOnTop && !finished -> lightPaper
            else -> !dark
        },
    )
    // Hiding the bars waits for the system, so the frame that shows the reader goes first. That needs
    // no page, and the page's size doesn't depend on the bars. An activity made again over the reader (a
    // rotation) hides them at once: they were hidden already.
    var shown by remember { mutableStateOf(reading) }
    LaunchedEffect(reading) {
        if (reading) withFrameNanos {}
        shown = reading
    }
    display.immersive(reading && shown && !barsVisible)
    val (rotation, keepScreenOn, volumeButtons) = settingsViewModel.settings.collectPart {
        Triple(it?.rotation ?: Rotation.FollowPhone, it?.keepScreenOn ?: true, it?.volumeButtons == true)
    }.value
    val turnsWithVolume by rememberVolumeButtonsTurn(readerViewModel)
    display.readingEffects(
        active = reading,
        rotation = rotation,
        keepScreenOn = keepScreenOn,
        volumeButtons = volumeButtons && turnsWithVolume,
        onTurn = { forward -> readerViewModel.turn(forward) },
    )
}

/** [volumeButtonsTurn] of the open book. The states are read only in here, as they change with each page. */
@Composable
private fun rememberVolumeButtonsTurn(readerViewModel: ReaderViewModel): State<Boolean> {
    val state = readerViewModel.state.collectAsState()
    val annotations = readerViewModel.annotations.collectAsState()
    val readaloud = readerViewModel.readaloud.state.collectAsState()
    return remember(state, annotations, readaloud) {
        derivedStateOf { volumeButtonsTurn(state.value, annotations.value, narrated = readaloud.value != null) }
    }
}
