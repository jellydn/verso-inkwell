package app.versoreader.shared.playback

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.mp4.FragmentedMp4Extractor
import androidx.media3.extractor.mp4.Mp4Extractor
import app.versoreader.shared.core.AudioSource
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.util.zip.CRC32
import java.util.zip.Deflater
import java.util.zip.DeflaterOutputStream
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import uniffi.verso_mobile.Mp4AudioCodec
import uniffi.verso_mobile.Mp4Index
import uniffi.verso_mobile.Mp4IndexException
import uniffi.verso_mobile.Mp4MoovBuilder
import uniffi.verso_mobile.Mp4Sample
import uniffi.verso_mobile.Mp4SeekPoint
import uniffi.verso_mobile.Mp4TrackInfo
import uniffi.verso_mobile.NoHandle

@OptIn(UnstableApi::class)
class CompactMp4ExtractorTest {
    private val tempDir = Files.createTempDirectory("compact-mp4-test").toFile()

    @BeforeTest
    fun configureMedia3ForHostJvm() {
        // Media3 1.11.2's ParsableByteArray checks Build.FINGERPRINT (null under Android's host stub jar)
        // unless legacy-method limit enforcement is configured explicitly.
        ParsableByteArray.setShouldEnforceLimitOnLegacyMethods(true)
    }

    @AfterTest
    fun clean() {
        tempDir.deleteRecursively()
    }

    // -----------------------------------------------------------------------
    // Stand-in UniFFI objects mirroring verso-mobile's Mp4MoovBuilder/Mp4Index
    // -----------------------------------------------------------------------

    private class FakeMp4Index(
        private val trackInfo: Mp4TrackInfo,
        private val samples: List<Mp4Sample>,
    ) : Mp4Index(NoHandle) {
        private var cursor = 0
        var closed = false
            private set
        var seekPointCalls = 0
            private set
        var nextSamplesCalls = 0
            private set

        override fun info(): Mp4TrackInfo = trackInfo

        override fun durationUs(): Long = trackInfo.durationUs

        override fun seekPoint(timeUs: Long): Mp4SeekPoint {
            seekPointCalls++
            val idx = findSampleAtOrBefore(timeUs)
            val s = samples[idx]
            return Mp4SeekPoint(idx, s.offset, s.ptsUs)
        }

        override fun seekCursor(timeUs: Long): Mp4SeekPoint {
            val idx = findSampleAtOrBefore(timeUs)
            cursor = idx
            val s = samples[idx]
            return Mp4SeekPoint(idx, s.offset, s.ptsUs)
        }

        override fun resetCursor(sampleIndex: Int): Boolean {
            if (sampleIndex !in 0..samples.size) return false
            cursor = sampleIndex
            return true
        }

        override fun nextSamples(maxCount: UInt): List<Mp4Sample> {
            nextSamplesCalls++
            if (cursor >= samples.size) return emptyList()
            val end = minOf(samples.size, cursor + maxCount.toInt())
            val slice = samples.subList(cursor, end).toList()
            cursor = end
            return slice
        }

        override fun close() {
            closed = true
        }

        private fun findSampleAtOrBefore(timeUs: Long): Int {
            val clamped = timeUs.coerceAtLeast(0L)
            var found = 0
            for (i in samples.indices) {
                if (samples[i].ptsUs <= clamped) found = i else break
            }
            return found
        }
    }

    private class FakeMoovBuilder(
        private val onFinish: (ByteArray) -> Mp4Index,
    ) : Mp4MoovBuilder(NoHandle) {
        private val out = ByteArrayOutputStream()
        val chunkSizes = mutableListOf<Int>()
        var closed = false
            private set

        override fun append(chunk: ByteArray) {
            chunkSizes += chunk.size
            out.write(chunk)
        }

        override fun finish(): Mp4Index = onFinish(out.toByteArray())

        override fun close() {
            closed = true
        }
    }

    // -----------------------------------------------------------------------
    // Recording ExtractorOutput & TrackOutput + seekable source harness
    // -----------------------------------------------------------------------

    private data class RecordedSample(val ptsUs: Long, val flags: Int, val bytes: ByteArray)

    private class RecordingTrackOutput : TrackOutput {
        var format: Format? = null
        var reportedDurationUs: Long = C.TIME_UNSET
        val samples = mutableListOf<RecordedSample>()
        private val pending = ByteArrayOutputStream()

        override fun durationUs(durationUs: Long) {
            reportedDurationUs = durationUs
        }

        override fun format(format: Format) {
            this.format = format
        }

        override fun sampleData(
            input: DataReader,
            length: Int,
            allowEndOfInput: Boolean,
            sampleDataPart: Int,
        ): Int {
            val buf = ByteArray(minOf(length, 17)) // intentionally short chunks to exercise partial-read loops
            val n = input.read(buf, 0, buf.size)
            if (n == C.RESULT_END_OF_INPUT) {
                if (allowEndOfInput) return C.RESULT_END_OF_INPUT
                throw EOFException()
            }
            pending.write(buf, 0, n)
            return n
        }

        override fun sampleData(data: ParsableByteArray, length: Int, sampleDataPart: Int) {
            val buf = ByteArray(length)
            data.readBytes(buf, 0, length)
            pending.write(buf)
        }

        override fun sampleMetadata(
            timeUs: Long,
            flags: Int,
            size: Int,
            offset: Int,
            cryptoData: TrackOutput.CryptoData?,
        ) {
            val all = pending.toByteArray()
            pending.reset()
            val end = all.size - offset
            val start = (end - size).coerceAtLeast(0)
            samples += RecordedSample(timeUs, flags, all.copyOfRange(start, end))
        }
    }

    private class RecordingExtractorOutput : ExtractorOutput {
        val tracks = linkedMapOf<Int, RecordingTrackOutput>()
        var endedTracks = false
        var seekMap: SeekMap? = null

        override fun track(id: Int, type: Int): TrackOutput =
            tracks.getOrPut(id) { RecordingTrackOutput() }

        override fun endTracks() {
            endedTracks = true
        }

        override fun seekMap(seekMap: SeekMap) {
            this.seekMap = seekMap
        }
    }

    private interface SeekableSource {
        val length: Long
        fun openAt(position: Long): DataReader
        fun close() = Unit
    }

    /** File-backed source (local file path, matching FileDataSource). */
    private class LocalFileSource(private val file: File) : SeekableSource {
        private var raf: RandomAccessFile? = null
        override val length: Long get() = file.length()
        override fun openAt(position: Long): DataReader {
            raf?.close()
            val handle = RandomAccessFile(file, "r").apply { seek(position) }
            raf = handle
            return DataReader { buffer, offset, readLength ->
                val n = handle.read(buffer, offset, readLength)
                if (n < 0) C.RESULT_END_OF_INPUT else n
            }
        }

