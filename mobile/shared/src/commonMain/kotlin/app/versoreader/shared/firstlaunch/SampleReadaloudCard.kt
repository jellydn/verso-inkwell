package app.versoreader.shared.firstlaunch

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.versoreader.shared.core.SampleError
import app.versoreader.shared.core.SampleStep
import app.versoreader.shared.core.Samples
import app.versoreader.shared.core.SamplesSnapshot
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.VersoButton
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.design.rememberAssetImage
import app.versoreader.shared.dictionaries.formatSize
import app.versoreader.shared.i18n.tr
import kotlinx.coroutines.launch

private const val SAMPLE_ID = "jekyll-hyde"

internal sealed interface SampleOffer {
    data object Loading : SampleOffer
    data object Installed : SampleOffer
    data class Active(val step: SampleStep) : SampleOffer
    data class Ready(val bytes: Long) : SampleOffer
    data class Retry(val error: SampleError, val refreshCatalog: Boolean) : SampleOffer
}

internal fun sampleOffer(snapshot: SamplesSnapshot?): SampleOffer {
    if (snapshot == null) return SampleOffer.Loading
    if (snapshot.installed.any { it.sampleId == SAMPLE_ID }) return SampleOffer.Installed
    snapshot.working?.takeIf { it.id == SAMPLE_ID }?.let { return SampleOffer.Active(it.step) }
    val sample = snapshot.samples.find { it.id == SAMPLE_ID }
    val error = snapshot.failed?.takeIf { it.sampleId == SAMPLE_ID }?.error
    // A replaced file can leave the previous URL, size or digest in memory.
    val stale = when (error) {
        is SampleError.HttpStatus -> error.status == 404 || error.status == 410
        SampleError.IntegrityMismatch, SampleError.TooLarge, SampleError.NotFound -> true
        else -> false
    }
    if (sample == null || stale) {
        if (snapshot.fetching) return SampleOffer.Loading
        val reason = if (snapshot.offline) SampleError.Offline else snapshot.catalogError ?: error ?: SampleError.NotFound
        return SampleOffer.Retry(reason, refreshCatalog = true)
    }
    if (snapshot.offline) return SampleOffer.Retry(SampleError.Offline, refreshCatalog = false)
    if (error != null && error != SampleError.Cancelled) return SampleOffer.Retry(error, refreshCatalog = false)
    return SampleOffer.Ready(sample.sizeBytes)
}

/** The worker owns the transfer. Leaving either screen only stops observing it. */
@Composable
internal fun SampleReadaloudCard(samples: Samples) {
    val snapshot by samples.snapshot.collectAsState()
    val cover = rememberAssetImage(ReadaloudDemo.COVER_ASSET)
    val scope = rememberCoroutineScope()
    LaunchedEffect(samples) {
        if (samples.snapshot.value == null) samples.refresh()
    }
    Surface(Modifier.widthIn(max = 440.dp).fillMaxWidth(), Layout.cardShape, MaterialTheme.colorScheme.surfaceContainer) {
        BoxWithConstraints(Modifier.padding(Space.m)) {
            // Large text needs the row's whole width, so the button goes under it.
            val stacked = maxWidth / LocalDensity.current.fontScale < 240.dp
            val offer = sampleOffer(snapshot)
            val sample = snapshot?.samples?.find { it.id == SAMPLE_ID }
            val status = offer.statusKey()?.let { tr(it) }
            val action: @Composable () -> Unit = {
                when (offer) {
                    SampleOffer.Loading -> Unit
                    SampleOffer.Installed -> if (!stacked) {
                        Icon(VersoIcons.CircleCheck, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                    }
                    is SampleOffer.Active -> SampleAction(tr("common-cancel"), stacked) {
                        scope.launch { samples.cancel(SAMPLE_ID) }
                    }
                    is SampleOffer.Ready -> {
                        val size = formatSize(offer.bytes)
                        SampleAction(
                            tr("first-launch-download-pack", mapOf("size" to size)), stacked,
                            short = size, icon = VersoIcons.Download,
                        ) { scope.launch { samples.download(SAMPLE_ID) } }
                    }
                    is SampleOffer.Retry -> SampleAction(tr("online-retry"), stacked) {
                        scope.launch {
                            if (offer.refreshCatalog) samples.refresh() else samples.download(SAMPLE_ID)
                        }
                    }
                }
            }
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Space.s)) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(Space.m),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (cover != null) {
                        Image(
                            bitmap = cover,
                            contentDescription = null,
                            modifier = Modifier.size(width = 40.dp, height = 60.dp).clip(Layout.itemShape),
                            contentScale = ContentScale.Crop,
                        )
                    }
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Space.xs)) {
                        Text(tr("sample-readaloud"), style = MaterialTheme.typography.titleMedium)
                        if (sample != null) {
                            SampleDetail(sample.title)
                            SampleDetail(sample.author)
                        } else if (status != null) {
                            SampleDetail(status)
                        }
                    }
                    if (!stacked) action()
                }
                if (sample != null && status != null) SampleDetail(status)
                if (offer is SampleOffer.Active) {
                    val step = offer.step
                    if (step is SampleStep.Downloading && step.total > 0) {
                        LinearProgressIndicator(progress = { step.done.toFloat() / step.total }, modifier = Modifier.fillMaxWidth())
                    } else {
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                }
                if (stacked) action()
            }
        }
    }
}

/** What the card says about this offer; null when its button or progress says it. */
private fun SampleOffer.statusKey(): String? = when (this) {
    SampleOffer.Loading -> "sample-loading"
    SampleOffer.Installed -> "sample-installed"
    is SampleOffer.Active, is SampleOffer.Ready -> null
    is SampleOffer.Retry -> when {
        error == SampleError.Offline -> "sample-offline"
        error == SampleError.SpaceFull -> "sample-space"
        refreshCatalog -> "sample-unavailable"
        else -> "sample-failed"
    }
}

/** Its lines sit closer together than the card's [Space.xs] gaps, so a wrapped title reads as one item. */
@Composable
private fun SampleDetail(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall.copy(lineHeight = 17.sp),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** The card's button: as wide as the card when [stacked], or else at the row's end, showing [short] and read out as [label]. */
@Composable
private fun SampleAction(
    label: String,
    stacked: Boolean,
    short: String = label,
    icon: ImageVector? = null,
    onClick: () -> Unit,
) {
    if (stacked) {
        VersoButton(label, secondary = true, icon = icon, onClick = onClick)
        return
    }
    FilledTonalButton(
        onClick,
        shape = Layout.controlShape,
        contentPadding = PaddingValues(horizontal = Space.m, vertical = Space.s),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(Space.xs))
        }
        Text(short, if (short == label) Modifier else Modifier.clearAndSetSemantics { contentDescription = label }, maxLines = 1)
    }
}
