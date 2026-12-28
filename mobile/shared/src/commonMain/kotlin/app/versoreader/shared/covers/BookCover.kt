package app.versoreader.shared.covers

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import app.versoreader.shared.LocalReducedMotion
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.tr
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.compose.AsyncImage
import coil3.compose.LocalPlatformContext
import coil3.decode.DataSource
import coil3.decode.ImageSource
import coil3.fetch.FetchResult
import coil3.fetch.Fetcher
import coil3.fetch.SourceFetchResult
import coil3.key.Keyer
import coil3.memory.MemoryCache
import coil3.request.CachePolicy
import coil3.request.ImageRequest
import coil3.request.Options
import coil3.request.crossfade
import coil3.size.SizeResolver
import kotlin.math.ceil
import okio.Buffer
import okio.Path
import okio.Path.Companion.toPath

/** The shared book cover corners. Uniform radius keeps clips and shadows on Skia's fast path. */
internal val CoverShape = RoundedCornerShape(8.dp)

/** Shared [TextMeasurer] for drawn cover initials, provided at the theme root. */
internal val LocalCoverTextMeasurer = staticCompositionLocalOf<TextMeasurer?> { null }

/** A cover identified by its core cover key and size. */
internal data class CoverKey(val key: String, val small: Boolean)

/** Shared Coil memory-cache key for a cover at the given size variant. */
internal fun coverCacheKey(key: String, small: Boolean): String = "verso-cover:$small:$key"

/** The player's large cover of a book; [key] is its cover key, so a changed cover is read again. */
internal data class PlayerCoverKey(val bookId: String, val key: String)

private fun playerCacheKey(cover: PlayerCoverKey): String = "verso-player-cover:${cover.bookId}:${cover.key}"

/** A Storyteller catalog thumbnail keyed by server, book UUID, shape, requested size and cover hash. */
internal data class StorytellerCoverKey(
    val bookUuid: String,
    val audiobook: Boolean,
    val size: Int,
    val serverId: String?,
    val coverKey: String? = null,
)

internal fun storytellerCacheKey(cover: StorytellerCoverKey): String =
    "verso-storyteller-cover:${cover.serverId.orEmpty()}:${cover.bookUuid}:${cover.audiobook}:${cover.size}:${cover.coverKey.orEmpty()}"

private class PlayerCoverKeyer : Keyer<PlayerCoverKey> {
    override fun key(data: PlayerCoverKey, options: Options): String = playerCacheKey(data)
}

private class CoverKeyer : Keyer<CoverKey> {
    override fun key(data: CoverKey, options: Options): String = coverCacheKey(data.key, data.small)
}

private class StorytellerCoverKeyer : Keyer<StorytellerCoverKey> {
    override fun key(data: StorytellerCoverKey, options: Options): String = storytellerCacheKey(data)
}

private class CoverFetcherFactory(private val loader: CoverLoader, private val filesDir: Path) : Fetcher.Factory<CoverKey> {
    override fun create(data: CoverKey, options: Options, imageLoader: ImageLoader): Fetcher =
        Fetcher {
            val source = loader.thumbnail(data, filesDir, options.fileSystem) ?: return@Fetcher null
            SourceFetchResult(source, "image/png", DataSource.DISK)
        }
}

private class PlayerCoverFetcherFactory(private val loader: CoverLoader) : Fetcher.Factory<PlayerCoverKey> {
    override fun create(data: PlayerCoverKey, options: Options, imageLoader: ImageLoader): Fetcher =
        CoverFetcher(options) { loader.loadPlayer(data.bookId) }
}

private class StorytellerCoverFetcherFactory(private val loader: CoverLoader) : Fetcher.Factory<StorytellerCoverKey> {
    override fun create(data: StorytellerCoverKey, options: Options, imageLoader: ImageLoader): Fetcher =
        CoverFetcher(options, mimeType = null, dataSource = DataSource.NETWORK) {
            loader.loadStoryteller(data.bookUuid, data.audiobook, data.size)
        }
}

