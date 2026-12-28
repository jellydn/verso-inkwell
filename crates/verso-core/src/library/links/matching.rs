//! Finds the ebook and the audiobook of one book by their metadata.
//!
//! [`Matcher::sync`] cuts each title and author into what is compared
//! (`names`) once, and only when a compared field changed: the index is also
//! published for covers and places. Certain pairs come from lookups by title
//! and identifier, so a pass is linear in the library. Only a question about
//! one book compares its title loosely, with the books of the other side.
//!
//! Two books are never the same when their languages, series numbers, or
//! volume or part numbers differ. Otherwise they are
//! - certain with the same identifier, or the same title and either a common
//!   author or a common folder (and no author who differs);
//! - likely with a similar title and an author of the same surname, or the
//!   same title when one of them names no author.
//!
//! A wrong link is worse than a missing one, so what makes the title unsure
//! makes a certain match likely:
//! - A subtitle only one of them has ("Thrawn" and "Thrawn: Alliances"), unless
//!   both have the same series and number in it. "A Novel", an edition and the
//!   series' name are no subtitles.
//! - A series number other than 1 that only one of them has, when the title may
//!   be the series' own name: the series' name starts with it, or isn't known.
//!   Other titles may lack the number, as many audio files do.
//! - A "1" in only one title. Any other number there rules the match out,
//!   unless the other's series number is the same.
//!
//! The folder everything is imported to, a library root and a chosen folder
//! itself are nobody's common folder; one inside them is.

use super::names::{People, Span, Title, series, series_number, similarity};
use super::{Links, Pair, Side, side};
use crate::dictionary::languages::{all_languages, native_name, normalize_language};
use crate::library::collections::normalize_cow;
use crate::library::{Book, LibraryIndex, epub, source};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

/// The most books of one title looked at: a title more books share says
/// nothing about which of them it is.
const MAX_NAMESAKES: usize = 50;
/// Shorter identifiers, such as "1" or "none", name no book.
const MIN_IDENTIFIER: usize = 8;
/// The first of a series.
const FIRST: Span = ((1, 0), (1, 0));
/// How alike titles are when only one has a subtitle: listed after equal ones.
const SUBTITLED: f64 = 0.9;

/// How sure a match is, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    /// Linked by itself when no other book fits either of them.
    Certain,
    /// Suggested.
    Likely,
    /// Only in the list to choose from.
    Unlikely,
}

/// A book that may be the asked one's other half.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub confidence: Confidence,
}

struct Entry {
    id: String,
    side: Side,
    /// An ISBN as 13 digits, or the identifier as it is; empty without one.
    identifier: String,
    title: Title,
    people: People,
    /// As titles are compared; empty when unknown.
    series: String,
    /// Normalized; None when unknown.
    language: Option<String>,
    number: Option<Span>,
    /// The folder it is in unless that is a root, and a folder audiobook's own.
    folders: Vec<PathBuf>,
    /// An EPUB not yet looked at for being a readaloud, which takes no part.
    unchecked: bool,
}

/// What the library's books are compared by, kept between questions.
#[derive(Default)]
pub struct Matcher {
    signature: Option<u64>,
    entries: Vec<Entry>,
    /// The id of every entry in the index, missing books' too.
    known: HashSet<String>,
    /// `Store::auto_link` is done with these entries.
    pub(super) linked: bool,
}

impl Matcher {
    /// Takes over `index` of the library folders `roots`. Costs a hash of the
    /// compared fields when they are as before.
    pub fn sync(&mut self, index: &LibraryIndex, roots: &[PathBuf]) {
        // A book still to be read has its file name for a title.
        let shown = |book: &&Book| book.available && !book.metadata_pending && !book.drm_protected;
        let books = || index.books.iter().filter(shown).filter_map(|book| Some((side(book)?, book)));
        let mut hash = DefaultHasher::new();
        roots.hash(&mut hash);
        for (side, book) in books() {
            let m = &book.metadata;
            (side, &book.id, &book.path, &m.identifier, &m.title, &m.authors, &m.creators).hash(&mut hash);
            (&m.narrator, &m.language, &m.series, &m.series_index, epub::readaloud_outdated(book)).hash(&mut hash);
        }
        for book in &index.books {
            book.id.hash(&mut hash);
        }
        let signature = hash.finish();
        if self.signature == Some(signature) {
            return;
        }
        let roots: Vec<_> = roots.iter().map(|root| normalize_cow(root)).collect();
        let is_root = |folder: &Path| roots.contains(&normalize_cow(folder));
        let mut languages = HashMap::new();
        let entries = books().map(|(side, book)| Entry::new(book, side, &is_root, &mut languages)).collect();
        let known = index.books.iter().map(|book| book.id.clone()).collect();
        *self = Self { signature: Some(signature), entries, known, linked: false };
    }

