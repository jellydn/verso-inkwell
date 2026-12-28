//! The library and import threads and the jobs they take.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, Mutex};

use verso_core::library::collections::Collections;
use verso_core::library::groups::Groups;
use verso_core::library::search::SearchCache;
use verso_core::library::sort::Ranks;
use verso_core::library::worker::Worker;
use verso_core::library::{Book, LibraryIndex, covers as cover_cache};
use verso_core::lock::MutexExt;
use verso_core::store::Store;

use super::actions::{UndoEntry, run_book_action, run_finish_undo, run_undo};
use super::collections::{
    CollectionOp, CollectionUndoRecord, available_books, collection_change, collection_summary, collections_holding,
    run_collection_op,
};
use super::companions::{CompanionEdit, Companions};
use super::details::{DetailsExtras, folder_display_name, plain_synopsis, root_labels};
use super::home::{load_home, post_home_update};
use super::listing::{build_listing, build_scope_books};
use super::types::Saved;
use super::{
    BookAction, BookDetails, BookItem, BookStatus, CollectionAction, HomeSnapshot, Library, LibraryBrowse,
    LibraryEvent, LibraryQuery, LibraryWorker, NextBook, NextBookKind,
};
use crate::bridge::{self, Bridge, Lane};
use crate::error::MobileError;
use crate::import;
use crate::jobs::JobWorker;
use crate::reader::FinishUndo;
use crate::source::{Discovery, FileAction, LinkedFolder, LinkedListing, Links};

pub(super) enum ImportJob {
    Restore,
    Import {
        request_id: u64,
        file: File,
        display_name: String,
        mime_type: Option<String>,
    },
    Link {
        request_id: u64,
        listings: Vec<LinkedListing>,
        retry: bool,
        stops: u64,
    },
    Unlink {
        request_id: u64,
        uri: String,
    },
    LinkedBook {
        request_id: u64,
        authority: String,
        document_id: String,
    },
    CheckLinkedBook {
        request_id: u64,
        book_id: String,
    },
    AddLinkedFolder {
        request_id: u64,
        folder: LinkedFolder,
    },
    FileAction {
        request_id: u64,
        action: FileAction,
    },
    #[cfg(test)]
    Die,
}

pub(super) enum LibraryJob {
    Cover {
        request_id: u64,
        key: String,
        small: bool,
    },
    /// `covers::player_cover` of `book`, made off this thread.
    PlayerCover {
        request_id: u64,
        book: Box<Book>,
    },
    LoadHome {
        /// Rebuild Home in full after a reader session, keeping the quick
        /// update that still keeps the phone responsive.
        rebuild: bool,
    },
    LoadOpened,
    Action {
        request_id: u64,
        action: BookAction,
        ids: Vec<String>,
        since: u64,
    },
    Undo {
        request_id: u64,
        /// The action request a toast's Undo belongs to; older ones do nothing.
        action_request_id: u64,
        since: u64,
    },
    UndoFinish {
        request_id: u64,
        undo: FinishUndo,
        since: u64,
    },
    Listing {
        request_id: u64,
        lane: Lane,
        generation: u64,
        query: LibraryQuery,
        index: Arc<LibraryIndex>,
        collections: Arc<Collections>,
        groups: Arc<Groups>,
    },
    ScopeBooks {
        request_id: u64,
        query: LibraryQuery,
        index: Arc<LibraryIndex>,
        collections: Arc<Collections>,
        groups: Arc<Groups>,
    },
    Details {
        request_id: u64,
        lane: Lane,
        generation: u64,
        book: Box<BookItem>,
        extras: Box<DetailsExtras>,
    },
    NextBook {
        request_id: u64,
        lane: Lane,
        generation: u64,
        finished_id: String,
        index: Arc<LibraryIndex>,
        collections: Arc<Collections>,
    },
    Collections {
        request_id: u64,
    },
    CollectionsHolding {
        request_id: u64,
        ids: Vec<String>,
    },
    CollectionEdit {
        request_id: u64,
        op: CollectionOp,
        since: u64,
    },
    CollectionUndo {
        request_id: u64,
        action_request_id: u64,
    },
    /// Sends the pairs: as the thread starts, and when they were lost.
    ReadCompanions,
    /// The library changed; `index` is None while a scan is still filling it.
    Published {
        index: Option<Arc<LibraryIndex>>,
        since: u64,
    },
    Companion {
        request_id: u64,
        id: String,
    },
    CompanionCandidates {
        request_id: u64,
        id: String,
        query: String,
    },
    CompanionEdit {
        request_id: u64,
        edit: CompanionEdit,
        since: u64,
    },
    #[cfg(test)]
    Die,
}

