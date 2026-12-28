package app.versoreader.shared.reports

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextDirection
import app.versoreader.shared.core.ReportFile
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.VersoSection
import app.versoreader.shared.design.VersoSheet
import app.versoreader.shared.i18n.tr

/**
 * What a report holds: the files' exact text, under what is taken out of it (the [removedId]
 * message) and what goes beside it.
 */
@Composable
internal fun ReportSheet(title: String, removedId: String, files: List<ReportFile>, onDismiss: () -> Unit) {
    // A log is up to 256 KB: laid out in pieces, as they scroll into view.
    val blocked = remember(files) { files.map { file -> file.name to file.text?.let(::reportBlocks) } }
    VersoSheet(
        title = title,
        closeLabel = tr("common-close"),
        onDismiss = onDismiss,
        scrolls = false,
    ) {
        val note = MaterialTheme.typography.bodyMedium
        val exact = MaterialTheme.typography.bodySmall.copy(
            fontFamily = FontFamily.Monospace,
            textDirection = TextDirection.Ltr,
        )
        LazyColumn(Modifier.fillMaxWidth()) {
            item { Text(tr(removedId), style = note) }
            item { Text(tr("report-device"), Modifier.padding(top = Space.s), style = note) }
            if (blocked.isEmpty()) {
                item { Text(tr("report-no-logs"), Modifier.padding(top = Space.s), style = note) }
            }
            blocked.forEach { (name, blocks) ->
                item { VersoSection(name) }
                if (blocks == null) {
                    item { Text(tr("report-binary"), style = note) }
                } else {
                    items(blocks) { Text(it, Modifier.fillMaxWidth(), style = exact) }
                }
            }
        }
    }
}

/**
 * [text] in pieces of at most [limit] characters, cut at line ends where a line fits. Each cut at a
 * line end takes that newline, which the next piece's start shows.
 */
internal fun reportBlocks(text: String, limit: Int = 2000): List<String> {
    val blocks = mutableListOf<String>()
    var start = 0
    while (text.length - start > limit) {
        val newline = text.lastIndexOf('\n', start + limit)
        if (newline >= start) {
            blocks += text.substring(start, newline)
            start = newline + 1
        } else {
            var end = start + limit
            // Not through the middle of a character.
            if (text[end - 1].isHighSurrogate()) end--
            blocks += text.substring(start, end)
            start = end
        }
    }
    if (start < text.length) blocks += text.substring(start)
    return blocks
}
