package app.versoreader.shared.core

import android.content.res.AssetManager
import android.os.Build
import app.versoreader.shared.traced
import java.io.File
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.concurrent.thread
import kotlin.coroutines.resume
import uniffi.verso_mobile.App
import uniffi.verso_mobile.AppConfig
import uniffi.verso_mobile.BookFont as RustBookFont
import uniffi.verso_mobile.LanguageResolution as RustLanguageResolution
import uniffi.verso_mobile.LocaleInfo as RustLocaleInfo
import uniffi.verso_mobile.MobileException
import uniffi.verso_mobile.ReportDevice
import uniffi.verso_mobile.Strings as RustStrings
import uniffi.verso_mobile.Subsystem
import uniffi.verso_mobile.Waker
import uniffi.verso_mobile.resolveLanguage as rustResolveLanguage
import uniffi.verso_mobile.supportedLocales as rustSupportedLocales

private const val FONTS_WAIT_MS = 10_000L

/**
 * [VersoCore] over the UniFFI objects. The App and Library are opened on the
 * bridge dispatcher, never on the main thread; Rust's waker posts to the same
 * dispatcher, which drains what it woke for and publishes the events as flows.
 */
class AndroidVersoCore(
    private val filesDir: String,
    private val cacheDir: String,
    assets: AssetManager,
    engineMarker: String,
    private val network: AndroidNetworkMonitor? = null,
    private val bookSource: AndroidBookSource? = null,
    /** Android's `noBackupFilesDir`; by default the folder of that name beside [filesDir]. */
    private val secretsDir: String = File(filesDir).resolveSibling("no_backup").path,
    private val secretCipher: KeystoreCipher = KeystoreCipher(),
    /** Android's `isLowRamDevice`. */
    private val lowRam: Boolean = false,
    /** Names the build in reports and panic markers, to find its symbols. */
    private val buildId: String = "unknown",
    /** Whether a fresh install sends crash reports until the reader chooses. */
    private val defaultCrashReports: Boolean = false,
    /** Where a debug build sends reports instead; always null in a release. */
    private val reportUrl: String? = null,
    private val localNetwork: LocalNetworkAccess = LocalNetworkAccess { true },
) : VersoCore {
    private val stringsFlow = MutableStateFlow<Strings?>(null)
    private val openErrorFlow = MutableStateFlow<String?>(null)
    private val fontsReady = MutableStateFlow<List<BookFont>>(emptyList())
    private val fontsRequested = AtomicBoolean(false)
    @Volatile
    private var fontsLanguage: String? = null
    private val engineFiles = EngineFiles(assets, File(filesDir, "verso"), engineMarker)

    override val strings: StateFlow<Strings?> = stringsFlow.asStateFlow()
    override val openError: StateFlow<String?> = openErrorFlow.asStateFlow()

    private var app: App? = null

    private val activeReader = MutableStateFlow<AndroidReaderSession?>(null)
    private val activeAudio = MutableStateFlow<AndroidAudioSession?>(null)

    /**
     * Sessions another one replaced before their `Closed` was drained, which answers whoever waits.
     * Opening for listening can end both kinds.
     */
    private val leavingReaders = mutableListOf<AndroidReaderSession>()
    private val leavingAudio = mutableListOf<AndroidAudioSession>()

    private var rustStrings: RustStrings? = null
    private var currentLanguageCode: String? = null
    private val retiredStrings = mutableListOf<RustStrings>()
    override val reader: StateFlow<ReaderSession?> = activeReader.asStateFlow()
    override val audio: StateFlow<AudioSession?> = activeAudio.asStateFlow()
    private val closed = AtomicBoolean(false)

    private val waker = object : Waker {
        override fun wake(dirty: UInt) {
            dispatcher.wake(dirty.toInt())
        }
    }

    private val dispatcher = BridgeDispatcher(::drain)
    private val readerOpenings = ReaderOpenings(dispatcher) { abandoned ->
        if (activeReader.value === abandoned) {
            activeReader.value = null
            leavingReaders += abandoned
        }
    }
    private val books =
        AndroidLibrary(dispatcher, bookSource?.let { AndroidLinkedTree(it.resolver) }) { activeReader.value != null }
    override val library: Library get() = books
    override val linked: LinkedFolders get() = books.linkedFolders
    override val bookActions: BookActions get() = books.bookActions
    override val companions: Companions get() = books.companions
    private val lookupsOnline = AndroidOnline(dispatcher) { app }
    override val online: OnlineLookups get() = lookupsOnline
    private val progressSync = AndroidProgressSync(dispatcher, localNetwork) { app }
    override val sync: ProgressSync get() = progressSync
    private val androidStoryteller = AndroidStoryteller(dispatcher, localNetwork) { app }
    override val storyteller: Storyteller get() = androidStoryteller
    private val androidSettings = AndroidSettings(dispatcher) { app }
    override val settings: Settings get() = androidSettings
    // Sync signs in with the saved logins, so it waits until they were read.
    private val androidCredentials = AndroidCredentials(
        dispatcher,
        { app?.openCredentials(secretsDir, secretCipher) },
        onLoaded = {
            progressSync.start()
            androidStoryteller.start()
        },
    )
    override val credentials: Credentials get() = androidCredentials
    private val androidDictionaries =
        AndroidDictionaries(dispatcher, { app?.dictionary() }) { activeReader.value?.rustSession }
    override val dictionaries: Dictionaries get() = androidDictionaries
    private val androidStats = AndroidStats(dispatcher) { app?.stats() }
    override val stats: Stats get() = androidStats
    private val androidNotes = AndroidNotes(dispatcher) { app }
    override val notes: Notes get() = androidNotes
    private val androidReports = AndroidReports(dispatcher) { app?.reports(reportDevice()) }
    override val reports: Reports get() = androidReports
    private val androidSamples = AndroidSamples(dispatcher) { app?.samples() }
    override val samples: Samples get() = androidSamples

    init {
        dispatcher.post { open() }
    }

    override suspend fun interfaceLocales(): List<LocaleInfo> = onDispatcher {
        try {
            rustSupportedLocales().map { LocaleInfo(it.code, it.name) }
        } catch (e: Exception) {
            VersoLog.e("VersoCore", "supported_locales failed: $e")
            listOf(LocaleInfo("en", "English"))
        }
    }.orEmpty()

    override suspend fun resolveLanguage(choice: String, phoneLocales: List<String>): LanguageResolution =
        onDispatcher {
            try {
                rustResolveLanguage(choice, phoneLocales).toModel()
            } catch (e: Exception) {
                VersoLog.e("VersoCore", "resolve_language failed: $e")
                LanguageResolution("en", "English", matched = false)
            }
        } ?: LanguageResolution("en", "English", matched = false)

    override suspend fun applyAppLanguage(choice: String, phoneLocales: List<String>): LanguageResolution =
        onDispatcher {
            val resolution = try {
                rustResolveLanguage(choice, phoneLocales).toModel()
            } catch (e: Exception) {
                VersoLog.e("VersoCore", "resolve_language failed: $e")
                LanguageResolution("en", "English", matched = false)
            }
            books.setLanguage(resolution.code)
            if (stringsFlow.value == null || currentLanguageCode != resolution.code) {
                try {
                    val strings = RustStrings(resolution.code)
                    rustStrings?.let { retiredStrings += it }
                    rustStrings = strings
                    currentLanguageCode = resolution.code
                    stringsFlow.value = cachedStrings(strings)
                } catch (e: Exception) {
                    VersoLog.e("VersoCore", "switching language failed: $e")
                }
            }
            resolution
        } ?: LanguageResolution("en", "English", matched = false)

    override suspend fun availableFonts(language: String?): List<BookFont> {
        fontsRequested.set(true)
        fontsLanguage = language
        val immediate = onDispatcher {
            try {
                app?.availableFonts(language).orEmpty().map { it.toModel() }
            } catch (e: MobileException) {
                VersoLog.e("VersoCore", "available_fonts failed: $e")
                emptyList()
            }
        }.orEmpty()
        if (immediate.isNotEmpty()) {
            fontsReady.value = immediate
            return immediate
        }
        // The worker registers fonts on verso-book; its reply wakes drain(),
        // which publishes the list here without blocking the bridge dispatcher.
        return withTimeoutOrNull(FONTS_WAIT_MS) {
            fontsReady.first { it.isNotEmpty() || closed.get() }
        }.orEmpty()
    }

    override suspend fun openReader(bookId: String, screen: ReaderScreen, appDark: Boolean): OpenReaderResult =
        readerOpenings.open { openReaderNow(bookId, screen, appDark) }

    private fun openReaderNow(bookId: String, screen: ReaderScreen, appDark: Boolean): OpenReaderResult {
        val app = app ?: return OpenReaderResult.NotReady
        return try {
            val session = AndroidReaderSession(bookId, app.openReader(bookId, screen.toRust(), appDark), dispatcher, {
                books.linkedFolders.scanAgain(bookId)
            }, androidDictionaries::start) { ended ->
                leavingReaders.remove(ended)
                readerOpenings.ended(ended)
                if (activeReader.value === ended) activeReader.value = null
                if (activeReader.value == null) {
                    // Frees Hunspell and the lookup's memory; the next lookup loads them again.
                    androidDictionaries.readerClosed()
                    if (books.deferringSnapshot) dispatcher.post { books.drain() }
                }
            }
            activeReader.value?.let { leavingReaders += it }
            activeReader.value = session
            OpenReaderResult.Opened(session)
        } catch (e: MobileException) {
            VersoLog.w("VersoCore", "open_reader failed: $e")
            when (e) {
                is MobileException.ReaderOpen -> OpenReaderResult.AlreadyOpen(e.id)
                is MobileException.UnknownBook -> OpenReaderResult.UnknownBook
                is MobileException.NotReady, is MobileException.Closed -> OpenReaderResult.NotReady
                else -> OpenReaderResult.Failed(e.toString())
            }
        }
    }

    override suspend fun openAudio(bookId: String): OpenAudioResult =
        suspendCancellableCoroutine { continuation ->
            val posted = dispatcher.post {
                if (!continuation.isActive) return@post
                val result = openAudioNow(bookId)
                continuation.resume(result) { _, _, _ ->
                    // Nobody took the session, so nobody would close it.
                    ((result as? OpenAudioResult.Opened)?.session as? AndroidAudioSession)?.requestClose()
                }
            }
            if (!posted && continuation.isActive) continuation.resume(OpenAudioResult.NotReady)
        }

    private fun openAudioNow(bookId: String): OpenAudioResult {
        val app = app ?: return OpenAudioResult.NotReady
        return try {
            val session = AndroidAudioSession(bookId, app.openAudio(bookId), dispatcher, {
                books.linkedFolders.scanAgain(bookId)
            }) { ended ->
                if (!leavingAudio.remove(ended) && activeAudio.value === ended) activeAudio.value = null
            }
            activeAudio.value?.let { leavingAudio += it }
            activeAudio.value = session
            OpenAudioResult.Opened(session)
        } catch (e: MobileException) {
            VersoLog.w("VersoCore", "open_audio failed: $e")
            when (e) {
                is MobileException.UnknownBook -> OpenAudioResult.UnknownBook
                is MobileException.NotReady, is MobileException.Closed -> OpenAudioResult.NotReady
                else -> OpenAudioResult.Failed(e.toString())
            }
        }
    }

    private suspend fun <T> onDispatcher(block: () -> T): T? = dispatcher.call(block)

    /** Closes the Rust objects on the dispatcher and stops the dispatcher. */
    fun close() {
        if (!closed.compareAndSet(false, true)) return
        val done = CountDownLatch(1)
        books.linkedFolders.stop()
        network?.stop()
        val posted = dispatcher.post {
            books.settle()
            androidCredentials.settle()
            try {
                // Saves the open books, if any.
                (leavingReaders + listOfNotNull(activeReader.value)).forEach { it.end(saved = true) }
                (leavingAudio + listOfNotNull(activeAudio.value)).forEach { it.end(saved = true) }
                activeReader.value = null
                activeAudio.value = null
                books.close()
                androidDictionaries.close()
                androidStats.close()
                androidNotes.close()
                androidReports.close()
                androidSamples.close()
                androidCredentials.close()
                lookupsOnline.close()
                progressSync.close()
                androidStoryteller.close()
                app?.close()
                rustStrings?.close()
                retiredStrings.forEach { it.close() }
                retiredStrings.clear()
                app = null
                rustStrings = null
                currentLanguageCode = null
                stringsFlow.value = null
            } finally {
                done.countDown()
            }
        }
        if (posted && !dispatcher.isOnDispatcherThread) {
            try {
                done.await(2, TimeUnit.SECONDS)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
            }
        }
        dispatcher.shutdown()
    }

    /** Off the bridge thread: only a lookup needs the word forms, and it retries a missing pack. */
    private fun extractWordForms() = thread(name = "verso-wordforms") {
        try {
            val started = System.nanoTime()
            if (engineFiles.extractWordForms()) {
                VersoLog.i("EngineFiles", "extracted word forms in ${(System.nanoTime() - started) / 1_000_000}ms")
            }
        } catch (e: IOException) {
            VersoLog.e("EngineFiles", "word forms failed: $e")
        }
    }

    private fun open() {
        VersoLog.init(filesDir)
        extractWordForms()
        try {
            val started = System.nanoTime()
            val extracted = engineFiles.extractIfNeeded()
            val elapsedMs = (System.nanoTime() - started) / 1_000_000
            VersoLog.i(
                "EngineFiles",
                if (extracted) "extracted engine files in ${elapsedMs}ms" else "engine files up to date in ${elapsedMs}ms",
            )
            val config = AppConfig(
                filesDir = filesDir,
                cacheDir = cacheDir,
                defaultCrashReports = defaultCrashReports,
                buildId = buildId,
            )
            val app = App(config, waker)
            this.app = app
            app.setBookSource(bookSource)
            app.setLowRam(lowRam)
            androidCredentials.start()
            val strings = app.strings()
            rustStrings?.close()
            rustStrings = strings
            currentLanguageCode = strings.code()
            stringsFlow.value = cachedStrings(strings)
            books.open(app.library())
            network?.let { monitor ->
                app.setNetworkLink(monitor.current())
                monitor.start { link -> dispatcher.post { this.app?.setNetworkLink(link) } }
            }
            openErrorFlow.value = null
            drain(ALL_SUBSYSTEMS)
        } catch (e: Exception) {
            VersoLog.e("VersoCore", "open failed: $e")
            closeOpenObjects()
            fallBackToEnglishStrings()
            openErrorFlow.value = e.message?.takeIf { it.isNotBlank() } ?: e.toString()
        }
    }

    private fun closeOpenObjects() {
        try {
            books.close()
        } catch (_: Exception) {
        }
        androidDictionaries.close()
        androidStats.close()
        androidNotes.close()
        androidReports.close()
        androidSamples.close()
        androidCredentials.close()
        lookupsOnline.close()
        progressSync.close()
        androidStoryteller.close()
        try {
            app?.close()
        } catch (_: Exception) {
        }
        try {
            rustStrings?.close()
        } catch (_: Exception) {
        }
        app = null
        rustStrings = null
        currentLanguageCode = null
        stringsFlow.value = null
    }

    private fun fallBackToEnglishStrings() {
        try {
            val english = RustStrings("en")
            rustStrings = english
            currentLanguageCode = "en"
            stringsFlow.value = cachedStrings(english)
        } catch (e: Exception) {
            VersoLog.e("VersoCore", "fallback strings failed: $e")
        }
    }

    /**
     * Drains the woken subsystems. One whose drain would find something that no wake of its own
     * told of is woken for it by Rust (`bridge.rs`), not drained in passing here.
     */
    private fun drain(dirty: Int) {
        // Nothing wakes for credentials that wait to be opened again: any drain tries.
        var waiting = if (androidCredentials.reopening) Subsystem.CREDENTIALS.bit else 0
        // Nor for a snapshot left behind for a reader, should its end not have drained it.
        if (activeReader.value == null && books.deferringSnapshot) waiting = waiting or Subsystem.LIBRARY.bit
        drainDirty(dirty or waiting) { subsystem ->
            when (subsystem) {
                Subsystem.FONTS -> drainFonts()
                Subsystem.LIBRARY -> {
                    books.drain()
                    books.linkedFolders.scanAtStart()
                }
                Subsystem.READER -> (leavingReaders + listOfNotNull(activeReader.value)).forEach { it.drain() }
                Subsystem.AUDIO -> (leavingAudio + listOfNotNull(activeAudio.value)).forEach { it.drain() }
                Subsystem.DICTIONARY -> androidDictionaries.drain()
                Subsystem.STATS -> androidStats.drain()
                Subsystem.NOTES -> androidNotes.drain()
                Subsystem.CREDENTIALS -> androidCredentials.drain()
                Subsystem.ONLINE -> lookupsOnline.drain()
                Subsystem.SYNC -> progressSync.drain()
                Subsystem.STORYTELLER -> androidStoryteller.drain()
                Subsystem.REPORTS -> androidReports.drain()
                Subsystem.SAMPLES -> androidSamples.drain()
            }
        }
    }

    private fun reportDevice() = ReportDevice(
        model = Build.MODEL,
        os = "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})",
        abi = Build.SUPPORTED_ABIS.firstOrNull().orEmpty(),
        lowRam = lowRam,
        debugUrl = reportUrl,
    )

    private fun drainFonts() {
        if (!fontsRequested.get() || fontsReady.value.isNotEmpty()) return
        val app = app ?: return
        val fonts = try {
            app.availableFonts(fontsLanguage).orEmpty().map { it.toModel() }
        } catch (e: MobileException) {
            VersoLog.e("VersoCore", "available_fonts failed: $e")
            emptyList()
        }
        if (fonts.isNotEmpty()) fontsReady.value = fonts
    }
}

/** One cache per Rust object, so a language change starts empty. */
private fun cachedStrings(strings: RustStrings): Strings {
    val adapter = RustStringsAdapter(strings)
    return CachedStrings(adapter, template = adapter::template)
}

private class RustStringsAdapter(private val strings: RustStrings) : Strings {
    override val code: String get() = strings.code()
    override val name: String get() = strings.name()
    override fun t(id: String): String = traced("verso.text.t") { strings.t(id) }
    override fun fmt(id: String, args: Map<String, String>): String = traced("verso.text.fmt") { strings.fmt(id, args) }
    fun template(id: String) = traced("verso.text.template") { strings.template(id) }
    override fun count(id: String, count: Long): String =
        traced("verso.text.count") { strings.count(id, count.coerceAtLeast(0L).toULong()) }
}

private fun RustBookFont.toModel() = BookFont(name = name, file = file, index = index.toInt())

private fun RustLanguageResolution.toModel() = LanguageResolution(code, name, matched)

private fun RustLocaleInfo.toModel() = LocaleInfo(code, name)