/// The saved state of the books of `index`, each read once; [`Saved::NONE`]
/// for an unavailable one.
fn saved_states<'a>(store: &'a Store, index: &'a LibraryIndex) -> impl Fn(usize) -> Saved + 'a {
    let saved = store.saved_book_ids();
    let cache: RefCell<HashMap<usize, Saved>> = RefCell::new(HashMap::new());
    move |i| {
        if let Some(&found) = cache.borrow().get(&i) {
            return found;
        }
        let value = match index.books.get(i).filter(|book| book.available) {
            Some(book) => Saved::of(&saved.book(store, &book.id)),
            None => Saved::NONE,
        };
        cache.borrow_mut().insert(i, value);
        value
    }
}

/// What making one player cover needs.
struct PlayerCover {
    store: Store,
    bridge: Arc<Bridge<LibraryEvent>>,
    covers: Arc<Mutex<HashSet<u64>>>,
    request_id: u64,
}

impl PlayerCover {
    /// Answers the request with the PNG, unless its caller left meanwhile.
    fn run(self, book: &Book) {
        if !self.covers.lock_unpoisoned().contains(&self.request_id) {
            return;
        }
        let stretch = self.store.config().stretch_covers;
        let key = cover_cache::key(book, self.store.color_mode(), stretch);
        // A decoder's panic must still answer.
        let png = bridge::call("player cover", || Ok(cover_cache::player_cover(book, &self.store, stretch)))
            .ok()
            .and_then(|made| made.inspect_err(|e| log::debug!("player cover: {e:#}")).ok().flatten())
            .and_then(|path| std::fs::read(path).ok());
        if self.covers.lock_unpoisoned().remove(&self.request_id) {
            self.bridge.post_always(player_cover_event(self.request_id, key, png));
        }
    }
}

fn player_cover_event(request_id: u64, key: String, png: Option<Vec<u8>>) -> LibraryEvent {
    LibraryEvent::Cover { request_id, key, png, small: false }
}

