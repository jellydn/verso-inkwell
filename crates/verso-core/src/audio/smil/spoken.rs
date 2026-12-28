//! The words a cue speaks, read from its chapter for a bookmark made while
//! listening, when no reader has the text laid out.
use super::{MAX_FILE, SmilTimeline};
use crate::library::{Book, epub, source};
use anyhow::{Context, Result};
use quick_xml::{Reader, XmlVersion, events::Event};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Longer than any sentence; a clip of whole paragraphs keeps its beginning.
const MAX_CHARS: usize = 1000;

/// The text spoken `ms` into `track` of a readaloud. None between clips, for
/// one of a picture, and for one of a whole chapter, which tells no sentence.
/// Reads the book's file: on a worker.
pub fn spoken_text(cache: &Path, book: &Book, track: usize, ms: u64, stop: &AtomicBool) -> Result<Option<String>> {
    let timeline = SmilTimeline::load(cache, book, stop)?;
    let spoken = |cue: &&super::Cue| cue.track == track && cue.begin_ms <= ms && cue.end_ms.is_none_or(|end| ms < end);
    let Some(cue) = timeline.cues.iter().filter(spoken).max_by_key(|cue| cue.begin_ms).filter(|cue| !cue.id.is_empty())
    else {
        return Ok(None);
    };
    let mut zip = epub::open_reader(source::open_until(&book.path, stop)?)?;
    let (chapters, _) = epub::overlay_spine(&mut zip)?;
    let path = chapters.iter().find(|(_, spine)| **spine == cue.spine).context("cue outside the spine")?.0;
    let text = element_text(&epub::entry(&mut zip, path, MAX_FILE)?, &cue.id)?;
    Ok(Some(text).filter(|text| !text.is_empty()))
}

/// The text of the first element with `id`, its spaces joined.
fn element_text(bytes: &[u8], id: &str) -> Result<String> {
    let decoded;
    let mut xml = match encoding_rs::Encoding::for_bom(bytes).filter(|(e, _)| !e.is_ascii_compatible()) {
        Some((encoding, _)) => {
            decoded = encoding.decode(bytes).0;
            Reader::from_str(&decoded)
        }
        None => Reader::from_reader(bytes),
    };
    let config = xml.config_mut();
    config.expand_empty_elements = true;
    config.check_end_names = false;
    let (mut text, mut depth, mut hidden) = (String::new(), 0usize, 0usize);
    loop {
        match xml.read_event()? {
            Event::Start(e) if depth == 0 => {
                let named = e.attributes().with_checks(false).flatten().any(|a| {
                    a.key.local_name().as_ref() == b"id"
                        && a.decoded_and_normalized_value(XmlVersion::Implicit1_0, xml.decoder()).is_ok_and(|v| v == id)
                });
                depth = usize::from(named);
            }
            Event::Start(e) => {
                depth += 1;
                match e.local_name().as_ref() {
                    // Ruby readings would double the word.
                    b"rt" | b"rp" | b"script" | b"style" => hidden += 1,
                    b"br" | b"p" | b"div" | b"li" | b"td" => text.push(' '),
                    _ => {}
                }
            }
            Event::End(e) if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                if matches!(e.local_name().as_ref(), b"rt" | b"rp" | b"script" | b"style") {
                    // The end tag may be a stray one.
                    hidden = hidden.saturating_sub(1);
                }
            }
            Event::Text(e) if depth > 0 && hidden == 0 => text.push_str(&e.xml_content(XmlVersion::Implicit1_0)?),
            Event::CData(e) if depth > 0 && hidden == 0 => text.push_str(&e.xml_content(XmlVersion::Implicit1_0)?),
            Event::GeneralRef(e) if depth > 0 && hidden == 0 => {
                let name = e.decode()?;
                text.push_str(&quick_xml::escape::unescape(&format!("&{name};")).unwrap_or(" ".into()));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = text.char_indices().nth(MAX_CHARS) {
        text.truncate(text[..end].rfind(' ').unwrap_or(end));
        text.push('…');
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cue_speaks_its_elements_words_and_a_picture_or_whole_chapter_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.epub");
        super::super::tests::fixture(&path);
        let book = Book { path, id: "a".into(), ..crate::library::selection_tests::book(1) };
        let at = |ms| spoken_text(dir.path(), &book, 0, ms, &AtomicBool::new(false)).unwrap();
        let first = at(12_499).unwrap();
        assert!(first.starts_with("First sentence. First") && first.ends_with(". First…"), "{first}");
        assert!(at(12_500).unwrap().starts_with("Second sentence."));
        assert_eq!((at(499), at(15_100)), (None, None));

        let page = r#"<html><body><p id="a">Not <i id="b">Tom &amp; <ruby>漢<rt>kan</rt></ruby>&nbsp;&#x2014;
            <b>late</b><br/>again</i>.</p><p id="c"><img src="x.png"/></p></body></html>"#;
        for (id, words) in [("b", "Tom & 漢 — late again"), ("c", ""), ("gone", "")] {
            assert_eq!(element_text(page.as_bytes(), id).unwrap(), words, "{id}");
        }
        assert_eq!(element_text(b"<p id='a'><i>One</rt> two</p>", "a").unwrap(), "One two", "a stray end tag");
    }
}