        override fun close() {
            raf?.close()
            raf = null
        }
    }

    /** Simulates a SAF / content:// DataSource and records all byte ranges read. */
    private class TrackedSafSource(private val bytes: ByteArray) : SeekableSource {
        var openCount = 0
            private set
        val readRanges = mutableListOf<LongRange>()
        override val length: Long get() = bytes.size.toLong()

        override fun openAt(position: Long): DataReader {
            openCount++
            var pos = position.toInt()
            return DataReader { buffer, offset, readLength ->
                if (pos >= bytes.size) return@DataReader C.RESULT_END_OF_INPUT
                val n = minOf(readLength, bytes.size - pos)
                System.arraycopy(bytes, pos, buffer, offset, n)
                readRanges += pos.toLong() until (pos + n).toLong()
                pos += n
                n
            }
        }
    }

    /** EPUB ZIP source using the real ZipAudioInput (stored or deflated entry). */
    private class ZipSource(
        private val archive: File,
        private val track: AudioSource.Zip,
        private val cacheDir: File,
    ) : SeekableSource {
        private var current: ZipAudioInput? = null
        override val length: Long get() = track.size
        override fun openAt(position: Long): DataReader {
            current?.close()
            val opened = ZipAudioInput.open(archive.inputStream(), track, cacheDir, position)
            current = opened
            return DataReader { buffer, offset, readLength ->
                val n = opened.read(buffer, offset, readLength)
                if (n < 0) C.RESULT_END_OF_INPUT else n
            }
        }

        override fun close() {
            current?.close()
            current = null
        }
    }

    /** Runs Media3's standard ExtractorInput + RESULT_SEEK extraction loop. */
    private fun driveExtractor(
        extractor: Extractor,
        source: SeekableSource,
        output: RecordingExtractorOutput,
        startPosition: Long = 0L,
        maxReads: Int = 10_000,
    ) {
        var position = startPosition
        var input = DefaultExtractorInput(source.openAt(position), position, source.length)
        val holder = PositionHolder()
        var steps = 0
        while (steps++ < maxReads) {
            when (val res = extractor.read(input, holder)) {
                Extractor.RESULT_CONTINUE -> Unit
                Extractor.RESULT_SEEK -> {
                    position = holder.position
                    input = DefaultExtractorInput(source.openAt(position), position, source.length)
                }
                Extractor.RESULT_END_OF_INPUT -> return
                else -> error("Unexpected Extractor.ReadResult: $res")
            }
        }
        error("Extractor exceeded $maxReads read steps")
    }

    // -----------------------------------------------------------------------
    // Minimal real ISO BMFF / MP4 / fMP4 byte builders
    // -----------------------------------------------------------------------

    private fun box(type: String, body: ByteArray): ByteArray {
        val out = ByteBuffer.allocate(8 + body.size)
        out.putInt(8 + body.size)
        out.put(type.toByteArray(Charsets.US_ASCII))
        out.put(body)
        return out.array()
    }

    private fun largeBox(type: String, body: ByteArray): ByteArray {
        val out = ByteBuffer.allocate(16 + body.size)
        out.putInt(1)
        out.put(type.toByteArray(Charsets.US_ASCII))
        out.putLong(16L + body.size)
        out.put(body)
        return out.array()
    }

    private fun fullBox(type: String, version: Int, flags: Int, body: ByteArray): ByteArray {
        val payload = ByteBuffer.allocate(4 + body.size)
        payload.putInt((version shl 24) or (flags and 0x00FFFFFF))
        payload.put(body)
        return box(type, payload.array())
    }

    private fun concat(vararg chunks: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        for (c in chunks) out.write(c)
        return out.toByteArray()
    }

    private fun ftypBox(majorBrand: String = "M4B "): ByteArray =
        box("ftyp", concat(majorBrand.toByteArray(Charsets.US_ASCII), byteArrayOf(0, 0, 0, 0), "isomM4B mp42".toByteArray(Charsets.US_ASCII)))

    /** Builds a valid AAC-LC 44.1 kHz stereo esds box (ASC = 0x12, 0x10). */
    private fun aacEsdsBox(asc: ByteArray = byteArrayOf(0x12, 0x10)): ByteArray {
        val dsi = concat(byteArrayOf(0x05, asc.size.toByte()), asc)
        val dcd = ByteBuffer.allocate(13 + dsi.size).apply {
            put(0x40) // MPEG-4 Audio
            put(0x15)
            put(0); put(0); put(0)
            putInt(96_000) // maxBitrate
            putInt(64_000) // avgBitrate
            put(dsi)
        }.array()
        val es = concat(byteArrayOf(0, 1, 0, 0x04, dcd.size.toByte()), dcd)
        val body = concat(byteArrayOf(0x03, es.size.toByte()), es)
        return fullBox("esds", 0, 0, body)
    }

