//! What titles, chapter names and people's names are compared by.
//!
//! Text is compatibility-normalized and folded as search folds it
//! ([`fold`]: case, accents, Turkish i's), then cut into words. Numbers are
//! read only where they number something: next to a word such as "Book" or
//! "Глава", or at the end of a title. The word lists cover the languages with
//! many audiobooks; in others a number still counts as a word, so two books
//! that differ in it don't match. Input is cut at [`MAX_CHARS`], as it comes
//! from files.

use crate::library::Metadata;
use crate::library::audiobook::{CJK_NUMERALS, NUMBER_WORDS};
use crate::library::search::fold;
use crate::library::sort::{Position, parse_number};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// The most characters read of one title or name.
const MAX_CHARS: usize = 256;
/// The most authors read of one book.
const MAX_CREATORS: usize = 64;

#[rustfmt::skip]
const CHAPTER: &[&str] = &[
    "chapter", "chap", "ch", "chapitre", "capitulo", "capitolo", "cap", "kapitel", "kap", "kapittel", "hoofdstuk",
    "rozdzial", "kapitola", "bolum", "fejezet", "luku", "глава", "гл", "розділ", "раздзел", "գլուխ", "κεφαλαιο",
];
#[rustfmt::skip]
const VOLUME: &[&str] = &[
    "volume", "volumes", "vol", "vols", "book", "books", "bk", "tome", "tomo", "tom", "band", "bande", "bd", "buch",
    "libro", "livre", "boek", "kniha", "cilt", "kitap", "kotet", "том", "тома", "т", "книга", "книги", "кн", "հատոր",
    "գիրք", "τομος", "βιβλιο",
];
#[rustfmt::skip]
const PART: &[&str] = &[
    "part", "parts", "pt", "teil", "teile", "parte", "partie", "czesc", "cast", "kisim", "deel", "del", "osa", "resz",
    "часть", "части", "ч", "частина", "մաս", "μερος",
];
/// Languages that also put the number first: "2. Band", "1. Bölüm", "3 том".
#[rustfmt::skip]
const AFTER_NUMBER: &[&str] = &[
    "band", "buch", "teil", "kapitel", "cilt", "kitap", "kisim", "bolum", "kotet", "resz", "fejezet", "osa", "luku",
    "том", "книга", "часть", "глава", "հատոր", "գիրք", "մաս", "գլուխ",
];
/// What says how a recording was made, not which book it is.
#[rustfmt::skip]
const NOISE: &[&str] = &[
    "unabridged", "abridged", "audiobook", "audiobooks", "mp3", "m4b", "ebook", "epub", "horbuch", "ungekurzt",
    "ungekurzte", "gekurzt", "audiolibro", "аудиокнига",
];
#[rustfmt::skip]
const ARTICLES: &[&str] = &[
    "the", "a", "an", "der", "die", "das", "le", "la", "les", "el", "los", "las", "il", "lo", "gli", "un", "une",
    "una", "ein", "eine", "de", "het",
];
/// Subtitles that say what kind of book it is, not which one.
const KINDS: &[&str] = &["novel", "novella", "memoir", "roman", "роман", "повесть", "վեպ"];
/// The words of a subtitle that names an edition ("50th Anniversary Edition").
const EDITION: &[&str] = &["edition", "anniversary", "special", "deluxe", "collectors", "illustrated"];
/// Russian numbers by their stems, whatever the ending ("первая", "первый"),
/// with a longer stem before the one it starts with.
#[rustfmt::skip]
const RUSSIAN: &[(&str, u32)] = &[
    ("одиннадцат", 11), ("двенадцат", 12), ("тринадцат", 13), ("четырнадцат", 14), ("пятнадцат", 15),
    ("шестнадцат", 16), ("семнадцат", 17), ("восемнадцат", 18), ("девятнадцат", 19), ("двадцат", 20), ("тридцат", 30),
    ("сорок", 40), ("пятьдесят", 50), ("пятидесят", 50), ("шестьдесят", 60), ("семьдесят", 70), ("восемьдесят", 80),
    ("девяност", 90), ("перв", 1), ("втор", 2), ("трет", 3), ("четверт", 4), ("пят", 5), ("шест", 6), ("седьм", 7),
    ("восьм", 8), ("девят", 9), ("десят", 10),
];
const TENS: [&str; 7] = ["thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

/// A number, or the two ends of a range ("Books 1-3").
pub(super) type Span = (Position, Position);

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// Where a subtitle or a bracket starts or ends.
    Break,
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// What a Chinese, Japanese or Korean counter after a number counts, as one of
/// the words above.
fn counter(c: char) -> Option<&'static str> {
    match c {
        '章' | '回' | '话' | '話' | '장' | '화' => Some("chapter"),
        '巻' | '卷' | '冊' | '册' | '권' => Some("volume"),
        '部' | '부' => Some("part"),
        _ => None,
    }
}

