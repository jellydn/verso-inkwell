//! The same place in a book's text and its audio, to offer when the reader
//! goes from one to the other (`library::links`).
//!
//! The app makes an outline of each book from what it already has:
//! [`TextOutline`] from an open book's Contents, text map and hidden sections,
//! [`AudioOutline`] from the tracks and `library::audio::book_chapters`. The
//! outline that is being left gives a [`Spot`], which owns what it needs, so
//! the other book can be opened later; `find` on the other outline gives a
//! [`Handoff`]. Without the first book's outline, [`Spot::at_progress`] takes
//! its saved progress. Nothing here opens a book, moves a place or decides
//! whether to offer it, and the caller words the offer from the result.
//!
//! **By chapter.** The chapter the place is in is looked for by title, else by
//! number, from the deepest Contents entry up, and the place is as far into it
//! as in the first book. Several chapters may be called "Chapter 1", so the
//! part they are in tells them apart, or else their order, when both books
//! have equally many. A chapter without a title of its own, one that is the
//! whole book, and one of a very different share of the book (a spoken
//! "Part One") don't count. In a folder audiobook a title that is only digits
//! may be the file's number, so it counts only when both books have equally
//! many numbered chapters. A match far from the place the book's progress
//! gives ([`MAX_APART`]) is taken for another chapter.
//!
//! Cutting the titles into what is compared ([`ChapterNames`]) is the slow
//! part of an outline: the app does it once, off its UI thread.
//!
//! **By progress**, when no chapter answers: the same share of the main text
//! and of the playing time. Hidden sections (`reader::hidden`) are no part of
//! the text here: they add no length, and a place found is never in one.

use crate::document::TocEntry;
use crate::library::audio::BookChapter;
use crate::library::links::names::ChapterKey;
use crate::reader::hidden::Hidden;
use crate::reader::{TextMap, chapter_name};
use crate::store::audio::{AudioPlace, AudioPosition, Track};
use std::ops::Range;

/// A chapter with more of the book than this is the book.
const WHOLE_BOOK: f64 = 0.95;
/// Chapters this close in their share of the book may be the same, however
/// many times longer one is.
const CLOSE_SHARE: f64 = 0.02;
const MAX_TIMES_LONGER: f64 = 4.0;
/// How far a chapter's place may be from the same share of the book. Back
/// matter that isn't read aloud moves the last chapters by less.
const MAX_APART: f64 = 0.25;

/// What the chapters of one book are compared by, in their order.
#[derive(Clone, Debug, Default)]
pub struct ChapterNames(Vec<ChapterKey>);

impl ChapterNames {
    pub fn of_text(toc: &[TocEntry]) -> Self {
        Self(toc.iter().map(|entry| ChapterKey::new(&entry.title, false)).collect())
    }

    pub fn of_audio(chapters: &[BookChapter]) -> Self {
        let key = |c: &BookChapter| if c.named { ChapterKey::new(&c.title, true) } else { ChapterKey::default() };
        Self(chapters.iter().map(key).collect())
    }

    fn get(&self, i: usize) -> ChapterKey {
        self.0.get(i).cloned().unwrap_or_default()
    }
}

/// A place in one book, as the other can look for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// The share of the main text or playing time before it (0–1).
    share: f64,
    /// The chapters around it, the innermost first.
    chapters: Vec<Passage>,
}

/// A chapter with a place in it.
#[derive(Clone, Debug, PartialEq)]
struct Passage {
    key: ChapterKey,
    /// Which of the chapters with this name it is, and how many there are.
    of_all: (usize, usize),
    /// The same within its part.
    of_part: (usize, usize),
    /// How far into it the place is (0–1); None when its length is unknown.
    fraction: Option<f64>,
    size: Option<f64>,
    /// How many numbered chapters the book has.
    numbered: usize,
}

impl Spot {
    /// A place known only by the book's progress (0–10000,
    /// `BookState::progress`).
    pub fn at_progress(progress: u32) -> Self {
        Self { share: f64::from(progress.min(10_000)) / 10_000.0, chapters: Vec::new() }
    }

