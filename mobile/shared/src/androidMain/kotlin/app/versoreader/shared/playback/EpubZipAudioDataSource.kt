package app.versoreader.shared.playback

import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSourceException
import androidx.media3.datasource.DataSpec
import app.versoreader.shared.core.AudioSource
import java.io.File
import java.io.FileInputStream
import java.io.IOException

/** Each Media3 open owns a new descriptor, independent of the reader and any other track. */
@OptIn(UnstableApi::class)
internal class EpubZipAudioDataSource(
    private val context: Context,
    private val track: AudioSource.Zip,
) : BaseDataSource(false) {
    private var input: ZipAudioInput? = null
    private var address: Uri? = null

    override fun open(dataSpec: DataSpec): Long {
        transferInitializing(dataSpec)
        if (dataSpec.position > track.size) {
            throw DataSourceException(PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE)
        }
        val uri = dataSpec.uri
        val cache = File(context.cacheDir, "readaloud-audio")
        val stream = when (val location = track.epub) {
            is AudioSource.File -> FileInputStream(location.path)
            is AudioSource.Document -> {
                val fd = context.contentResolver.openFileDescriptor(uri, "r") ?: throw IOException("No EPUB descriptor")
                ParcelFileDescriptor.AutoCloseInputStream(fd)
            }
        }
        val opened = ZipAudioInput.open(stream, track, cache, dataSpec.position, dataSpec.length)
        input = opened
        address = uri
        transferStarted(dataSpec)
        return if (dataSpec.length == C.LENGTH_UNSET.toLong()) opened.remaining else dataSpec.length
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        val count = checkNotNull(input).read(buffer, offset, length)
        if (count > 0) bytesTransferred(count)
        return count
    }

    override fun getUri(): Uri? = address

    override fun close() {
        val opened = input ?: return
        input = null
        address = null
        try {
            opened.close()
        } finally {
            transferEnded()
        }
    }
}
