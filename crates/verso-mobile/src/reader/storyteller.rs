//! Storyteller v2 reading-position sync for an open `ReaderSession`.
//!
//! Talks to `verso-storyteller-sync` through [`StorytellerSyncHub`] and asks
//! `verso-book` to map crengine positions ↔ Readium locators without blocking
//! the bridge thread. Incoming Storyteller offers surface through the same
//! `ReaderEvent::SyncOffer` channel as KOSync/Readest.

use verso_core::document::Position;
use verso_core::document::thread::{Command, Page};
use verso_core::reader::offer::page_by_progress;
use verso_core::stats::tracker::Moment;
use verso_core::storyteller::StorytellerSource;
use verso_core::storyteller::sync::{
    OpenBookSync, ReadiumLocations, ReadiumLocator, ResolvedLocator, StorytellerPosition, SyncEvent as CoreSyncEvent,
    SyncJob as CoreSyncJob,
};
use verso_core::sync::service::Trigger;

use super::history::Leave;
use super::types::{ReaderSyncOffer, SyncOfferForm};
use super::{Phase, Session};

#[derive(Default)]
pub(super) struct StorytellerState {
    source: Option<StorytellerSource>,
    sign_out_epoch: u64,
    shown: bool,
    read_at_ms: u64,
    moved: bool,
    latest_locator: Option<ReadiumLocator>,
    /// Last known non-empty spine `href`, retained so a fallback push before
    /// `Reply::StorytellerLocator` arrives never sends an invalid empty `href`.
    last_href: Option<String>,
    locator_request: Option<(u64, u64)>,
    next_request: u64,
    found: Option<FoundOffer>,
    landing: Option<u64>,
}

struct FoundOffer {
    position: StorytellerPosition,
    resolving: Option<(u64, u64)>,
    place: Option<(u64, usize, Option<Position>)>,
    offset: Option<u64>,
    form: Option<SyncOfferForm>,
}

impl Session {
    pub(super) fn start_storyteller(&mut self, last_read: u64) {
        let Some(source) = self.book.storyteller.clone() else { return };
        let epoch = self.storyteller_sync.sign_out_epoch();
        self.storyteller = StorytellerState {
            source: Some(source.clone()),
            sign_out_epoch: epoch,
            read_at_ms: last_read.saturating_mul(1000),
            ..Default::default()
        };
        self.storyteller_sync.set_open_reader(Some(OpenBookSync {
            book_id: self.book.id.clone(),
            source: source.clone(),
            generation: self.opened,
            local: None,
        }));
        self.storyteller_sync.send(CoreSyncJob::Pull {
            book_id: self.book.id.clone(),
            source,
            local_timestamp_ms: (last_read > 0).then(|| last_read.saturating_mul(1000)),
            generation: self.opened,
        });
    }

    fn fallback_storyteller_locator(&self) -> Option<ReadiumLocator> {
        let page = self.shown.as_ref()?;
        let href = self.storyteller.last_href.clone().filter(|h| !h.is_empty())?;
        let total_progression = (f64::from(page.progress) / 10_000.0).clamp(0.0, 1.0);
        Some(ReadiumLocator {
            href,
            media_type: "application/xhtml+xml".to_owned(),
            title: None,
            locations: Some(ReadiumLocations { total_progression: Some(total_progression), ..Default::default() }),
        })
    }

    fn current_storyteller_position(&self) -> Option<StorytellerPosition> {
        let locator = self.storyteller.latest_locator.clone().or_else(|| self.fallback_storyteller_locator())?;
        let timestamp = self.storyteller.read_at_ms;
        Some(StorytellerPosition { locator, timestamp })
    }