    /// The pairs that are certainly one book: each fits the other and no third
    /// book, whether that one is linked, refused or still unchecked.
    pub(super) fn certain(&self) -> Vec<Pair> {
        let mut by_title: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_main: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_identifier: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, ebook) in self.entries.iter().enumerate().filter(|(_, e)| e.side == Side::Ebook) {
            by_title.entry(&ebook.title.full).or_default().push(i);
            if let Some(main) = &ebook.title.main {
                by_main.entry(main).or_default().push(i);
            }
            if ebook.title.led {
                by_main.entry(&ebook.series).or_default().push(i);
            }
            by_identifier.entry(&ebook.identifier).or_default().push(i);
        }
        let mut pairs = Vec::new();
        for (a, audio) in self.entries.iter().enumerate().filter(|(_, e)| e.side == Side::Audio) {
            let title = audio.title.full.as_str();
            let mut found = vec![by_identifier.get(audio.identifier.as_str()), by_title.get(title)];
            found.push(match &audio.title.main {
                Some(main) => by_title.get(main.as_str()),
                None => by_main.get(title),
            });
            found.push(by_title.get(audio.series.as_str()).filter(|_| audio.title.led));
            let found = found.into_iter().flatten().filter(|books| books.len() <= MAX_NAMESAKES).flatten();
            let mut ebooks: Vec<usize> = found.copied().collect();
            ebooks.sort_unstable();
            ebooks.dedup();
            pairs.extend(ebooks.into_iter().filter(|&e| self.entries[e].certain(audio)).map(|e| (e, a)));
        }
        let mut fits = vec![0; self.entries.len()];
        for &(e, a) in &pairs {
            fits[e] += 1;
            fits[a] += 1;
        }
        pairs.retain(|&(e, a)| fits[e] == 1 && fits[a] == 1 && !self.entries[e].unchecked);
        let pair = |(e, a): (usize, usize)| Pair {
            ebook_id: self.entries[e].id.clone(),
            audio_id: self.entries[a].id.clone(),
        };
        pairs.into_iter().map(pair).collect()
    }

    /// The books that are likely `id`'s other half, best first, without
    /// refused pairs. None when it is linked or takes no part.
    pub fn suggestions(&self, links: &Links, id: &str) -> Vec<Candidate> {
        // Ids are unique across both kinds, so the order in the pair says nothing.
        let refused = |other: &str| {
            links
                .dismissed
                .iter()
                .any(|p| (p.ebook_id == id && p.audio_id == other) || (p.ebook_id == other && p.audio_id == id))
        };
        let mut all = self.ranked(links, id);
        all.retain(|candidate| candidate.confidence < Confidence::Unlikely && !refused(&candidate.id));
        all
    }

    /// Every unlinked book of the other kind, for choosing one by hand: the
    /// best matches first, then by title. Empty when `id` is linked or takes
    /// no part.
    pub fn ranked(&self, links: &Links, id: &str) -> Vec<Candidate> {
        // A partner replaced by another book leaves its link behind.
        let is_linked =
            |link: &super::BookLink| self.known.contains(&link.ebook_id) && self.known.contains(&link.audio_id);
        let links = links.all().iter().filter(|link| is_linked(link));
        let taken: HashSet<&str> = links.flat_map(|link| [link.ebook_id.as_str(), link.audio_id.as_str()]).collect();
        let Some(asked) = self.entries.iter().find(|e| e.id == id && !taken.contains(id)) else { return Vec::new() };
        let others = self.entries.iter().filter(|e| e.side != asked.side && !taken.contains(e.id.as_str()));
        let mut ranked: Vec<_> = others.map(|e| (asked.compare(e), e)).collect();
        ranked.sort_by(|((a, x), e), ((b, y), f)| {
            a.cmp(b).then(y.total_cmp(x)).then_with(|| (&e.title.full, &e.id).cmp(&(&f.title.full, &f.id)))
        });
        ranked.into_iter().map(|((confidence, _), e)| Candidate { id: e.id.clone(), confidence }).collect()
    }
}