    /// Its share of the book, to compare with a [`Handoff::progress`] in the
    /// same outline (0–10000).
    pub fn progress(&self) -> u32 {
        basis_points(self.share)
    }
}

/// How a place was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matched {
    /// As far into the same chapter.
    Chapter,
    /// At the start of the same chapter: how long it is isn't known.
    ChapterStart,
    /// By the share of the whole book.
    Progress,
}

/// Where to go on in the other book.
#[derive(Clone, Debug, PartialEq)]
pub struct Handoff<P> {
    pub place: P,
    pub matched: Matched,
    /// The chapter `place` is in: its index in the list the outline was made
    /// from, and its name. None before the first and without chapters.
    pub chapter: Option<(usize, String)>,
    /// Of the main text or the playing time (0–10000), as the book would save it.
    pub progress: u32,
}

/// A chapter to be found by name.
struct Named {
    key: ChapterKey,
    /// Its share of the book; None when unknown.
    size: Option<f64>,
}

impl Named {
    fn is_chapter(&self) -> bool {
        !self.key.is_empty() && self.size.is_none_or(|size| size < WHOLE_BOOK)
    }
}

fn numbered(list: &[Named]) -> usize {
    list.iter().filter(|n| n.is_chapter() && n.key.number.is_some()).count()
}

/// Chapter `i` of `list` with a place `fraction` into it.
fn passage(list: &[Named], i: usize, fraction: Option<f64>) -> Option<Passage> {
    let own = list.get(i).filter(|own| own.is_chapter())?;
    let place = |same: &dyn Fn(&Named) -> bool| {
        let alike =
            |list: &[Named]| list.iter().filter(|n| n.is_chapter() && n.key.agrees(&own.key) && same(n)).count();
        (alike(&list[..i]), alike(list))
    };
    Some(Passage {
        key: own.key.clone(),
        of_all: place(&|_| true),
        of_part: place(&|n| n.key.part == own.key.part),
        fraction,
        size: own.size,
        numbered: numbered(list),
    })
}

/// The one chapter of `list` that `wanted` is.
fn find(list: &[Named], wanted: &Passage) -> Option<usize> {
    let part = |i: &usize| list[*i].key.part;
    let mut alike: Vec<usize> =
        (0..list.len()).filter(|&i| list[i].is_chapter() && list[i].key.agrees(&wanted.key)).collect();
    let (mut nth, mut count) = wanted.of_all;
    if wanted.key.part.is_some() && alike.iter().any(|i| part(i).is_some()) {
        if alike.iter().any(|i| part(i) == wanted.key.part) {
            (nth, count) = wanted.of_part;
            alike.retain(|i| part(i) == wanted.key.part);
        } else {
            return None;
        }
    }
    let found = *alike.get(nth).filter(|_| alike.len() == count)?;
    if (wanted.key.maybe_file || list[found].key.maybe_file) && wanted.numbered != numbered(list) {
        return None;
    }
    let plausible = match (wanted.size, list[found].size) {
        (Some(a), Some(b)) => (a - b).abs() <= CLOSE_SHARE || a.max(b) <= MAX_TIMES_LONGER * a.min(b),
        _ => true,
    };
    plausible.then_some(found)
}

fn is_near(spot: &Spot, share: f64) -> bool {
    (spot.share - share).abs() <= MAX_APART
}

fn basis_points(share: f64) -> u32 {
    (share * 10_000.0).clamp(0.0, 10_000.0) as u32
}

/// A place in a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextPlace {
    /// Its page in the layout the outline was made from.
    pub page: usize,
    /// Its raw text offset; None in a book known by its pages only.
    pub offset: Option<u64>,
}

/// An open book's Contents and text. Offsets are characters, or pages in a
/// book without text (a PDF).
pub struct TextOutline<'a> {
    toc: &'a [TocEntry],
    hidden: &'a Hidden,
    pages: usize,
    by_pages: bool,
    /// Raw characters or pages in the book.
    length: u64,
    /// Without hidden sections.
    main_length: u64,
    /// Each Contents entry's raw start; None when unknown.
    starts: Vec<Option<u64>>,
    /// Each entry's part of the main text, up to the next one at its level or
    /// above; empty when hidden.
    spans: Vec<Range<u64>>,
    named: Vec<Named>,
}