fn cjk_number(text: &[char]) -> Option<u32> {
    let (mut total, mut digit) = (0u32, None);
    for &c in text {
        let unit = match c {
            '十' => 10,
            '百' => 100,
            '千' => 1000,
            '两' | '兩' => {
                digit = Some(2);
                continue;
            }
            '零' => {
                digit = Some(0);
                continue;
            }
            _ => {
                let value =
                    c.to_digit(10).or_else(|| "〇一二三四五六七八九".chars().position(|d| d == c).map(|d| d as u32))?;
                digit = Some(digit.unwrap_or(0u32).checked_mul(10)?.checked_add(value)?);
                continue;
            }
        };
        total = total.checked_add(digit.take().unwrap_or(1).checked_mul(unit)?)?;
    }
    total.checked_add(digit.unwrap_or(0))
}

/// `第三章`, `제3장` or `3巻` at the start of `text`: the word, the number and
/// the characters taken.
fn counted(text: &[char]) -> Option<(&'static str, u32, usize)> {
    let lead = usize::from(matches!(text[0], '第' | '제'));
    let digits = text[lead..]
        .iter()
        .take(9)
        .take_while(|c| c.is_ascii_digit() || (lead == 1 && CJK_NUMERALS.contains(**c)))
        .count();
    let end = lead + digits;
    let word = counter(*text.get(end)?).filter(|_| digits > 0)?;
    Some((word, cjk_number(&text[lead..end])?, end + 1))
}

fn tokens(text: &str) -> Vec<Token> {
    let plain: String = text.chars().take(MAX_CHARS).nfkc().take(2 * MAX_CHARS).collect();
    // The two spellings of the Armenian "and".
    let text: Vec<char> = fold(&plain).replace("եւ", "եվ").chars().collect();
    let digit = |i: usize| text.get(i).is_some_and(char::is_ascii_digit);
    let space = |i: usize| text.get(i).is_none_or(|c| c.is_whitespace());
    let mut out = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<Token>| {
        if !word.is_empty() {
            out.push(Token::Word(std::mem::take(word)));
        }
    };
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        let between_digits = i > 0 && digit(i - 1) && digit(i + 1);
        let in_number = between_digits && word.starts_with(|c: char| c.is_ascii_digit());
        if (matches!(c, '第' | '제') || (digit(i) && (i == 0 || !digit(i - 1))))
            && let Some((name, number, taken)) = counted(&text[i..])
        {
            flush(&mut word, &mut out);
            out.extend([name.to_owned(), number.to_string()].map(Token::Word));
            i += taken;
            continue;
        }
        match c {
            '\'' | '’' | '‘' | 'ʼ' | '`' | '՚' => {}
            '&' | '+' => {
                flush(&mut word, &mut out);
                out.push(Token::Word("and".into()));
            }
            '#' if digit(i + 1) => {
                flush(&mut word, &mut out);
                out.push(Token::Word("volume".into()));
            }
            '.' if in_number => word.push('.'),
            '-' | '–' if in_number => word.push('-'),
            // "Part 1/3" is part 1.
            '/' if in_number => {
                while digit(i + 1) {
                    i += 1;
                }
            }
            '-' | '–' if !(space(i + 1) && (i == 0 || space(i - 1))) => flush(&mut word, &mut out),
            ':' | '-' | '–' | '—' | '―' | '|' | '~' | '〜' | '(' | ')' | '[' | ']' | '{' | '}' | '「' | '」' | '『'
            | '』' | '【' | '】' | '《' | '》' | '«' | '»' => {
                flush(&mut word, &mut out);
                out.push(Token::Break);
            }
            c if c.is_alphanumeric() || is_combining_mark(c) => {
                // "三体II" is two words.
                if word
                    .chars()
                    .next_back()
                    .is_some_and(|last| is_cjk(last) != is_cjk(c) && (last.is_ascii() || c.is_ascii()))
                {
                    flush(&mut word, &mut out);
                }
                word.push(c);
            }
            _ => flush(&mut word, &mut out),
        }
        i += 1;
    }
    flush(&mut word, &mut out);
    out
}