/// How the titles of two books go together, numbers aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Titles {
    Same,
    /// The same but for a subtitle only one has.
    Subtitled,
    Other,
}

/// How the volume, part and series numbers of two books go together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Numbers {
    Same,
    /// Only one says it is the first.
    Unsure,
    Differ,
}

impl Entry {
    fn new(
        book: &Book,
        side: Side,
        is_root: &dyn Fn(&Path) -> bool,
        languages: &mut HashMap<String, Option<String>>,
    ) -> Self {
        let m = &book.metadata;
        let folders = if let Some((root, folder)) = source::folder(&book.path) {
            let own = source::own_folder(&book.path).filter(|_| book.audio.is_some());
            Some(folder).filter(|folder| *folder != root).into_iter().chain(own.map(|(_, own)| own)).collect()
        } else {
            let own = book.audio.is_some().then(|| book.path.clone());
            let around = book.path.parent().filter(|folder| !is_root(folder));
            around.map(PathBuf::from).into_iter().chain(own).collect()
        };
        let series = series(&m.series);
        Self {
            id: book.id.clone(),
            side,
            identifier: identifier(&m.identifier),
            title: Title::new(&book.title(), &series),
            people: People::authors(m),
            series,
            language: languages.entry(m.language.clone()).or_insert_with(|| language(&m.language)).clone(),
            number: series_number(&m.series_index),
            folders,
            unchecked: epub::readaloud_outdated(book),
        }
    }

    fn numbers(&self, other: &Self) -> Numbers {
        let (a, b) = (&self.title, &other.title);
        if let (Some(x), Some(y)) = (self.number, other.number)
            && x != y
        {
            return Numbers::Differ;
        }
        let first = |span: Span| if span == FIRST { Numbers::Unsure } else { Numbers::Differ };
        let alone = |span: Span, series: Option<Span>| match series {
            Some(number) if number == span => Numbers::Same,
            Some(_) => Numbers::Differ,
            None => first(span),
        };
        match (a.volume, a.part, b.volume, b.part) {
            // "Dune II" and "Dune: Part Two".
            (Some(x), None, None, Some(y)) | (None, Some(x), Some(y), None) => {
                if x == y {
                    Numbers::Same
                } else {
                    Numbers::Differ
                }
            }
            _ => {
                let volume = match (a.volume, b.volume) {
                    (Some(x), Some(y)) if x != y => Numbers::Differ,
                    (Some(x), None) => alone(x, other.number),
                    (None, Some(y)) => alone(y, self.number),
                    _ => Numbers::Same,
                };
                let part = match (a.part, b.part) {
                    (Some(x), Some(y)) if x != y => Numbers::Differ,
                    (Some(x), None) | (None, Some(x)) => first(x),
                    _ => Numbers::Same,
                };
                volume.max(part)
            }
        }
    }

    fn titles(&self, other: &Self) -> Titles {
        if self.title.full.is_empty() {
            Titles::Other
        } else if self.title.full == other.title.full {
            Titles::Same
        } else {
            self.with_subtitle(other).or_else(|| other.with_subtitle(self)).unwrap_or(Titles::Other)
        }
    }

    /// Whether this title is `plain`'s and a subtitle.
    fn with_subtitle(&self, plain: &Self) -> Option<Titles> {
        let (long, short) = (&self.title, &plain.title);
        if short.main.is_some() {
            return None;
        }
        if long.main.as_ref() == Some(&short.full) {
            let subtitle = long.full.strip_prefix(&short.full).unwrap_or_default();
            // Its own series was left out already.
            let is_series = !plain.series.is_empty() && series(subtitle) == plain.series;
            return Some(if is_series { Titles::Same } else { Titles::Subtitled });
        }
        (long.led && self.series == short.full).then_some(Titles::Subtitled)
    }

    /// Whether two books of these `titles` are surely one if their authors are.
    fn sure_title(&self, other: &Self, titles: Titles) -> bool {
        let (numbered, number, plain) = match (titles, self.number, other.number) {
            (Titles::Other, ..) => return false,
            (Titles::Subtitled, a, b) => {
                return a.is_some() && a == b && !self.series.is_empty() && self.series == other.series;
            }
            (Titles::Same, Some(number), None) => (self, number, other),
            (Titles::Same, None, Some(number)) => (other, number, self),
            (Titles::Same, ..) => return true,
        };
        let title = numbered.title.full.as_str();
        // "Mistborn" is also the "Mistborn Saga".
        let names =
            |series: &str| series.strip_prefix(title).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
        let is_series = numbered.series.is_empty() || names(&numbered.series) || names(&plain.series);
        number == FIRST || plain.title.volume == Some(number) || !is_series
    }

