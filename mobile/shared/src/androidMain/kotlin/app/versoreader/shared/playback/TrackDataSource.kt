package app.versoreader.shared.playback

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.PlaybackException
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.ContentDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSourceException
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.FileDataSource
import androidx.media3.datasource.TransferListener
import app.versoreader.shared.core.AudioSource
import java.io.File
import java.io.IOException

/**
 * Reads one track, and nothing else: the address in a request is ignored. A document that several
 * chosen folders reach is read through the first that opens it, as one folder's access may be gone.
 */
@OptIn(UnstableApi::class)
internal class TrackDataSource(private val places: Places) : DataSource {
    /** Shared by a track's reads, so that the later ones begin with the address that worked. */
    internal class Places(private val addresses: List<Uri>, val open: (Uri) -> DataSource) {
        @Volatile
        private var worked = 0

        fun inOrder(): List<Int> = listOf(worked) + (addresses.indices - worked)

        operator fun get(index: Int): Uri? = addresses.getOrNull(index)

        fun worked(index: Int) {
            worked = index
        }
    }

    class Factory(context: Context, source: AudioSource) : DataSource.Factory {
        // Media3 makes a factory for every entry. Parse SAF routes only for tracks it reads.
        private val places by lazy {
            val zip = source as? AudioSource.Zip
            val location = zip?.epub ?: source as AudioSource.Location
            val addresses = when (location) {
                is AudioSource.File -> listOf(Uri.fromFile(File(location.path)))
                is AudioSource.Document -> location.uris.map(Uri::parse).filter { it.scheme == ContentResolver.SCHEME_CONTENT }
            }
            Places(addresses) {
                when {
                    zip != null -> EpubZipAudioDataSource(context, zip)
                    location is AudioSource.File -> FileDataSource()
                    else -> ContentDataSource(context)
                }
            }
        }

        override fun createDataSource(): DataSource = TrackDataSource(places)
    }

    private val listeners = mutableListOf<TransferListener>()
    private var opened: DataSource? = null

    override fun addTransferListener(transferListener: TransferListener) {
        listeners += transferListener
    }

    override fun open(dataSpec: DataSpec): Long {
        var failure: IOException? = null
        for (index in places.inOrder()) {
            val address = places[index] ?: continue
            val source = places.open(address)
            listeners.forEach(source::addTransferListener)
            try {
                val length = source.open(dataSpec.buildUpon().setUri(address).build())
                places.worked(index)
                opened = source
                return length
            } catch (e: IOException) {
                source.closeQuietly()
                // The file is there; it is only shorter than thought.
                if (DataSourceException.isCausedByPositionOutOfRange(e)) throw e
                failure = failure ?: e
            } catch (e: SecurityException) {
                source.closeQuietly()
                failure = failure ?: DataSourceException(e, PlaybackException.ERROR_CODE_IO_NO_PERMISSION)
            }
        }
        throw failure ?: DataSourceException(PlaybackException.ERROR_CODE_IO_FILE_NOT_FOUND)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int =
        checkNotNull(opened) { "not open" }.read(buffer, offset, length)

    override fun getUri(): Uri? = opened?.uri

    override fun close() {
        val source = opened
        opened = null
        source?.close()
    }

    private fun DataSource.closeQuietly() = try {
        close()
    } catch (_: IOException) {
    }
}
