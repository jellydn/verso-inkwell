//! Verso's phone apps: the UniFFI API, phone settings, interface strings and
//! library and reader orchestration over `verso-core`.
//!
//! Kotlin and Swift see flat records and enums; core types never cross the
//! bridge. Every object that does work takes a [`Waker`] callback and exposes
//! `drain()` events; panics in calls become typed errors and close the object.

mod app;
mod audio;
mod bridge;
mod credentials;
mod dictionary;
mod error;
mod fonts;
mod handoff;
mod import;
mod jobs;
mod library;
mod logging;
mod mp4_index;
mod notes;
mod online;
mod reader;
mod reports;
mod samples;
mod settings;
#[cfg(test)]
mod settings_tests;
mod source;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod stack;
mod stats;
mod storyteller;
mod strings;
mod sync;
mod turns;

pub use app::{App, AppConfig, NetworkLink};
pub use audio::{
    AudioBookmark, AudioBookmarkChange, AudioChapter, AudioEvent, AudioFailure, AudioHandoff, AudioOpened, AudioPoint,
    AudioSession, AudioSource, AudioSyncOffer, AudioTrack, ReadaloudMode,
};
pub use bridge::{Subsystem, Waker};
pub use credentials::{Credentials, CredentialsEvent, DeepLKeyError, DeepLTier, SecretCipher, Unsealed};
pub use dictionary::{
    BatteryReading, Dictionary, DictionaryEvent, DictionaryLanguage, DictionaryManageError, DictionarySet,
    DictionaryWarning, InstalledDictionary, LookupBaseForms, LookupBlock, LookupBlockKind, LookupDictionary,
    LookupEntry, LookupError, LookupGroup, LookupMatch, LookupPreparing, LookupResult, LookupSet, LookupSpan,
    LookupState, PackCatalog, PackCategory, PackError, PackFailure, PackInfo, PackKind, PackStep, PackVariant,
    PackWorking, PacksSnapshot, SetDictionary, dictionary_languages,
};
pub use error::{AudioLimit, ImportError, MobileError, SizeLimit};
pub use fonts::BookFont;
pub use handoff::HandoffMatch;
pub use library::{
    AudioKind, BookAction, BookActionError, BookAudio, BookDetails, BookFolder, BookItem, BookLink, BookStatus,
    BookStoryteller, CollectionAction, CollectionChange, CollectionError, CollectionSummary, CompanionBook,
    CompanionCandidate, CompanionCandidates, CompanionError, CompanionInfo, CompanionPair, CompanionSide, CoverColors,
    DetailsConsumer, HomeBook, HomeSnapshot, Library, LibraryBrowse, LibraryEvent, LibraryGroup, LibraryGroupCover,
    LibraryGroupSort, LibraryListing, LibraryMediaFilter, LibraryQuery, LibraryQuerySource, LibrarySnapshot,
    LibrarySort, LibraryWorker, LinkedBookCheck, NextBook, NextBookKind,
};
pub use mp4_index::{Mp4AudioCodec, Mp4Index, Mp4IndexError, Mp4MoovBuilder, Mp4Sample, Mp4SeekPoint, Mp4TrackInfo};
pub use notes::{
    NoteAudio, NoteEntry, Notes, NotesBook, NotesBookLine, NotesBookSort, NotesBooks, NotesCounts, NotesEditFailure,
    NotesEntries, NotesEvent, NotesExport, NotesExportFormat, NotesQuery, NotesScope, NotesShow, NotesSkipped,
    NotesSort,
};
pub use online::{
    Online, OnlineError, OnlineEvent, OnlineLanguage, OnlineTool, OnlineTranslation, TranslationFallback,
    TranslationProvider, TranslationResult, WikiArticle, WikiBlock, WikiHit, WikipediaResult, translation_languages,
    wikipedia_editions,
};
pub use reader::{
    AnnotationItem, AnnotationKind, AnnotationsSnapshot, BookmarkToggle, ContentsEntry, CueEnds, CueGeometry, CueLine,
    ExclusionChange, FinishUndo, FixedArea, FixedAreaPage, FixedViewport, HighlightColor, HighlightStyle, LentPixels,
    PagePixels, ReaderChrome, ReaderContents, ReaderCue, ReaderEvent, ReaderFailure, ReaderFootnote, ReaderHandoff,
    ReaderImage, ReaderJump, ReaderLayout, ReaderOnlineLanguages, ReaderPage, ReaderPageText, ReaderPageWords,
    ReaderScreen, ReaderSelection, ReaderSession, ReaderSyncOffer, ReaderTap, ReadingDirection, ReturnHistory,
    SearchHitMark, SearchMatch, SearchSnapshot, SelectionAdjust, SelectionHandle, SelectionHandleGeometry,
    SelectionRect, SyncOfferForm, note_limit,
};
pub use reports::{
    CapturedBuild, ExitReport, PendingPrompt, ReportDevice, ReportFailure, ReportFile, Reports, ReportsEvent,
};
pub use samples::{
    InstalledSample, SampleError, SampleFailure, SampleInfo, SampleStep, SampleWorking, Samples, SamplesEvent,
    SamplesSnapshot,
};
pub use settings::{
    Animations, AppearanceMode, AppearancePalette, BarItem, BarSettings, CollectionPreviews, FirstLaunchStep,
    FixedCrop, FixedFit, FixedLayout, FixedPageLimits, FixedPageView, HighlightMark, PageLayoutSettings,
    PageNumberSource, ParagraphsMode, PhoneSettings, ProgressLineMode, ProgressScope, ReadaloudHighlight, ReadingReset,
    ReadingSettings, Rotation, SettingLimits, TapZone, TextAlignment, TextSettingsLimits, Theme, TypographySettings,
    fixed_page_limits, text_settings_limits,
};
pub use source::{
    BookSource, DocumentCapabilities, LinkFailure, LinkedDeletePreview, LinkedDocument, LinkedFileChange,
    LinkedFileEdit, LinkedFileError, LinkedFileFailure, LinkedFileTarget, LinkedFolder, LinkedListing,
    ProviderDocument, ProviderDocumentReply, ProviderListing, ProviderMutation, ProviderProblem,
};
pub use stats::{
    Stats, StatsBar, StatsBook, StatsBookDetail, StatsBookStatus, StatsCalendar, StatsCalendarDay, StatsCalendarKind,
    StatsDay, StatsDayBook, StatsEvent, StatsGoal, StatsGoalKind, StatsHabits, StatsHome, StatsListened, StatsOverview,
    StatsRead, StatsSession, StatsSpan, StatsTotals,
};
pub use storyteller::{
    Storyteller, StorytellerBook, StorytellerBrowserStep, StorytellerDownload, StorytellerEdition, StorytellerEvent,
    StorytellerFile, StorytellerProblem, StorytellerRequest, StorytellerSeries, StorytellerSetup, StorytellerStep,
    StorytellerSyncOffer, StorytellerSyncStatus,
};
pub use strings::{LanguageResolution, LocaleInfo, MessagePart, Strings, resolve_language, supported_locales};
pub use sync::{
    ProgressSync, SyncChange, SyncEvent, SyncMatching, SyncOffer, SyncProblem, SyncResult, SyncServer, SyncSetup,
    SyncSignIn, SyncStatus,
};

uniffi::setup_scaffolding!();
