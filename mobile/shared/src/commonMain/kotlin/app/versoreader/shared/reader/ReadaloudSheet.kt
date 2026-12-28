/**
 * The Readaloud sheet: how the narration sounds and how its sentence is marked, in less than half the
 * screen so the page above shows the change. Speed and the sleep timer have pages of their own, with the
 * audio player's controls.
 */
package app.versoreader.shared.reader

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.PhoneSettings
import app.versoreader.shared.core.SleepTimer
import app.versoreader.shared.design.IconButton
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.VersoChoices
import app.versoreader.shared.design.VersoControlLabel
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.design.VersoRow
import app.versoreader.shared.design.VersoToggle
import app.versoreader.shared.i18n.LocalStrings
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.playback.SleepControls
import app.versoreader.shared.playback.SpeedControls
import app.versoreader.shared.playback.playerOptions
import app.versoreader.shared.playback.speedText
import app.versoreader.shared.playback.timerText
import app.versoreader.shared.settings.ChoiceLook
import app.versoreader.shared.settings.ColorChoiceDots
import app.versoreader.shared.settings.RangeRow
import app.versoreader.shared.settings.SettingChoice
import app.versoreader.shared.settings.SettingRange
import app.versoreader.shared.settings.SettingRow
import app.versoreader.shared.settings.SettingSwitch
import app.versoreader.shared.settings.readaloudRows
import app.versoreader.shared.settings.resolve
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

@Composable
internal fun ReadaloudSheet(
    settings: PhoneSettings?,
    readaloud: () -> ReadaloudState?,
    actions: ReadaloudActions,
) {
    val title = tr("reader-readaloud-options")
    val rows = remember(settings) { settings?.let(::readaloudRows).orEmpty() }
    Column(
        Modifier
            .fillMaxWidth()
            .heightIn(max = quickSheetMaxHeight())
            .verticalScroll(rememberScrollState())
            .padding(horizontal = Space.l)
            .padding(bottom = Space.s)
            .semantics { paneTitle = title },
    ) {
        if (quickSheetColumns()) {
            val (choices, switches) = rows.partition { it !is SettingSwitch }
            Row(horizontalArrangement = Arrangement.spacedBy(Space.l)) {
                Column(Modifier.weight(1f)) {
                    PlayerRows(readaloud, actions)
                    switches.forEach { ReadaloudRow(it, actions) }
                    AudioSettingsRow(actions)
                }
                Column(Modifier.weight(1f)) { choices.forEach { ReadaloudRow(it, actions) } }
            }
        } else {
            PlayerRows(readaloud, actions)
            rows.forEach { ReadaloudRow(it, actions) }
            AudioSettingsRow(actions)
        }
    }
}

/** Speed and the sleep timer, which are the player's: it may have another book, or none, until this one plays. */
@Composable
private fun PlayerRows(readaloud: () -> ReadaloudState?, actions: ReadaloudActions) {
    val narration = actions.player ?: return
    if (isNarrated(readaloud)) {
        SpeedRow(narration.player) { actions.onSheet(ReaderSheet.ReadaloudSpeed) }
        SleepRow(narration.timer) { actions.onSheet(ReaderSheet.ReadaloudSleep) }
    } else {
        val hint = tr("reader-readaloud-play-first")
        VersoRow(tr("reader-readaloud-speed"), hint, VersoIcons.Speed, enabled = false) {}
        VersoRow(tr("player-sleep-timer"), hint, VersoIcons.Moon, enabled = false) {}
    }
}

/** Whether the player has this book. */
@Composable
private fun isNarrated(readaloud: () -> ReadaloudState?): Boolean {
    val narrated by remember(readaloud) { derivedStateOf { readaloud()?.playback != null } }
    return narrated
}