private class CoverFetcher(
    private val options: Options,
    private val mimeType: String? = "image/png",
    private val dataSource: DataSource = DataSource.DISK,
    private val load: suspend () -> ByteArray?,
) : Fetcher {
    override suspend fun fetch(): FetchResult? {
        val bytes = load() ?: return null
        return SourceFetchResult(
            source = ImageSource(Buffer().apply { write(bytes) }, options.fileSystem),
            mimeType = mimeType,
            dataSource = dataSource,
        )
    }
}

/** Keep the ten percent budget on small heaps and cap larger ones at 24 MiB. */
internal fun coverCacheBytes(heapMiB: Int): Long = minOf(heapMiB * 1024L * 1024 / 10, 24L * 1024 * 1024)

/**
 * One ImageLoader with the active store’s cover folder and a bounded memory cache.
 * Covers already live in the core's cache, so there is no second disk cache.
 * Create once in app scope and shut the old one down when the core reopens.
 */
fun versoImageLoader(context: PlatformContext, loader: CoverLoader, filesDir: String, heapMiB: Int): ImageLoader =
    ImageLoader.Builder(context)
        .components {
            add(CoverKeyer())
            add(CoverFetcherFactory(loader, filesDir.toPath()))
            add(PlayerCoverKeyer())
            add(PlayerCoverFetcherFactory(loader))
            add(StorytellerCoverKeyer())
            add(StorytellerCoverFetcherFactory(loader))
        }
        .memoryCache {
            MemoryCache.Builder().maxSizeBytes(coverCacheBytes(heapMiB)).build()
        }
        .diskCachePolicy(CachePolicy.DISABLED)
        .build()

/** Duration for a cold cover fading in over its placeholder. */
internal const val COVER_FADE_MS = 150

/** The letter drawn when a book has no cover art or its cover can't be read. */
internal fun coverPlaceholderInitial(title: String): String = title.trim().take(1).uppercase().ifEmpty { "?" }

/**
 * A drawn title cover's card and its ink, which draws the letter and the
 * outline around the card. The card is the theme's inverse surface, so it
 * stands out from the group tile a stack or mosaic draws behind it; the
 * outline keeps the cover apart from a reading page the card blends into,
 * when the app's mode and the reading theme differ.
 */
internal fun titleCoverColors(colors: ColorScheme): Pair<Color, Color> =
    colors.inverseSurface to colors.inverseOnSurface

/** Height of the progress bar drawn along the bottom edge of a grid cover. */
internal val CoverProgressBarHeight = 3.dp

/** The least a bar fills, so a book just started shows past the cover's rounded corner. */
private val CoverProgressMinFill = 6.dp

/** Track behind a partial cover progress bar. */
internal val CoverProgressTrackColor = Color.Black.copy(alpha = 0.35f)

/**
 * Draws a [CoverProgressBarHeight] progress bar along the bottom edge of the cover.
 * Call inside [CoverShape]'s clip so the bar follows the cover's 8 dp bottom corners.
 */
internal fun DrawScope.drawCoverProgressBar(fraction: Float, fillColor: Color) {
    val clamped = fraction.coerceIn(0f, 1f)
    val barHeight = CoverProgressBarHeight.toPx().coerceAtMost(size.height)
    val top = size.height - barHeight
    if (clamped < 1f) {
        drawRect(
            color = CoverProgressTrackColor,
            topLeft = Offset(0f, top),
            size = Size(size.width, barHeight),
        )
    }
    if (clamped > 0f) {
        val fillWidth = (size.width * clamped).coerceAtLeast(CoverProgressMinFill.toPx()).coerceAtMost(size.width)
        val left = if (layoutDirection == LayoutDirection.Rtl) size.width - fillWidth else 0f
        drawRect(
            color = fillColor,
            topLeft = Offset(left, top),
            size = Size(fillWidth, barHeight),
        )
    }
}

/**
 * A book cover, or the shared placeholder when the art is absent or broken.
 * [elevation] 0 casts no shadow. When [progress] is non-null, a 3 dp bar is drawn
 * along the bottom edge inside [CoverShape]'s clip.
 */