    private fun aacTrackBox(
        trackId: Int,
        sampleSizes: IntArray,
        chunkOffset: Int,
        sampleDelta: Int = 1024,
        timescale: Int = 44_100,
    ): ByteArray {
        val duration = sampleSizes.size * sampleDelta
        val tkhd = ByteBuffer.allocate(80).apply {
            putInt(0); putInt(0)
            putInt(trackId)
            putInt(0)
            putInt(duration)
            position(72)
        }.array()
        val tkhdBox = fullBox("tkhd", 0, 3, tkhd)

        val mdhd = ByteBuffer.allocate(20).apply {
            putInt(0); putInt(0)
            putInt(timescale)
            putInt(duration)
            putShort(0x55C4.toShort())
            putShort(0)
        }.array()
        val mdhdBox = fullBox("mdhd", 0, 0, mdhd)

        val hdlr = concat(ByteArray(4), "soun".toByteArray(Charsets.US_ASCII), ByteArray(13))
        val hdlrBox = fullBox("hdlr", 0, 0, hdlr)

        val smhdBox = fullBox("smhd", 0, 0, ByteArray(4))
        val urlBox = fullBox("url ", 0, 1, ByteArray(0))
        val dref = ByteBuffer.allocate(4 + urlBox.size).apply {
            putInt(1); put(urlBox)
        }.array()
        val dinfBox = box("dinf", fullBox("dref", 0, 0, dref))

        val esds = aacEsdsBox()
        val mp4aBody = ByteBuffer.allocate(28 + esds.size).apply {
            position(6)
            putShort(1) // data_reference_index
            position(16)
            putShort(2) // channels
            putShort(16) // bits
            putShort(0); putShort(0)
            putInt(timescale shl 16)
            put(esds)
        }.array()
        val mp4aBox = box("mp4a", mp4aBody)
        val stsdBox = fullBox("stsd", 0, 0, concat(ByteBuffer.allocate(4).putInt(1).array(), mp4aBox))

        val sttsBody = if (sampleSizes.isEmpty()) {
            ByteBuffer.allocate(4).putInt(0).array()
        } else {
            ByteBuffer.allocate(12).putInt(1).putInt(sampleSizes.size).putInt(sampleDelta).array()
        }
        val sttsBox = fullBox("stts", 0, 0, sttsBody)

        val stscBody = if (sampleSizes.isEmpty()) {
            ByteBuffer.allocate(4).putInt(0).array()
        } else {
            ByteBuffer.allocate(16).putInt(1).putInt(1).putInt(sampleSizes.size).putInt(1).array()
        }
        val stscBox = fullBox("stsc", 0, 0, stscBody)

        val stszBody = ByteBuffer.allocate(8 + sampleSizes.size * 4).apply {
            putInt(0)
            putInt(sampleSizes.size)
            for (s in sampleSizes) putInt(s)
        }.array()
        val stszBox = fullBox("stsz", 0, 0, stszBody)

        val stcoBody = if (sampleSizes.isEmpty()) {
            ByteBuffer.allocate(4).putInt(0).array()
        } else {
            ByteBuffer.allocate(8).putInt(1).putInt(chunkOffset).array()
        }
        val stcoBox = fullBox("stco", 0, 0, stcoBody)

        val stbl = box("stbl", concat(stsdBox, sttsBox, stscBox, stszBox, stcoBox))
        val minf = box("minf", concat(smhdBox, dinfBox, stbl))
        val mdia = box("mdia", concat(mdhdBox, hdlrBox, minf))
        return box("trak", concat(tkhdBox, mdia))
    }

    private fun mvhdBox(timescale: Int = 44_100, duration: Int = 4096): ByteArray {
        val body = ByteBuffer.allocate(96).apply {
            putInt(0); putInt(0)
            putInt(timescale)
            putInt(duration)
            putInt(0x00010000) // rate 1.0
            putShort(0x0100) // volume 1.0
            position(32)
            putInt(0x00010000); putInt(0); putInt(0)
            putInt(0); putInt(0x00010000); putInt(0)
            putInt(0); putInt(0); putInt(0x40000000)
            position(92)
            putInt(3) // next_track_ID
        }.array()
        return fullBox("mvhd", 0, 0, body)
    }

    private data class BuiltMp4(
        val bytes: ByteArray,
        val moovBody: ByteArray,
        val samples: List<Mp4Sample>,
        val payloads: List<ByteArray>,
        val mdatOffset: Long,
        val mdatSize: Long,
    )

    private fun buildM4b(
        payloads: List<ByteArray>,
        trailingMoov: Boolean = false,
        mdatPaddingBytes: Int = 0,
        useLargeMdat: Boolean = false,
        extraMoovPaddingBytes: Int = 0,
        sizeZeroTrailingMoov: Boolean = false,
    ): BuiltMp4 {
        val ftyp = ftypBox()
        val mdatPayload = concat(ByteArray(mdatPaddingBytes), *payloads.toTypedArray())
        val mdatHeaderLen = if (useLargeMdat) 16 else 8
        val mdatBox = if (useLargeMdat) largeBox("mdat", mdatPayload) else box("mdat", mdatPayload)

        val sizes = IntArray(payloads.size) { payloads[it].size }
        val durationTicks = payloads.size * 1024
        val moovExtra = if (extraMoovPaddingBytes > 0) box("free", ByteArray(extraMoovPaddingBytes)) else ByteArray(0)

        fun makeMoovBody(firstSampleOffset: Int): ByteArray = concat(
            mvhdBox(44_100, durationTicks),
            aacTrackBox(1, sizes, firstSampleOffset),
            moovExtra,
        )

        val mdatOffset: Long
        val firstSampleOffset: Int
        val moovBody: ByteArray
        val fileBytes: ByteArray
        if (trailingMoov) {
            mdatOffset = ftyp.size.toLong()
            firstSampleOffset = ftyp.size + mdatHeaderLen + mdatPaddingBytes
            moovBody = makeMoovBody(firstSampleOffset)
            val moovBox = if (sizeZeroTrailingMoov) {
                concat(ByteArray(4), "moov".toByteArray(Charsets.US_ASCII), moovBody)
            } else {
                box("moov", moovBody)
            }
            fileBytes = concat(ftyp, mdatBox, moovBox)
        } else {
            val probe = box("moov", makeMoovBody(0))
            mdatOffset = (ftyp.size + probe.size).toLong()
            firstSampleOffset = ftyp.size + probe.size + mdatHeaderLen + mdatPaddingBytes
            moovBody = makeMoovBody(firstSampleOffset)
            fileBytes = concat(ftyp, box("moov", moovBody), mdatBox)
        }

        var off = firstSampleOffset.toLong()
        val entries = payloads.mapIndexed { i, data ->
            val ptsUs = (i.toLong() * 1024L * 1_000_000L) / 44_100L
            Mp4Sample(off, data.size, ptsUs).also { off += data.size }
        }
        return BuiltMp4(fileBytes, moovBody, entries, payloads, mdatOffset, mdatBox.size.toLong())
    }

    /** Builds a valid real fragmented MP4 whose `moov(mvex)` sits after a >4 KiB `free` box so sniffUnfragmented returns true. */
    private fun buildFragmentedMp4(payload: ByteArray, leadingFreeBytes: Int): ByteArray {
        val ftyp = ftypBox("isom")
        val free = if (leadingFreeBytes > 0) box("free", ByteArray(leadingFreeBytes)) else ByteArray(0)
        val trex = fullBox(
            "trex",
            0,
            0,
            ByteBuffer.allocate(20).apply {
                putInt(1) // track_ID
                putInt(1) // default_sample_description_index
                putInt(1024) // default_sample_duration
                putInt(payload.size) // default_sample_size
                putInt(0) // default_sample_flags
            }.array(),
        )
        val mvex = box("mvex", trex)
        val moov = box("moov", concat(mvhdBox(44_100, 0), aacTrackBox(1, IntArray(0), 0), mvex))

        val mfhd = fullBox("mfhd", 0, 0, ByteBuffer.allocate(4).putInt(1).array())
        val tfhd = fullBox("tfhd", 0, 0x020000 /* default-base-is-moof */, ByteBuffer.allocate(4).putInt(1).array())
        val tfdt = fullBox("tfdt", 0, 0, ByteBuffer.allocate(4).putInt(0).array())

        // Compute trun data_offset (from start of moof to start of mdat payload).
        fun makeMoof(dataOffset: Int): ByteArray {
            val trun = fullBox(
                "trun",
                0,
                0x000001 or 0x000100 or 0x000200, // data-offset, sample-duration, sample-size
                ByteBuffer.allocate(16).apply {
                    putInt(1) // sample_count
                    putInt(dataOffset)
                    putInt(1024)
                    putInt(payload.size)
                }.array(),
            )
            val traf = box("traf", concat(tfhd, tfdt, trun))
            return box("moof", concat(mfhd, traf))
        }

        val moofLen = makeMoof(0).size
        val moof = makeMoof(moofLen + 8) // +8 for mdat header
        val mdat = box("mdat", payload)
        return concat(ftyp, free, moov, moof, mdat)
    }

