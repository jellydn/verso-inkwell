package app.versoreader.shared.covers

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.i18n.tr

/** Whether the book's thumbnails are square: an audiobook's, and a readaloud's with near-square art. */
internal val BookItem.squareCover: Boolean get() = audio?.squareCover == true

/** Width over height of the book's cover, known before its art loads. */
internal val BookItem.coverAspect: Float get() = if (squareCover) 1f else SHELF_ASPECT

private const val SHELF_ASPECT = 2f / 3f

/**
 * The room of a tall cover, [modifier]'s width or height, holding a [book]'s cover and what is
 * laid on it, so tiles of both shapes line up. A square cover is as wide as the slot and stands
 * on its bottom, or sits where [alignment] says. With [square] the room is square, for a list of
 * audiobooks: a readaloud's tall cover is as high as it.
 */
@Composable
internal fun CoverSlot(
    book: BookItem,
    modifier: Modifier,
    alignment: Alignment = Alignment.BottomCenter,
    matchHeight: Boolean = false,
    square: Boolean = false,
    content: @Composable BoxScope.() -> Unit,
) {
    Box(modifier.aspectRatio(if (square) 1f else SHELF_ASPECT, matchHeight), contentAlignment = alignment) {
        Box(
            when {
                book.squareCover -> Modifier.fillMaxWidth().aspectRatio(1f)
                square -> Modifier.fillMaxHeight().aspectRatio(SHELF_ASPECT, matchHeightConstraintsFirst = true)
                else -> Modifier.fillMaxSize()
            },
            content = content,
        )
    }
}

/** The badge over an audiobook's or a readaloud's cover; other books have none. */
@Composable
internal fun AudioBadge(kind: AudioKind, modifier: Modifier = Modifier, small: Boolean = false) {
    Box(
        modifier.size(if (small) 18.dp else 22.dp).clip(Layout.itemShape).background(CoverBadgeColor),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = if (kind == AudioKind.Audiobook) VersoIcons.Headphones else VersoIcons.BookHeadphones,
            contentDescription = tr(if (kind == AudioKind.Audiobook) "book-badge-audiobook" else "book-badge-readaloud"),
            tint = Color.White,
            modifier = Modifier.size(if (small) 12.dp else 14.dp),
        )
    }
}

/** The dark chip behind what is written or drawn on a cover. */
internal val CoverBadgeColor = Color(0xFF121522).copy(alpha = 0.72f)
