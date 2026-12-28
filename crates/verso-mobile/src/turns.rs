//! One position FIFO per open book. The reader and the player can share it.
//! Replacing a session of the same kind still waits on that session's worker
//! for its predecessor to finish. Both workers flush earlier queued writes
//! before loading saved state. Claims keep the writer alive through close.
//!
//! What one session does that the other must know (a status change, sound
//! starting or stopping) goes to its inbox as a [`Notice`].
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};

use verso_core::device::Waker;
use verso_core::lock::MutexExt;
use verso_core::stats::Sitting;
use verso_core::stats::tracker::Moment;
use verso_core::store::audio::ReadaloudMode;
use verso_core::store::position::{Status, Writer as Fifo};
use verso_core::store::{BookState, Store};

#[derive(Clone)]
pub(crate) enum Notice {
    /// A save failed, or one worked again after that.
    Save(Result<(), String>),
    /// The other session changed the reading status.
    Status(Status),
    /// The player started or stopped sounding then.
    Narrating(bool, Moment),
}

type Inbox = Mutex<Vec<Notice>>;

struct Shared {
    fifo: Fifo,
    mode: Mutex<ReadaloudMode>,
    inboxes: Mutex<Vec<Weak<Inbox>>>,
    narrating: AtomicBool,
    /// How many sessions have shared it.
    sessions: AtomicU64,
}

/// One session's end of the book's writer. Each sees failure and recovery even
/// when the other drains first.
pub(crate) struct Writer {
    shared: Arc<Shared>,
    inbox: Arc<Inbox>,
    session: u64,
}

impl std::ops::Deref for Writer {
    type Target = Fifo;
    fn deref(&self) -> &Fifo {
        &self.shared.fifo
    }
}

impl Writer {
    pub(crate) fn drain(&self) -> Vec<Notice> {
        for result in self.shared.fifo.drain() {
            self.tell(&Notice::Save(result.map_err(|e| format!("{e:#}"))), true);
        }
        std::mem::take(&mut *self.inbox.lock_unpoisoned())
    }

    fn tell(&self, notice: &Notice, me_too: bool) {
        self.shared.inboxes.lock_unpoisoned().retain(|inbox| {
            let Some(inbox) = inbox.upgrade() else { return false };
            if me_too || !Arc::ptr_eq(&inbox, &self.inbox) {
                inbox.lock_unpoisoned().push(notice.clone());
            }
            true
        });
    }

    pub(crate) fn status(&self, status: Status) {
        self.shared.fifo.status(status);
        self.tell(&Notice::Status(status), false);
    }

    /// The player started or stopped sounding: its time is listening, so the
    /// reader must not count it as reading too.
    pub(crate) fn narrating(&self, on: bool, at: Moment) {
        self.shared.narrating.store(on, Ordering::Relaxed);
        self.tell(&Notice::Narrating(on, at), false);
    }

    /// The FIFO tells sittings apart by key, and every session's tracker counts
    /// its keys from 0.
    pub(crate) fn stats(&self, mut sittings: Vec<Sitting>) {
        for sitting in &mut sittings {
            sitting.key |= self.session << 32;
        }
        self.shared.fifo.stats(sittings);
    }

