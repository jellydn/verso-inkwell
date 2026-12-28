package app.versoreader.shared.library

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.isSpecified
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.graphics.vector.rememberVectorPainter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import app.versoreader.shared.LocalReducedMotion
import app.versoreader.shared.core.CollectionPreviews
import app.versoreader.shared.core.LibraryBrowse
import app.versoreader.shared.core.LibraryGroupCover
import app.versoreader.shared.covers.COVER_FADE_MS
import app.versoreader.shared.covers.CoverKey
import app.versoreader.shared.covers.LocalCoverTextMeasurer
import app.versoreader.shared.covers.coverCacheKey
import app.versoreader.shared.covers.coverPlaceholderInitial
import app.versoreader.shared.covers.titleCoverColors
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.VersoIcons as DesignIcons
import app.versoreader.shared.ui.VersoIcons as UiIcons
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.compose.LocalPlatformContext
import coil3.compose.asPainter
import coil3.decode.DataSource
import coil3.memory.MemoryCache
import coil3.request.ErrorResult
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.size.SizeResolver
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.sin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

/** Standard 2:3 book cover aspect ratio, which stacked covers take. */
internal const val DEFAULT_COVER_ASPECT = 2f / 3f

/** The most covers a group tile draws. The core sends as many (`PREVIEW_COVERS`). */
private const val MAX_COVERS = 3

/** One cover slot inside [GroupCoverArt], in tile coordinates before [rotation] around [rect].center. */
internal data class GroupCoverSlot(
    /** Index into the visible covers list (0 is the primary/front cover). */
    val coverIndex: Int,
    /** Slot bounds in tile coordinates. */
    val rect: Rect,
    /** Rotation in degrees around [rect].center. */
    val rotation: Float = 0f,
    /** Whether this slot uses the small cover variant, matching BookCover's cache key. */
    val small: Boolean,
)

/** Whether a slot in [previews] with [count] visible covers uses the `small` cover variant. */
internal fun groupCoverSmall(previews: CollectionPreviews, count: Int, coverIndex: Int): Boolean =
    when (previews) {
        CollectionPreviews.Mosaics -> count > 2
        CollectionPreviews.Stacks -> coverIndex != 0
    }

/** Where a square cover goes in a place made for a tall one: as wide as fits, standing on its bottom. */
private fun Rect.squared(): Rect {
    val side = minOf(width, height)
    return Rect(center.x - side / 2f, bottom - side, center.x + side / 2f, bottom)
}

/**
 * Pure Mosaic (1–3) slot geometry from [size] and [layoutDirection].
 * A cover fills its slot, cropped evenly on the sides that stick out. A
 * [squares] one keeps its shape instead; alone, it may be wider than a tall one.
 */
internal fun mosaicSlots(
    count: Int,
    size: Size,
    layoutDirection: LayoutDirection,
    squares: List<Boolean> = emptyList(),
): List<GroupCoverSlot> {
    val shown = count.coerceAtMost(MAX_COVERS)
    if (shown <= 0 || size.width <= 0f || size.height <= 0f) return emptyList()
    val gap = size.width * 0.03f
    val padding = size.width * 0.04f
    val innerWidth = (size.width - padding * 2f).coerceAtLeast(0f)
    val innerHeight = (size.height - padding * 2f).coerceAtLeast(0f)
    val small = groupCoverSmall(CollectionPreviews.Mosaics, shown, 0)
    val ltrRects = when (shown) {
        1 -> {
            val w = if (squares.firstOrNull() == true) minOf(innerWidth, innerHeight) else innerWidth * 0.54f
            val left = padding + (innerWidth - w) / 2f
            listOf(Rect(left, padding, left + w, padding + innerHeight))
        }
        2 -> {
            val slotW = (innerWidth - gap) / 2f
            listOf(
                Rect(padding, padding, padding + slotW, padding + innerHeight),
                Rect(padding + slotW + gap, padding, padding + innerWidth, padding + innerHeight),
            )
        }
        else -> {
            val availW = innerWidth - gap
            val leftW = availW * (0.56f / (0.56f + 0.41f))
            val rightLeft = padding + leftW + gap
            val subH = (innerHeight - gap) / 2f
            listOf(
                Rect(padding, padding, padding + leftW, padding + innerHeight),
                Rect(rightLeft, padding, padding + innerWidth, padding + subH),
                Rect(rightLeft, padding + subH + gap, padding + innerWidth, padding + innerHeight),
            )
        }
    }
    return ltrRects.mapIndexed { index, tall ->
        val rect = if (squares.getOrNull(index) == true) tall.squared() else tall
        val placed = if (layoutDirection == LayoutDirection.Rtl) {
            Rect(size.width - rect.right, rect.top, size.width - rect.left, rect.bottom)
        } else {
            rect
        }
        GroupCoverSlot(coverIndex = index, rect = placed, rotation = 0f, small = small)
    }
}