    pub(super) fn storyteller_presented(&mut self, new: bool, relaid: bool, at: Moment) {
        if self.storyteller.source.is_none() {
            return;
        }
        self.check_storyteller_sign_out();
        let Some(page) = self.shown.clone() else { return };
        let landed = self.jump == 0 && self.target == (page.number, page.part);
        let relaid = relaid || self.anchor_held == Some((page.generation, page.number, page.part));

        if !self.storyteller.shown {
            self.storyteller.shown = true;
        } else if new
            && landed
            && let Some(timestamp_ms) = self.storyteller.landing.take()
        {
            self.storyteller.moved = false;
            self.storyteller.read_at_ms = at.unix.saturating_mul(1000).max(timestamp_ms);
            self.storyteller_sync.send(CoreSyncJob::Settled {
                book_id: self.book.id.clone(),
                timestamp_ms,
                taken: true,
            });
        } else if new && !relaid {
            self.storyteller.moved = true;
            self.storyteller.read_at_ms = at.unix.saturating_mul(1000);
            if self.storyteller.landing.is_none()
                && !self.selection.active()
                && let Some(found) = self.storyteller.found.take()
            {
                if found.form.is_some() {
                    self.storyteller_sync.send(CoreSyncJob::Settled {
                        book_id: self.book.id.clone(),
                        timestamp_ms: found.position.timestamp,
                        taken: false,
                    });
                    self.tell_offer();
                } else {
                    self.storyteller.found = Some(found);
                }
            }
        }

        if new || self.storyteller.latest_locator.is_none() {
            if new {
                self.storyteller.latest_locator = None;
            }
            if self.storyteller.read_at_ms > 0
                && let Some(pos) = self.current_storyteller_position()
            {
                self.storyteller_sync.update_reader_position(&self.book.id, pos);
            }
            if !self.fixed {
                self.storyteller.next_request += 1;
                let request_id = self.storyteller.next_request;
                let generation = page.generation;
                self.storyteller.locator_request = Some((generation, request_id));
                let total_progression = (f64::from(page.progress) / 10_000.0).clamp(0.0, 1.0);
                self.send(Command::StorytellerLocator {
                    generation,
                    request_id,
                    position: page.position.clone(),
                    total_progression,
                    title: None,
                });
            }
        }
        self.resolve_storyteller_offer();
    }

    pub(super) fn receive_storyteller_locator(
        &mut self,
        generation: u64,
        request_id: u64,
        locator: Option<ReadiumLocator>,
    ) {
        if self.storyteller.locator_request != Some((generation, request_id)) {
            return;
        }
        self.storyteller.locator_request = None;
        if let Some(locator) = locator {
            if !locator.href.is_empty() {
                self.storyteller.last_href = Some(locator.href.clone());
            }
            self.storyteller.latest_locator = Some(locator.clone());
            if self.storyteller.read_at_ms > 0 {
                let position = StorytellerPosition { locator, timestamp: self.storyteller.read_at_ms };
                self.storyteller_sync.update_reader_position(&self.book.id, position);
            }
        }
    }

    pub(super) fn storyteller_leaves(&mut self, trigger: Trigger) {
        let Some(source) = self.storyteller.source.clone() else { return };
        if self.storyteller.moved
            && let Some(position) = self.current_storyteller_position()
        {
            self.storyteller.moved = false;
            self.storyteller_sync.send(CoreSyncJob::Push { book_id: self.book.id.clone(), source, position });
        } else {
            self.storyteller_sync.send(CoreSyncJob::Flush);
        }
        if trigger == Trigger::Close {
            self.storyteller_sync.set_open_reader(None);
            self.storyteller = StorytellerState::default();
        }
    }

    pub(super) fn storyteller_returned(&mut self) {
        let Some(source) = self.storyteller.source.clone() else { return };
        self.check_storyteller_sign_out();
        self.storyteller_sync.send(CoreSyncJob::Pull {
            book_id: self.book.id.clone(),
            source,
            local_timestamp_ms: (self.storyteller.read_at_ms > 0).then_some(self.storyteller.read_at_ms),
            generation: self.opened,
        });
    }

