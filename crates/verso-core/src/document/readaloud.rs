//! A page keeps its own clipped geometry. The timeline survives layout
//! changes, but no rectangles or page numbers are kept on the document.
use super::{CreDocument, Document, Position, TextLine, TextRange};
use crate::audio::smil::SmilTimeline;
use crate::geom::Rect;

/// A whole clip or narrated element, as its shares are counted.
pub const WHOLE: u32 = crengine_sys::ID_WHOLE;

#[derive(Debug, Clone)]
pub struct ReadaloudCueGeometry {
    /// Multiple clips may point to the same element. Store its shape once.
    pub cues: Vec<usize>,
    pub rects: Vec<Rect>,
    pub lines: Vec<Option<TextLine>>,
    /// The page's part of the element, as shares of its characters up to
    /// `WHOLE`. All of it where the parts aren't told apart (`paced`).
    pub from: u32,
    pub to: u32,
}

#[derive(Debug)]
pub struct Target {
    pub range: TextRange,
    pub first_page: usize,
    pub last_page: usize,
}

impl CreDocument {
    pub fn resolve_id(&mut self, spine: usize, id: &str) -> Option<Target> {
        let found = self.epub().resolve_id(spine, id)?;
        Some(Target {
            range: TextRange { start: Position(found.start), end: Position(found.end) },
            first_page: found.first_page,
            last_page: found.last_page,
        })
    }

    /// The innermost EPUB `(spine, id)` around `position` or the first one
    /// after it, up to `last_spine`. `id` is empty when the spine item has no
    /// element id at or after `position`.
    pub fn nearest_epub_id(&mut self, position: &Position, last_spine: usize) -> Option<(usize, String)> {
        self.epub().nearest_id(&position.0, last_spine, &|_, _| true)
    }

    /// The first cue of the narrated element around `position`, else of the
    /// next one. Books have many ids without a clip: notes, pages, headings.
    pub(super) fn nearest_cue(&mut self, position: &Position) -> Option<usize> {
        let timeline = self.readaloud.clone()?;
        // The rest of the book isn't searched after the last narrated chapter.
        let last = timeline.cues.iter().map(|cue| cue.spine).max()?;
        let narrated = |spine: usize, id: &str| !timeline.indices(spine, id).is_empty();
        let (spine, id) = self.epub().nearest_id(&position.0, last, &narrated)?;
        timeline.indices(spine, &id).first().copied()
    }

    /// Whether the audio's place inside an element tells the page: a clip of a
    /// whole chapter is too long to guess by, and one of several clips on an
    /// element says nothing of its place there.
    fn paced(&self, timeline: &SmilTimeline, spine: usize, id: &str) -> bool {
        !id.is_empty() && timeline.indices(spine, id).len() == 1 && !self.is_partial()
    }

    /// The share of the element before `page`; None for a page without a range.
    fn share(&mut self, page: usize, spine: usize, id: &str) -> Option<u32> {
        let share = self.epub().id_share(page, spine, id)?;
        // Only a split element needs the text offsets.
        self.counted |= share > 0 && share < WHOLE;
        Some(share)
    }

    /// The page of a cue: its first, or the one reached after `progress` of
    /// its clip, up to `WHOLE`, read at a constant pace.
    pub(super) fn cue_page(&mut self, index: usize, progress: Option<u32>) -> Option<usize> {
        let timeline = self.readaloud.clone()?;
        let cue = timeline.cues.get(index)?;
        let target = self.resolve_id(cue.spine, &cue.id)?;
        let mut found = target.first_page;
        if let Some(progress) = progress.filter(|_| self.paced(&timeline, cue.spine, &cue.id)) {
            for page in target.first_page + 1..=target.last_page {
                match self.share(page, cue.spine, &cue.id) {
                    Some(share) if share == WHOLE || share > progress => break,
                    Some(_) => found = page,
                    None => {}
                }
            }
        }
        Some(found)
    }

    pub fn id_geometry(&mut self, page: usize, spine: usize, id: &str) -> Option<(Vec<Rect>, Vec<Option<TextLine>>)> {
        if self.epub().id_geometry(page, spine, id)? == 0 {
            return None;
        }
        Some((self.selection_rects().ok()?, self.selection_lines()))
    }

    /// The narrated elements on `page`; None before the book has its timeline.
    pub(super) fn cue_rects(&mut self, page: usize) -> Option<Vec<ReadaloudCueGeometry>> {
        let timeline = self.readaloud.clone()?;
        let pages = self.page_count();
        // Duplicate IDs resolve to the same node. Each target has a unique
        // first cue, so even a long cue list is copied only once per page.
        let mut seen = std::collections::HashSet::new();
        let shapes = self
            .epub()
            .page_ids(page)
            .into_iter()
            .filter_map(|(spine, id)| {
                let cues = timeline.indices(spine, &id);
                if !seen.insert(*cues.first()?) {
                    return None;
                }
                let (rects, lines) = self.id_geometry(page, spine, &id)?;
                let (from, to) = if self.paced(&timeline, spine, &id) {
                    let from = self.share(page, spine, &id).unwrap_or(0);
                    (from, (page + 1..=pages).find_map(|next| self.share(next, spine, &id)).unwrap_or(WHOLE))
                } else {
                    (0, WHOLE)
                };
                Some(ReadaloudCueGeometry { cues: cues.to_vec(), rects, lines, from, to })
            })
            .collect();
        Some(shapes)
    }
}

