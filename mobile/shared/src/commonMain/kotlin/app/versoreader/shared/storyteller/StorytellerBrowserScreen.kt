package app.versoreader.shared.storyteller

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.StorytellerBook
import app.versoreader.shared.core.StorytellerDownload
import app.versoreader.shared.core.StorytellerEdition
import app.versoreader.shared.core.StorytellerFile
import app.versoreader.shared.core.StorytellerSeries
import app.versoreader.shared.core.StorytellerStep
import app.versoreader.shared.core.Strings
import app.versoreader.shared.covers.StorytellerBookCover
import app.versoreader.shared.design.Button
import app.versoreader.shared.design.IconButton
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.OutlinedButton
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.TextButton
import app.versoreader.shared.design.VersoButton
import app.versoreader.shared.design.VersoFilterChip
import app.versoreader.shared.design.VersoIcons as DesignIcons
import app.versoreader.shared.design.VersoScreenHeader
import app.versoreader.shared.dictionaries.formatSize
import app.versoreader.shared.i18n.LocalStrings
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.settings.resolve
import app.versoreader.shared.settings.storytellerProblemText
import app.versoreader.shared.stats.duration
import app.versoreader.shared.ui.VersoIcons as UiIcons
import coil3.ImageLoader
import kotlin.math.roundToInt

/** What [StorytellerBrowserScreen] asks of its view model and host. */
class StorytellerBrowserActions(
    val onBack: () -> Unit,
    val onRefresh: () -> Unit,
    val onOpenSettings: () -> Unit,
    val onReauth: () -> Unit = onOpenSettings,
    val onQueryChange: (String) -> Unit,
    val onFilterChange: (StorytellerFilter) -> Unit,
    val onDownload: (StorytellerBook, StorytellerEdition) -> Unit,
    val onCancelDownload: (Long) -> Unit,
    val onOpenBook: (BookItem) -> Unit,
    val onNoticeShown: (Long) -> Unit,
)

/**
 * Storyteller server catalog browser: search and edition/downloaded filters,
 * book cards with cover thumbnails, edition badges, and per-edition download,
 * progress, cancel, and direct-open actions.
 */
@Composable
fun StorytellerBrowserScreen(
    state: StorytellerBrowserUiState,
    imageLoader: ImageLoader,
    actions: StorytellerBrowserActions,
) {
    val strings = LocalStrings.current
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(state.notice?.id) {
        val notice = state.notice ?: return@LaunchedEffect
        val text = notice.message.resolve(strings)
        val actionLabel = if (notice.needsReauth) strings.t("storyteller-browser-reauth-action") else null
        snackbar.currentSnackbarData?.dismiss()
        val result = snackbar.showSnackbar(
            message = text,
            actionLabel = actionLabel,
            duration = if (notice.needsReauth) SnackbarDuration.Long else SnackbarDuration.Short,
        )
        actions.onNoticeShown(notice.id)
        if (result == SnackbarResult.ActionPerformed && notice.needsReauth) {
            actions.onReauth()
        }
    }
    Scaffold(
        modifier = Modifier.imePadding(),
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        snackbarHost = { SnackbarHost(snackbar, modifier = Modifier.navigationBarsPadding()) },
    ) { padding ->
        BoxWithConstraints(
            modifier = Modifier.fillMaxSize().padding(padding).statusBarsPadding(),
        ) {
            val gutter = Layout.gutter(maxWidth)
            Column(Modifier.fillMaxSize()) {
                VersoScreenHeader(
                    title = tr("storyteller-title"),
                    backLabel = tr("library-back"),
                    onBack = actions.onBack,
                    titleStyle = MaterialTheme.typography.headlineSmall,
                ) {
                    if (state.signedIn) {
                        IconButton(onClick = actions.onRefresh, enabled = !state.loading) {
                            Icon(DesignIcons.Refresh, contentDescription = tr("storyteller-browser-refresh"))
                        }
                    }
                    IconButton(onClick = actions.onOpenSettings) {
                        Icon(UiIcons.Settings, contentDescription = tr("storyteller-browser-settings"))
                    }
                }
                if (!state.signedIn) {
                    NotSignedInBody(gutter = gutter, onOpenSettings = actions.onOpenSettings)
                } else {
                    SignedInBody(
                        state = state,
                        imageLoader = imageLoader,
                        gutter = gutter,
                        actions = actions,
                    )
                }
            }
        }
    }
}

