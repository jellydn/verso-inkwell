package app.versoreader.shared.reports

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.TextButton
import app.versoreader.shared.design.VersoButton
import app.versoreader.shared.design.VersoHeader
import app.versoreader.shared.design.VersoToggle
import app.versoreader.shared.i18n.tr

/** Settings' Send feedback page. One scroll holds it all, so that the keyboard can't cover Send for good. */
@Composable
internal fun FeedbackScreen(viewModel: FeedbackViewModel, onBack: () -> Unit) {
    val state by viewModel.state.collectAsState()
    val focus = LocalFocusManager.current
    val outcome = remember { BringIntoViewRequester() }
    LaunchedEffect(state.note) {
        if (state.note != null) {
            // Once it is laid out.
            withFrameNanos {}
            outcome.bringIntoView()
        }
    }
    val send = { action: () -> Unit ->
        focus.clearFocus()
        action()
    }
    BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().imePadding(), contentAlignment = Alignment.TopCenter) {
        val gutter = Layout.gutter(maxWidth.coerceAtMost(640.dp))
        Column(Modifier.widthIn(max = 640.dp).fillMaxSize()) {
            VersoHeader(tr("settings-feedback"), tr("library-back"), onBack)
            Column(
                Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState())
                    .padding(start = gutter, end = gutter, bottom = Space.xl),
                verticalArrangement = Arrangement.spacedBy(Space.m),
            ) {
                OutlinedTextField(
                    value = state.message,
                    onValueChange = viewModel::setMessage,
                    modifier = Modifier.fillMaxWidth(),
                    enabled = !state.sending,
                    shape = Layout.controlShape,
                    label = { Text(tr("feedback-message")) },
                    supportingText = counter(state.message, FEEDBACK_MESSAGE_LIMIT),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                    minLines = 4,
                    maxLines = 8,
                )
                OutlinedTextField(
                    value = state.contact,
                    onValueChange = viewModel::setContact,
                    modifier = Modifier.fillMaxWidth(),
                    enabled = !state.sending,
                    shape = Layout.controlShape,
                    label = { Text(tr("feedback-contact")) },
                    supportingText = counter(state.contact, FEEDBACK_CONTACT_LIMIT)
                        ?: { Text(tr("feedback-contact-hint")) },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email),
                    singleLine = true,
                )
                VersoToggle(
                    tr("feedback-logs"),
                    checked = state.includeLogs,
                    hint = tr("feedback-logs-hint"),
                    enabled = !state.sending,
                    onChange = viewModel::setIncludeLogs,
                )
                val muted = MaterialTheme.colorScheme.onSurfaceVariant
                if (state.includeLogs) {
                    TextButton(
                        onClick = { send(viewModel::preview) },
                        enabled = !state.busy,
                        shape = Layout.controlShape,
                        // In line with the text above and below.
                        contentPadding = PaddingValues(vertical = Space.s),
                    ) {
                        Text(tr(if (state.previewing) "feedback-reading" else "feedback-preview"))
                    }
                } else {
                    Text(tr("feedback-only"), style = MaterialTheme.typography.bodyMedium, color = muted)
                }
                Text(tr("report-device"), style = MaterialTheme.typography.bodyMedium, color = muted)
                Column(
                    Modifier.fillMaxWidth().bringIntoViewRequester(outcome),
                    verticalArrangement = Arrangement.spacedBy(Space.s),
                ) {
                    state.note?.let { note ->
                        Text(
                            tr(note.messageId),
                            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                            style = MaterialTheme.typography.bodyMedium,
                            color = if (note == FeedbackNote.Sent) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.error
                            },
                        )
                        if (note == FeedbackNote.LogsUnavailable) {
                            TextButton(
                                onClick = { send(viewModel::sendWithoutLogs) },
                                enabled = state.canSend,
                                shape = Layout.controlShape,
                                contentPadding = PaddingValues(vertical = Space.s),
                            ) { Text(tr("feedback-send-without-logs")) }
                        }
                        if (note == FeedbackNote.LogsChanged) {
                            TextButton(
                                onClick = { send(viewModel::preview) },
                                enabled = !state.busy,
                                shape = Layout.controlShape,
                                contentPadding = PaddingValues(vertical = Space.s),
                            ) { Text(tr("feedback-look-again")) }
                        }
                    }
                    VersoButton(
                        label = tr(if (state.sending) "feedback-sending" else "feedback-send"),
                        enabled = state.canSend,
                        onClick = { send(viewModel::send) },
                    )
                }
            }
        }
    }
    state.preview?.let { preview ->
        ReportSheet(tr("feedback-logs-title"), "feedback-logs-removed", preview.files, viewModel::closePreview)
    }
}

/** Shown near the limit, where typing stops. */
@Composable
private fun counter(text: String, limit: Int): (@Composable () -> Unit)? {
    val count = text.codePointLength()
    if (count * 10 < limit * 9) return null
    return { Text(tr("reader-note-counter", mapOf("count" to count.toString(), "limit" to limit.toString()))) }
}
