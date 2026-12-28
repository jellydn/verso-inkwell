//! What of an audio session crosses the bridge.

use crate::handoff::HandoffMatch;
use crate::library::AudioKind;
use crate::reader::FinishUndo;

/// How a readaloud was last used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReadaloudMode {
    /// In the reader, with or without the narration.
    Read,
    /// In the player, without the pages.
    Listen,
}

/// Where the player finds a track.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AudioSource {
    /// An entry inside the shared `AudioOpened::epub`.
    Zip {
        offset: u64,
        compressed_size: u64,
        size: u64,
        deflated: bool,
        crc32: u32,
    },
    File {
        path: String,
    },
    /// A document of a chosen folder. Every one of these tree URIs reaches it,
    /// as far as its permission lasts.
    Document {
        tree_uris: Vec<String>,
        document_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AudioTrack {
    pub source: AudioSource,
    /// The folder filename or EPUB entry path, unique in the book. Empty for a
    /// single file.
    pub name: String,
    /// From the file's tags; may be empty.
    pub title: String,
    /// 0 when unknown.
    pub duration_ms: u64,
}

/// A place in the audio: a track (an index in `AudioOpened::tracks`) and the
/// time into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AudioPoint {
    pub track: u32,
    pub position_ms: u64,
}

/// What the book opens with.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AudioOpened {
    pub kind: AudioKind,
    /// File or document shared by all ZIP tracks, sent once even for a long SAF route.
    pub epub: Option<AudioSource>,
    /// In playing order.
    pub tracks: Vec<AudioTrack>,
    /// Of the whole book; 0 when unknown.
    pub duration_ms: u64,
    /// The saved place, in today's tracks. None plays from the beginning: never
    /// played, or finished at its end, where playing starts it again.
    pub place: Option<AudioPoint>,
    /// The book's own speed; None follows the phone's setting.
    pub speed: Option<f32>,
    /// None for an audiobook, and a readaloud never listened to.
    pub last_mode: Option<ReadaloudMode>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AudioChapter {
    pub track: u32,
    pub start_ms: u64,
    /// 0 when unknown.
    pub duration_ms: u64,
    /// Never empty: "Ch. 3" when the file has no name for it.
    pub title: String,
}

/// Where the ebook of this audiobook is, in the audio.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AudioHandoff {
    /// The ebook.
    pub from: String,
    pub matched: HandoffMatch,
    /// The chapter it is in; empty without one.
    pub chapter: String,
    /// Basis points of the playing time.
    pub progress: u32,
    pub at: AudioPoint,
}

/// A newer remote Storyteller position in this audiobook or readaloud.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AudioSyncOffer {
    /// UTC Unix milliseconds from Storyteller.
    pub timestamp_ms: u64,
    /// The chapter it falls in; empty without chapters.
    pub chapter: String,
    /// Basis points of the playing time (0..=10000).
    pub progress: u32,
    pub at: AudioPoint,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AudioBookmark {
    pub id: String,
    pub track: u32,
    pub position_ms: u64,
    /// As it was called when the bookmark was made; empty without chapters.
    pub chapter: String,
    /// The sentence a readaloud speaks there; empty without one.
    pub spoken: String,
    pub note: Option<String>,
    /// Local time, to the minute.
    pub created: String,
}

/// What became of a bookmark request.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AudioBookmarkChange {
    Added {
        id: String,
    },
    Removed,
    /// The note was saved; the bookmark has a new id.
    Edited,
    /// One there has a note: ask, then toggle `confirmed`.
    Confirm,
    /// Nothing was changed: it couldn't be saved, or the book is closed or gone.
    Failed,
}

/// Why a book didn't open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AudioFailure {
    Missing,
    /// Its saved place can't be read; opening it anyway would lose it.
    StateUnreadable,
    /// The permission for its chosen folder is gone.
    Access,
    /// Its files aren't as the folder's last listing had them: list it again.
    Changed,
    /// Its provider didn't answer, or failed.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum AudioEvent {
    Opened {
        book: AudioOpened,
    },
    /// `Closed` follows.
    OpenFailed {
        reason: AudioFailure,
        detail: String,
    },
    /// The book's chapters; empty for a single file without any. A track not
    /// read yet counts as one chapter until the list is `complete`.
    Chapters {
        chapters: Vec<AudioChapter>,
        complete: bool,
    },
    /// The answer to `paused`, `seeked`, `ended` or `flush`: whether what was
    /// heard before it is on disk.
    Flushed {
        request_id: u64,
        saved: bool,
    },
    /// The answer to `bookmarks`, in playing order; None when they can't be read.
    Bookmarks {
        request_id: u64,
        bookmarks: Option<Vec<AudioBookmark>>,
    },
    BookmarkChanged {
        request_id: u64,
        change: AudioBookmarkChange,
    },
    /// The answer to `request_handoff`: where to go on, or None when there is
    /// nothing worth offering.
    Handoff {
        request_id: u64,
        offer: Option<AudioHandoff>,
    },
    /// A newer remote Storyteller position for this book; None once answered or cleared.
    SyncOffer {
        offer: Option<AudioSyncOffer>,
    },
    /// The book was finished just now.
    Finished {
        undo: FinishUndo,
    },
    SaveFailed {
        detail: String,
    },
    SaveRecovered,
    /// A thread died; `Closed` follows.
    WorkerGone,
    /// The last event, once: nothing holds the book any more.
    Closed {
        saved: bool,
    },
}