@Composable
private fun NotSignedInBody(
    gutter: androidx.compose.ui.unit.Dp,
    onOpenSettings: () -> Unit,
) {
    Box(
        modifier = Modifier.fillMaxSize().padding(horizontal = gutter),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(Space.m),
        ) {
            Icon(
                imageVector = DesignIcons.Cloud,
                contentDescription = null,
                modifier = Modifier.size(40.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = tr("storyteller-browser-not-signed-in"),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            VersoButton(
                label = tr("storyteller-browser-open-settings"),
                onClick = onOpenSettings,
            )
        }
    }
}

@Composable
private fun SignedInBody(
    state: StorytellerBrowserUiState,
    imageLoader: ImageLoader,
    gutter: androidx.compose.ui.unit.Dp,
    actions: StorytellerBrowserActions,
) {
    Column(Modifier.fillMaxSize()) {
        OutlinedTextField(
            shape = Layout.controlShape,
            value = state.query,
            onValueChange = actions.onQueryChange,
            modifier = Modifier.fillMaxWidth().padding(horizontal = gutter, vertical = Space.xs),
            singleLine = true,
            placeholder = { Text(tr("storyteller-browser-search")) },
            leadingIcon = { Icon(UiIcons.Search, contentDescription = null) },
            trailingIcon = {
                if (state.query.isNotEmpty()) {
                    IconButton(onClick = { actions.onQueryChange("") }) {
                        Icon(UiIcons.Close, contentDescription = tr("storyteller-browser-search-clear"))
                    }
                }
            },
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .selectableGroup()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = gutter, vertical = Space.xs),
            horizontalArrangement = Arrangement.spacedBy(Space.xs),
        ) {
            for (filter in StorytellerFilter.entries) {
                VersoFilterChip(
                    label = tr(filterLabelId(filter)),
                    selected = state.filter == filter,
                    onClick = { actions.onFilterChange(filter) },
                )
            }
        }
        val error = state.error
        when {
            state.loading && state.books.isEmpty() -> {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator()
                }
            }
            error != null && state.books.isEmpty() -> {
                ErrorBody(
                    message = storytellerProblemText(error).resolve(LocalStrings.current),
                    needsReauth = state.errorNeedsReauth,
                    gutter = gutter,
                    onRetry = actions.onRefresh,
                    onReauth = actions.onReauth,
                )
            }
            else -> {
                if (state.loading) {
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
                if (error != null) {
                    InlineErrorBanner(
                        message = storytellerProblemText(error).resolve(LocalStrings.current),
                        needsReauth = state.errorNeedsReauth,
                        gutter = gutter,
                        onRetry = actions.onRefresh,
                        onReauth = actions.onReauth,
                    )
                } else if (state.authPaused) {
                    InlineErrorBanner(
                        message = tr("storyteller-auth-paused-note"),
                        needsReauth = true,
                        gutter = gutter,
                        onRetry = actions.onRefresh,
                        onReauth = actions.onReauth,
                    )
                }
                val visibleBooks = remember(state.books, state.query, state.filter, state.downloaded) {
                    state.filteredBooks
                }
                val navBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
                if (visibleBooks.isEmpty()) {
                    Box(
                        modifier = Modifier.fillMaxSize().padding(horizontal = gutter),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = tr(
                                if (state.books.isEmpty()) "storyteller-browser-empty"
                                else "storyteller-browser-no-matches",
                            ),
                            style = MaterialTheme.typography.bodyLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = TextAlign.Center,
                        )
                    }
                } else {
                    LazyColumn(
                        modifier = Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(
                            start = gutter,
                            end = gutter,
                            top = Space.s,
                            bottom = Space.xl + navBottom,
                        ),
                        verticalArrangement = Arrangement.spacedBy(Space.m),
                    ) {
                        items(visibleBooks, key = { it.uuid }) { book ->
                            StorytellerBookCard(
                                book = book,
                                serverId = state.serverId,
                                downloads = state.downloads,
                                downloaded = state.downloaded,
                                imageLoader = imageLoader,
                                onDownload = { edition -> actions.onDownload(book, edition) },
                                onCancelDownload = actions.onCancelDownload,
                                onOpenBook = actions.onOpenBook,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ErrorBody(
    message: String,
    needsReauth: Boolean,
    gutter: androidx.compose.ui.unit.Dp,
    onRetry: () -> Unit,
    onReauth: () -> Unit,
) {
    Box(
        modifier = Modifier.fillMaxSize().padding(horizontal = gutter),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(Space.m),
        ) {
            Text(
                text = message,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.error,
                textAlign = TextAlign.Center,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(Space.s)) {
                if (needsReauth) {
                    Button(onClick = onReauth, shape = Layout.controlShape) {
                        Text(tr("storyteller-browser-reauth-action"))
                    }
                    OutlinedButton(onClick = onRetry, shape = Layout.controlShape) {
                        Text(tr("storyteller-browser-retry"))
                    }
                } else {
                    Button(onClick = onRetry, shape = Layout.controlShape) {
                        Text(tr("storyteller-browser-retry"))
                    }
                }
            }
        }
    }
}

@Composable
private fun InlineErrorBanner(
    message: String,
    needsReauth: Boolean,
    gutter: androidx.compose.ui.unit.Dp,
    onRetry: () -> Unit,
    onReauth: () -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxWidth().padding(horizontal = gutter, vertical = Space.xs),
        shape = Layout.itemShape,
        color = MaterialTheme.colorScheme.errorContainer,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = Space.m, vertical = Space.s),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Space.s),
        ) {
            Text(
                text = message,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            TextButton(
                onClick = if (needsReauth) onReauth else onRetry,
                shape = Layout.controlShape,
            ) {
                Text(tr(if (needsReauth) "storyteller-browser-reauth-action" else "storyteller-browser-retry"))
            }
        }
    }
}

@Composable
private fun StorytellerBookCard(
    book: StorytellerBook,
    serverId: String?,
    downloads: Map<StorytellerEditionKey, StorytellerDownload>,
    downloaded: Map<StorytellerEditionKey, BookItem>,
    imageLoader: ImageLoader,
    onDownload: (StorytellerEdition) -> Unit,
    onCancelDownload: (Long) -> Unit,
    onOpenBook: (BookItem) -> Unit,
) {
    val strings = LocalStrings.current
    val cleanTitle = safeDisplayName(book.title)
    val title = isolateBidi(cleanTitle)
    val subtitle = book.subtitle?.let { safeDisplayName(it) }?.takeIf { it.isNotEmpty() }?.let(::isolateBidi)
    val authors = book.authors
        .mapNotNull { safeDisplayName(it).takeIf(String::isNotEmpty)?.let(::isolateBidi) }
        .joinToString(", ")
        .takeIf { it.isNotEmpty() }
    val narrators = book.narrators
        .mapNotNull { safeDisplayName(it).takeIf(String::isNotEmpty)?.let(::isolateBidi) }
        .joinToString(", ")
        .takeIf { it.isNotEmpty() }
        ?.let { strings.fmt("book-narrator", mapOf("narrator" to it)) }
    val seriesLine = book.series.firstOrNull()?.let(::formatSeries)
    val audiobookOnly = book.audiobook != null && book.readaloud == null && book.ebook == null
    val coverKey = if (audiobookOnly) {
        book.audiobook.coverKey
    } else {
        book.readaloud?.coverKey ?: book.ebook?.coverKey ?: book.audiobook?.coverKey
    }
    val coverModifier = if (audiobookOnly) Modifier.size(72.dp) else Modifier.width(64.dp).height(96.dp)
    val editions = book.availableEditions()

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = Layout.itemShape,
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Column(modifier = Modifier.padding(Space.m), verticalArrangement = Arrangement.spacedBy(Space.s)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(Space.m),
                verticalAlignment = Alignment.Top,
            ) {
                StorytellerBookCover(
                    bookUuid = book.uuid,
                    audiobook = audiobookOnly,
                    serverId = serverId,
                    coverKey = coverKey,
                    title = cleanTitle,
                    imageLoader = imageLoader,
                    modifier = coverModifier,
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Medium,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (subtitle != null) {
                        Text(
                            text = subtitle,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (authors != null) {
                        Text(
                            text = authors,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (narrators != null) {
                        Text(
                            text = narrators,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (seriesLine != null) {
                        Text(
                            text = seriesLine,
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            if (editions.isNotEmpty()) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                Column(verticalArrangement = Arrangement.spacedBy(Space.s)) {
                    for ((edition, file) in editions) {
                        val key = StorytellerEditionKey(book.uuid, edition)
                        EditionRow(
                            bookTitle = cleanTitle,
                            edition = edition,
                            file = file,
                            localBook = downloaded[key],
                            download = downloads[key],
                            onDownload = { onDownload(edition) },
                            onCancelDownload = onCancelDownload,
                            onOpenBook = onOpenBook,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun EditionRow(
    bookTitle: String,
    edition: StorytellerEdition,
    file: StorytellerFile,
    localBook: BookItem?,
    download: StorytellerDownload?,
    onDownload: () -> Unit,
    onCancelDownload: (Long) -> Unit,
    onOpenBook: (BookItem) -> Unit,
) {
    val strings = LocalStrings.current
    val details = editionDetails(file, strings)
    val editionLabel = strings.t(editionLabelId(edition))
    val actionDescription: (String) -> String = { action ->
        if (bookTitle.isNotEmpty()) "$action $editionLabel, $bookTitle" else "$action $editionLabel"
    }
    Column(verticalArrangement = Arrangement.spacedBy(Space.xs)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Space.s),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                EditionBadge(edition)
                if (details != null) {
                    Text(
                        text = details,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            when {
                localBook != null -> {
                    val openLabel = tr("storyteller-browser-open")
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(Space.xs),
                    ) {
                        Icon(
                            imageVector = DesignIcons.CircleCheck,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                            tint = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = tr("storyteller-browser-downloaded"),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        TextButton(
                            onClick = { onOpenBook(localBook) },
                            modifier = Modifier.semantics { contentDescription = actionDescription(openLabel) },
                            shape = Layout.controlShape,
                        ) {
                            Text(openLabel)
                        }
                    }
                }
                download != null -> {
                    val cancelLabel = tr("common-cancel")
                    TextButton(
                        onClick = { onCancelDownload(download.downloadId) },
                        modifier = Modifier.semantics { contentDescription = actionDescription(cancelLabel) },
                        shape = Layout.controlShape,
                    ) {
                        Text(cancelLabel)
                    }
                }
                else -> {
                    val downloadLabel = tr("storyteller-browser-download")
                    OutlinedButton(
                        onClick = onDownload,
                        modifier = Modifier.semantics { contentDescription = actionDescription(downloadLabel) },
                        shape = Layout.controlShape,
                    ) {
                        Icon(
                            imageVector = DesignIcons.Download,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(Space.xs))
                        Text(downloadLabel)
                    }
                }
            }
        }
        if (download != null && localBook == null) {
            DownloadProgressStrip(download.step)
        }
    }
}

@Composable
private fun EditionBadge(edition: StorytellerEdition) {
    val icon: ImageVector = when (edition) {
        StorytellerEdition.Readaloud -> DesignIcons.BookHeadphones
        StorytellerEdition.Ebook -> DesignIcons.BookText
        StorytellerEdition.Audiobook -> DesignIcons.Headphones
    }
    Surface(
        shape = Layout.itemShape,
        color = MaterialTheme.colorScheme.secondaryContainer,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = Space.s, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                modifier = Modifier.size(14.dp),
                tint = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Text(
                text = tr(editionLabelId(edition)),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
        }
    }
}

@Composable
private fun DownloadProgressStrip(step: StorytellerStep) {
    val strings = LocalStrings.current
    val label = downloadStepText(step, strings)
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        val fraction = downloadFraction(step)
        if (fraction != null) {
            LinearProgressIndicator(
                progress = { fraction },
                modifier = Modifier.fillMaxWidth(),
            )
        } else {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }
    }
}

internal fun downloadFraction(step: StorytellerStep): Float? = when (step) {
    is StorytellerStep.Downloading -> {
        val total = step.total
        if (total != null && total > 0L) {
            (step.done.toDouble() / total.toDouble()).toFloat().coerceIn(0f, 1f)
        } else {
            null
        }
    }
    else -> null
}

internal fun downloadStepText(step: StorytellerStep, strings: Strings): String = when (step) {
    StorytellerStep.Queued -> strings.t("storyteller-browser-queued")
    StorytellerStep.Preparing -> strings.t("storyteller-browser-preparing")
    StorytellerStep.Finishing -> strings.t("storyteller-browser-finishing")
    is StorytellerStep.Downloading -> {
        val total = step.total
        if (total != null && total > 0L) {
            val pct = ((step.done.toDouble() / total.toDouble()) * 100.0).roundToInt().coerceIn(0, 100)
            strings.fmt(
                "storyteller-browser-downloading-known",
                mapOf(
                    "percent" to pct.toString(),
                    "done" to formatSize(step.done),
                    "total" to formatSize(total),
                ),
            )
        } else {
            strings.fmt(
                "storyteller-browser-downloading-unknown",
                mapOf("done" to formatSize(step.done)),
            )
        }
    }
}

internal fun editionDetails(file: StorytellerFile, strings: Strings): String? {
    val parts = buildList {
        val ms = file.durationMs
        if (ms != null && ms > 0L) {
            val mins = (ms / 60_000L + if (ms % 60_000L >= 30_000L) 1L else 0L).coerceAtLeast(1L)
            add(strings.duration(mins))
        }
        val size = file.size
        if (size != null && size > 0L) {
            add(formatSize(size))
        }
    }
    return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
}

internal fun formatSeries(series: StorytellerSeries): String? {
    val name = safeDisplayName(series.name)
    if (name.isEmpty()) return null
    val position = series.position?.takeIf { it.isFinite() }?.let { pos ->
        val whole = pos.toLong()
        if (pos == whole.toDouble()) whole.toString() else pos.toString()
    }
    val raw = if (position != null) "$name #$position" else name
    return isolateBidi(raw)
}

internal fun filterLabelId(filter: StorytellerFilter): String = when (filter) {
    StorytellerFilter.All -> "storyteller-browser-filter-all"
    StorytellerFilter.Readaloud -> "storyteller-browser-filter-readaloud"
    StorytellerFilter.Ebook -> "storyteller-browser-filter-ebook"
    StorytellerFilter.Audiobook -> "storyteller-browser-filter-audiobook"
    StorytellerFilter.Downloaded -> "storyteller-browser-filter-downloaded"
}

internal fun editionLabelId(edition: StorytellerEdition): String = when (edition) {
    StorytellerEdition.Readaloud -> "storyteller-edition-readaloud"
    StorytellerEdition.Ebook -> "storyteller-edition-ebook"
    StorytellerEdition.Audiobook -> "storyteller-edition-audiobook"
}
