package app.versoreader.shared.playback

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.ParserException
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.container.OpusUtil
import androidx.media3.extractor.AacUtil
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorInput
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.SeekPoint
import androidx.media3.extractor.SniffFailure
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.mp4.FragmentedMp4Extractor
import androidx.media3.extractor.mp4.Mp4Extractor
import androidx.media3.extractor.mp4.Sniffer
import androidx.media3.extractor.text.SubtitleParser
import java.io.EOFException
import uniffi.verso_mobile.Mp4AudioCodec
import uniffi.verso_mobile.Mp4Index
import uniffi.verso_mobile.Mp4IndexException
import uniffi.verso_mobile.Mp4MoovBuilder
import uniffi.verso_mobile.Mp4Sample
import uniffi.verso_mobile.Mp4TrackInfo

/**
 * Thin Media3 [Extractor] backed by `verso-core`'s compact [Mp4Index] (~2 B/sample instead of
 * stock [Mp4Extractor]'s ~32 B/sample).
 *
 * Threading: this extractor owns its UniFFI [Mp4Index] (and transient [Mp4MoovBuilder]) directly
 * on ExoPlayer's playback/loader thread — it never touches `BridgeDispatcher`, `Store`, or any core
 * worker. [release] and every error/fallback path always close the native handle immediately.
 * [CompactSeekMap.getSeekPoints] may be queried from the playback thread while [read] runs on the
 * loader thread, so [indexLock] synchronizes [Mp4Index.seekPoint] against [closeIndex] while
 * keeping the streaming cursor strictly owned by the loader thread.
 */