impl<'a> TextOutline<'a> {
    /// `names` are `toc`'s, and `pages` is the current layout's, which `toc`
    /// counts in. While `text` isn't there yet, the outline goes by pages.
    pub fn new(
        toc: &'a [TocEntry],
        names: &ChapterNames,
        text: Option<&TextMap>,
        hidden: &'a Hidden,
        pages: usize,
    ) -> Self {
        let text = text.filter(|text| text.length > 0);
        let starts: Vec<Option<u64>> = toc
            .iter()
            .map(|entry| match text {
                Some(text) => text.starts.get(&entry.position.0).copied(),
                None => Some(entry.page as u64),
            })
            .collect();
        let mut outline = Self {
            toc,
            hidden,
            pages,
            by_pages: text.is_none(),
            length: text.map_or(pages as u64, |text| text.length),
            main_length: 0,
            starts,
            spans: vec![0..0; toc.len()],
            named: Vec::with_capacity(toc.len()),
        };
        outline.main_length = outline.main(outline.length);
        // The entries that aren't over yet.
        let mut open: Vec<usize> = Vec::new();
        for (i, entry) in toc.iter().enumerate() {
            let mut key = names.get(i);
            if let Some(start) = outline.starts[i].map(|start| outline.main(start)) {
                while let Some(&last) = open.last().filter(|&&last| toc[last].level >= entry.level) {
                    outline.spans[last].end = start;
                    open.pop();
                }
                outline.spans[i] = start..outline.main_length;
                // A chapter listed again under itself is there once.
                let again = |&at: &usize| outline.spans[at].start == start && outline.named[at].key.agrees(&key);
                if open.iter().any(again) {
                    key = ChapterKey::default();
                }
                key.part = key.part.or_else(|| open.iter().rev().find_map(|&at| outline.named[at].key.part));
                open.push(i);
            }
            outline.named.push(Named { key, size: None });
        }
        for (named, span) in outline.named.iter_mut().zip(&outline.spans) {
            named.size = Some(span.end.saturating_sub(span.start) as f64 / outline.main_length.max(1) as f64);
            if span.is_empty() {
                named.key = ChapterKey::default();
            }
        }
        outline
    }

    fn main(&self, raw: u64) -> u64 {
        if self.by_pages { self.hidden.main_before(raw as usize) as u64 } else { self.hidden.main_offset(raw) }
    }

    fn raw(&self, main: u64) -> u64 {
        if self.by_pages {
            self.hidden.main_page(main as usize, self.pages) as u64
        } else {
            self.hidden.raw_offset(main)
        }
    }

    /// The place at the page shown: its number, its text offset when known,
    /// and its raw progress (0–10000).
    pub fn spot(&self, page: usize, offset: Option<u64>, progress: u32) -> Spot {
        let by_progress = || (u128::from(self.length) * u128::from(progress.min(10_000)) / 10_000) as u64;
        let raw = if self.by_pages { page as u64 } else { offset.unwrap_or_else(by_progress) };
        let main = self.main(raw.min(self.length)).min(self.main_length.saturating_sub(1));
        let around = (0..self.spans.len()).rev().filter(|&i| self.spans[i].contains(&main));
        let chapters = around.filter_map(|i| {
            let span = &self.spans[i];
            passage(&self.named, i, Some((main - span.start) as f64 / (span.end - span.start) as f64))
        });
        Spot { share: main as f64 / self.main_length.max(1) as f64, chapters: chapters.collect() }
    }