    pub(super) fn storyteller_reconnected(&mut self) {
        if self.phase != Phase::Open {
            return;
        }
        let Some(source) = self.storyteller.source.clone() else { return };
        self.check_storyteller_sign_out();
        if self.storyteller.moved
            && let Some(position) = self.current_storyteller_position()
        {
            self.storyteller.moved = false;
            self.storyteller_sync.send(CoreSyncJob::Push {
                book_id: self.book.id.clone(),
                source: source.clone(),
                position,
            });
        }
        if !self.sync.away {
            self.storyteller_sync.send(CoreSyncJob::Pull {
                book_id: self.book.id.clone(),
                source,
                local_timestamp_ms: (self.storyteller.read_at_ms > 0).then_some(self.storyteller.read_at_ms),
                generation: self.opened,
            });
        }
    }

    fn check_storyteller_sign_out(&mut self) {
        let epoch = self.storyteller_sync.sign_out_epoch();
        if epoch != self.storyteller.sign_out_epoch {
            self.storyteller.sign_out_epoch = epoch;
            self.storyteller.landing = None;
            if self.storyteller.found.take().is_some() {
                self.tell_offer();
            }
        }
    }

    pub(super) fn receive_storyteller(&mut self) {
        if self.storyteller.source.is_none() {
            return;
        }
        self.check_storyteller_sign_out();
        for event in self.storyteller_sync.take_reader_offers() {
            let CoreSyncEvent::Offer { book_id, generation, position, .. } = event else { continue };
            if book_id != self.book.id
                || generation.is_some_and(|g| g != self.opened)
                || self.sync.away
                || self.storyteller.landing.is_some()
            {
                continue;
            }
            if self.storyteller.found.as_ref().is_some_and(|existing| existing.position.timestamp == position.timestamp)
            {
                continue;
            }
            self.storyteller.found =
                Some(FoundOffer { position: *position, resolving: None, place: None, offset: None, form: None });
        }
        self.resolve_storyteller_offer();
    }

    fn resolve_storyteller_offer(&mut self) {
        let generation = self.cache.generation;
        if !self.laid_out() || self.shown.as_ref().is_none_or(|page| page.generation != generation) {
            return;
        }
        let Some(found) = &mut self.storyteller.found else { return };
        if found.place.as_ref().is_some_and(|(of, _, _)| *of == generation) {
            return self.decide_storyteller_offer();
        }
        if found.resolving.is_some_and(|(of, _)| of == generation) {
            return;
        }
        if self.fixed {
            let resolved = found.position.locator.total_progression().map(|p| {
                let (page, progress) = page_by_progress(p, self.pages);
                ResolvedLocator::TotalProgression { page, progress }
            });
            self.apply_storyteller_resolved(generation, resolved);
            return;
        }
        self.storyteller.next_request += 1;
        let request_id = self.storyteller.next_request;
        let locator = found.position.locator.clone();
        found.resolving = Some((generation, request_id));
        self.send(Command::ResolveStorytellerLocator { generation, request_id, locator });
    }

    pub(super) fn receive_storyteller_resolved(
        &mut self,
        generation: u64,
        request_id: u64,
        resolved: Option<ResolvedLocator>,
    ) {
        let Some(found) = &mut self.storyteller.found else { return };
        if found.resolving != Some((generation, request_id)) {
            return;
        }
        found.resolving = None;
        if generation == self.cache.generation {
            self.apply_storyteller_resolved(generation, resolved);
        }
    }

    fn apply_storyteller_resolved(&mut self, generation: u64, resolved: Option<ResolvedLocator>) {
        let Some(found) = &mut self.storyteller.found else { return };
        let (page, position) = match resolved {
            Some(ResolvedLocator::Element { position, page }) => (page, Some(position)),
            Some(ResolvedLocator::TotalProgression { page, .. }) => (page, None),
            None => match found.position.locator.total_progression() {
                Some(p) => (page_by_progress(p, self.pages).0, None),
                None => {
                    let timestamp_ms = found.position.timestamp;
                    self.storyteller.found = None;
                    self.storyteller_sync.send(CoreSyncJob::Settled {
                        book_id: self.book.id.clone(),
                        timestamp_ms,
                        taken: false,
                    });
                    self.tell_offer();
                    return;
                }
            },
        };
        let page = page.min(self.pages.saturating_sub(1));
        found.place = Some((generation, page, position));
        found.offset = None;
        if !self.fixed {
            self.ask(page, 0, true);
        }
        self.decide_storyteller_offer();
    }