    private fun aacTrackInfo(sampleCount: Int, maxSampleSize: Int, durationUs: Long) = Mp4TrackInfo(
        codec = Mp4AudioCodec.AAC,
        sampleRate = 44_100,
        channels = 2,
        bitsPerSample = 16,
        codecConfig = byteArrayOf(0x12, 0x10),
        encoderDelay = 2112,
        encoderPadding = 512,
        durationUs = durationUs,
        sampleCount = sampleCount,
        maxSampleSize = maxSampleSize,
        avgBitrate = 64_000,
        maxBitrate = 96_000,
    )

    // -----------------------------------------------------------------------
    // Tests
    // -----------------------------------------------------------------------

    @Test
    fun media3BackendPlacesCompactExtractorFirstAndRejectsNonMp4() {
        val extractors = Media3Backend.EXTRACTORS.createExtractors()
        assertTrue(extractors[0] is CompactMp4Extractor, "CompactMp4Extractor must be ahead of stock Mp4Extractor")
        assertTrue(extractors[1] is Mp4Extractor)
        assertTrue(extractors[2] is FragmentedMp4Extractor)

        val compact = extractors[0]
        for (nonMp4 in listOf(
            "ID3\u0003\u0000\u0000\u0000\u0000\u0000\u0000".toByteArray(),
            "OggS\u0000\u0002\u0000\u0000\u0000\u0000\u0000\u0000".toByteArray(),
            "fLaC\u0000\u0000\u0000\u0022".toByteArray(),
        )) {
            val src = TrackedSafSource(nonMp4)
            val input = DefaultExtractorInput(src.openAt(0), 0, src.length)
            assertFalse(compact.sniff(input))
        }
    }

    @Test
    fun playsLocalM4bSeeksByChapterPreservesSeekMapCursorIsolationAndClosesNativeHandle() {
        val payloads = List(600) { i -> ByteArray(48) { b -> ((i * 31 + b) and 0xFF).toByte() } }
        val built = buildM4b(payloads, trailingMoov = false)
        val file = File(tempDir, "book.m4b").apply { writeBytes(built.bytes) }
        val durationUs = (payloads.size.toLong() * 1024L * 1_000_000L) / 44_100L

        var createdBuilder: FakeMoovBuilder? = null
        var createdIndex: FakeMp4Index? = null
        var receivedMoov: ByteArray? = null
        val extractor = CompactMp4Extractor(
            createBuilder = {
                FakeMoovBuilder { moov ->
                    receivedMoov = moov
                    FakeMp4Index(aacTrackInfo(payloads.size, 48, durationUs), built.samples).also { createdIndex = it }
                }.also { createdBuilder = it }
            },
        )

        val source = LocalFileSource(file)
        try {
            val sniffInput = DefaultExtractorInput(source.openAt(0), 0, source.length)
            assertTrue(extractor.sniff(sniffInput))

            val output = RecordingExtractorOutput()
            extractor.init(output)

            // Drive until first 5 samples are read, then query SeekMap mid-stream to verify cursor isolation.
            var position = 0L
            var input = DefaultExtractorInput(source.openAt(0), 0, source.length)
            val holder = PositionHolder()
            while (output.tracks[0]?.samples?.size.let { it == null || it < 5 }) {
                when (extractor.read(input, holder)) {
                    Extractor.RESULT_CONTINUE -> Unit
                    Extractor.RESULT_SEEK -> {
                        position = holder.position
                        input = DefaultExtractorInput(source.openAt(position), position, source.length)
                    }
                    else -> error("Unexpected EOF")
                }
            }
            val seekMap = assertNotNull(output.seekMap)
            assertTrue(seekMap.isSeekable)
            assertEquals(durationUs, seekMap.durationUs)

            // Repeated SeekMap queries (chapter 2, start, end, negative) MUST NOT disturb streaming cursor!
            val chapterTarget = built.samples[400]
            assertEquals(chapterTarget.offset, seekMap.getSeekPoints(chapterTarget.ptsUs).first.position)
            assertEquals(built.samples[0].offset, seekMap.getSeekPoints(-1_000L).first.position)
            assertEquals(built.samples.last().offset, seekMap.getSeekPoints(durationUs + 1_000_000L).first.position)
            assertEquals(3, createdIndex!!.seekPointCalls)

            // Finish streaming to EOF (crosses the 512-sample batch boundary: 2 nextSamples calls + 1 EOF call).
            while (true) {
                when (extractor.read(input, holder)) {
                    Extractor.RESULT_CONTINUE -> Unit
                    Extractor.RESULT_SEEK -> {
                        position = holder.position
                        input = DefaultExtractorInput(source.openAt(position), position, source.length)
                    }
                    Extractor.RESULT_END_OF_INPUT -> break
                }
            }

            val track = assertNotNull(output.tracks[0])
            assertTrue(output.endedTracks)
            assertContentEquals(built.moovBody, receivedMoov)
            assertTrue(createdBuilder!!.closed, "builder must close immediately after finish()")
            assertEquals(payloads.size, track.samples.size)
            for (i in payloads.indices) {
                assertEquals(built.samples[i].ptsUs, track.samples[i].ptsUs)
                assertEquals(C.BUFFER_FLAG_KEY_FRAME, track.samples[i].flags)
                assertContentEquals(payloads[i], track.samples[i].bytes)
            }
            assertEquals(3, createdIndex.nextSamplesCalls, "600 samples at batch=512 takes 3 FFI calls")

            // Chapter seek to sample 400 and stream to end.
            val sp = seekMap.getSeekPoints(chapterTarget.ptsUs).first
            track.samples.clear()
            extractor.seek(sp.position, chapterTarget.ptsUs)
            driveExtractor(extractor, source, output, startPosition = sp.position)
            assertEquals(200, track.samples.size)
            assertEquals(chapterTarget.ptsUs, track.samples.first().ptsUs)
            assertContentEquals(payloads[400], track.samples.first().bytes)
            assertContentEquals(payloads.last(), track.samples.last().bytes)

            extractor.release()
            assertTrue(createdIndex.closed, "release() must close the native Mp4Index")
        } finally {
            source.close()
        }
    }

