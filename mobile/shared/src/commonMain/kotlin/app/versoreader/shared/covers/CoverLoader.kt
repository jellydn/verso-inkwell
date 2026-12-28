package app.versoreader.shared.covers

import app.versoreader.shared.core.StorytellerCoverResult
import app.versoreader.shared.core.VersoCore
import coil3.decode.ImageSource
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okio.Buffer
import okio.FileSystem
import okio.Path

/** Matches the core store's sharded cover cache. Reject invalid keys before either lookup. */
internal fun CoverKey.pathIn(filesDir: Path): Path? {
    if (key.length < 2 || !key.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) return null
    val name = if (small) "$key-s.png" else "$key.png"
    return filesDir / "verso" / "covers" / key.take(2) / name
}

/** Library thumbnails are already on disk. Only misses and generated or remote art need the core. */
class CoverLoader(private val core: VersoCore) {
    internal suspend fun thumbnail(cover: CoverKey, filesDir: Path, fs: FileSystem): ImageSource? {
        val path = cover.pathIn(filesDir) ?: return null
        return withContext(Dispatchers.IO) {
            if (fs.metadataOrNull(path)?.isRegularFile == true) {
                ImageSource(path, fs)
            } else {
                val bytes = bounded { core.library.requestCover(cover.key, cover.small) } ?: return@withContext null
                ImageSource(Buffer().write(bytes), fs)
            }
        }
    }

    /** Loads the player's large cover of [bookId], or null when unavailable. */
    suspend fun loadPlayer(bookId: String): ByteArray? = bounded { core.library.requestPlayerCover(bookId) }

    /** Loads a Storyteller catalog cover thumbnail for [bookUuid], or null when unavailable. */
    suspend fun loadStoryteller(bookUuid: String, audiobook: Boolean, size: Int): ByteArray? =
        bounded {
            when (val result = core.storyteller.fetchCover(bookUuid, audiobook, size)) {
                is StorytellerCoverResult.Image -> result.bytes
                is StorytellerCoverResult.Failed -> null
            }
        }

    private suspend fun bounded(request: suspend () -> ByteArray?): ByteArray? =
        try {
            withTimeoutOrNull(COVER_TIMEOUT_MS) { request() }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            null
        }

    private companion object {
        const val COVER_TIMEOUT_MS = 15_000L
    }
}