/// A Roman numeral up to XXXIX: larger ones are also words, such as "mix".
fn roman(word: &str) -> Option<u32> {
    let units = word.trim_start_matches('x');
    let tens = word.len() - units.len();
    let units = ["", "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix"].iter().position(|u| *u == units)?;
    (!word.is_empty() && tens <= 3).then_some((tens * 10 + units) as u32)
}

fn spelled(word: &str) -> Option<u32> {
    let english = NUMBER_WORDS.iter().position(|w| *w == word).map(|i| i as u32 + 1);
    let tens = || TENS.iter().position(|w| *w == word).map(|i| i as u32 * 10 + 30);
    let russian = || RUSSIAN.iter().find(|(stem, _)| word.starts_with(stem)).map(|(_, n)| *n);
    english.or_else(tens).or_else(russian)
}

/// "3", "1.5" or "1-3".
fn digits(word: &str) -> Option<Span> {
    let (from, to) = word.split_once('-').unwrap_or((word, word));
    Some((parse_number(from)?, parse_number(to)?))
}

/// The number `words` start with, in digits, Roman or spelled out, and how many
/// words it takes.
fn number(words: &[String]) -> Option<(Span, usize)> {
    let first = words.first()?;
    if let Some(span) = digits(first) {
        return Some((span, 1));
    }
    let (mut value, mut taken) = (roman(first).or_else(|| spelled(first))?, 1);
    let next = words.get(1).map(String::as_str);
    if value >= 20
        && value.is_multiple_of(10)
        && let Some(unit) = next.and_then(spelled).filter(|unit| *unit < 10)
    {
        (value, taken) = (value + unit, 2);
    } else if next == Some("hundred") {
        return None;
    }
    let position = (u64::from(value), 0);
    Some(((position, position), taken))
}

/// "of 3" at the start of `words`.
fn of_total(words: &[String]) -> bool {
    matches!(words, [of, n, ..] if matches!(of.as_str(), "of" | "из" | "von" | "de") && digits(n).is_some())
}

/// "Book 2", "Part 1 of 3" or "2. Band" at the start of `words`: the word, its
/// number, and how many words it takes.
fn numbered(words: &[String]) -> Option<(&str, Span, usize)> {
    let marks = |word: &str| [CHAPTER, VOLUME, PART].iter().any(|list| list.contains(&word));
    let first = words.first()?;
    if marks(first)
        && let Some((span, taken)) = number(&words[1..])
    {
        let total = if of_total(&words[1 + taken..]) { 2 } else { 0 };
        return Some((first, span, 1 + taken + total));
    }
    let second = words.get(1).filter(|word| AFTER_NUMBER.contains(&word.as_str()))?;
    // "2 Buch 3" is read as "Buch 3".
    digits(first).filter(|_| number(&words[2..]).is_none()).map(|span| (second.as_str(), span, 2))
}

/// The first, middle or last volume of a Chinese or Japanese book.
fn half(word: &str) -> Option<Span> {
    let at = ["上", "中", "下"].iter().position(|half| *half == word)? as u64 + 1;
    Some(((at, 0), (at, 0)))
}

