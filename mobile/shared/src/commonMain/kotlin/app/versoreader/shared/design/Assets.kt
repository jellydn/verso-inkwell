package app.versoreader.shared.design

import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.ImageBitmap

/** Decodes a bundled asset image once per path, returning null when unavailable. */
@Composable
internal expect fun rememberAssetImage(assetPath: String): ImageBitmap?