/** A stacked cover's place, in fractions of the tile, and its lean in degrees. */
private class StackPlace(val center: Float, val height: Float, val rotation: Float = 0f)

private val ONE_COVER = listOf(StackPlace(0.5f, 0.92f))
private val TWO_COVERS = listOf(StackPlace(0.36f, 0.86f, -4f), StackPlace(0.67f, 0.8f, 8f))
private val THREE_COVERS = listOf(StackPlace(0.5f, 0.86f), StackPlace(0.79f, 0.8f, 9f), StackPlace(0.21f, 0.8f, -9f))

private fun stackPlaces(count: Int): List<StackPlace> = when (count) {
    1 -> ONE_COVER
    2 -> TWO_COVERS
    else -> THREE_COVERS
}

/**
 * Pure Stack (1–3) slot geometry in draw order (back to front, so coverIndex 0 is drawn last on top).
 */
internal fun stackSlots(
    count: Int,
    size: Size,
    layoutDirection: LayoutDirection,
    squares: List<Boolean> = emptyList(),
): List<GroupCoverSlot> {
    val shown = count.coerceAtMost(MAX_COVERS)
    if (shown <= 0 || size.width <= 0f || size.height <= 0f) return emptyList()
    val places = stackPlaces(shown)
    val rtl = layoutDirection == LayoutDirection.Rtl
    val cy = size.height / 2f
    return List(shown) { drawIndex ->
        // Back to front: coverIndex (shown - 1) down to 0.
        val coverIndex = shown - 1 - drawIndex
        val place = places[coverIndex]
        val h = size.height * place.height
        val w = h * DEFAULT_COVER_ASPECT
        val cx = (if (rtl) 1f - place.center else place.center) * size.width
        val rotation = if (rtl) -place.rotation else place.rotation
        val tall = Rect(cx - w / 2f, cy - h / 2f, cx + w / 2f, cy + h / 2f)
        // A square stands as wide as the tall ones, on their baseline; alone, as wide as they are high.
        val rect = when {
            squares.getOrNull(coverIndex) != true -> tall
            shown == 1 -> minOf(h, size.width).let { Rect(cx - it / 2f, tall.bottom - it, cx + it / 2f, tall.bottom) }
            else -> tall.squared()
        }
        GroupCoverSlot(
            coverIndex = coverIndex,
            rect = rect,
            rotation = rotation,
            small = groupCoverSmall(CollectionPreviews.Stacks, shown, coverIndex),
        )
    }
}

/** The tile behind a group's covers: the prototype's stack and mosaic gradients. */
internal fun groupTileColors(previews: CollectionPreviews, colors: ColorScheme): List<Color> = when (previews) {
    CollectionPreviews.Stacks -> listOf(lerp(colors.surface, colors.primaryContainer, 0.45f), colors.primaryContainer)
    CollectionPreviews.Mosaics -> listOf(colors.primaryContainer, lerp(colors.primaryContainer, colors.primary, 0.12f))
}

/** A linear gradient at a CSS angle (0 up, 90 right), over the drawing's own size. */
private fun tileGradient(angle: Float, colors: List<Color>, size: Size): Brush {
    val radians = angle * PI.toFloat() / 180f
    val (dx, dy) = sin(radians) to -cos(radians)
    val length = abs(size.width * dx) + abs(size.height * dy)
    return Brush.linearGradient(
        colors = colors,
        start = Offset(size.width / 2 - dx * length / 2, size.height / 2 - dy * length / 2),
        end = Offset(size.width / 2 + dx * length / 2, size.height / 2 + dy * length / 2),
    )
}

private sealed interface SlotArt {
    data object Loading : SlotArt
    data class Loaded(val painter: Painter) : SlotArt
    data object Missing : SlotArt
    data object Failed : SlotArt
}

private class SlotEntry(
    val coverKey: String?,
    val small: Boolean,
    initialArt: SlotArt,
    initialAlpha: Float,
) {
    var art: SlotArt by mutableStateOf(initialArt)
    val alpha = Animatable(initialAlpha)
}