/// A book's title: its words, without articles, noise or the numbers of
/// volumes and parts, which are kept apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Title {
    /// With the subtitle; never empty unless the title is.
    pub full: String,
    /// Without it; None when there is none.
    pub main: Option<String>,
    /// It started with the name of its series, which isn't in `full`.
    pub led: bool,
    pub volume: Option<Span>,
    pub part: Option<Span>,
}

impl Title {
    pub fn new(text: &str, series: &str) -> Self {
        let mut title = Self::default();
        let tokens = tokens(text);
        let mut pieces: Vec<Vec<String>> = Vec::new();
        for (at, words) in tokens.split(|t| *t == Token::Break).enumerate() {
            let words: Vec<String> = words
                .iter()
                .filter_map(|t| if let Token::Word(word) = t { Some(word.clone()) } else { None })
                .collect();
            let (mut piece, mut i, mut marked) = (Vec::new(), 0, false);
            while i < words.len() {
                // "(1 of 3)" is a part too.
                if let Some(span) = digits(&words[i]).filter(|_| of_total(&words[i + 1..])) {
                    title.part.get_or_insert(span);
                    marked = true;
                    i += 3;
                    continue;
                }
                match numbered(&words[i..]) {
                    Some((word, span, taken)) if !CHAPTER.contains(&word) => {
                        let slot = if PART.contains(&word) { &mut title.part } else { &mut title.volume };
                        slot.get_or_insert(span);
                        marked = true;
                        i += taken;
                    }
                    _ => {
                        if !NOISE.contains(&words[i].as_str()) {
                            piece.push(words[i].clone());
                        }
                        i += 1;
                    }
                }
            }
            if let [only] = &piece[..]
                && let Some(half) = half(only).filter(|_| at > 0)
            {
                title.part.get_or_insert(half);
                continue;
            }
            // "(The Stormlight Archive, Book 1)" names the series.
            if !piece.is_empty() && !(marked && at > 0 && !pieces.is_empty()) {
                pieces.push(piece);
            }
        }
        let mut first = true;
        pieces.retain(|piece| std::mem::take(&mut first) || !is_generic(piece));
        if !series.is_empty() && pieces.len() > 1 {
            let named = |piece: &Vec<String>| bare(piece) == series;
            if !pieces.iter().all(named) {
                title.led = named(&pieces[0]);
                pieces.retain(|piece| !named(piece));
            }
        }
        if let Some(first) = pieces.first_mut()
            && first.len() > 1
            && title.volume.is_none()
            && title.part.is_none()
        {
            let last = first.last().map_or("", String::as_str);
            let short = |word: &str| word.len() <= 3 || word.contains(['.', '-']);
            // "Malcolm X" and "You and I" aren't numbered.
            let roman = || roman(last).filter(|_| last.len() > 1).map(|n| ((u64::from(n), 0), (u64::from(n), 0)));
            if let Some(half) = half(last) {
                title.part = Some(half);
                first.pop();
            } else if let Some(span) = digits(last).filter(|_| short(last)).or_else(roman) {
                title.volume = Some(span);
                first.pop();
            }
        }
        if pieces.is_empty() {
            // Nothing but noise and numbers, such as "Volume 1".
            let words =
                tokens.iter().filter_map(|t| if let Token::Word(word) = t { Some(word.as_str()) } else { None });
            title.full = words.collect::<Vec<_>>().join(" ");
            return title;
        }
        title.main = (pieces.len() > 1).then(|| bare(&pieces[0]));
        title.full = bare(&pieces.concat());
        title
    }
}

/// "A Novel" or "50th Anniversary Edition".
fn is_generic(piece: &[String]) -> bool {
    let anniversary = piece.iter().any(|word| word == "anniversary");
    let of_edition = |word: &String| {
        EDITION.contains(&word.as_str()) || (anniversary && word.starts_with(|c: char| c.is_ascii_digit()))
    };
    KINDS.contains(&bare(piece).as_str())
        || ((anniversary || piece.iter().any(|word| word == "edition")) && piece.iter().all(of_edition))
}

