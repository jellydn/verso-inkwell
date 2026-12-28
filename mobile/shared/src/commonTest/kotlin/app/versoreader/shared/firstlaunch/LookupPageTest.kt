package app.versoreader.shared.firstlaunch

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.style.TextDecoration
import app.versoreader.shared.core.Theme
import app.versoreader.shared.design.InterfaceMode
import app.versoreader.shared.design.Palette
import app.versoreader.shared.design.interfaceScheme
import app.versoreader.shared.design.paperPreviewColors
import app.versoreader.shared.reader.LookupTool
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LookupPageTest {
    @Test
    fun bothLinksDriveAllThreeTabsFromBundledEntries() {
        var selected = SampleWord.Fleecy
        val passage = lookupPassage(selected, paperPreviewColors(Theme.Light), Color.Blue) { selected = it }
        val links = passage.getLinkAnnotations(0, passage.length)
        assertEquals(listOf("Surrey", "fleecy"), links.map { passage.text.substring(it.start, it.end) })
        for ((index, range) in links.withIndex()) {
            val link = range.item as LinkAnnotation.Clickable
            link.linkInteractionListener!!.onClick(link)
            val key = listOf("surrey", "fleecy")[index]
            assertEquals("first-launch-$key-meaning", selected.preview(LookupTool.Dictionary, null))
            assertEquals("first-launch-$key-wiki", selected.preview(LookupTool.Wikipedia, null))
            assertEquals(listOf("Суррей", "пушистый")[index], selected.preview(LookupTool.Translate, "ru"))
            assertNull(selected.preview(LookupTool.Translate, "hy"))
        }
    }

    @Test
    fun onlyTheSelectedWordIsTintedAndReadableOnEveryPaper() {
        for (theme in Theme.entries) for (palette in Palette.entries) for (dark in listOf(false, true)) {
            val paper = paperPreviewColors(theme)
            val accent = interfaceScheme(palette, InterfaceMode.System, dark).primary
            val passage = lookupPassage(SampleWord.Fleecy, paper, accent) {}
            val (other, selected) = passage.getLinkAnnotations(0, passage.length)
                .map { (it.item as LinkAnnotation.Clickable).styles!!.style!! }
            assertEquals(Color.Unspecified, other.background)
            assertEquals(TextDecoration.Underline, other.textDecoration)
            val lighter = maxOf(selected.color.luminance(), selected.background.luminance())
            val darker = minOf(selected.color.luminance(), selected.background.luminance())
            assertTrue((lighter + 0.05f) / (darker + 0.05f) >= 4.5f, "$theme $palette dark=$dark")
        }
    }
}