private fun createEntries(
    visibleCovers: List<LibraryGroupCover>,
    previews: CollectionPreviews,
    imageLoader: ImageLoader,
    context: PlatformContext,
): List<SlotEntry> {
    val count = visibleCovers.size
    val cache = imageLoader.memoryCache
    return visibleCovers.mapIndexed { index, cover ->
        val small = groupCoverSmall(previews, count, index)
        val key = cover.coverKey
        if (key.isNullOrBlank()) {
            SlotEntry(coverKey = null, small = small, initialArt = SlotArt.Missing, initialAlpha = 1f)
        } else {
            val cached = cache?.get(MemoryCache.Key(coverCacheKey(key, small)))?.image
            if (cached != null) {
                SlotEntry(
                    coverKey = key,
                    small = small,
                    initialArt = SlotArt.Loaded(cached.asPainter(context)),
                    initialAlpha = 1f,
                )
            } else {
                SlotEntry(coverKey = key, small = small, initialArt = SlotArt.Loading, initialAlpha = 0f)
            }
        }
    }
}

/**
 * Single-node group cover preview for both [CollectionPreviews.Mosaics] and
 * [CollectionPreviews.Stacks], of 1–3 covers. Memory-cache hits render on the first draw;
 * misses load in one coroutine per tile and crossfade in draw scope without recomposing.
 */
@Composable
fun GroupCoverArt(
    covers: List<LibraryGroupCover>,
    browse: LibraryBrowse,
    imageLoader: ImageLoader,
    previews: CollectionPreviews,
    modifier: Modifier = Modifier,
) {
    val shape = Layout.cardShape
    val colors = MaterialTheme.colorScheme
    val typography = MaterialTheme.typography
    val context = LocalPlatformContext.current
    val reducedMotion by rememberUpdatedState(LocalReducedMotion.current)
    val textMeasurer = LocalCoverTextMeasurer.current ?: rememberTextMeasurer(cacheSize = 1)

    val visibleCovers = remember(covers) { covers.take(MAX_COVERS) }
    val emptyPainter = if (visibleCovers.isEmpty()) {
        rememberVectorPainter(if (browse == LibraryBrowse.Folders) DesignIcons.Folder else UiIcons.Library)
    } else {
        null
    }
    // Its art is read only in the effect and while drawing: a read here would compose the tile again.
    val entries = remember(visibleCovers, previews, imageLoader, context) {
        createEntries(visibleCovers, previews, imageLoader, context)
    }

    LaunchedEffect(entries) {
        coroutineScope {
            for (entry in entries) {
                val key = entry.coverKey ?: continue
                if (entry.art !is SlotArt.Loading) continue
                launch {
                    val request = ImageRequest.Builder(context)
                        .data(CoverKey(key, entry.small))
                        .memoryCacheKey(coverCacheKey(key, entry.small))
                        .size(SizeResolver.ORIGINAL)
                        .build()
                    when (val result = imageLoader.execute(request)) {
                        is SuccessResult -> {
                            entry.art = SlotArt.Loaded(result.image.asPainter(context))
                            val immediate = reducedMotion ||
                                result.dataSource == DataSource.MEMORY_CACHE ||
                                result.dataSource == DataSource.MEMORY
                            if (immediate) {
                                entry.alpha.snapTo(1f)
                            } else {
                                entry.alpha.animateTo(1f, tween(COVER_FADE_MS))
                            }
                        }
                        is ErrorResult -> {
                            entry.art = SlotArt.Failed
                        }
                    }
                }
            }
        }
    }

    val tileColors = remember(previews, colors) { groupTileColors(previews, colors) }
    val (placeholderCard, placeholderInk) = remember(colors) { titleCoverColors(colors) }
    val loadingColor = colors.surfaceVariant
    val stackBorderColor = colors.outlineVariant
    val iconTint = colors.onSurfaceVariant
    val largeInitialStyle = typography.headlineMedium
    val smallInitialStyle = typography.titleMedium

    Box(
        modifier = modifier.fillMaxSize().clip(shape).drawWithCache {
            val angle = if (previews == CollectionPreviews.Stacks) 155f else 135f
            val brush = tileGradient(angle, tileColors, size)
            val squares = visibleCovers.map { it.square }
            val slots = if (previews == CollectionPreviews.Stacks) {
                stackSlots(visibleCovers.size, size, layoutDirection, squares)
            } else {
                mosaicSlots(visibleCovers.size, size, layoutDirection, squares)
            }
            val maxCornerPx = 8.dp.toPx()
            val corners = slots.map { minOf(maxCornerPx, minOf(it.rect.width, it.rect.height) / 2f) }
            val clipPaths = slots.mapIndexed { index, slot ->
                Path().apply { addRoundRect(RoundRect(slot.rect, CornerRadius(corners[index]))) }
            }
            val borderStrokePx = ceil(1.dp.toPx())
            val smallStyleThresholdPx = 44.dp.toPx()

            onDrawBehind {
                drawRect(brush)
                if (emptyPainter != null) {
                    val iconSize = size.height * 0.42f
                    translate((size.width - iconSize) / 2f, (size.height - iconSize) / 2f) {
                        with(emptyPainter) {
                            draw(Size(iconSize, iconSize), colorFilter = ColorFilter.tint(iconTint))
                        }
                    }
                    return@onDrawBehind
                }

                for ((index, slot) in slots.withIndex()) {
                    val cover = visibleCovers[slot.coverIndex]
                    val entry = entries[slot.coverIndex]
                    val art = entry.art
                    val drawRect = slot.rect
                    val cornerPx = corners[index]

                    fun drawSlotContent() {
                        clipPath(clipPaths[index]) {
                            when (art) {
                                SlotArt.Loading -> {
                                    drawRect(loadingColor, topLeft = drawRect.topLeft, size = drawRect.size)
                                }
                                is SlotArt.Loaded -> {
                                    val alpha = entry.alpha.value
                                    if (alpha < 1f) {
                                        drawRect(loadingColor, topLeft = drawRect.topLeft, size = drawRect.size)
                                    }
                                    drawCoverPainter(
                                        painter = art.painter,
                                        rect = drawRect,
                                        alpha = alpha,
                                    )
                                }
                                SlotArt.Missing, SlotArt.Failed -> {
                                    drawPlaceholderSlot(
                                        rect = drawRect,
                                        corner = CornerRadius(cornerPx),
                                        title = cover.title,
                                        card = placeholderCard,
                                        ink = placeholderInk,
                                        borderStrokePx = borderStrokePx,
                                        style = if (drawRect.height < smallStyleThresholdPx) {
                                            smallInitialStyle
                                        } else {
                                            largeInitialStyle
                                        },
                                        textMeasurer = textMeasurer,
                                    )
                                }
                            }
                        }
                        if (previews == CollectionPreviews.Stacks && (art is SlotArt.Loading || art is SlotArt.Loaded)) {
                            val half = borderStrokePx / 2f
                            drawRoundRect(
                                color = stackBorderColor,
                                topLeft = Offset(drawRect.left + half, drawRect.top + half),
                                size = Size(
                                    (drawRect.width - borderStrokePx).coerceAtLeast(0f),
                                    (drawRect.height - borderStrokePx).coerceAtLeast(0f),
                                ),
                                cornerRadius = CornerRadius((cornerPx - half).coerceAtLeast(0f)),
                                style = Stroke(borderStrokePx),
                            )
                        }
                    }

                    if (slot.rotation != 0f) {
                        rotate(slot.rotation, pivot = slot.rect.center) {
                            drawSlotContent()
                        }
                    } else {
                        drawSlotContent()
                    }
                }
            }
        },
    )
}

