package app.versoreader.shared.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import app.versoreader.shared.core.PendingPrompt
import app.versoreader.shared.design.Button
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.TextButton
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.reports.ReportSheet

/** The offer to send a crash report, in Home's own flow so that it covers nothing. */
@Composable
internal fun CrashPromptCard(
    state: CrashPromptState,
    onDetails: () -> Unit,
    onDismiss: () -> Unit,
    onSend: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = Layout.cardShape,
        color = colors.surfaceVariant,
        contentColor = colors.onSurface,
    ) {
        // The buttons sit nearer the card's edges than the text: their labels have padding of their own.
        Column(
            Modifier.padding(top = Space.m, bottom = Space.s),
            verticalArrangement = Arrangement.spacedBy(Space.xs),
        ) {
            val text = Modifier.padding(horizontal = Space.l)
            Text(
                tr("home-crash-title"),
                text.semantics { heading() },
                style = MaterialTheme.typography.titleMedium,
            )
            Text(tr("home-crash-text"), text, style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
            state.noteId?.let {
                Text(
                    tr(it),
                    text.semantics { liveRegion = LiveRegionMode.Polite },
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
            FlowRow(
                Modifier.fillMaxWidth().padding(horizontal = Space.s),
                horizontalArrangement = Arrangement.End,
                itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = onDetails, shape = Layout.controlShape) { Text(tr("home-crash-details")) }
                TextButton(onClick = onDismiss, enabled = !state.busy, shape = Layout.controlShape) {
                    Text(tr("home-crash-dismiss"))
                }
                Button(onClick = onSend, enabled = !state.busy, shape = Layout.controlShape) {
                    Text(tr(if (state.sending) "home-crash-sending" else "home-crash-send"))
                }
            }
        }
    }
}

/** What a crash report holds. */
@Composable
internal fun CrashReportSheet(prompt: PendingPrompt, onDismiss: () -> Unit) =
    ReportSheet(tr("home-crash-report-title"), "home-crash-report-removed", prompt.files, onDismiss)