    /// How sure it is that these are one book, and how alike the titles are
    /// when it isn't certain.
    fn compare(&self, other: &Self) -> (Confidence, f64) {
        let numbers = self.numbers(other);
        let languages = self.language.is_none() || other.language.is_none() || self.language == other.language;
        let titles = self.titles(other);
        let alike = match titles {
            Titles::Same => Some(1.0),
            Titles::Subtitled => Some(SUBTITLED),
            Titles::Other => similarity(&self.title.full, &other.title.full),
        };
        let score = alike.unwrap_or(0.0);
        if !languages || numbers == Numbers::Differ {
            return (Confidence::Unlikely, score);
        }
        if !self.identifier.is_empty() && self.identifier == other.identifier {
            return (Confidence::Certain, 1.0);
        }
        let common = |a: &[String], b: &[String]| a.iter().any(|name| b.contains(name));
        let (p, q) = (&self.people, &other.people);
        let unnamed = p.names.is_empty() || q.names.is_empty();
        let same_author = common(&p.names, &q.names);
        let surname = same_author || common(&p.surnames, &q.surnames);
        let same_folder = || self.folders.iter().any(|folder| other.folders.contains(folder));
        let sure = numbers == Numbers::Same && self.sure_title(other, titles);
        if sure && (same_author || ((surname || unnamed) && same_folder())) {
            (Confidence::Certain, 1.0)
        } else if (alike.is_some() && surname) || (titles != Titles::Other && unnamed) {
            (Confidence::Likely, score)
        } else {
            (Confidence::Unlikely, score)
        }
    }

    fn certain(&self, other: &Self) -> bool {
        self.compare(other).0 == Confidence::Certain
    }
}

/// An ISBN as 13 digits, so "urn:isbn:0-441-17271-7" is "9780441172719";
/// any other identifier as it is.
fn identifier(text: &str) -> String {
    let text = text.trim().to_ascii_lowercase();
    let bare = text.trim_start_matches("urn:").trim_start_matches("isbn").trim_start_matches([':', ' ']);
    let digits: Vec<u32> = bare
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .take(14)
        .map(|c| if c == 'x' { 10 } else { c.to_digit(10).unwrap_or(99) })
        .collect();
    let check =
        |digits: &[u32]| digits.iter().enumerate().map(|(i, d)| d * if i % 2 == 0 { 1 } else { 3 }).sum::<u32>() % 10;
    if digits.iter().all(|d| *d <= 10) {
        let mut isbn = match digits.len() {
            13 if digits.iter().all(|d| *d < 10) && check(&digits) == 0 => digits,
            10 if digits.iter().zip((1..=10).rev()).map(|(d, weight)| d * weight).sum::<u32>() % 11 == 0
                && digits[..9].iter().all(|d| *d < 10) =>
            {
                [&[9, 7, 8], &digits[..9], &[0]].concat()
            }
            _ => Vec::new(),
        };
        if isbn.iter().any(|d| *d != 0) {
            isbn[12] = (10 - check(&isbn[..12])) % 10;
            return isbn.iter().map(u32::to_string).collect();
        }
    }
    if text.len() < MIN_IDENTIFIER || text.len() > 256 { String::new() } else { text }
}

/// The language of a tag, which in audio files may also be a name
/// ("English"); None when it says nothing.
fn language(tag: &str) -> Option<String> {
    let code = normalize_language(tag);
    if all_languages().any(|(known, _)| known == code) {
        return Some(code);
    }
    let name = tag.trim().to_lowercase();
    let is_name = |code: &str, english: &str| {
        english.to_lowercase() == name || native_name(code).is_some_and(|native| native.to_lowercase() == name)
    };
    if let Some((code, _)) = all_languages().find(|(code, english)| is_name(code, english)) {
        return Some(code.to_owned());
    }
    let is_code = matches!(code.len(), 2 | 3) && code.bytes().all(|b| b.is_ascii_lowercase());
    (is_code && !matches!(code.as_str(), "und" | "mul" | "zxx" | "mis" | "xxx")).then_some(code)
}