impl Library {
    /// Starts the library job thread. Its caches and Undo records live in the
    /// thread's closure.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_jobs(
        store: &Store,
        bridge: &Arc<Bridge<LibraryEvent>>,
        links: &Arc<Links>,
        books_dir: &Path,
        covers: &Arc<Mutex<HashSet<u64>>>,
        ready_home: &Arc<Mutex<Option<HomeSnapshot>>>,
        worker: &Worker,
        language: &Arc<Mutex<String>>,
    ) -> Result<JobWorker<LibraryJob>, MobileError> {
        let job_worker = {
            let (store, bridge, links, books_dir) =
                (store.clone(), bridge.clone(), links.clone(), books_dir.to_path_buf());
            let covers = covers.clone();
            // One player cover is made at a time: making one clears out the others'.
            let player_covers = Arc::new(Mutex::new(()));
            let ready_home = ready_home.clone();
            let language = language.clone();
            let mut ranks: Ranks = HashMap::new();
            let mut search = SearchCache::default();
            let mut search_index: Option<Arc<LibraryIndex>> = None;
            let mut last_action: Option<(u64, Vec<UndoEntry>, u64)> = None;
            let mut last_collection_action: Option<CollectionUndoRecord> = None;
            let worker = worker.clone();
            let gone = LibraryEvent::WorkerGone { worker: LibraryWorker::Job };
            let mut companions = Companions::default();
            let (posts, saved) = (bridge.clone(), store.clone());
            let mut handle = move |job, companions: &mut Companions| match job {
                #[cfg(test)]
                LibraryJob::Die => panic!("the job thread died"),
                LibraryJob::Cover { request_id, key, small } => {
                    if !covers.lock_unpoisoned().contains(&request_id) {
                        return;
                    }
                    let path = if small { store.small_cover_path(&key) } else { store.cover_path(&key) };
                    let png = std::fs::read(path).ok();
                    if covers.lock_unpoisoned().remove(&request_id) {
                        bridge.post_always(LibraryEvent::Cover { request_id, key, png, small });
                    }
                }
                LibraryJob::PlayerCover { request_id, book } => {
                    let making = PlayerCover {
                        // Nothing joins this thread, so it must not keep the services.
                        store: store.worker_clone(),
                        bridge: bridge.clone(),
                        covers: covers.clone(),
                        request_id,
                    };
                    let one = player_covers.clone();
                    // Reading the book and decoding its art takes long enough
                    // to hold up the covers of a grid, so it has its own thread.
                    let thread = std::thread::Builder::new().name("verso-mobile-player-cover".to_owned());
                    if let Err(e) = thread.spawn(move || {
                        let _one = one.lock_unpoisoned();
                        making.run(&book);
                    }) {
                        log::warn!("starting the player cover thread: {e}");
                        if covers.lock_unpoisoned().remove(&request_id) {
                            bridge.post_always(player_cover_event(request_id, String::new(), None));
                        }
                    }
                }
                LibraryJob::LoadHome { rebuild } => {
                    ranks = store.opened().map(|opened| opened.ranks()).unwrap_or_default();
                    load_home(&store, &worker, &bridge, &ready_home);
                    if rebuild {
                        worker.refresh_home();
                    }
                }
                LibraryJob::LoadOpened => {
                    ranks = store.opened().map(|opened| opened.ranks()).unwrap_or_default();
                }
                LibraryJob::Action { request_id, action, ids, since } => {
                    let index = worker.current();
                    let run = run_book_action(&store, &index, action, &ids, since);
                    last_action = Some((request_id, run.undo, since));
                    post_home_update(&store, &worker, &bridge, &ready_home);
                    bridge.post_always(LibraryEvent::BookAction {
                        request_id,
                        action,
                        changed: run.changed,
                        error: run.error,
                    });
                }
                LibraryJob::Undo { request_id, action_request_id, since } => {
                    let (attempted, changed, error) = match last_action.take() {
                        Some((id, entries, action_since)) if id == action_request_id => {
                            let attempted = !entries.is_empty();
                            let (changed, error) = if attempted {
                                let index = worker.current();
                                run_undo(&store, &index, entries, action_since.min(since))
                            } else {
                                (Vec::new(), None)
                            };
                            (attempted, changed, error)
                        }
                        other => {
                            last_action = other;
                            (false, Vec::new(), None)
                        }
                    };
                    if attempted {
                        post_home_update(&store, &worker, &bridge, &ready_home);
                    }
                    bridge.post_always(LibraryEvent::Undo { request_id, changed, error });
                }
                LibraryJob::UndoFinish { request_id, undo, since } => {
                    let (changed, error) = run_finish_undo(&store, &worker.current(), &undo, since);
                    if !changed.is_empty() {
                        post_home_update(&store, &worker, &bridge, &ready_home);
                    }
                    bridge.post_always(LibraryEvent::Undo { request_id, changed, error });
                }
                LibraryJob::Listing { request_id, lane, generation, query, index, collections, groups } => {
                    if search_index.as_ref().is_none_or(|cached| !Arc::ptr_eq(cached, &index)) {
                        search.sync(&index);
                        search_index = Some(index.clone());
                    }
                    let user_collections = match store.collections() {
                        Ok(collections) => collections,
                        Err(error) => {
                            log::warn!("reading collections for a listing: {error}");
                            Vec::new()
                        }
                    };
                    // Only saved books are read, and each once per listing: Status groups need
                    // every status, while other tabs only read the listed books' progress.
                    let states = saved_states(&store, &index);
                    let labels = (query.browse == LibraryBrowse::Folders
                        && query.folder.is_none()
                        && collections.roots.len() > 1)
                        .then(|| root_labels(&links, &books_dir, &language.lock_unpoisoned()));
                    let listing = build_listing(
                        &index,
                        &collections,
                        &groups,
                        &user_collections,
                        &mut search,
                        &ranks,
                        &states,
                        labels.as_ref(),
                        &query,
                    );
                    bridge.post(lane, generation, LibraryEvent::Listing { request_id, listing });
                }
                LibraryJob::ScopeBooks { request_id, query, index, collections, groups } => {
                    let user_collections = match store.collections() {
                        Ok(collections) => collections,
                        Err(error) => {
                            log::warn!("reading collections for scope books: {error}");
                            Vec::new()
                        }
                    };
                    let states = saved_states(&store, &index);
                    let books =
                        build_scope_books(&index, &collections, &groups, &user_collections, &ranks, &states, &query);
                    bridge.post_always(LibraryEvent::ScopeBooks { request_id, books });
                }
                LibraryJob::Details { request_id, lane, generation, book, extras } => {
                    let mut book = *book;
                    let DetailsExtras {
                        path,
                        wants_synopsis,
                        authors,
                        series,
                        genres,
                        folder,
                        file_name,
                        file_size,
                        language,
                        added_day,
                    } = *extras;
                    let state = store.book(&book.id);
                    let saved = Saved::of(&state);
                    let status: BookStatus = saved.status.into();
                    let Saved { progress, pinned, hidden, .. } = saved;
                    book = book.with_saved(saved);
                    let synopsis = if wants_synopsis {
                        match verso_core::library::read_synopsis(&path) {
                            Ok(text) => text.and_then(|raw| plain_synopsis(&raw)),
                            Err(error) => {
                                log::debug!("reading synopsis for {}: {error}", path.display());
                                None
                            }
                        }
                    } else {
                        None
                    };
                    // The count behind the details screen's Notes row.
                    let annotations = worker
                        .current()
                        .books
                        .iter()
                        .find(|b| b.id == book.id)
                        .map(|b| if b.annotation_id.is_empty() { b.id.clone() } else { b.annotation_id.clone() })
                        .unwrap_or_else(|| book.id.clone());
                    // The manifest alone: reading every record file would cost
                    // thousands of reads for a book with many imported highlights.
                    let annotations =
                        u32::try_from(verso_core::annotations::notes::count(&store, &annotations)).unwrap_or(u32::MAX);
                    let details = BookDetails {
                        book,
                        status,
                        progress,
                        last_opened: state.last_opened,
                        finished: state.finished,
                        pinned,
                        hidden,
                        synopsis,
                        annotations,
                        authors,
                        series,
                        genres,
                        folder,
                        file_name,
                        file_size,
                        language,
                        added_day,
                    };
                    bridge.post(lane, generation, LibraryEvent::Details { request_id, details: Box::new(details) });
                }
                LibraryJob::NextBook { request_id, lane, generation, finished_id, index, collections } => {
                    let saved = store.saved_book_ids();
                    let state_of = |id: &str| saved.book(&store, id);
                    let next = match index.books.iter().find(|book| book.id == finished_id) {
                        Some(finished) => {
                            let offer = verso_core::library::next::next_book(&index, finished, state_of);
                            let book = offer
                                .book
                                .map(|book| BookItem::from(book).with_saved(Saved::of(&saved.book(&store, &book.id))));
                            NextBook {
                                book,
                                kind: offer.kind.map(NextBookKind::from),
                                ended: offer.ended,
                                series: finished.metadata.series.clone(),
                                folder: folder_display_name(
                                    finished,
                                    &collections,
                                    &root_labels(&links, &books_dir, &language.lock_unpoisoned()),
                                ),
                            }
                        }
                        // The dispatcher checked the book was there; a delete
                        // since then still answers.
                        None => NextBook {
                            book: None,
                            kind: None,
                            ended: false,
                            series: String::new(),
                            folder: String::new(),
                        },
                    };
                    bridge.post(lane, generation, LibraryEvent::NextBook { request_id, next });
                }
                LibraryJob::Collections { request_id } => {
                    let (collections, error) = match store.collections() {
                        Ok(collections) => {
                            let index = worker.current();
                            let books = available_books(&index);
                            let summaries = collections.iter().map(|c| collection_summary(c, &books)).collect();
                            (summaries, None)
                        }
                        Err(error) => (Vec::new(), Some(error.into())),
                    };
                    bridge.post_always(LibraryEvent::Collections { request_id, collections, error });
                }
                LibraryJob::CollectionsHolding { request_id, ids } => match store.collections() {
                    Ok(collections) => {
                        let held = collections_holding(&collections, &ids);
                        bridge.post_always(LibraryEvent::CollectionsHolding { request_id, ids: held, error: None });
                    }
                    Err(error) => bridge.post_always(LibraryEvent::CollectionsHolding {
                        request_id,
                        ids: Vec::new(),
                        error: Some(error.into()),
                    }),
                },
                LibraryJob::CollectionEdit { request_id, op, since } => {
                    let action = op.action();
                    match run_collection_op(&store, &op, since) {
                        Ok(core) => {
                            let undo = core.undo.clone();
                            let index = worker.current();
                            let change = collection_change(&store, &index, action, core);
                            last_collection_action = Some(CollectionUndoRecord { request_id, undo, since });
                            bridge.post_always(LibraryEvent::CollectionEdited {
                                request_id,
                                change: Some(change),
                                error: None,
                            });
                        }
                        Err(error) => bridge.post_always(LibraryEvent::CollectionEdited {
                            request_id,
                            change: None,
                            error: Some(error.into()),
                        }),
                    }
                }
                LibraryJob::CollectionUndo { request_id, action_request_id } => {
                    let record = last_collection_action.take();
                    match record {
                        Some(record) if record.request_id == action_request_id => match record.undo {
                            Some(undo) => {
                                let index = worker.current();
                                let keep = |id: &str| !store.book_removed_since(id, record.since);
                                match store.undo_collection(&undo, &keep) {
                                    Ok(core) => {
                                        let change = collection_change(&store, &index, CollectionAction::Undo, core);
                                        bridge.post_always(LibraryEvent::CollectionUndo {
                                            request_id,
                                            change: Some(change),
                                            error: None,
                                        });
                                    }
                                    Err(error) => bridge.post_always(LibraryEvent::CollectionUndo {
                                        request_id,
                                        change: None,
                                        error: Some(error.into()),
                                    }),
                                }
                            }
                            None => bridge.post_always(LibraryEvent::CollectionUndo {
                                request_id,
                                change: None,
                                error: None,
                            }),
                        },
                        Some(record) => {
                            last_collection_action = Some(record);
                            bridge.post_always(LibraryEvent::CollectionUndo { request_id, change: None, error: None });
                        }
                        None => {
                            bridge.post_always(LibraryEvent::CollectionUndo { request_id, change: None, error: None })
                        }
                    }
                }
                LibraryJob::ReadCompanions => companions.tell_again(&store, &bridge),
                LibraryJob::Published { index, since } => match index {
                    Some(index) => companions.published(index, since),
                    None => companions.tell(&store, &bridge),
                },
                LibraryJob::Companion { request_id, id } => {
                    let info = companions.info(&store, &worker.current(), &id);
                    bridge.post_always(LibraryEvent::CompanionRead { request_id, info });
                }
                LibraryJob::CompanionCandidates { request_id, id, query } => {
                    let index = worker.current();
                    if search_index.as_ref().is_none_or(|cached| !Arc::ptr_eq(cached, &index)) {
                        search.sync(&index);
                        search_index = Some(index.clone());
                    }
                    let candidates = companions.candidates(&store, &index, &search, &id, &query);
                    bridge.post_always(LibraryEvent::CompanionCandidates { request_id, candidates });
                }
                LibraryJob::CompanionEdit { request_id, edit, since } => {
                    let (removed, error) = match companions.edit(&store, &worker.current(), &edit, since) {
                        Ok(removed) => (removed, None),
                        Err(error) => (Vec::new(), Some(error)),
                    };
                    companions.tell(&store, &bridge);
                    bridge.post_always(LibraryEvent::CompanionEdited { request_id, removed, error });
                }
            };
            JobWorker::spawn_with_idle("verso-mobile-library", posts.clone(), gone, move |job| {
                match job {
                    Some(job) => handle(job, &mut companions),
                    None => companions.pass(&saved, &posts),
                }
                companions.waits()
            })
            .map_err(|e| MobileError::Io { message: format!("starting the library worker: {e}") })?
        };
        Ok(job_worker)
    }

    /// Starts the import thread, which also owns linked-folder discovery.
    pub(super) fn spawn_import_jobs(
        store: &Store,
        worker: &Worker,
        bridge: &Arc<Bridge<LibraryEvent>>,
        books_dir: &Path,
        links: &Arc<Links>,
    ) -> Result<JobWorker<ImportJob>, MobileError> {
        let import_worker = {
            let links = links.clone();
            let (store, worker, bridge, books_dir) =
                (store.clone(), worker.clone(), bridge.clone(), books_dir.to_path_buf());
            let gone = LibraryEvent::WorkerGone { worker: LibraryWorker::Import };
            let posts = bridge.clone();
            let text_files = store.config().text_files;
            let mut discovery =
                Discovery::new(links.clone(), worker.clone(), text_files, move |event| posts.post_always(event));
            JobWorker::spawn_with_idle("verso-mobile-import", bridge.clone(), gone, move |job| match job {
                #[cfg(test)]
                Some(ImportJob::Die) => panic!("the import thread died"),
                None => discovery.read_next(),
                Some(ImportJob::Import { request_id, file, display_name, mime_type }) => {
                    let event = match import::import_book(
                        file,
                        &display_name,
                        mime_type.as_deref(),
                        &books_dir,
                        &store,
                        &worker,
                    ) {
                        Ok(book) => LibraryEvent::Imported { request_id, book: BookItem::from(&book) },
                        Err(error) => LibraryEvent::ImportFailed { request_id, error },
                    };
                    bridge.post_always(event);
                    true
                }
                Some(ImportJob::Restore) => {
                    links.restore();
                    bridge.wake_others(bridge::dirty::REPORTS);
                    bridge.wake();
                    discovery.resume();
                    true
                }
                Some(ImportJob::Link { request_id, listings, retry, stops }) => {
                    discovery.reconcile(request_id, listings, retry, stops);
                    true
                }
                Some(ImportJob::Unlink { request_id, uri }) => {
                    discovery.unlink(request_id, uri);
                    true
                }
                Some(ImportJob::LinkedBook { request_id, authority, document_id }) => {
                    discovery.linked_book_for(request_id, &authority, &document_id);
                    true
                }
                Some(ImportJob::CheckLinkedBook { request_id, book_id }) => {
                    discovery.check_linked_book(request_id, &book_id);
                    true
                }
                Some(ImportJob::AddLinkedFolder { request_id, folder }) => {
                    let error = discovery.add_folder(folder).err();
                    bridge.post_always(LibraryEvent::LinkedFolderSaved { request_id, error });
                    true
                }
                Some(ImportJob::FileAction { request_id, action }) => {
                    let outcome = discovery.file_action(request_id, action);
                    bridge.post_always(LibraryEvent::LinkedFileEdited {
                        request_id,
                        change: outcome.change,
                        error: outcome.error,
                    });
                    true
                }
            })
            .map_err(|e| MobileError::Io { message: format!("starting the import worker: {e}") })?
        };
        Ok(import_worker)
    }
}