    /// Where `spot` of the audiobook is; None in a book without text and pages.
    pub fn find(&self, spot: &Spot) -> Option<Handoff<TextPlace>> {
        let last = self.main_length.checked_sub(1)?;
        let chapter = spot.chapters.iter().find_map(|wanted| {
            let span = &self.spans[find(&self.named, wanted)?];
            let into = (wanted.fraction.unwrap_or(0.0) * (span.end - span.start) as f64) as u64;
            let main = (span.start + into).min(span.end - 1);
            let matched = if wanted.fraction.is_some() { Matched::Chapter } else { Matched::ChapterStart };
            // Without its size, the share is a guess too.
            let near = wanted.size.is_none() || is_near(spot, main as f64 / self.main_length as f64);
            near.then_some((main, matched))
        });
        let (main, matched) = chapter.unwrap_or(((spot.share * self.main_length as f64) as u64, Matched::Progress));
        let main = main.min(last);
        let raw = self.raw(main);
        let chapter = self.starts.iter().rposition(|start| start.is_some_and(|start| start <= raw));
        Some(Handoff {
            place: TextPlace { page: self.page(raw), offset: (!self.by_pages).then_some(raw) },
            matched,
            chapter: chapter.map(|i| (i, chapter_name(self.toc, i).full().into_owned())),
            progress: basis_points(main as f64 / self.main_length as f64),
        })
    }

    /// The page of a raw offset, by the pages of the Contents entries around it.
    fn page(&self, raw: u64) -> usize {
        let last = self.pages.saturating_sub(1);
        if self.by_pages {
            return (raw as usize).min(last);
        }
        let (mut before, mut after) = ((0, 0), (self.length, self.pages));
        for (entry, start) in self.toc.iter().zip(&self.starts) {
            match *start {
                Some(start) if start <= raw && start >= before.0 => before = (start, entry.page),
                Some(start) if start > raw && start < after.0 => after = (start, entry.page),
                _ => {}
            }
        }
        let into = (raw - before.0) as f64 / (after.0.saturating_sub(before.0)).max(1) as f64;
        (before.1 + (into * after.1.saturating_sub(before.1) as f64) as usize).min(last)
    }
}

/// An audiobook's tracks and chapters.
pub struct AudioOutline<'a> {
    tracks: &'a [Track<'a>],
    chapters: &'a [BookChapter],
    /// The chapters each name is made of: a long one is often cut into files
    /// of one title.
    sections: Vec<Range<usize>>,
    named: Vec<Named>,
}