    @Test
    fun trailingMoovAndLargesizeMdatSkipMdatWithoutReadingAudioAndStreamChunkedMoovOverSaf() {
        val payloads = listOf(byteArrayOf(1, 2, 3, 4), byteArrayOf(5, 6, 7, 8), byteArrayOf(9, 10, 11, 12))
        // >256 KiB mdat padding ensures RESULT_SEEK skips mdat instead of reading it;
        // >256 KiB moov ensures chunked feeding exercises multiple <=256 KiB chunks.
        val built = buildM4b(
            payloads = payloads,
            trailingMoov = true,
            mdatPaddingBytes = 300 * 1024,
            useLargeMdat = true,
            extraMoovPaddingBytes = 300 * 1024,
            sizeZeroTrailingMoov = true,
        )
        val safSource = TrackedSafSource(built.bytes)
        val durationUs = (3L * 1024L * 1_000_000L) / 44_100L

        var builder: FakeMoovBuilder? = null
        val extractor = CompactMp4Extractor(
            createBuilder = {
                FakeMoovBuilder {
                    FakeMp4Index(aacTrackInfo(payloads.size, 4, durationUs), built.samples)
                }.also { builder = it }
            },
        )
        assertTrue(extractor.sniff(DefaultExtractorInput(safSource.openAt(0), 0, safSource.length)))

        val output = RecordingExtractorOutput()
        extractor.init(output)
        driveExtractor(extractor, safSource, output)

        // Verify the 300 KiB mdat padding was skipped via RESULT_SEEK (never read!).
        val skippedPaddingStart = built.mdatOffset + 16 + 1024
        val skippedPaddingEnd = built.samples[0].offset - 1024
        assertTrue(
            safSource.readRanges.none { it.first < skippedPaddingEnd && it.last > skippedPaddingStart },
            "mdat padding must be skipped via RESULT_SEEK, not read",
        )
        // Verify moov was fed in bounded <=256 KiB chunks.
        val chunks = assertNotNull(builder).chunkSizes
        assertTrue(chunks.size >= 2, "300 KiB moov must split across multiple chunks: $chunks")
        assertTrue(chunks.all { it <= CompactMp4Extractor.MOOV_CHUNK_BYTES })
        assertTrue(builder.closed)

        val track = assertNotNull(output.tracks[0])
        assertEquals(3, track.samples.size)
        for (i in payloads.indices) assertContentEquals(payloads[i], track.samples[i].bytes)
        extractor.release()
    }

    @Test
    fun playsAndSeeksTrailingMoovM4aInsideStoredAndDeflatedEpubZip() {
        val payloads = listOf(byteArrayOf(11, 22, 33), byteArrayOf(44, 55, 66), byteArrayOf(77, 88, 99))
        val built = buildM4b(payloads, trailingMoov = true, mdatPaddingBytes = 2048)
        val durationUs = (3L * 1024L * 1_000_000L) / 44_100L

        for (deflated in listOf(false, true)) {
            val archive = File(tempDir, "readaloud-$deflated.epub").apply { writeText("PK-header") }
            val cache = File(tempDir, "cache-$deflated")
            val offset = archive.length()
            if (deflated) {
                val deflater = Deflater(6, true)
                try {
                    DeflaterOutputStream(FileOutputStream(archive, true), deflater).use { it.write(built.bytes) }
                } finally {
                    deflater.end()
                }
            } else {
                archive.appendBytes(built.bytes)
            }
            val compressedSize = archive.length() - offset
            val crc = CRC32().apply { update(built.bytes) }.value
            val zipTrack = AudioSource.Zip(
                epub = AudioSource.File(archive.path),
                offset = offset,
                compressedSize = compressedSize,
                size = built.bytes.size.toLong(),
                deflated = deflated,
                crc32 = crc,
            )

            val source = ZipSource(archive, zipTrack, cache)
            try {
                val extractor = CompactMp4Extractor(
                    createBuilder = {
                        FakeMoovBuilder { FakeMp4Index(aacTrackInfo(3, 3, durationUs), built.samples) }
                    },
                )
                assertTrue(extractor.sniff(DefaultExtractorInput(source.openAt(0), 0, source.length)))
                val output = RecordingExtractorOutput()
                extractor.init(output)
                driveExtractor(extractor, source, output)

                val track = assertNotNull(output.tracks[0])
                assertEquals(3, track.samples.size)
                assertContentEquals(payloads[2], track.samples[2].bytes)

                // Seek to sample 1 inside the EPUB ZIP entry.
                val sp = output.seekMap!!.getSeekPoints(built.samples[1].ptsUs).first
                track.samples.clear()
                extractor.seek(sp.position, built.samples[1].ptsUs)
                driveExtractor(extractor, source, output, startPosition = sp.position)
                assertEquals(2, track.samples.size)
                assertContentEquals(payloads[1], track.samples[0].bytes)
                assertContentEquals(payloads[2], track.samples[1].bytes)
                extractor.release()
            } finally {
                source.close()
            }
        }
    }