@Composable
fun BookCover(
    coverKey: String?,
    title: String,
    imageLoader: ImageLoader,
    modifier: Modifier = Modifier,
    small: Boolean = false,
    elevation: Dp = 2.dp,
    progress: Float? = null,
) {
    val clipped = if (elevation > 0.dp) {
        modifier.shadow(elevation, CoverShape, clip = true)
    } else {
        modifier.clip(CoverShape)
    }
    val jacket = if (progress != null) {
        val fillColor = MaterialTheme.colorScheme.primary
        val clamped = progress.coerceIn(0f, 1f)
        clipped.drawWithContent {
            drawContent()
            drawCoverProgressBar(clamped, fillColor)
        }
    } else {
        clipped
    }
    if (coverKey.isNullOrBlank()) {
        CoverPlaceholder(title, jacket)
    } else {
        CoverArtwork(coverKey, title, imageLoader, small, jacket)
    }
}

/**
 * The cover's image, composed once: nothing here reads the load's state, so a
 * finished load only redraws. With the size already known, Coil answers from
 * its memory cache while the image attaches, before the first draw. While a
 * cold cover fetches, the card stays a plain tinted surface so no initial
 * letter is shaped just to vanish when art arrives; a failed load still falls
 * back to [TitleCoverPainter].
 */
@Composable
private fun CoverArtwork(
    coverKey: String,
    title: String,
    imageLoader: ImageLoader,
    small: Boolean,
    modifier: Modifier,
) {
    val context = LocalPlatformContext.current
    val fadeMs = if (LocalReducedMotion.current) 0 else COVER_FADE_MS
    val request = remember(context, coverKey, small, fadeMs) {
        ImageRequest.Builder(context)
            .data(CoverKey(coverKey, small))
            .memoryCacheKey(coverCacheKey(coverKey, small))
            .size(SizeResolver.ORIGINAL)
            // Coil doesn't fade covers from its memory cache.
            .crossfade(fadeMs)
            .build()
    }
    val error = rememberTitleCoverPainter(title)
    AsyncImage(
        model = request,
        contentDescription = tr("book-cover", mapOf("title" to title)),
        imageLoader = imageLoader,
        modifier = modifier.background(MaterialTheme.colorScheme.surfaceVariant),
        placeholder = null,
        error = error,
        contentScale = ContentScale.Crop,
        clipToBounds = false,
    )
}

/**
 * A book's cover in the player. The large one is made on first use, so the library's own shows
 * until it is there, and stays when it can't be made.
 */
@Composable
internal fun PlayerCover(
    bookId: String,
    coverKey: String?,
    title: String,
    imageLoader: ImageLoader,
    modifier: Modifier = Modifier,
) {
    Box(modifier) {
        if (coverKey.isNullOrBlank()) {
            // The letter of a tile would be lost on a cover of this size.
            val letter = with(LocalDensity.current) { 96.dp.toSp() }
            CoverPlaceholder(
                title, Modifier.matchParentSize().shadow(6.dp, CoverShape, clip = true),
                MaterialTheme.typography.headlineMedium.copy(fontSize = letter, lineHeight = letter),
            )
        } else {
            BookCover(coverKey, title, imageLoader, Modifier.matchParentSize(), elevation = 6.dp)
            val context = LocalPlatformContext.current
            val fadeMs = if (LocalReducedMotion.current) 0 else COVER_FADE_MS
            val request = remember(context, bookId, coverKey, fadeMs) {
                val cover = PlayerCoverKey(bookId, coverKey)
                ImageRequest.Builder(context)
                    .data(cover)
                    .memoryCacheKey(playerCacheKey(cover))
                    .size(SizeResolver.ORIGINAL)
                    .crossfade(fadeMs)
                    .build()
            }
            AsyncImage(
                model = request,
                contentDescription = null,
                imageLoader = imageLoader,
                modifier = Modifier.matchParentSize().clip(CoverShape),
                contentScale = ContentScale.Crop,
            )
        }
    }
}

/**
 * A Storyteller catalog thumbnail fetched through the core's Storyteller client
 * and cached in Coil's memory cache, falling back to [TitleCoverPainter] on error.
 */
