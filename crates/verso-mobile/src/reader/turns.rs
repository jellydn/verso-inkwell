//! Moving through the book: the target page, turns, jumps, and the pages
//! drawn ahead.

use std::sync::Arc;

use verso_core::document::Position;
use verso_core::document::pdf::{self, View};
use verso_core::document::thread::{Command, MarkLook, Page, Paint};
use verso_core::reader::hidden::PageNumber;
use verso_core::reader::offer::page_by_progress;
use verso_core::reader::{Turning, book_percent, main_progress, shows};

use super::lent::LentPixels;
use super::types::{ReaderEvent, ReaderPage};
use super::{Phase, Session};

impl Session {
    /// Pages are known and none of the layout is under way.
    pub(super) fn laid_out(&self) -> bool {
        self.phase == Phase::Open && !self.laying_out && self.pages > 0
    }

    fn turning(&self) -> Turning<'_> {
        Turning {
            hidden: &self.hidden,
            pages: self.pages,
            skip_hidden: self.skip_hidden && !self.fixed,
            // `step_fixed` moves within a fixed page, by regions.
            parts: false,
        }
    }

    pub(super) fn turn(&mut self, forward: bool, now: u64) -> bool {
        if !self.laid_out() {
            return false;
        }
        self.reader_moves(false);
        if self.fixed {
            return self.step_fixed(forward, now);
        }
        if forward && self.ends_at(self.target.0) {
            return self.advance_past_end(now);
        }
        match self.cache.neighbour(self.target, forward, &self.turning()) {
            Some((page, part)) => {
                let moved = self.go_to(page, part, true);
                // A turn that had to lay the book out again lands as a jump.
                self.forward = forward && moved && !self.laying_out;
                moved
            }
            None => false,
        }
    }

    pub(super) fn go_to_progress(&mut self, progress: u32) -> bool {
        if !self.laid_out() {
            return false;
        }
        let progress = progress.min(10_000);
        let (index, _) = page_by_progress(f64::from(progress) / 10_000.0, self.hidden.main_total(self.pages));
        self.go_to_with_share(self.hidden.main_page(index, self.pages), 0, false, progress)
    }

    /// What is shown next didn't come by reading forward, so it can't finish
    /// the book.
    pub(super) fn not_forward(&mut self) {
        self.forward = false;
        self.fixed_state.advance = None;
    }

    /// Moves the target; `stepping`: by a turn rather than a jump.
    pub(super) fn go_to(&mut self, page: usize, part: usize, stepping: bool) -> bool {
        if !self.laid_out() {
            return false;
        }
        let page = page.min(self.pages - 1);
        let share = self.share_of_page(page);
        self.go_to_with_share(page, part, stepping, share)
    }

    /// Where `page` falls in the book, in basis points of its main pages.
    pub(super) fn share_of_page(&self, page: usize) -> u32 {
        let total = self.hidden.main_total(self.pages);
        if total <= 1 {
            return 0;
        }
        let index = self.hidden.main_index(page, self.pages);
        if index == 0 {
            0
        } else if index + 1 >= total {
            10_000
        } else {
            (((index as f64 + 0.5) * 10_000.0 / total as f64).round() as u32).min(10_000)
        }
    }

    fn go_to_with_share(&mut self, page: usize, part: usize, stepping: bool, share: u32) -> bool {
        if !self.laid_out() {
            return false;
        }
        if !self.selection.take_keep_on_turn() {
            self.clear_selection_state();
        }
        self.cancel_pending_link();
        self.cancel_pending_image();
        self.cancel_search_hit();
        self.jump = 0;
        self.jump_destination = None;
        self.pending_page = None;
        let clamped = page.min(self.pages - 1);
        let share = share.min(10_000);
        if self.fixed && clamped != self.target.0 && !self.fixed_state.keep_pan_on_announce {
            self.fixed_state.clear_for_page(false);
            self.fixed_state.pan = pdf::fixed_entry_pan(true, self.turns_rtl());
        }
        self.continuous.place_set();
        if self.two_pages() != self.layout_two_pages {
            if let Some(cached) = self.cache.get(clamped, part) {
                self.anchor = cached.position.clone();
                self.anchor_held = None;
                self.relayout();
            } else {
                self.relayout();
                self.pending_page = Some(share);
            }
            return true;
        }
        self.target = (clamped, part);
        self.target_share = share;
        self.stepping = stepping;
        self.not_forward();
        match self.target_page() {
            Some(page) => self.announce(&page),
            None => self.request_target(),
        }
        true
    }

    /// The target, if it can be announced: drawn, or drawn as an area once it is.
    pub(super) fn target_page(&self) -> Option<Arc<Page>> {
        if self.is_fixed_continuous() {
            return Some(self.continuous_shown_page(self.cache.generation, self.target.0));
        }
        self.cache.get(self.target.0, self.target.1)
    }

    /// Continuous needs no reply to know a position's page.
    fn continuous_page_at(&self, position: &Position) -> Option<usize> {
        let (page, _) = pdf::parse_position(position).filter(|_| self.is_fixed_continuous())?;
        (page < self.pages).then_some(page)
    }

    pub(super) fn jump_to(&mut self, position: Position) {
        if self.phase == Phase::Ended {
            return;
        }
        self.clear_selection_state();
        self.cancel_pending_link();
        self.cancel_pending_image();
        self.cancel_search_hit();
        // A position jump is the latest choice, over any pending page jump.
        self.pending_page = None;
        if self.phase == Phase::Open && self.two_pages() != self.layout_two_pages {
            self.relayout();
            self.pending_jump = Some(position);
            return;
        }
        if !self.laid_out() {
            // Page numbers are about to change; the latest choice wins.
            self.pending_jump = Some(position);
            return;
        }
        self.stepping = false;
        self.not_forward();
        if let Some(page) = self.continuous_page_at(&position) {
            self.jump = 0;
            self.jump_destination = None;
            self.target = (page, 0);
            let page = self.continuous_shown_page(self.cache.generation, page);
            // Presented already, so only this reaches its places.
            if self.shown.as_ref().is_some_and(|s| (s.generation, s.number) == (page.generation, page.number)) {
                self.settle_history();
            }
            return self.announce(&page);
        }
        self.next_jump += 1;
        self.jump = self.next_jump;
        self.jump_destination = Some(position.clone());
        self.send(Command::Position { generation: self.cache.generation, position, jump: self.jump });
    }

    /// Jumps to the first screen page whose text offset is at least `offset`,
    /// using the same jump reply path as `jump_to`.
    pub(super) fn jump_to_offset(&mut self, offset: u64) {
        if !self.laid_out() {
            return;
        }
        self.clear_selection_state();
        self.cancel_pending_link();
        self.cancel_pending_image();
        self.cancel_search_hit();
        self.pending_page = None;
        self.stepping = false;
        self.not_forward();
        self.next_jump += 1;
        self.jump = self.next_jump;
        self.jump_destination = None;
        self.send(Command::Offset { generation: self.cache.generation, offset, jump: self.jump });
    }

    /// The target is drawn: tells Kotlin, and draws the pages beside it.
    pub(super) fn announce(&mut self, page: &Arc<Page>) {
        // A jump asked for before the first page arrived wins: the page it
        // replaces is never announced, so opening at a saved passage doesn't
        // show the place the book would have opened at first. The layout stays
        // under way until the jump's page arrives, so nothing announces the
        // replaced target meanwhile; its own announcements come with that page.
        // (A jump after the first page is applied below, once that page is
        // announced.)
        let mut page = page;
        let jumped;
        if self.announced.is_none()
            && let Some(number) = self.pending_jump.as_ref().and_then(|p| self.continuous_page_at(p))
        {
            self.pending_jump = None;
            jumped = self.continuous_shown_page(page.generation, number);
            page = &jumped;
        }
        if self.announced.is_none()
            && let Some(position) = self.pending_jump.take()
        {
            self.clear_selection_state();
            self.cancel_pending_link();
            self.cancel_pending_image();
            self.cancel_search_hit();
            self.pending_page = None;
            self.numbering_pending = true;
            self.stepping = false;
            self.next_jump += 1;
            self.jump = self.next_jump;
            self.jump_destination = Some(position.clone());
            self.send(Command::Position { generation: self.cache.generation, position, jump: self.jump });
            return;
        }
        let relaid = std::mem::take(&mut self.laying_out) && self.announced.is_some() && !self.fixed;
        self.reopening = false;
        // A last part asked for is now known.
        self.target = (page.number, page.part);
        let now = (page.generation, page.number, page.part);
        self.announced = Some(now);
        if relaid {
            self.anchor_held = Some(now);
        } else if self.anchor_held != Some(now) {
            self.anchor_held = None;
            self.anchor = page.position.clone();
            self.anchor_progress = page.progress;
        }
        self.drop_outdated_page(page.number);
        let described = self.describe(page);
        self.events.push(ReaderEvent::Page { page: described });
        self.fixed_page_announced(page);
        let numbering_pending = std::mem::take(&mut self.numbering_pending);
        if numbering_pending {
            self.announce_layout();
            self.announce_contents();
        }
        self.emit_chrome_for(page);
        if numbering_pending {
            self.refresh_search_labels();
            self.tell_offer();
        }
        self.start_pending_search();
        if let Some(position) = self.pending_jump.take() {
            return self.jump_to(position);
        }
        if let Some(share) = self.pending_page.take()
            && self.apply_share(share, page.number, page.part)
        {
            return;
        }
        self.prefetch();
        self.relayout_for_language();
    }

    /// Lands on the page `share` names in the new layout; true when it moved
    /// away from the page just announced.
    fn apply_share(&mut self, share: u32, page: usize, part: usize) -> bool {
        let progress = share.min(10_000);
        let (index, _) = page_by_progress(f64::from(progress) / 10_000.0, self.hidden.main_total(self.pages));
        let target = self.hidden.main_page(index, self.pages);
        if (target, 0) == (page, part) {
            self.target_share = progress;
            return false;
        }
        self.go_to_with_share(target, 0, false, progress);
        true
    }

    /// The target goes back to the page announced last.
    pub(super) fn target_announced(&mut self) {
        self.reread_start = false;
        self.stepping = false;
        self.not_forward();
        if let Some((_, page, part)) = self.announced.filter(|(generation, ..)| *generation == self.cache.generation) {
            self.target = (page, part);
        }
    }

    pub(super) fn request_target(&mut self) {
        // The book thread skips a page asked for during a preview; the layout
        // after the preview asks for it again.
        if self.previewing() {
            return;
        }
        if self.is_fixed_continuous() {
            return self.draw_continuous();
        }
        let (number, part) = self.target;
        if self.cache.request(number, part) {
            self.ask(number, part, false);
        }
    }

    fn prefetch(&mut self) {
        if self.previewing() || self.is_fixed_continuous() {
            return;
        }
        if !self.neighbours {
            // The page left by a jump may be beside the new one.
            return self.drop_neighbours();
        }
        let turning = Turning {
            hidden: &self.hidden,
            pages: self.pages,
            skip_hidden: self.skip_hidden && !self.fixed,
            parts: false,
        };
        let ahead = self.cache.prefetch(self.target, &turning);
        for (number, part) in ahead {
            self.ask(number, part, true);
        }
    }

    /// See `ReaderSession::keep_neighbours`.
    pub(super) fn keep_neighbours(&mut self, keep: bool) {
        self.neighbours = keep;
        if keep {
            self.send(Command::KeepSpares(true));
            self.prefetch_settled();
        } else {
            // First, as their buffers may go to the pool that is emptied then.
            self.drop_neighbours();
            self.send(Command::KeepSpares(false));
        }
    }

    /// Keeps only the target and the page Kotlin was told of, whose pixels it
    /// may not have asked for yet.
    fn drop_neighbours(&mut self) {
        let (target, announced) = (self.target, self.announced);
        self.cache.evict(|page| {
            !shows(page, target.0, target.1) && announced != Some((page.generation, page.number, page.part))
        });
    }

    /// Prefetches again once the target is drawn with nothing under way.
    pub(super) fn prefetch_settled(&mut self) {
        if !self.previewing()
            && self.laid_out()
            && self.jump == 0
            && self.cache.get(self.target.0, self.target.1).is_some()
        {
            self.prefetch();
        }
    }

    pub(super) fn ask(&self, number: usize, part: usize, prefetch: bool) {
        // Themes colour the page in its layout: the Kindle's dark mode stays off.
        self.send(Command::Page { generation: self.cache.generation, number, part, dark: false, prefetch });
    }

    pub(super) fn neighbour(&self, forward: bool) -> Option<ReaderPage> {
        if !self.laid_out() {
            return None;
        }
        if self.fixed && self.steps_within_page(forward) || forward && self.ends_at(self.target.0) {
            return None;
        }
        let (number, part) = self.cache.neighbour(self.target, forward, &self.turning())?;
        self.cache.get(number, part).map(|page| self.describe(&page))
    }

    /// Hands over a drawn page's own buffer, with its highlights drawn into it.
    /// None when it was handed over before, and for a page that isn't kept: one
    /// that is wanted is then drawn again.
    pub(super) fn pixels(&mut self, generation: u64, number: usize, part: usize) -> Option<Arc<LentPixels>> {
        if generation != self.cache.generation || !self.laid_out() || self.is_fixed_continuous() {
            return None;
        }
        let (width, height) = (self.screen.width, self.screen.height);
        if self.fixed && (number, part) == (self.target.0, 0) && self.fixed_state.has_region(generation, number) {
            let Some(region) = self.fixed_state.take_region() else {
                // The page's own picture is of another zoom or place.
                self.request_fixed_region();
                return None;
            };
            return LentPixels::new(width, height, region);
        }
        let Some(page) = self.cache.get(number, part) else {
            // On its way already, unless drawing it failed.
            if (number, part) == self.target {
                self.request_target();
            }
            return None;
        };
        let Some(mut pixels) = self.cache.take(number, part) else {
            self.draw_again(&page);
            return None;
        };
        if !page.painted.is_empty() {
            let line = ((0.2 * self.screen.dpi as f32 / 25.4).round() as i32).max(1) * 3 / 2;
            let on_dark = !self.fixed && self.applied.theme.is_dark();
            let look = MarkLook {
                thickness: line.max(1),
                radius: (3 * self.screen.dpi) as f32 / 160.0,
                tolerance: self.edge_tolerance(),
                on_dark,
            };
            Paint::draw_in_place(&page.painted, &mut pixels, (width, height), look);
        }
        LentPixels::new(width, height, pixels)
    }

    /// How far apart the edges of lines may be to be lined up (`even_edges`): 2 dp.
    pub(super) fn edge_tolerance(&self) -> i32 {
        (2 * self.screen.dpi / 160).max(1) as i32
    }

    /// Draws a page whose pixels are gone once more, as one the cache forgot:
    /// the target at once, one beside it with the pages drawn ahead.
    fn draw_again(&mut self, page: &Page) {
        let wanted = shows(page, self.target.0, self.target.1);
        let whole = self.active_fixed_mode().0 == View::Page && !self.fixed_state.needs_region(page.number);
        if self.fixed && wanted && !whole {
            return self.request_fixed_region();
        }
        let gone = (page.number, page.part);
        self.cache.evict(|cached| (cached.number, cached.part) == gone);
        if wanted {
            self.request_target();
        } else {
            self.prefetch_settled();
        }
    }

    pub(super) fn describe(&self, page: &Page) -> ReaderPage {
        let progress = main_progress(&self.hidden, self.text.as_deref(), page.progress, page.offset);
        let label = {
            let numbering = self.page_numbering();
            let offset = self.page_offset(page);
            numbering.position_label(page.number, offset, self.pages).unwrap_or_default()
        };
        ReaderPage {
            cue_rects: page.cue_rects.as_deref().map(|cues| super::narration::shapes(cues, self.edge_tolerance())),
            revision: self.revisions.get(&(page.generation, page.number, page.part)).copied().unwrap_or(0),
            generation: page.generation,
            page: page.number as u32,
            part: page.part as u32,
            parts: page.parts as u32,
            progress,
            percent: book_percent(page.number, self.hidden.last_main_page(self.pages), progress),
            label,
            excluded: matches!(self.hidden.page_number(page.number), PageNumber::Hidden { .. }),
            at_end: self.ends_at(page.number),
        }
    }
}