    @Test
    fun buildsValidMedia3FormatsForAllFiveCodecsAndPreservesAacOffloadEncoding() {
        // AAC-LC 44.1 kHz stereo (ASC 0x12, 0x10)
        val aac = assertNotNull(CompactMp4Extractor.buildFormat(aacTrackInfo(10, 512, 1_000_000L)))
        assertEquals(MimeTypes.AUDIO_AAC, aac.sampleMimeType)
        assertEquals("mp4a.40.2", aac.codecs)
        assertNotEquals(
            C.ENCODING_INVALID,
            MimeTypes.getEncoding(aac.sampleMimeType!!, aac.codecs),
            "AAC Format.codecs must yield a valid encoding so Phase 7b DSP offload stays active",
        )
        assertEquals(44_100, aac.sampleRate)
        assertEquals(2, aac.channelCount)
        assertEquals(2112, aac.encoderDelay)
        assertEquals(512, aac.encoderPadding)
        assertEquals(512, aac.maxInputSize)
        assertEquals(64_000, aac.averageBitrate)
        assertEquals(96_000, aac.peakBitrate)
        assertContentEquals(byteArrayOf(0x12, 0x10), aac.initializationData.single())

        // Invalid AAC ASC returns null so CompactMp4Extractor falls back to stock Mp4Extractor.
        assertNull(
            CompactMp4Extractor.buildFormat(
                aacTrackInfo(10, 512, 1_000_000L).copy(codecConfig = byteArrayOf(0xFF.toByte())),
            ),
        )

        // Opus with non-zero dOps pre-skip (312 = 0x0138 BE) and +0.5 dB gain (0x0080 BE):
        // converted to RFC 7845 OpusHead (version 1, little-endian fields) with exact CSD-1 ns.
        val dopsWithPreSkip = byteArrayOf(0, 2, 0x01, 0x38, 0x00, 0x00, 0xBB.toByte(), 0x80.toByte(), 0x00, 0x80.toByte(), 0)
        val opus = assertNotNull(
            CompactMp4Extractor.buildFormat(
                Mp4TrackInfo(Mp4AudioCodec.OPUS, 48_000, 2, 0, dopsWithPreSkip, 312, 120, 1_000_000L, 10, 400, 0, 0),
            ),
        )
        assertEquals(MimeTypes.AUDIO_OPUS, opus.sampleMimeType)
        assertEquals(3, opus.initializationData.size)
        val expectedOpusHead = "OpusHead".toByteArray(Charsets.US_ASCII) +
            byteArrayOf(1, 2, 0x38, 0x01, 0x80.toByte(), 0xBB.toByte(), 0x00, 0x00, 0x80.toByte(), 0x00, 0)
        assertContentEquals(expectedOpusHead, opus.initializationData[0])
        val preSkipNs = ByteBuffer.wrap(opus.initializationData[1]).order(ByteOrder.nativeOrder()).long
        assertEquals(312L * 1_000_000_000L / 48_000L, preSkipNs)
        assertEquals(0, opus.encoderDelay, "Opus pre-skip in dOps must not be double-applied as encoderDelay")
        assertEquals(120, opus.encoderPadding)

        // Opus with zero dOps pre-skip still preserves explicit encoderDelay.
        val dopsZeroPreSkip = byteArrayOf(0, 2, 0, 0, 0x00, 0x00, 0xBB.toByte(), 0x80.toByte(), 0, 0, 0)
        val opusZero = assertNotNull(
            CompactMp4Extractor.buildFormat(
                Mp4TrackInfo(Mp4AudioCodec.OPUS, 48_000, 2, 0, dopsZeroPreSkip, 312, 0, 1_000_000L, 10, 400, 0, 0),
            ),
        )
        assertEquals(312, opusZero.encoderDelay)

        // FLAC prepends "fLaC" to dfLa metadata blocks.
        val dflaBlocks = ByteArray(38).apply { this[0] = 0x80.toByte(); this[3] = 34 }
        val flac = assertNotNull(
            CompactMp4Extractor.buildFormat(
                Mp4TrackInfo(Mp4AudioCodec.FLAC, 44_100, 2, 16, dflaBlocks, 0, 0, 1_000_000L, 10, 4096, 0, 0),
            ),
        )
        assertEquals(MimeTypes.AUDIO_FLAC, flac.sampleMimeType)
        assertContentEquals("fLaC".toByteArray(Charsets.US_ASCII) + dflaBlocks, flac.initializationData.single())

        // ALAC preserves magic cookie and maps bitsPerSample -> pcmEncoding.
        val alacCookie = ByteArray(24) { it.toByte() }
        val alac = assertNotNull(
            CompactMp4Extractor.buildFormat(
                Mp4TrackInfo(Mp4AudioCodec.ALAC, 44_100, 2, 24, alacCookie, 0, 0, 1_000_000L, 10, 4096, 0, 0),
            ),
        )
        assertEquals(MimeTypes.AUDIO_ALAC, alac.sampleMimeType)
        assertEquals(Util.getPcmEncoding(24), alac.pcmEncoding)
        assertContentEquals(alacCookie, alac.initializationData.single())

        // MP3 needs no CSD.
        val mp3 = assertNotNull(
            CompactMp4Extractor.buildFormat(
                Mp4TrackInfo(Mp4AudioCodec.MP3, 44_100, 2, 0, ByteArray(0), 576, 1152, 1_000_000L, 10, 417, 128_000, 0),
            ),
        )
        assertEquals(MimeTypes.AUDIO_MPEG, mp3.sampleMimeType)
        assertTrue(mp3.initializationData.isEmpty())
        assertEquals(576, mp3.encoderDelay)
        assertEquals(1152, mp3.encoderPadding)
    }

    @Test
    fun fallsBackInternallyToStockMp4ExtractorOnUnsupportedMalformedOrInvalidFormatAfterSniff() {
        val payloads = listOf(byteArrayOf(0x21, 0x01, 0x02, 0x03), byteArrayOf(0x21, 0x04, 0x05, 0x06))
        val built = buildM4b(payloads)

        val cases: List<Pair<String, () -> Mp4Index>> = listOf(
            "Unsupported" to { throw Mp4IndexException.Unsupported("AudioTrackCount") },
            "Malformed" to { throw Mp4IndexException.Malformed("corrupt") },
            "InvalidAacCsd" to {
                FakeMp4Index(
                    aacTrackInfo(2, 4, 46_439L).copy(codecConfig = byteArrayOf(0xFF.toByte())),
                    built.samples,
                )
            },
        )
        for ((name, finishAction) in cases) {
            var builder: FakeMoovBuilder? = null
            var leakedIndex: FakeMp4Index? = null
            val extractor = CompactMp4Extractor(
                createBuilder = {
                    FakeMoovBuilder {
                        finishAction().also { if (it is FakeMp4Index) leakedIndex = it }
                    }.also { builder = it }
                },
            )
            val source = TrackedSafSource(built.bytes)
            assertTrue(extractor.sniff(DefaultExtractorInput(source.openAt(0), 0, source.length)), name)

            val output = RecordingExtractorOutput()
            extractor.init(output)
            driveExtractor(extractor, source, output)

            assertTrue(extractor.underlyingImplementation is Mp4Extractor, "$name must delegate to stock Mp4Extractor")
            assertTrue(builder!!.closed, "$name must close builder")
            leakedIndex?.let { assertTrue(it.closed, "$name must close rejected Mp4Index") }

            val track = assertNotNull(output.tracks.values.firstOrNull(), "$name must still emit track")
            assertEquals(MimeTypes.AUDIO_AAC, track.format?.sampleMimeType)
            assertEquals(2, track.samples.size)
            assertContentEquals(payloads[0], track.samples[0].bytes)
            assertContentEquals(payloads[1], track.samples[1].bytes)
            extractor.release()
        }
    }