    /// Both producers run on the bridge thread, just before their place.
    pub(crate) fn mode(&self, next: ReadaloudMode) {
        let mut mode = self.shared.mode.lock_unpoisoned();
        if *mode != next {
            self.shared.fifo.save_readaloud_mode(next);
            *mode = next;
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Lane {
    Reader,
    Audio,
    Cancelled,
}

#[derive(Default)]
struct Book {
    claims: VecDeque<(u64, Lane)>,
    closing: bool,
    writer: Option<Arc<Shared>>,
}

#[derive(Default)]
pub(crate) struct Turns {
    queues: Mutex<Queues>,
    changed: Condvar,
}

#[derive(Default)]
struct Queues {
    last: u64,
    /// The claims of each book, the one whose turn it is first.
    books: HashMap<String, Book>,
}

/// A session's place in its book's queue; dropping it leaves the queue.
pub(crate) struct Claim(Ticket);

/// Waits for a [`Claim`]'s turn on the session's worker.
#[derive(Clone)]
pub(crate) struct Ticket {
    turns: Arc<Turns>,
    book: String,
    number: u64,
}

impl Turns {
    pub(crate) fn claim(self: &Arc<Self>, book: &str) -> Claim {
        self.join(book, Lane::Audio)
    }
    pub(crate) fn reader(self: &Arc<Self>, book: &str) -> Claim {
        self.join(book, Lane::Reader)
    }
    fn join(self: &Arc<Self>, book: &str, lane: Lane) -> Claim {
        let mut queues = self.queues.lock_unpoisoned();
        queues.last += 1;
        let number = queues.last;
        queues.books.entry(book.to_owned()).or_default().claims.push_back((number, lane));
        Claim(Ticket { turns: self.clone(), book: book.to_owned(), number })
    }
}

impl Claim {
    pub(crate) fn writer(&self, store: &Store, saved: &BookState, waker: Waker) -> Writer {
        let mut queues = self.0.turns.queues.lock_unpoisoned();
        let book = queues.books.get_mut(&self.0.book).expect("live claim");
        if let Some(shared) = &book.writer {
            shared.fifo.opened_again();
        }
        let shared = book
            .writer
            .get_or_insert_with(|| {
                Arc::new(Shared {
                    fifo: Fifo::new(store.clone(), self.0.book.clone(), waker),
                    mode: Mutex::new(saved.audio.as_ref().and_then(|a| a.last_mode).unwrap_or(ReadaloudMode::Read)),
                    inboxes: Mutex::default(),
                    narrating: AtomicBool::new(false),
                    sessions: AtomicU64::new(0),
                })
            })
            .clone();
        let narrating = shared.narrating.load(Ordering::Relaxed);
        let inbox = Arc::new(Mutex::new(
            narrating.then(|| Notice::Narrating(true, Moment::now())).into_iter().collect::<Vec<_>>(),
        ));
        shared.inboxes.lock_unpoisoned().push(Arc::downgrade(&inbox));
        let session = shared.sessions.fetch_add(1, Ordering::Relaxed);
        Writer { shared, inbox, session }
    }

    /// Wake a waiting loader, keeping the last FIFO join off the bridge thread.
    pub(crate) fn cancel(&self) {
        let Ticket { turns, book, number } = &self.0;
        let mut queues = turns.queues.lock_unpoisoned();
        if let Some((_, lane)) = queues.books.get_mut(book).and_then(|b| b.claims.iter_mut().find(|(n, _)| n == number))
        {
            *lane = Lane::Cancelled;
        }
        turns.changed.notify_all();
    }

    pub(crate) fn ticket(&self) -> Ticket {
        self.0.clone()
    }
}

impl Ticket {
    /// Wait for the previous session of this kind. False when cancelled.
    pub(crate) fn wait(&self) -> bool {
        let mut queues = self.turns.queues.lock_unpoisoned();
        loop {
            let Some(book) = queues.books.get(&self.book) else { return false };
            let Some(&(_, lane)) = book.claims.iter().find(|(n, _)| *n == self.number) else { return false };
            if lane == Lane::Cancelled {
                return false;
            }
            if !book.closing && book.claims.iter().find(|(_, r)| *r == lane).unwrap().0 == self.number {
                let writer = book.writer.clone();
                drop(queues);
                if let Some(writer) = writer {
                    let _ = writer.fifo.flush();
                }
                return true;
            }
            queues = self.turns.changed.wait(queues).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let Ticket { turns, book, number } = &self.0;
        let mut queues = turns.queues.lock_unpoisoned();
        let Some(queue) = queues.books.get_mut(book) else { return };
        queue.claims.retain(|(n, _)| n != number);
        if queue.claims.is_empty() && !queue.closing {
            // Another session may claim the book while Stop retries a failed
            // save. Hold its loader back until the final join has completed.
            if let Some(writer) = queue.writer.take() {
                queue.closing = true;
                drop(queues);
                drop(writer);
                queues = turns.queues.lock_unpoisoned();
                queues.books.get_mut(book).unwrap().closing = false;
            }
            if queues.books[book].claims.is_empty() {
                queues.books.remove(book);
            }
        }
        drop(queues);
        turns.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_book_goes_to_its_claims_in_order_and_a_dropped_one_stops_waiting() {
        let turns = Arc::new(Turns::default());
        let first = turns.claim("a");
        assert!(turns.claim("b").ticket().wait(), "another book");
        let (second, third) = (turns.claim("a"), turns.claim("a"));
        let waits = [second.ticket(), third.ticket()].map(|ticket| std::thread::spawn(move || ticket.wait()));
        drop(second);
        let [second, third_waits] = waits;
        assert!(!second.join().unwrap());
        assert!(!third_waits.is_finished(), "the first still has the book");
        assert!(first.ticket().wait());
        drop(first);
        assert!(third_waits.join().unwrap());
        drop(third);
        assert!(turns.queues.lock().unwrap().books.is_empty());
    }
}
