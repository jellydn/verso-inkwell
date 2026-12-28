/** Book Details' parts about the companion: the suggestion, the linked book and the picker. */
package app.versoreader.shared.library

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.CompanionCandidate
import app.versoreader.shared.core.CompanionSide
import app.versoreader.shared.covers.BookCover
import app.versoreader.shared.covers.CoverSlot
import app.versoreader.shared.covers.squareCover
import app.versoreader.shared.design.DirectionIcon
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.TextButton
import app.versoreader.shared.design.VersoField
import app.versoreader.shared.design.VersoIcons as DesignIcons
import app.versoreader.shared.design.VersoSection
import app.versoreader.shared.design.VersoSheet
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.tr
import coil3.ImageLoader

/** What Book Details can do about a companion. */
class CompanionActions(
    val onOpen: (BookItem) -> Unit = {},
    val onLink: (String) -> Unit = {},
    val onUnlink: () -> Unit = {},
    val onDismiss: (String) -> Unit = {},
    val onChoose: () -> Unit = {},
    val onQuery: (String) -> Unit = {},
    val onClosePicker: () -> Unit = {},
)

/** The best suggestion, or the linked book; nothing for a book with neither. */
@Composable
internal fun CompanionSection(state: CompanionUiState, imageLoader: ImageLoader, actions: CompanionActions) {
    val info = state.info ?: return
    val side = info.side ?: return
    val companion = info.companion
    if (companion != null) {
        VersoSection(tr(if (side == CompanionSide.Ebook) "companion-linked-audiobook" else "companion-linked-ebook"))
        val book = companion.book
        if (book == null) {
            Text(
                text = tr(if (side == CompanionSide.Ebook) "companion-gone-audiobook" else "companion-gone-ebook"),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            val note = when {
                !book.available -> tr("companion-missing")
                companion.pair.auto -> tr("companion-auto")
                else -> null
            }
            CompanionRow(book, imageLoader, note, open = { actions.onOpen(book) }.takeIf { book.available })
        }
        TextButton(
            onClick = actions.onUnlink,
            enabled = !state.busy,
            shape = Layout.controlShape,
            // Past the button's least width, which would center a short word off the edge.
            contentPadding = PaddingValues(end = Space.xl),
        ) {
            Text(tr("companion-unlink"), fontWeight = FontWeight.SemiBold)
        }
        return
    }
    val suggested = info.suggestions.firstOrNull() ?: return
    Column(
        modifier = Modifier.fillMaxWidth().padding(top = Space.s).clip(Layout.itemShape)
            .background(MaterialTheme.colorScheme.surfaceVariant)
            .padding(start = Space.m, end = Space.m, top = Space.m, bottom = Space.xs),
        verticalArrangement = Arrangement.spacedBy(Space.xs),
    ) {
        Text(
            text = tr(if (side == CompanionSide.Ebook) "companion-suggest-audiobook" else "companion-suggest-ebook"),
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
        )
        CompanionRow(suggested, imageLoader, note = null, open = null)
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Space.s, Alignment.End)) {
            TextButton(onClick = { actions.onDismiss(suggested.id) }, enabled = !state.busy, shape = Layout.controlShape) {
                Text(tr("companion-dismiss"))
            }
            TextButton(onClick = { actions.onLink(suggested.id) }, enabled = !state.busy, shape = Layout.controlShape) {
                Text(tr("companion-link"))
            }
        }
    }
}

/** A cover, a title, its authors and a note; a chevron when it opens the book. */
@Composable
private fun CompanionRow(
    book: BookItem,
    imageLoader: ImageLoader,
    note: String?,
    open: (() -> Unit)?,
) {
    val click = if (open != null) Modifier.clickable(role = Role.Button, onClick = open) else Modifier
    Row(
        modifier = Modifier.fillMaxWidth().then(click).heightIn(min = Layout.rowHeight(true))
            .padding(vertical = Space.s),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(Space.m),
    ) {
        CoverSlot(book, Modifier.width(48.dp), alignment = Alignment.Center, square = book.squareCover) {
            BookCover(
                coverKey = book.coverKey,
                title = book.title,
                imageLoader = imageLoader,
                modifier = Modifier.fillMaxSize(),
                small = true,
            )
        }
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = isolateBidi(safeDisplayName(book.title)),
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            val authors = safeDisplayName(book.authors)
            Text(
                text = if (authors.isEmpty()) tr("book-author-unknown") else isolateBidi(authors),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (note != null) {
                Text(
                    text = note,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }
        if (open != null) {
            DirectionIcon(DesignIcons.Next, null, MaterialTheme.colorScheme.primary)
        }
    }
}

/** The sheet to choose a companion from: the likely books first, as the core ranks them. */
@Composable
internal fun CompanionPickerSheet(state: CompanionUiState, imageLoader: ImageLoader, actions: CompanionActions) {
    val picker = state.picker ?: return
    val side = state.info?.side ?: return
    VersoSheet(
        title = tr(if (side == CompanionSide.Ebook) "companion-link-audiobook" else "companion-link-ebook"),
        closeLabel = tr("common-close"),
        onDismiss = actions.onClosePicker,
        scrolls = false,
    ) {
        VersoField(label = tr("companion-search"), value = picker.query, onChange = actions.onQuery)
        val result = picker.result
        val message = when {
            picker.failed -> tr("companion-read-failed")
            result == null || result.books.isNotEmpty() -> null
            picker.query.isNotBlank() -> tr("companion-none-found")
            else -> tr(if (side == CompanionSide.Ebook) "companion-none-audiobook" else "companion-none-ebook")
        }
        if (message != null) {
            Text(
                text = message,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (result == null) {
            if (!picker.failed) CircularProgressIndicator(Modifier.align(Alignment.CenterHorizontally))
        } else {
            CompanionList(result.books, result.total, imageLoader, actions.onLink, Modifier.weight(1f, fill = false))
        }
    }
}

@Composable
private fun CompanionList(
    books: List<CompanionCandidate>,
    total: Int,
    imageLoader: ImageLoader,
    choose: (String) -> Unit,
    modifier: Modifier,
) {
    LazyColumn(modifier.fillMaxWidth()) {
        items(books, key = { it.book.id }) { candidate ->
            CompanionRow(
                book = candidate.book,
                imageLoader = imageLoader,
                note = if (candidate.likely) tr("companion-likely") else null,
                open = { choose(candidate.book.id) },
            )
        }
        if (total > books.size) {
            item {
                Text(
                    text = tr("companion-more", mapOf("shown" to books.size.toString(), "total" to total.toString())),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = Space.s),
                )
            }
        }
    }
}