    pub(super) fn storyteller_offer_drawn(&mut self, page: &Page) {
        if let Some(found) = &mut self.storyteller.found
            && found.place.as_ref().is_some_and(|(g, num, _)| (*g, *num) == (page.generation, page.number))
            && page.part == 0
            && found.offset != page.offset
        {
            found.offset = page.offset;
            self.tell_offer();
        }
    }

    fn decide_storyteller_offer(&mut self) {
        let generation = self.cache.generation;
        let Some(here) = self.shown.as_ref().filter(|page| page.generation == generation).map(|page| page.number)
        else {
            return;
        };
        let Some(found) = &self.storyteller.found else { return };
        let Some((_, page, _)) = found.place.as_ref().filter(|(of, _, _)| *of == generation) else { return };
        let page = *page;
        if found.form.is_some() {
            return self.tell_offer();
        }
        if self.jump != 0 || self.shown.as_ref().is_some_and(|p| self.target != (p.number, p.part)) {
            return;
        }
        if page == here {
            let timestamp_ms = found.position.timestamp;
            self.storyteller.found = None;
            self.storyteller_sync.send(CoreSyncJob::Settled {
                book_id: self.book.id.clone(),
                timestamp_ms,
                taken: false,
            });
            return self.tell_offer();
        }
        let bare = !self.covered && !self.selection.active() && !self.search.active() && self.adjusting.is_none();
        let fresh = bare && !self.sync.touched && !self.sync.chosen;
        let form = if fresh { SyncOfferForm::Card } else { SyncOfferForm::Pill };
        if let Some(found) = &mut self.storyteller.found {
            found.form = Some(form);
        }
        self.tell_offer();
    }

    pub(super) fn storyteller_offer_snapshot(&self) -> Option<ReaderSyncOffer> {
        let found = self.storyteller.found.as_ref()?;
        let form = found.form?;
        let (_, page, _) = found.place.as_ref()?;
        Some(ReaderSyncOffer {
            form,
            device: "Storyteller".to_owned(),
            left_at: found.position.timestamp / 1000,
            progress: self.share_of_page(*page),
            label: self.page_numbering().point_label(*page, found.offset),
            from_label: self.label_here(),
        })
    }

    pub(super) fn accept_storyteller_offer(&mut self) -> bool {
        let generation = self.cache.generation;
        if !self.laid_out() || self.storyteller.landing.is_some() {
            return false;
        }
        let asks = |found: &mut FoundOffer| {
            matches!(found.form, Some(SyncOfferForm::Card | SyncOfferForm::Pill))
                && found.place.as_ref().is_some_and(|(of, _, _)| *of == generation)
        };
        let Some(FoundOffer { position, place: Some((_, page, cre_pos)), .. }) = self.storyteller.found.take_if(asks)
        else {
            return false;
        };
        self.sync.touched = true;
        self.sync.chosen = false;
        if self.shown.as_ref().is_some_and(|shown| (shown.generation, shown.number) == (generation, page)) {
            self.storyteller_sync.send(CoreSyncJob::Settled {
                book_id: self.book.id.clone(),
                timestamp_ms: position.timestamp,
                taken: true,
            });
        } else {
            self.remember(Leave::Jump);
            match cre_pos {
                Some(pos) => self.jump_to(pos),
                None => drop(self.go_to(page, 0, false)),
            }
            self.storyteller.landing = Some(position.timestamp);
        }
        self.tell_offer();
        true
    }

    pub(super) fn dismiss_storyteller_offer(&mut self) -> bool {
        let Some(found) = self.storyteller.found.take_if(|found| found.form.is_some()) else { return false };
        self.sync.touched = true;
        self.storyteller_sync.send(CoreSyncJob::Settled {
            book_id: self.book.id.clone(),
            timestamp_ms: found.position.timestamp,
            taken: false,
        });
        self.tell_offer();
        true
    }

    pub(super) fn storyteller_landing_lost(&mut self) {
        if self.storyteller.landing.take().is_some() {
            self.storyteller.found = None;
            self.tell_offer();
        }
    }
}