/** Draws a cover over the whole of [rect], centered; the caller clips what sticks out. */
private fun DrawScope.drawCoverPainter(
    painter: Painter,
    rect: Rect,
    alpha: Float,
) {
    val intrinsic = painter.intrinsicSize
    if (intrinsic.isSpecified && intrinsic.width > 0f && intrinsic.height > 0f) {
        val scale = ContentScale.Crop.computeScaleFactor(intrinsic, rect.size)
        val w = intrinsic.width * scale.scaleX
        val h = intrinsic.height * scale.scaleY
        translate(rect.left + (rect.width - w) / 2f, rect.top + (rect.height - h) / 2f) {
            with(painter) { draw(Size(w, h), alpha = alpha) }
        }
    } else {
        translate(rect.left, rect.top) {
            with(painter) { draw(rect.size, alpha = alpha) }
        }
    }
}

private fun DrawScope.drawPlaceholderSlot(
    rect: Rect,
    corner: CornerRadius,
    title: String,
    card: Color,
    ink: Color,
    borderStrokePx: Float,
    style: TextStyle,
    textMeasurer: TextMeasurer,
) {
    drawRect(card, topLeft = rect.topLeft, size = rect.size)
    // Clipped to the rounded rect, so a 2x stroke draws a crisp 1 dp inner border.
    drawRoundRect(
        color = ink,
        topLeft = rect.topLeft,
        size = rect.size,
        cornerRadius = corner,
        style = Stroke(2f * borderStrokePx),
    )
    val letter = textMeasurer.measure(
        text = coverPlaceholderInitial(title),
        style = style,
        constraints = Constraints(
            maxWidth = ceil(rect.width).toInt().coerceAtLeast(1),
            maxHeight = ceil(rect.height).toInt().coerceAtLeast(1),
        ),
        layoutDirection = layoutDirection,
        density = this,
    )
    drawText(
        textLayoutResult = letter,
        color = ink,
        topLeft = Offset(
            rect.left + (rect.width - letter.size.width) / 2f,
            rect.top + (rect.height - letter.size.height) / 2f,
        ),
    )
}