@Composable
internal fun StorytellerBookCover(
    bookUuid: String,
    audiobook: Boolean,
    serverId: String?,
    coverKey: String?,
    title: String,
    imageLoader: ImageLoader,
    modifier: Modifier = Modifier,
    elevation: Dp = 2.dp,
    sizePx: Int = 320,
) {
    val clipped = if (elevation > 0.dp) {
        modifier.shadow(elevation, CoverShape, clip = true)
    } else {
        modifier.clip(CoverShape)
    }
    val context = LocalPlatformContext.current
    val fadeMs = if (LocalReducedMotion.current) 0 else COVER_FADE_MS
    val request = remember(context, bookUuid, audiobook, serverId, coverKey, sizePx, fadeMs) {
        val cover = StorytellerCoverKey(bookUuid, audiobook, sizePx, serverId, coverKey)
        ImageRequest.Builder(context)
            .data(cover)
            .memoryCacheKey(storytellerCacheKey(cover))
            .size(SizeResolver.ORIGINAL)
            .crossfade(fadeMs)
            .build()
    }
    val error = rememberTitleCoverPainter(title)
    AsyncImage(
        model = request,
        contentDescription = tr("book-cover", mapOf("title" to isolateBidi(title))),
        imageLoader = imageLoader,
        modifier = clipped.background(MaterialTheme.colorScheme.surfaceVariant),
        placeholder = null,
        error = error,
        contentScale = ContentScale.Crop,
        clipToBounds = false,
    )
}

/** The title cover of a book that has no art. */
@Composable
private fun CoverPlaceholder(
    title: String,
    modifier: Modifier,
    letterStyle: TextStyle = MaterialTheme.typography.headlineMedium,
) {
    val description = tr("book-cover", mapOf("title" to title))
    val (card, ink) = titleCoverColors(MaterialTheme.colorScheme)
    Box(
        modifier.background(card)
            .border(1.dp, ink, CoverShape)
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = coverPlaceholderInitial(title),
            style = letterStyle,
            color = ink,
        )
    }
}

private data class TitleCoverLook(
    val initial: String,
    val card: Color,
    val ink: Color,
    val style: TextStyle,
    val measurer: TextMeasurer,
)

@Composable
private fun rememberTitleCoverPainter(title: String): Painter {
    val (card, ink) = titleCoverColors(MaterialTheme.colorScheme)
    val measurer = LocalCoverTextMeasurer.current ?: rememberTextMeasurer(cacheSize = 1)
    val look = rememberUpdatedState(
        TitleCoverLook(
            coverPlaceholderInitial(title), card, ink,
            MaterialTheme.typography.headlineMedium, measurer,
        ),
    )
    return remember { TitleCoverPainter(look) }
}

/**
 * Draws what [CoverPlaceholder] shows, for a cover that can't be read. It
 * reads its [look] while drawing: Coil keeps the painter it was given when
 * the load ended, so a new painter for new colors would never be drawn.
 */
private class TitleCoverPainter(private val look: State<TitleCoverLook>) : Painter() {
    private var alpha = 1f

    override val intrinsicSize: Size get() = Size.Unspecified

    override fun applyAlpha(alpha: Float): Boolean {
        this.alpha = alpha
        return true
    }

    override fun DrawScope.onDraw() {
        val look = look.value
        drawRect(look.card, alpha = alpha)
        // The cover's clip hides the outer half of this line.
        drawOutline(
            CoverShape.createOutline(size, layoutDirection, this), look.ink,
            alpha = alpha, style = Stroke(2 * ceil(1.dp.toPx())),
        )
        val letter = look.measurer.measure(
            look.initial, look.style,
            constraints = Constraints(maxWidth = ceil(size.width).toInt(), maxHeight = ceil(size.height).toInt()),
            layoutDirection = layoutDirection,
            density = this,
        )
        drawText(
            letter, look.ink,
            topLeft = Offset((size.width - letter.size.width) / 2, (size.height - letter.size.height) / 2),
            alpha = alpha,
        )
    }
}