@OptIn(UnstableApi::class)
internal class CompactMp4Extractor(
    private val createBuilder: (UInt) -> Mp4MoovBuilder = { Mp4MoovBuilder(it) },
    private val fallbackMp4: () -> Extractor = {
        Mp4Extractor(SubtitleParser.Factory.UNSUPPORTED, Mp4Extractor.FLAG_DISABLE_ARTWORK_METADATA)
    },
    private val fallbackFragmented: () -> Extractor = {
        FragmentedMp4Extractor(SubtitleParser.Factory.UNSUPPORTED)
    },
) : Extractor {
    private val headerScratch = ByteArray(16)
    private val indexLock = Any()

    private var lastSniffFailures: List<SniffFailure> = emptyList()
    private var extractorOutput: ExtractorOutput? = null
    private var trackOutput: TrackOutput? = null
    private var delegate: Extractor? = null

    private var index: Mp4Index? = null
    private var pendingSeekTimeUs: Long = 0L
    private var expectedBoxOffset: Long = 0L
    private var topLevelBoxesScanned: Int = 0

    private var batch: List<Mp4Sample> = emptyList()
    private var batchPos: Int = 0
    private var sampleBytesWritten: Int = 0

    override fun sniff(input: ExtractorInput): Boolean {
        val failure = Sniffer.sniffUnfragmented(input)
        lastSniffFailures = if (failure == null) emptyList() else listOf(failure)
        return failure == null
    }

    override fun getSniffFailureDetails(): List<SniffFailure> = lastSniffFailures

    override fun getUnderlyingImplementation(): Extractor = delegate?.underlyingImplementation ?: this

    override fun init(output: ExtractorOutput) {
        extractorOutput = output
    }

    override fun read(input: ExtractorInput, seekPosition: PositionHolder): Int {
        delegate?.let { return it.read(input, seekPosition) }
        return if (index == null) scanForMoov(input, seekPosition) else readSample(input, seekPosition)
    }

    override fun seek(position: Long, timeUs: Long) {
        val activeDelegate = delegate
        if (activeDelegate != null) {
            activeDelegate.seek(position, timeUs)
            return
        }
        batch = emptyList()
        batchPos = 0
        sampleBytesWritten = 0
        val current = synchronized(indexLock) { index }
        if (current != null) {
            current.seekCursor(timeUs.coerceAtLeast(0L))
        } else {
            pendingSeekTimeUs = timeUs.coerceAtLeast(0L)
            if (position == 0L) {
                expectedBoxOffset = 0L
                topLevelBoxesScanned = 0
            }
        }
    }

    override fun release() {
        closeIndex()
        delegate?.release()
        delegate = null
        trackOutput = null
        extractorOutput = null
        pendingSeekTimeUs = 0L
        expectedBoxOffset = 0L
        topLevelBoxesScanned = 0
        batch = emptyList()
        batchPos = 0
        sampleBytesWritten = 0
    }

    private fun scanForMoov(input: ExtractorInput, seekPosition: PositionHolder): Int {
        if (input.position != expectedBoxOffset) {
            seekPosition.position = expectedBoxOffset
            return Extractor.RESULT_SEEK
        }
        while (topLevelBoxesScanned < MAX_TOP_LEVEL_BOXES) {
            topLevelBoxesScanned++
            val boxStart = input.position
            val hasHeader = try {
                input.readFully(headerScratch, 0, 8, /* allowEndOfInput = */ true)
            } catch (_: EOFException) {
                return delegateTo(fragmented = false, seekPosition = seekPosition)
            }
            if (!hasHeader) return delegateTo(fragmented = false, seekPosition = seekPosition)

            val size32 = readUnsignedIntBE(headerScratch, 0)
            val boxType = readIntBE(headerScratch, 4)
            var headerBytes = 8L
            val boxSize: Long = when (size32) {
                1L -> {
                    val hasLarge = try {
                        input.readFully(headerScratch, 8, 8, /* allowEndOfInput = */ true)
                    } catch (_: EOFException) {
                        return delegateTo(fragmented = false, seekPosition = seekPosition)
                    }
                    if (!hasLarge) return delegateTo(fragmented = false, seekPosition = seekPosition)
                    headerBytes = 16L
                    readLongBE(headerScratch, 8)
                }
                0L -> {
                    val fileLen = input.length
                    if (fileLen == C.LENGTH_UNSET.toLong()) {
                        return delegateTo(fragmented = false, seekPosition = seekPosition)
                    }
                    fileLen - boxStart
                }
                else -> size32
            }
            if (boxSize < headerBytes || boxSize > Long.MAX_VALUE - boxStart) {
                return delegateTo(fragmented = false, seekPosition = seekPosition)
            }
            val nextBoxOffset = boxStart + boxSize
            val fileLen = input.length
            if (fileLen != C.LENGTH_UNSET.toLong() && nextBoxOffset > fileLen) {
                return delegateTo(fragmented = false, seekPosition = seekPosition)
            }
            val bodySize = boxSize - headerBytes

            when (boxType) {
                TYPE_MOOF -> return delegateTo(fragmented = true, seekPosition = seekPosition)
                TYPE_MOOV -> return handleMoov(input, bodySize, seekPosition)
                else -> {
                    if (fileLen != C.LENGTH_UNSET.toLong() && nextBoxOffset == fileLen) {
                        return delegateTo(fragmented = false, seekPosition = seekPosition)
                    }
                    if (bodySize <= MAX_IN_PLACE_SKIP) {
                        if (bodySize > 0L) {
                            try {
                                input.skipFully(bodySize.toInt())
                            } catch (_: EOFException) {
                                return delegateTo(fragmented = false, seekPosition = seekPosition)
                            }
                        }
                        expectedBoxOffset = nextBoxOffset
                    } else {
                        expectedBoxOffset = nextBoxOffset
                        seekPosition.position = nextBoxOffset
                        return Extractor.RESULT_SEEK
                    }
                }
            }
        }
        return delegateTo(fragmented = false, seekPosition = seekPosition)
    }

    private fun handleMoov(input: ExtractorInput, bodySize: Long, seekPosition: PositionHolder): Int {
        if (bodySize <= 0L || bodySize > MAX_MOOV_BYTES) {
            return delegateTo(fragmented = false, seekPosition = seekPosition)
        }
        val parsed = when (val result = readAndParseMoov(input, bodySize.toInt())) {
            is MoovResult.Ok -> result.index
            MoovResult.Fragmented -> return delegateTo(fragmented = true, seekPosition = seekPosition)
            MoovResult.Fallback -> return delegateTo(fragmented = false, seekPosition = seekPosition)
        }
        var committed = false
        try {
            val info = parsed.info()
            val format = if (info.sampleCount > 0 && info.durationUs >= 0L) buildFormat(info) else null
            if (format == null) {
                return delegateTo(fragmented = false, seekPosition = seekPosition)
            }
            if (pendingSeekTimeUs > 0L) {
                parsed.seekCursor(pendingSeekTimeUs)
                pendingSeekTimeUs = 0L
            }
            val output = checkNotNull(extractorOutput) { "init() must be called before read()" }
            synchronized(indexLock) {
                index = parsed
            }
            committed = true
            val track = output.track(0, C.TRACK_TYPE_AUDIO)
            track.durationUs(info.durationUs)
            track.format(format)
            output.endTracks()
            output.seekMap(CompactSeekMap(info.durationUs))
            trackOutput = track
            return Extractor.RESULT_CONTINUE
        } finally {
            if (!committed) parsed.close()
        }
    }

    private fun readAndParseMoov(input: ExtractorInput, bodySize: Int): MoovResult {
        val builder = try {
            createBuilder(bodySize.toUInt())
        } catch (_: Mp4IndexException.Fragmented) {
            return MoovResult.Fragmented
        } catch (_: Mp4IndexException) {
            return MoovResult.Fallback
        }
        try {
            val chunkSize = minOf(bodySize, MOOV_CHUNK_BYTES)
            val chunk = ByteArray(chunkSize)
            var remaining = bodySize
            while (remaining > 0) {
                val toRead = minOf(remaining, chunkSize)
                val ok = try {
                    input.readFully(chunk, 0, toRead, /* allowEndOfInput = */ true)
                } catch (_: EOFException) {
                    return MoovResult.Fallback
                }
                if (!ok) return MoovResult.Fallback
                val slice = if (toRead == chunk.size) chunk else chunk.copyOf(toRead)
                builder.append(slice)
                remaining -= toRead
            }
            return MoovResult.Ok(builder.finish())
        } catch (_: Mp4IndexException.Fragmented) {
            return MoovResult.Fragmented
        } catch (_: Mp4IndexException) {
            return MoovResult.Fallback
        } finally {
            builder.close()
        }
    }

    private fun readSample(input: ExtractorInput, seekPosition: PositionHolder): Int {
        if (batchPos >= batch.size) {
            val current = checkNotNull(index)
            batch = current.nextSamples(BATCH_SIZE)
            batchPos = 0
            if (batch.isEmpty()) return Extractor.RESULT_END_OF_INPUT
        }
        val sample = batch[batchPos]
        val expectedPosition = sample.offset + sampleBytesWritten
        if (input.position != expectedPosition) {
            val skip = expectedPosition - input.position
            if (skip in 1L..MAX_IN_PLACE_SKIP) {
                input.skipFully(skip.toInt())
            } else {
                seekPosition.position = expectedPosition
                return Extractor.RESULT_SEEK
            }
        }
        val output = checkNotNull(trackOutput)
        while (sampleBytesWritten < sample.size) {
            val remaining = sample.size - sampleBytesWritten
            val written = output.sampleData(input, remaining, /* allowEndOfInput = */ false)
            if (written <= 0) throw EOFException("Unexpected end of MP4 audio sample")
            sampleBytesWritten += written
        }
        output.sampleMetadata(
            sample.ptsUs,
            C.BUFFER_FLAG_KEY_FRAME,
            sample.size,
            0,
            null,
        )
        batchPos++
        sampleBytesWritten = 0
        return Extractor.RESULT_CONTINUE
    }

    private fun delegateTo(fragmented: Boolean, seekPosition: PositionHolder): Int {
        closeIndex()
        pendingSeekTimeUs = 0L
        expectedBoxOffset = 0L
        topLevelBoxesScanned = 0
        batch = emptyList()
        batchPos = 0
        sampleBytesWritten = 0
        val fallback = if (fragmented) fallbackFragmented() else fallbackMp4()
        val output = checkNotNull(extractorOutput) { "init() must be called before read()" }
        fallback.init(output)
        delegate = fallback
        seekPosition.position = 0L
        return Extractor.RESULT_SEEK
    }

    private fun closeIndex() {
        synchronized(indexLock) {
            index?.close()
            index = null
        }
    }

    private inner class CompactSeekMap(private val durationUs: Long) : SeekMap {
        override fun isSeekable(): Boolean = true
        override fun getDurationUs(): Long = durationUs
        override fun getSeekPoints(timeUs: Long): SeekMap.SeekPoints {
            val clamped = timeUs.coerceAtLeast(0L)
            val point = synchronized(indexLock) { index?.seekPoint(clamped) }
                ?: return SeekMap.SeekPoints(SeekPoint.START)
            return SeekMap.SeekPoints(SeekPoint(point.ptsUs, point.offset))
        }
    }

    private sealed interface MoovResult {
        data class Ok(val index: Mp4Index) : MoovResult
        data object Fragmented : MoovResult
        data object Fallback : MoovResult
    }

    internal companion object {
        internal const val MAX_MOOV_BYTES = 64L * 1024 * 1024
        internal const val MOOV_CHUNK_BYTES = 256 * 1024
        internal const val BATCH_SIZE: UInt = 512u
        private const val MAX_IN_PLACE_SKIP = 256L * 1024
        private const val MAX_TOP_LEVEL_BOXES = 1024

        private const val TYPE_MOOV = 0x6D6F6F76 // "moov"
        private const val TYPE_MOOF = 0x6D6F6F66 // "moof"

        private val OPUS_MAGIC = "OpusHead".toByteArray(Charsets.US_ASCII)
        private val FLAC_MAGIC = "fLaC".toByteArray(Charsets.US_ASCII)

        internal fun buildFormat(info: Mp4TrackInfo): Format? {
            val builder = Format.Builder()
                .setId(1)
                .setContainerMimeType(MimeTypes.AUDIO_MP4)
            var applyEncoderDelay = true

            when (info.codec) {
                Mp4AudioCodec.AAC -> {
                    val aac = try {
                        AacUtil.parseAudioSpecificConfig(info.codecConfig)
                    } catch (_: ParserException) {
                        return null
                    } catch (_: IndexOutOfBoundsException) {
                        return null
                    }
                    // Populating `codecs` (e.g. "mp4a.40.2") is required so MimeTypes.getEncoding()
                    // returns a valid AAC encoding and keeps Phase 7b hardware DSP offload active.
                    builder
                        .setSampleMimeType(MimeTypes.AUDIO_AAC)
                        .setCodecs(aac.codecs)
                        .setSampleRate(aac.sampleRateHz)
                        .setChannelCount(aac.channelCount)
                        .setInitializationData(listOf(info.codecConfig))
                }
                Mp4AudioCodec.OPUS -> {
                    if (info.codecConfig.size < 11) return null
                    // Convert MP4 big-endian `dOps` (version 0) to RFC 7845 little-endian
                    // `OpusHead` (version 1) so OpusUtil.buildInitializationData computes the
                    // right pre-skip nanoseconds in CSD-1 and Android's Opus MediaCodec receives
                    // valid little-endian pre-skip, input sample rate, and output gain fields.
                    val header = dopsToOpusHead(info.codecConfig)
                    builder
                        .setSampleMimeType(MimeTypes.AUDIO_OPUS)
                        .setSampleRate(info.sampleRate)
                        .setChannelCount(info.channels)
                        .setInitializationData(OpusUtil.buildInitializationData(header))
                    // Avoid double-trimming when `dOps` already carries non-zero pre-skip in CSD-1.
                    if (OpusUtil.getPreSkipSamples(header) > 0) applyEncoderDelay = false
                }
                Mp4AudioCodec.FLAC -> {
                    if (info.codecConfig.size < 38) return null
                    builder
                        .setSampleMimeType(MimeTypes.AUDIO_FLAC)
                        .setSampleRate(info.sampleRate)
                        .setChannelCount(info.channels)
                        .setInitializationData(listOf(FLAC_MAGIC + info.codecConfig))
                }
                Mp4AudioCodec.ALAC -> {
                    if (info.codecConfig.size < 24) return null
                    val pcm = Util.getPcmEncoding(info.bitsPerSample)
                    builder
                        .setSampleMimeType(MimeTypes.AUDIO_ALAC)
                        .setSampleRate(info.sampleRate)
                        .setChannelCount(info.channels)
                        .setInitializationData(listOf(info.codecConfig))
                    if (pcm != C.ENCODING_INVALID) {
                        builder.setPcmEncoding(pcm)
                    }
                }
                Mp4AudioCodec.MP3 -> {
                    builder
                        .setSampleMimeType(MimeTypes.AUDIO_MPEG)
                        .setSampleRate(info.sampleRate)
                        .setChannelCount(info.channels)
                }
            }

            if (info.maxSampleSize > 0) builder.setMaxInputSize(info.maxSampleSize)
            if (info.avgBitrate > 0) builder.setAverageBitrate(info.avgBitrate)
            if (info.maxBitrate > 0) builder.setPeakBitrate(info.maxBitrate)
            if (applyEncoderDelay && info.encoderDelay > 0) builder.setEncoderDelay(info.encoderDelay)
            if (info.encoderPadding > 0) builder.setEncoderPadding(info.encoderPadding)
            return builder.build()
        }

        private fun dopsToOpusHead(dops: ByteArray): ByteArray {
            val header = ByteArray(OPUS_MAGIC.size + dops.size)
            System.arraycopy(OPUS_MAGIC, 0, header, 0, OPUS_MAGIC.size)
            System.arraycopy(dops, 0, header, OPUS_MAGIC.size, dops.size)
            header[8] = 1
            header[10] = dops[3]
            header[11] = dops[2]
            header[12] = dops[7]
            header[13] = dops[6]
            header[14] = dops[5]
            header[15] = dops[4]
            header[16] = dops[9]
            header[17] = dops[8]
            return header
        }

        private fun readUnsignedIntBE(buf: ByteArray, offset: Int): Long =
            ((buf[offset].toLong() and 0xFF) shl 24) or
                ((buf[offset + 1].toLong() and 0xFF) shl 16) or
                ((buf[offset + 2].toLong() and 0xFF) shl 8) or
                (buf[offset + 3].toLong() and 0xFF)

        private fun readIntBE(buf: ByteArray, offset: Int): Int =
            ((buf[offset].toInt() and 0xFF) shl 24) or
                ((buf[offset + 1].toInt() and 0xFF) shl 16) or
                ((buf[offset + 2].toInt() and 0xFF) shl 8) or
                (buf[offset + 3].toInt() and 0xFF)

        private fun readLongBE(buf: ByteArray, offset: Int): Long =
            (readUnsignedIntBE(buf, offset) shl 32) or readUnsignedIntBE(buf, offset + 4)
    }
}