/// The words without a leading article, or the one a sort name ends in
/// ("Hobbit, The").
fn bare(words: &[String]) -> String {
    let mut words = words;
    if let [first, rest @ ..] = words
        && !rest.is_empty()
        && ARTICLES.contains(&first.as_str())
    {
        words = rest;
    }
    if let [rest @ .., last] = words
        && !rest.is_empty()
        && last == "the"
    {
        words = rest;
    }
    words.join(" ")
}

/// A series name as [`Title::new`] looks for it.
pub(super) fn series(text: &str) -> String {
    let words = tokens(text).into_iter().filter_map(|t| if let Token::Word(word) = t { Some(word) } else { None });
    bare(&words.collect::<Vec<_>>())
}

/// A series number, also written "III" or "Book 3".
pub(super) fn series_number(text: &str) -> Option<Span> {
    let words: Vec<String> =
        tokens(text).into_iter().filter_map(|t| if let Token::Word(word) = t { Some(word) } else { None }).collect();
    number(&words).or_else(|| numbered(&words).map(|(_, span, taken)| (span, taken))).map(|(span, _)| span)
}

/// The least similarity of titles that may be the same.
const SIMILAR: f64 = 0.85;

/// How alike two titles are, from [`SIMILAR`] to 1; None below it, and when a
/// number in them differs. By edit distance, looking only as far from the
/// diagonal as a similar title can be.
pub(super) fn similarity(a: &str, b: &str) -> Option<f64> {
    let numbers = |s: &str| -> Vec<String> {
        s.split(' ').filter(|w| digits(w).is_some() || spelled(w).is_some()).map(str::to_owned).collect()
    };
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longest = x.len().max(y.len());
    let limit = (longest as f64 * (1.0 - SIMILAR)) as usize;
    if longest == 0 || x.len().abs_diff(y.len()) > limit {
        return None;
    }
    if a == b {
        return Some(1.0);
    }
    let far = limit + 1;
    let mut row: Vec<usize> = (0..=y.len()).map(|j| j.min(far)).collect();
    for (i, cx) in x.iter().enumerate() {
        let (from, to) = ((i + 1).saturating_sub(limit).max(1), (i + 1 + limit).min(y.len()));
        let mut diagonal = row[from - 1];
        row[from - 1] = if from == 1 { (i + 1).min(far) } else { far };
        let mut best = row[from - 1];
        for j in from..=to {
            let above = if j == i + 1 + limit { far } else { row[j] };
            let cost = (diagonal + usize::from(*cx != y[j - 1])).min(above + 1).min(row[j - 1] + 1).min(far);
            diagonal = row[j];
            row[j] = cost;
            best = best.min(cost);
        }
        if best > limit {
            return None;
        }
    }
    let distance = row[y.len()];
    (distance <= limit && numbers(a) == numbers(b)).then_some(1.0 - distance as f64 / longest as f64)
}

/// The words of an author's field that names no one.
const NOBODY: &[&str] = &["unknown", "various", "author", "authors", "artist", "artists"];

/// Who wrote a book.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct People {
    /// Each name's words in one order, so "Herbert, Frank" is "Frank Herbert".
    /// A text that may be one name or two is there both ways.
    pub names: Vec<String>,
    pub surnames: Vec<String>,
}

impl People {
    /// The authors of `m`. An audiobook's artists often include the narrator,
    /// who is left out while someone else is named.
    pub fn authors(m: &Metadata) -> Self {
        let mut people = Self::default();
        for creator in m.creators.iter().take(MAX_CREATORS) {
            people.add(&creator.name);
        }
        if people.names.is_empty() {
            people.add(&m.authors);
        }
        let mut narrators = Self::default();
        narrators.add(&m.narrator);
        let read = |name: &String| narrators.names.contains(name);
        if people.names.iter().any(|name| !read(name)) && people.names.iter().any(read) {
            people.names.retain(|name| !read(name));
            people.surnames.retain(|name| !narrators.surnames.contains(name));
        }
        people
    }