impl<'a> AudioOutline<'a> {
    /// `tracks` are `store::audio::tracks`, with the lengths the player found
    /// where the files don't say; `chapters` are `library::audio::book_chapters`,
    /// empty while they aren't read, and `names` theirs.
    pub fn new(tracks: &'a [Track<'a>], chapters: &'a [BookChapter], names: &ChapterNames) -> Self {
        let mut outline = Self { tracks, chapters, sections: Vec::new(), named: Vec::new() };
        let total = total_ms(tracks.iter().map(|t| t.duration_ms));
        // A single file has no name.
        let is_folder = tracks.iter().any(|track| !track.name.is_empty());
        for i in 0..chapters.len() {
            let mut key = names.get(i);
            key.maybe_file &= is_folder;
            match (outline.sections.last_mut(), outline.named.last()) {
                (Some(section), Some(last)) if !key.is_empty() && last.key == key => section.end = i + 1,
                _ => {
                    outline.sections.push(i..i + 1);
                    outline.named.push(Named { key, size: None });
                }
            }
        }
        for i in 0..outline.sections.len() {
            let length = outline.length(&outline.sections[i]);
            outline.named[i].size = length.zip(total).map(|(length, total)| length as f64 / total as f64);
        }
        if let [only] = &mut outline.named[..] {
            only.key = ChapterKey::default();
        }
        outline
    }

    /// The length of these chapters; None when one's is unknown.
    fn length(&self, section: &Range<usize>) -> Option<u64> {
        total_ms(self.chapters[section.clone()].iter().map(|c| c.duration_ms))
    }

    /// The chapter playing `position_ms` into `track`.
    fn chapter(&self, track: usize, position_ms: u64) -> Option<usize> {
        let at = self.chapters.partition_point(|c| (c.track, c.start_ms) <= (track, position_ms)).checked_sub(1)?;
        (self.chapters[at].track == track).then_some(at)
    }

    /// The place `position_ms` into `track`, an index as `AudioPlace::find`
    /// gives it.
    pub fn spot(&self, track: usize, position_ms: u64) -> Spot {
        let progress = AudioPosition::new(self.tracks, track, position_ms, 0, 0).progress;
        let mut spot = Spot::at_progress(progress);
        if let Some(at) = self.chapter(track, position_ms)
            && let Some(i) = self.sections.iter().position(|section| section.contains(&at))
        {
            let section = &self.sections[i];
            let fraction = self.length(section).map(|length| {
                let before = self.length(&(section.start..at)).unwrap_or(0);
                let into = position_ms - self.chapters[at].start_ms;
                ((before as f64 + into as f64) / length as f64).min(1.0)
            });
            spot.chapters.extend(passage(&self.named, i, fraction));
        }
        spot
    }

    /// Where `spot` of the ebook is; None when neither a chapter nor a length
    /// says.
    pub fn find(&self, spot: &Spot) -> Option<Handoff<AudioPlace>> {
        let chapter = spot.chapters.iter().find_map(|wanted| {
            let i = find(&self.named, wanted)?;
            let section = &self.sections[i];
            let into =
                self.length(section).zip(wanted.fraction).map(|(length, fraction)| (length as f64 * fraction) as u64);
            let pieces = self.chapters[section.clone()].iter().map(|c| (c.track, c.start_ms, c.duration_ms));
            let matched = if into.is_some() { Matched::Chapter } else { Matched::ChapterStart };
            let (track, ms) = walk(pieces, into.unwrap_or(0))?;
            let share = || f64::from(AudioPosition::new(self.tracks, track, ms, 0, 0).progress) / 10_000.0;
            let near = self.named[i].size.is_none() || is_near(spot, share());
            near.then_some(((track, ms), matched))
        });
        let ((track, position_ms), matched) = match chapter {
            Some(found) => found,
            None => (self.at_share(spot.share)?, Matched::Progress),
        };
        let at = self.chapter(track, position_ms);
        Some(Handoff {
            place: AudioPlace {
                track_index: track as u32,
                track: self.tracks.get(track)?.name.to_owned(),
                position_ms,
            },
            matched,
            chapter: at.map(|i| (i, self.chapters[i].title.clone())),
            progress: AudioPosition::new(self.tracks, track, position_ms, 0, 0).progress,
        })
    }

    /// The inverse of [`AudioPosition::new`]'s progress: by time, or with every
    /// track the same while a length is unknown.
    fn at_share(&self, share: f64) -> Option<(usize, u64)> {
        if let Some(total) = total_ms(self.tracks.iter().map(|t| t.duration_ms)) {
            let tracks = self.tracks.iter().enumerate().map(|(i, t)| (i, 0, t.duration_ms));
            return walk(tracks, (total as f64 * share) as u64);
        }
        let at = share * self.tracks.len() as f64;
        let track = (at as usize).min(self.tracks.len().checked_sub(1)?);
        let length = self.tracks[track].duration_ms;
        // One file of unknown length: its start would be no answer.
        (length > 0 || self.tracks.len() > 1).then(|| (track, (length as f64 * (at - track as f64).min(1.0)) as u64))
    }
}

/// The length of them all, as far as it can be counted: files may claim any.
/// None when one is unknown.
fn total_ms(lengths: impl IntoIterator<Item = u64>) -> Option<u64> {
    lengths.into_iter().try_fold(0u64, |sum, ms| (ms > 0).then(|| sum.saturating_add(ms)))
}

/// The track and time `into` these pieces (track, start and length), or their
/// end.
fn walk(pieces: impl Iterator<Item = (usize, u64, u64)>, mut into: u64) -> Option<(usize, u64)> {
    let mut end = None;
    for (track, start, length) in pieces {
        if into < length || length == 0 {
            return Some((track, start.saturating_add(into)));
        }
        into -= length;
        end = Some((track, start.saturating_add(length)));
    }
    end
}

#[cfg(test)]
mod tests;
