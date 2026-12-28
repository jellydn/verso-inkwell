package app.versoreader.shared.firstlaunch

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import app.versoreader.shared.core.AppearancePalette
import app.versoreader.shared.core.FirstLaunchStep
import app.versoreader.shared.design.AlertDialog
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Palette
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.TextButton
import app.versoreader.shared.design.VersoButton
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.design.VersoScene
import app.versoreader.shared.design.sceneColors
import app.versoreader.shared.design.toAppearancePalette
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.tr

/** First launch: explain the folder model, choose a folder, or continue without one. */
@Composable
fun FirstLaunchScreen(
    palette: Palette,
    temporaryFolder: String?,
    onChooseFolder: () -> Unit,
    onNext: () -> Unit,
    onDismissTemporary: () -> Unit,
) {
    val appearance = palette.toAppearancePalette()
    val artworkInk = sceneColors(appearance).deep
    Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        BoxWithConstraints(Modifier.fillMaxSize()) {
            val screenWidth = maxWidth
            val screenHeight = maxHeight
            val wide = screenWidth > 560.dp
            if (wide) {
                Row(Modifier.fillMaxSize().navigationBarsPadding()) {
                    WelcomeFan(
                        appearance = appearance,
                        wide = true,
                        modifier = Modifier.weight(1f).fillMaxHeight(),
                    )
                    Column(
                        Modifier.weight(1f).fillMaxHeight().statusBarsPadding(),
                    ) {
                        Box(Modifier.fillMaxWidth().padding(top = Space.m), contentAlignment = Alignment.Center) {
                            FirstLaunchStepDots(step = FirstLaunchStep.Welcome)
                        }
                        Column(
                            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
                        ) {
                            WelcomeSection(
                                onChooseFolder = onChooseFolder,
                                modifier = Modifier.fillMaxWidth(),
                                horizontal = screenWidth * 0.04f,
                                vertical = Space.l,
                            )
                        }
                        Box(
                            Modifier.fillMaxWidth().padding(horizontal = screenWidth * 0.04f, vertical = Space.m),
                        ) {
                            VersoButton(
                                label = tr("first-launch-next"),
                                secondary = true,
                                onClick = onNext,
                            )
                        }
                    }
                }
            } else {
                val fanHeight = screenHeight * (if (screenHeight < 785.dp) 0.34f else 0.42f)
                Column(Modifier.fillMaxSize().navigationBarsPadding()) {
                    Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
                        Box(Modifier.fillMaxWidth()) {
                            WelcomeFan(
                                appearance = appearance,
                                wide = false,
                                modifier = Modifier.fillMaxWidth().height(fanHeight),
                            )
                            Box(
                                Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = Space.m),
                            ) {
                                FirstLaunchStepDots(
                                    step = FirstLaunchStep.Welcome,
                                    activeColor = artworkInk,
                                    inactiveColor = artworkInk.copy(alpha = 0.28f),
                                )
                            }
                        }
                        WelcomeSection(
                            onChooseFolder = onChooseFolder,
                            modifier = Modifier.fillMaxWidth(),
                            horizontal = screenWidth * 0.07f,
                            vertical = screenHeight * 0.03f,
                        )
                    }
                    Box(
                        Modifier.align(Alignment.CenterHorizontally).widthIn(max = 480.dp).fillMaxWidth()
                            .padding(horizontal = screenWidth * 0.07f, vertical = Space.m),
                    ) {
                        VersoButton(
                            label = tr("first-launch-next"),
                            secondary = true,
                            onClick = onNext,
                        )
                    }
                }
            }
        }
    }
    if (temporaryFolder != null) {
        AlertDialog(
            onDismissRequest = onDismissTemporary,
            containerColor = MaterialTheme.colorScheme.surface,
            title = { Text(tr("first-launch-temporary-title"), style = MaterialTheme.typography.titleLarge) },
            text = {
                Text(
                    tr(
                        "first-launch-temporary-choose-body",
                        mapOf("name" to isolateBidi(safeDisplayName(temporaryFolder))),
                    ),
                )
            },
            confirmButton = {
                TextButton(shape = Layout.controlShape, onClick = {
                    onDismissTemporary()
                    onChooseFolder()
                }) { Text(tr("first-launch-choose-another-folder")) }
            },
            dismissButton = {
                TextButton(shape = Layout.controlShape, onClick = onDismissTemporary) { Text(tr("common-cancel")) }
            },
        )
    }
}