    fn add(&mut self, text: &str) {
        let text: String = text.chars().take(MAX_CHARS).collect();
        let texts = text.split([';', '|', '\n']).filter(|text| !text.trim().eq_ignore_ascii_case("n/a"));
        for text in texts.flat_map(|text| text.split('/')) {
            let mut pieces: Vec<Vec<String>> = Vec::new();
            let mut joined = false;
            for piece in text.split(',') {
                let words = tokens(piece).into_iter().filter_map(|t| match t {
                    Token::Word(word) => Some(word),
                    Token::Break => None,
                });
                let words: Vec<String> = words.collect();
                let mut names = words.split(|w| matches!(w.as_str(), "and" | "и" | "und" | "et" | "եվ" | "with"));
                joined |= words.len() > 1 && names.clone().count() > 1;
                pieces.extend(names.by_ref().map(whole_name).filter(|name| !name.is_empty()));
            }
            // "Le Guin, Ursula K.", unless it is a list of two.
            if let [last, first] = &pieces[..]
                && !joined
            {
                self.push([&last[..], &first[..]].concat(), last.last().cloned());
            }
            let alone = pieces.len() == 1;
            for words in pieces {
                if alone || words.len() > 1 || words[0].chars().any(is_cjk) {
                    let surname = words.last().cloned();
                    self.push(words, surname);
                }
            }
        }
    }

    fn push(&mut self, mut words: Vec<String>, surname: Option<String>) {
        // "Various Authors", or "Unknown".
        if words.iter().any(|w| matches!(w.as_str(), "unknown" | "various"))
            && words.iter().all(|w| NOBODY.contains(&w.as_str()))
        {
            return;
        }
        // East Asian names have one order and are written with or without a space.
        let name = if words.iter().all(|w| w.chars().all(is_cjk)) {
            words.concat()
        } else {
            words.sort_unstable();
            words.join(" ")
        };
        if self.names.contains(&name) {
            return;
        }
        self.names.push(name);
        self.surnames.extend(surname);
    }
}

/// A name's words with initials joined ("J. R. R." is "JRR") and titles left out.
fn whole_name(words: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut initials = false;
    for word in words.iter().filter(|w| !matches!(w.as_str(), "jr" | "sr" | "dr" | "phd" | "md")) {
        let single = word.chars().count() == 1 && !word.chars().any(is_cjk);
        match out.last_mut() {
            Some(last) if single && initials => last.push_str(word),
            _ => out.push(word.clone()),
        }
        initials = single;
    }
    out
}

/// What a chapter is called.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChapterKey {
    /// The part, book or volume it is in, when its own title or an entry
    /// around it says.
    pub part: Option<u64>,
    /// Its title is only the part's ("Part Two").
    pub is_part: bool,
    pub number: Option<u64>,
    /// An audio title that is only digits ("07"): in a folder audiobook the
    /// number may be the file's.
    pub maybe_file: bool,
    /// The title without those.
    pub words: String,
}

impl ChapterKey {
    /// `is_audio`: a number before a title is then the file's place in the
    /// folder ("03 - Arrakis"), not the chapter's.
    pub fn new(title: &str, is_audio: bool) -> Self {
        let words: Vec<String> = tokens(title)
            .into_iter()
            .filter_map(|t| if let Token::Word(word) = t { Some(word) } else { None })
            .collect();
        let mut key = Self::default();
        if let Some(((from, to), taken)) = number(&words)
            && taken == words.len()
            && from == to
        {
            key.number = Some(from.0);
            key.maybe_file = is_audio && digits(&words[0]).is_some();
            return key;
        }
        let place = |word: &str| digits(word).filter(|_| word.len() <= 3).map(|(from, _)| from.0);
        let lead = place(words.first().map_or("", String::as_str)).filter(|_| numbered(&words).is_none());
        let mut rest: Vec<&str> = Vec::new();
        let mut i = usize::from(lead.is_some());
        while i < words.len() {
            match numbered(&words[i..]) {
                Some((word, (from, _), taken)) if CHAPTER.contains(&word) && key.number.is_none() => {
                    key.number = Some(from.0);
                    i += taken;
                }
                // "Part 2: Chapter 3" is in part 2; "Chapter 3, Part 2" is a
                // piece of chapter 3.
                Some((word, (from, _), taken))
                    if !CHAPTER.contains(&word) && (key.number.is_some() || rest.is_empty()) =>
                {
                    if key.number.is_none() {
                        key.part.get_or_insert(from.0);
                    }
                    i += taken;
                }
                _ => {
                    rest.push(&words[i]);
                    i += 1;
                }
            }
        }
        key.words = rest.join(" ");
        if key.number.is_none() && !is_audio {
            key.number = lead;
        }
        key.is_part = key.part.is_some() && key.number.is_none() && key.words.is_empty();
        key
    }