#[cfg(test)]
pub(super) fn checks(engine: &super::CreEngine, layout: &super::Layout) {
    use super::{Layout, PageLayout, typography::Typography};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spoken.epub");
    let timeline = std::sync::Arc::new(crate::audio::smil::tests::fixture(&path));
    for two_pages in [false, true] {
        let layout = Layout { width: if two_pages { 1200 } else { 600 }, ..layout.clone() };
        let pages = PageLayout { two_pages, ..Default::default() };
        let mut doc = engine.open(&path, &layout, Some((&Typography::default(), &pages))).unwrap();
        assert_eq!(doc.two_pages(), two_pages);
        doc.readaloud = Some(timeline.clone());
        assert!(doc.resolve_id(0, "missing").is_none());
        let a = doc.resolve_id(0, "s1").unwrap();
        let b = doc.resolve_id(1, "s1").unwrap();
        assert_ne!(a.range, b.range);
        let whole = doc.resolve_id(1, "").unwrap();
        // IDs without a clip are passed over, also into the next chapter. A
        // chapter's own clip counts only after its sentences.
        for (spine, id, cue) in
            [(0, "s1", 0), (0, "intro", 0), (0, "note", 0), (0, "end", 1), (1, "", 1), (1, "note", 1), (1, "end", 2)]
        {
            let start = doc.resolve_id(spine, id).unwrap().range.start;
            assert_eq!(doc.nearest_cue(&start), Some(cue), "{spine} {id}");
        }
        assert!(whole.first_page <= b.first_page && whole.last_page >= b.last_page);
        doc.go_to_page(b.first_page);
        doc.draw(&mut vec![255; (layout.width * layout.height) as usize], layout.width as usize, false).unwrap();
        let cues = doc.cue_rects(b.first_page).unwrap();
        for index in [1, 2] {
            let mut shapes = cues.iter().filter(|g| g.cues.contains(&index));
            let shape = shapes.next().unwrap();
            assert!(shapes.next().is_none());
            assert!(!shape.rects.is_empty());
            assert_eq!(shape.lines.len(), shape.rects.len());
        }
    }
    a_split_sentence_has_a_page_for_each_part(engine, layout, &path, timeline);
}

#[cfg(test)]
fn a_split_sentence_has_a_page_for_each_part(
    engine: &super::CreEngine,
    layout: &super::Layout,
    path: &std::path::Path,
    timeline: std::sync::Arc<SmilTimeline>,
) {
    use super::{Layout, PageLayout, typography::Typography};
    let shared = std::sync::Arc::new(crate::audio::smil::tests::with_second_clip(path));
    for two_pages in [false, true] {
        let layout = Layout { width: if two_pages { 1200 } else { 600 }, height: 300, ..layout.clone() };
        let pages = PageLayout { two_pages, ..Default::default() };
        let mut doc = engine.open(path, &layout, Some((&Typography::default(), &pages))).unwrap();
        assert_eq!(doc.two_pages(), two_pages);
        let sentence = doc.resolve_id(0, "s1").unwrap();
        assert!(sentence.last_page >= sentence.first_page + 2, "{sentence:?}");
        let chapter = doc.resolve_id(1, "").unwrap().first_page;
        let mut part = |timeline: &std::sync::Arc<SmilTimeline>, page, cue| {
            doc.readaloud = Some(timeline.clone());
            doc.go_to_page(page);
            let shapes = doc.cue_rects(page).unwrap();
            let shape = shapes.iter().find(|shape| shape.cues.contains(&cue)).unwrap();
            (shape.from, shape.to)
        };
        let parts: Vec<_> = (sentence.first_page..=sentence.last_page).map(|page| part(&timeline, page, 0)).collect();
        // A clip of the whole chapter, and an element with two clips.
        let chapter = part(&timeline, chapter, 2);
        let twice = part(&shared, sentence.first_page + 1, 0);
        assert_eq!((chapter, twice), ((0, WHOLE), (0, WHOLE)));
        assert_eq!((parts[0].0, parts[parts.len() - 1].1), (0, WHOLE), "{parts:?}");
        assert!(parts.windows(2).all(|pair| pair[0].1 == pair[1].0 && pair[0].0 < pair[0].1), "{parts:?}");

        assert_eq!(doc.cue_page(0, Some(WHOLE)), Some(sentence.first_page), "two clips");
        doc.readaloud = Some(timeline.clone());
        assert_eq!(doc.cue_page(0, None), Some(sentence.first_page));
        assert_eq!(doc.cue_page(0, Some(WHOLE)), Some(sentence.last_page));
        for (i, (from, _)) in parts.iter().enumerate().skip(1) {
            let page = sentence.first_page + i;
            assert_eq!(doc.cue_page(0, Some(*from)), Some(page));
            assert_eq!(doc.cue_page(0, Some(from - 1)), Some(page - 1));
        }
    }
}