@Composable
private fun WelcomeFan(
    appearance: AppearancePalette,
    wide: Boolean,
    modifier: Modifier,
) {
    val colors = sceneColors(appearance)
    BoxWithConstraints(modifier.clipToBounds().background(colors.deep)) {
        val height = maxHeight
        val width = maxWidth
        VersoScene(appearance, Modifier.fillMaxWidth().height(height * 1.14f))
        val coverHeight = if (wide) minOf(height * 0.5f, width * 0.55f) else height * 0.57f
        val coverWidth = coverHeight * (2f / 3f)
        val top = height * 0.23f
        val sideDrop = coverHeight * 0.06f
        WelcomeCover(
            style = CoverStyle.Amber,
            modifier = Modifier
                .align(Alignment.TopCenter)
                .offset(x = -(coverWidth * 0.6f), y = top + sideDrop)
                .size(coverWidth, coverHeight)
                .graphicsLayer { rotationZ = -17f },
        )
        WelcomeCover(
            style = CoverStyle.Green,
            modifier = Modifier
                .align(Alignment.TopCenter)
                .offset(x = coverWidth * 0.6f, y = top + sideDrop)
                .size(coverWidth, coverHeight)
                .graphicsLayer { rotationZ = 17f },
        )
        WelcomeCover(
            style = CoverStyle.Plum,
            modifier = Modifier
                .align(Alignment.TopCenter)
                .offset(y = top)
                .size(coverWidth, coverHeight),
        )
    }
}

@Composable
private fun WelcomeSection(
    onChooseFolder: () -> Unit,
    modifier: Modifier,
    horizontal: Dp,
    vertical: Dp,
) {
    Column(modifier.padding(horizontal = horizontal, vertical = vertical)) {
        Text(
            "Verso",
            style = MaterialTheme.typography.displaySmall,
            color = MaterialTheme.colorScheme.primary,
        )
        Text(
            tr("first-launch-title"),
            Modifier.padding(top = Space.m).semantics { heading() },
            style = MaterialTheme.typography.headlineLarge.copy(
                fontSize = 30.sp,
                lineHeight = 36.sp,
                letterSpacing = (-0.045).em,
            ),
            color = MaterialTheme.colorScheme.onSurface,
        )
        Text(
            tr("first-launch-welcome-body"),
            Modifier.padding(top = Space.s, bottom = Space.xl),
            style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 24.sp),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        VersoButton(
            label = tr("first-launch-choose-folder"),
            secondary = false,
            icon = VersoIcons.Folder,
            onClick = onChooseFolder,
        )
    }
}

private enum class CoverStyle { Amber, Green, Plum }

@Composable
private fun WelcomeCover(style: CoverStyle, modifier: Modifier) {
    val (base, accent, light) = when (style) {
        CoverStyle.Amber -> Triple(Color(0xFFE47E4A), Color(0xFF6C2C21), Color(0xFFFFDAaa))
        CoverStyle.Green -> Triple(Color(0xFF439583), Color(0xFF133D3B), Color(0xFFBCE8CA))
        CoverStyle.Plum -> Triple(Color(0xFFA269AA), Color(0xFF41224E), Color(0xFFE5C1ED))
    }
    val shape = RoundedCornerShape(topStart = 3.dp, topEnd = 9.dp, bottomEnd = 9.dp, bottomStart = 3.dp)
    Box(
        modifier
            .shadow(8.dp, shape, clip = false)
            .clip(shape)
            .background(base),
    ) {
        Canvas(Modifier.fillMaxSize()) {
            drawRect(light.copy(alpha = 0.5f), topLeft = Offset(0f, size.height * 0.62f), size = Size(size.width, size.height * 0.38f))
            drawCircle(accent.copy(alpha = 0.85f), radius = size.width * 0.24f, center = Offset(size.width * 0.68f, size.height * 0.28f))
            val hill = Path().apply {
                moveTo(0f, size.height * 0.68f)
                cubicTo(size.width * 0.35f, size.height * 0.48f, size.width * 0.62f, size.height * 0.82f, size.width, size.height * 0.58f)
                lineTo(size.width, size.height)
                lineTo(0f, size.height)
                close()
            }
            drawPath(hill, accent)
            val rule = size.width * 0.08f
            drawRect(accent.copy(alpha = 0.9f), topLeft = Offset(rule, size.height * 0.12f), size = Size(size.width * 0.54f, size.height * 0.025f))
            drawRect(accent.copy(alpha = 0.55f), topLeft = Offset(rule, size.height * 0.17f), size = Size(size.width * 0.34f, size.height * 0.02f))
            drawRect(accent.copy(alpha = 0.7f), topLeft = Offset(rule, size.height * 0.88f), size = Size(size.width * 0.26f, size.height * 0.02f))
        }
    }
}