    pub fn is_empty(&self) -> bool {
        self.number.is_none() && self.words.is_empty() && !self.is_part
    }

    /// Whether both may name the same chapter, parts aside: the same title, or
    /// the same number while one has no title.
    pub fn agrees(&self, other: &Self) -> bool {
        let numbers = self.number.is_none() || other.number.is_none() || self.number == other.number;
        if self.is_part || other.is_part {
            self.is_part && other.is_part && self.part == other.part
        } else if !self.words.is_empty() && !other.words.is_empty() {
            numbers && self.words == other.words
        } else {
            self.number.is_some() && self.number == other.number
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_compare_without_articles_noise_and_volume_numbers() {
        let at = |n: u64| Some(((n, 0), (n, 0)));
        for (text, full, main, volume, part) in [
            ("The Hobbit", "hobbit", None, None, None),
            ("Hobbit, The", "hobbit", None, None, None),
            ("Dune (Unabridged) [MP3]", "dune", None, None, None),
            ("Sapiens: A Novel", "sapiens", None, None, None),
            ("Dune (Deluxe Edition)", "dune", None, None, None),
            ("Dune: 50th Anniversary Edition", "dune", None, None, None),
            ("Dune: The Graphic Novel", "dune the graphic novel", Some("dune"), None, None),
            ("Sapiens: A Brief History", "sapiens a brief history", Some("sapiens"), None, None),
            ("The Way of Kings: Book One of The Stormlight Archive", "way of kings", None, at(1), None),
            ("Dune Messiah (Dune Chronicles, Book 2)", "dune messiah", None, at(2), None),
            ("Mistborn Book 1: The Final Empire", "mistborn the final empire", Some("mistborn"), at(1), None),
            ("Dune: Part Two", "dune", None, None, at(2)),
            ("It, Part 1 of 3", "it", None, None, at(1)),
            ("Oathbringer (2 of 3)", "oathbringer", None, None, at(2)),
            ("Henry IV", "henry", None, at(4), None),
            ("Malcolm X", "malcolm x", None, None, None),
            ("1984", "1984", None, None, None),
            ("Blade Runner 2049", "blade runner 2049", None, None, None),
            ("Witcher #3", "witcher", None, at(3), None),
            ("Volume 1", "volume 1", None, at(1), None),
            ("Война и мир. Том 2", "воина и мир", None, at(2), None),
            ("Воскресение. Часть первая", "воскресение", None, None, at(1)),
            ("Der Turm, 2. Band", "turm", None, at(2), None),
            ("Վերք Հայաստանի, Մաս 2", "վերք հայաստանի", None, None, at(2)),
            ("İSTANBUL IŞIĞI", "istanbul isigi", None, None, None),
            ("istanbul ışığı", "istanbul isigi", None, None, None),
            ("三体Ⅱ", "三体", None, at(2), None),
            ("红楼梦（上）", "红楼梦", None, None, at(1)),
            ("ノルウェイの森 第２巻", "ノルウェイの森", None, at(2), None),
        ] {
            let expected = Title { full: full.into(), main: main.map(Into::into), volume, part, led: false };
            assert_eq!(Title::new(text, ""), expected, "{text}");
        }
        assert_eq!(Title::new("Dune Messiah: Dune Chronicles", &series("The Dune Chronicles")).full, "dune messiah");
        assert_eq!(Title::new("Books 1-3", "").volume, Some(((1, 0), (3, 0))));
        assert_eq!((series_number("III"), series_number("1.5")), (at(3), Some(((1, 500_000), (1, 500_000)))));
        // Titles come from files.
        assert!(Title::new(&"ﷺ ".repeat(100_000), "").full.len() < 8 * MAX_CHARS);
    }

    #[test]
    fn similar_titles_differ_in_little_and_in_no_number() {
        assert_eq!(similarity("dune", "dune"), Some(1.0));
        assert!(
            similarity("harry potter and the sorcerers stone", "harry potter and the sorcerer stone").unwrap() > 0.95
        );
        assert!(similarity("spider man", "spiderman").is_some());
        for (a, b) in [
            ("dune", "dunes"),
            ("ready player one", "ready player two"),
            ("the apollo 11 story", "the apollo 13 story"),
            ("harry potter and the goblet of fire", "harry potter and the order of the phoenix"),
            ("", ""),
        ] {
            assert_eq!(similarity(a, b), None, "{a} {b}");
        }
    }

    #[test]
    fn people_match_in_any_order_and_without_the_narrator() {
        let people = |authors: &str, narrator: &str| {
            People::authors(&Metadata { authors: authors.into(), narrator: narrator.into(), ..Default::default() })
        };
        let same = |a: &People, b: &People| a.names.iter().any(|name| b.names.contains(name));
        for (a, b) in [
            ("Frank Herbert", "Herbert, Frank"),
            ("J.R.R. Tolkien", "Tolkien, J. R. R."),
            ("Ursula K. Le Guin", "Le Guin, Ursula K."),
            ("Neil Gaiman", "Terry Pratchett & Neil Gaiman"),
            ("Лев Толстой", "ТОЛСТОЙ, ЛЕВ"),
            ("Հովհաննես Թումանյան", "Թումանյան, Հովհաննես"),
            ("村上春樹", "村上 春樹"),
        ] {
            assert!(same(&people(a, ""), &people(b, "")), "{a} {b}");
        }
        let read = people("Frank Herbert, Scott Brick", "Scott Brick");
        assert!(same(&read, &people("Frank Herbert", "")) && !same(&read, &people("Scott Brick", "")));
        assert_eq!(people("Scott Brick", "Scott Brick").names, ["brick scott"], "the only name there is");
        for nobody in
            ["Unknown", "Various", "Unknown Author", "Various Authors", "Author, Unknown", "N/A", " n/a; Various"]
        {
            assert_eq!(people(nobody, ""), People::default(), "{nobody}");
        }
        assert_eq!(people("F. Herbert", "").surnames, people("Herbert, Frank", "").surnames);
    }

    #[test]
    fn chapter_names_give_their_part_number_and_title() {
        for (title, is_audio, part, number, words) in [
            ("Chapter 3", false, None, Some(3), ""),
            ("Chapter Twenty-One: The Siege", false, None, Some(21), "the siege"),
            ("Chapter One Hundred", false, None, None, "chapter one hundred"),
            ("XIV", false, None, Some(14), ""),
            ("3. The Siege", false, None, Some(3), "the siege"),
            ("03 - The Siege", true, None, None, "the siege"),
            ("03 - Chapter 2", true, None, Some(2), ""),
            ("Book Two, Chapter 3", true, Some(2), Some(3), ""),
            ("Chapter 3 (Part 2)", true, None, Some(3), ""),
            ("Part Two", false, Some(2), None, ""),
            ("I Am Legend", false, None, None, "i am legend"),
            ("Глава двадцать первая", false, None, Some(21), ""),
            ("Գլուխ 5", false, None, Some(5), ""),
            ("1. Bölüm", false, None, Some(1), ""),
            ("第十二章 三体", false, None, Some(12), "三体"),
            ("제3장", false, None, Some(3), ""),
        ] {
            let key = ChapterKey::new(title, is_audio);
            assert_eq!((key.part, key.number, key.words.as_str()), (part, number, words), "{title}");
        }
    }
}