    @Test
    fun fallsBackInternallyToFragmentedMp4ExtractorAfterSniffReturnedTrue() {
        val payload = byteArrayOf(0x21, 0x10, 0x20, 0x30, 0x40)
        // A 5 KiB `free` box pushes `moov(mvex)` past Sniffer's 4096-byte search window,
        // so CompactMp4Extractor.sniff() returns true and read() must delegate internally!
        val fmp4 = buildFragmentedMp4(payload, leadingFreeBytes = 5 * 1024)

        // 1. Default factory delegates to a real Media3 FragmentedMp4Extractor and seeks back to 0.
        var defaultBuilder: FakeMoovBuilder? = null
        val defaultExtractor = CompactMp4Extractor(
            createBuilder = {
                FakeMoovBuilder { throw Mp4IndexException.Fragmented() }.also { defaultBuilder = it }
            },
        )
        val defaultSource = TrackedSafSource(fmp4)
        assertTrue(
            defaultExtractor.sniff(DefaultExtractorInput(defaultSource.openAt(0), 0, defaultSource.length)),
            "sniff() returns true when mvex lies beyond Sniffer's 4 KiB window",
        )
        val defaultOutput = RecordingExtractorOutput()
        defaultExtractor.init(defaultOutput)
        val holder = PositionHolder()
        val firstInput = DefaultExtractorInput(defaultSource.openAt(0), 0, defaultSource.length)
        assertEquals(Extractor.RESULT_SEEK, defaultExtractor.read(firstInput, holder))
        assertEquals(0L, holder.position, "fallback must rewind to byte 0")
        assertTrue(
            defaultExtractor.underlyingImplementation is FragmentedMp4Extractor,
            "Fragmented error must delegate internally to FragmentedMp4Extractor",
        )
        assertTrue(defaultBuilder!!.closed)
        defaultExtractor.release()

        // 2. Verify full delegated lifecycle (init, read from byte 0, seek forwarding, output, release).
        // (Media3's real FragmentedMp4Extractor calls android.util.Pair.create, which is stubbed to null
        // in plain JVM host tests, so we verify delegated read/seek/release forwarding with a stand-in.)
        var delegatedOutput: ExtractorOutput? = null
        var delegatedSeek: Pair<Long, Long>? = null
        var delegatedReleased = false
        val recordingDelegate = object : Extractor {
            override fun sniff(input: androidx.media3.extractor.ExtractorInput) = true
            override fun init(output: ExtractorOutput) {
                delegatedOutput = output
            }

            override fun read(input: androidx.media3.extractor.ExtractorInput, seekPosition: PositionHolder): Int {
                assertEquals(0L, input.position, "delegated read must start at byte 0")
                val out = checkNotNull(delegatedOutput)
                val track = out.track(0, C.TRACK_TYPE_AUDIO)
                track.format(Format.Builder().setSampleMimeType(MimeTypes.AUDIO_AAC).build())
                out.endTracks()
                out.seekMap(SeekMap.Unseekable(23_219L))
                track.sampleData(ParsableByteArray(payload), payload.size)
                track.sampleMetadata(0L, C.BUFFER_FLAG_KEY_FRAME, payload.size, 0, null)
                return Extractor.RESULT_END_OF_INPUT
            }

            override fun seek(position: Long, timeUs: Long) {
                delegatedSeek = position to timeUs
            }

            override fun release() {
                delegatedReleased = true
            }
        }
        val extractor = CompactMp4Extractor(
            createBuilder = { FakeMoovBuilder { throw Mp4IndexException.Fragmented() } },
            fallbackFragmented = { recordingDelegate },
        )
        val source = TrackedSafSource(fmp4)
        assertTrue(extractor.sniff(DefaultExtractorInput(source.openAt(0), 0, source.length)))
        val output = RecordingExtractorOutput()
        extractor.init(output)
        driveExtractor(extractor, source, output)

        val track = assertNotNull(output.tracks[0])
        assertEquals(MimeTypes.AUDIO_AAC, track.format?.sampleMimeType)
        assertEquals(1, track.samples.size)
        assertContentEquals(payload, track.samples[0].bytes)
        extractor.seek(128L, 10_000L)
        assertEquals(128L to 10_000L, delegatedSeek)
        extractor.release()
        assertTrue(delegatedReleased)
    }

    @Test
    fun oversizedMoovOver64MiBDelegatesToStockMp4ExtractorWithoutAllocating() {
        val header = ByteBuffer.allocate(16).apply {
            putInt(1) // largesize
            put("moov".toByteArray(Charsets.US_ASCII))
            putLong(CompactMp4Extractor.MAX_MOOV_BYTES + 1024L)
        }.array()
        val bytes = concat(ftypBox(), header)
        var delegatedMp4 = false
        val extractor = CompactMp4Extractor(
            createBuilder = { error("builder must not be created when moov exceeds 64 MiB") },
            fallbackMp4 = {
                object : Extractor {
                    override fun sniff(input: androidx.media3.extractor.ExtractorInput) = true
                    override fun init(output: ExtractorOutput) {
                        delegatedMp4 = true
                    }

                    override fun read(input: androidx.media3.extractor.ExtractorInput, seekPosition: PositionHolder): Int {
                        assertEquals(0L, input.position)
                        return Extractor.RESULT_END_OF_INPUT
                    }

                    override fun seek(position: Long, timeUs: Long) = Unit
                    override fun release() = Unit
                }
            },
        )
        // Use LENGTH_UNSET so scanForMoov passes the file-length check and reaches handleMoov's 64 MiB cap.
        val source = object : SeekableSource {
            override val length: Long = C.LENGTH_UNSET.toLong()
            override fun openAt(position: Long): DataReader {
                var pos = position.toInt()
                return DataReader { buffer, offset, readLength ->
                    if (pos >= bytes.size) return@DataReader C.RESULT_END_OF_INPUT
                    val n = minOf(readLength, bytes.size - pos)
                    System.arraycopy(bytes, pos, buffer, offset, n)
                    pos += n
                    n
                }
            }
        }
        val output = RecordingExtractorOutput()
        extractor.init(output)
        driveExtractor(extractor, source, output)
        assertTrue(delegatedMp4)
        extractor.release()
    }