@Composable
private fun SpeedRow(player: AudioPlayer, onClick: () -> Unit) {
    // Not the whole state, whose place changes twice a second.
    val speed by remember(player) { player.state.map { it?.speed ?: 1f }.distinctUntilChanged() }
        .collectAsState(player.state.value?.speed ?: 1f)
    VersoRow(
        tr("reader-readaloud-speed"),
        tr("player-speed-value", mapOf("speed" to speedText(speed))),
        VersoIcons.Speed,
        onClick = onClick,
    )
}

/** On its own, as the time left changes each second. */
@Composable
private fun SleepRow(timer: SleepTimer, onClick: () -> Unit) {
    val state by timer.state.collectAsState()
    val left = timerText(state)
    VersoRow(
        tr("player-sleep-timer"),
        when {
            left == null -> tr("settings-switch-off")
            left.isEmpty() -> tr("player-sleep-on")
            else -> tr("reader-readaloud-sleep-left", mapOf("time" to left))
        },
        VersoIcons.Moon,
        onClick = onClick,
    )
}

@Composable
private fun AudioSettingsRow(actions: ReadaloudActions) =
    VersoRow(tr("player-audio-settings"), icon = VersoIcons.Settings, onClick = actions.onAudioSettings)

/** A row of [readaloudRows], as Settings → Audio has it. */
@Composable
private fun ReadaloudRow(row: SettingRow, actions: ReadaloudActions) {
    val strings = LocalStrings.current
    when (row) {
        is SettingChoice -> {
            VersoControlLabel(row.name.resolve(strings), Modifier.padding(top = Space.s, bottom = Space.xs))
            if (row.look == ChoiceLook.HighlightColors) {
                ColorChoiceDots(row, { actions.onChoice(row.id, it) })
            } else {
                VersoChoices(
                    options = row.options,
                    selected = row.picked,
                    label = { it.name.resolve(strings) },
                    onSelect = { actions.onChoice(row.id, it.value) },
                )
            }
        }
        is SettingSwitch -> VersoToggle(
            title = row.name.resolve(strings),
            checked = row.checked,
            hint = row.hint?.resolve(strings),
            onChange = { actions.onToggle(row.id, it) },
        )
        is SettingRange -> RangeRow(row, actions.onRange)
        else -> Unit
    }
}

@Composable
internal fun ReadaloudSpeedPage(
    settings: PhoneSettings?,
    readaloud: () -> ReadaloudState?,
    actions: ReadaloudActions,
) = ReadaloudPage(tr("player-speed-title"), readaloud, actions) { narration ->
    SpeedControls(narration.player, remember(settings) { playerOptions(settings) }, narration.sound)
}

@Composable
internal fun ReadaloudSleepPage(
    settings: PhoneSettings?,
    readaloud: () -> ReadaloudState?,
    actions: ReadaloudActions,
) = ReadaloudPage(tr("player-sleep-timer"), readaloud, actions) { narration ->
    SleepControls(narration.player, remember(settings) { playerOptions(settings) }, narration.timer, narration.sound)
}

/** A page opened from the sheet, with the way back always in view. It goes back by itself once the player lets go of the book. */
@Composable
private fun ReadaloudPage(
    title: String,
    readaloud: () -> ReadaloudState?,
    actions: ReadaloudActions,
    content: @Composable ColumnScope.(NarrationPlayer) -> Unit,
) {
    val narration = actions.player ?: return
    val onBack by rememberUpdatedState { actions.onSheet(ReaderSheet.Readaloud) }
    val narrated = isNarrated(readaloud)
    LaunchedEffect(narrated) { if (!narrated) onBack() }
    Column(
        Modifier
            .fillMaxWidth()
            .heightIn(max = quickSheetMaxHeight())
            .padding(horizontal = Space.l)
            .semantics { paneTitle = title },
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = { onBack() }) { Icon(VersoIcons.Back, contentDescription = tr("reader-back")) }
            Text(
                title,
                Modifier.weight(1f).semantics { heading() },
                style = MaterialTheme.typography.titleMedium,
            )
        }
        Column(
            Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(bottom = Space.l),
            verticalArrangement = Arrangement.spacedBy(Layout.gap),
        ) { content(narration) }
    }
}