    @Test
    fun fallsBackInternallyToFragmentedMp4ExtractorWhenTopLevelMoofAppearsBeforeMoov() {
        // Synthetic sequence: ftyp + 5 KiB free + moof (triggers immediate fragmented delegation without reading moov).
        val bytes = concat(ftypBox("isom"), box("free", ByteArray(5 * 1024)), box("moof", ByteArray(16)))
        var delegatedFragmented = false
        val fakeFragmented = object : Extractor {
            override fun sniff(input: androidx.media3.extractor.ExtractorInput) = true
            override fun init(output: ExtractorOutput) {
                delegatedFragmented = true
            }

            override fun read(input: androidx.media3.extractor.ExtractorInput, seekPosition: PositionHolder): Int {
                assertEquals(0L, input.position, "fallback must rewind to byte 0")
                return Extractor.RESULT_END_OF_INPUT
            }

            override fun seek(position: Long, timeUs: Long) = Unit
            override fun release() = Unit
        }
        val extractor = CompactMp4Extractor(
            createBuilder = { error("builder must not be created when top-level moof appears first") },
            fallbackFragmented = { fakeFragmented },
        )
        val source = TrackedSafSource(bytes)
        assertTrue(extractor.sniff(DefaultExtractorInput(source.openAt(0), 0, source.length)))
        val output = RecordingExtractorOutput()
        extractor.init(output)
        driveExtractor(extractor, source, output)
        assertTrue(delegatedFragmented)
        extractor.release()
    }

    @Test
    fun recoversFromTransientIoErrorMidMoovAndHandlesEdgeSampleCasesAndPostReleaseSeekMap() {
        val payloads = listOf(byteArrayOf(10, 20, 30), ByteArray(0), byteArrayOf(40, 50, 60, 70))
        val built = buildM4b(payloads, trailingMoov = true, extraMoovPaddingBytes = 300 * 1024)
        val durationUs = (3L * 1024L * 1_000_000L) / 44_100L
        // Put sample 2 BEFORE sample 0 to exercise backward RESULT_SEEK in readSample, plus a 0-byte sample 1.
        val samples = listOf(
            built.samples[2].copy(ptsUs = 0L),
            Mp4Sample(built.samples[0].offset, 0, 23_219L),
            built.samples[0].copy(ptsUs = 46_439L),
        )

        var failedOnce = false
        val flakySource = object : SeekableSource {
            override val length: Long get() = built.bytes.size.toLong()
            override fun openAt(position: Long): DataReader {
                var pos = position.toInt()
                return DataReader { buffer, offset, readLength ->
                    // Fail mid-moov once after the first 256 KiB chunk to simulate a SAF retry at mid-moov offset.
                    if (!failedOnce && pos > built.mdatOffset + built.mdatSize + CompactMp4Extractor.MOOV_CHUNK_BYTES) {
                        failedOnce = true
                        throw IOException("transient read error mid-moov")
                    }
                    if (pos >= built.bytes.size) return@DataReader C.RESULT_END_OF_INPUT
                    val n = minOf(readLength, built.bytes.size - pos)
                    System.arraycopy(built.bytes, pos, buffer, offset, n)
                    pos += n
                    n
                }
            }
        }

        val extractor = CompactMp4Extractor(
            createBuilder = {
                FakeMoovBuilder { FakeMp4Index(aacTrackInfo(3, 4, durationUs), samples) }
            },
        )
        val output = RecordingExtractorOutput()
        extractor.init(output)

        // Drive until transient IOException occurs mid-moov, then resume at the interrupted position
        // (matching ProgressiveMediaPeriod.configureRetry on known-length streams without calling seek()).
        var pos = 0L
        var input = DefaultExtractorInput(flakySource.openAt(0), 0, flakySource.length)
        val holder = PositionHolder()
        var caughtIo = false
        while (true) {
            val res = try {
                extractor.read(input, holder)
            } catch (_: IOException) {
                caughtIo = true
                pos = input.position
                input = DefaultExtractorInput(flakySource.openAt(pos), pos, flakySource.length)
                continue
            }
            when (res) {
                Extractor.RESULT_CONTINUE -> Unit
                Extractor.RESULT_SEEK -> {
                    pos = holder.position
                    input = DefaultExtractorInput(flakySource.openAt(pos), pos, flakySource.length)
                }
                Extractor.RESULT_END_OF_INPUT -> break
            }
        }
        assertTrue(caughtIo, "test must trigger the mid-moov transient IOException")
        assertTrue(extractor.underlyingImplementation is CompactMp4Extractor, "must recover without delegating")
        val track = assertNotNull(output.tracks[0])
        assertEquals(3, track.samples.size)
        assertContentEquals(payloads[2], track.samples[0].bytes)
        assertEquals(0, track.samples[1].bytes.size)
        assertContentEquals(payloads[0], track.samples[2].bytes)

        // SeekMap queried after release() must not touch the closed handle.
        val seekMap = assertNotNull(output.seekMap)
        extractor.release()
        assertEquals(0L, seekMap.getSeekPoints(50_000L).first.position)
    }

    @Test
    fun sizeZeroMdatWithoutMoovDelegatesWithoutSeekingToEof() {
        // ftyp + >256 KiB mdat with size == 0 reaching EOF and no moov.
        val bytes = concat(ftypBox(), concat(ByteArray(4), "mdat".toByteArray(Charsets.US_ASCII), ByteArray(300 * 1024)))
        val openedPositions = mutableListOf<Long>()
        val source = object : SeekableSource {
            override val length: Long get() = bytes.size.toLong()
            override fun openAt(position: Long): DataReader {
                openedPositions += position
                var pos = position.toInt()
                return DataReader { buffer, offset, readLength ->
                    if (pos >= bytes.size) return@DataReader C.RESULT_END_OF_INPUT
                    val n = minOf(readLength, bytes.size - pos)
                    System.arraycopy(bytes, pos, buffer, offset, n)
                    pos += n
                    n
                }
            }
        }
        var delegated = false
        val extractor = CompactMp4Extractor(
            createBuilder = { error("no moov present") },
            fallbackMp4 = {
                object : Extractor {
                    override fun sniff(input: androidx.media3.extractor.ExtractorInput) = true
                    override fun init(output: ExtractorOutput) {
                        delegated = true
                    }

                    override fun read(input: androidx.media3.extractor.ExtractorInput, seekPosition: PositionHolder): Int =
                        Extractor.RESULT_END_OF_INPUT

                    override fun seek(position: Long, timeUs: Long) = Unit
                    override fun release() = Unit
                }
            },
        )
        val output = RecordingExtractorOutput()
        extractor.init(output)
        driveExtractor(extractor, source, output)
        assertTrue(delegated)
        assertFalse(openedPositions.contains(bytes.size.toLong()), "must not RESULT_SEEK to exact EOF")
        extractor.release()
    }
}
