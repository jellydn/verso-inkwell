//! The listening part of a `BookState`: the place in an audiobook or a
//! readaloud, the book's speed and how a readaloud was last used.
//!
//! A readaloud has two places, in the text and in the audio, and both survive:
//! listening never touches the page's position. `progress` belongs to whichever
//! the book opens in next, so listening moves it only in an audiobook, or in
//! `Listen` mode; the page's own then stays in `raw_progress`, which reopening
//! and progress sync read.
//!
//! Like a page, a checkpoint never changes the reading status, however near the
//! end it is: `reader::status::ReadStatus::played` does.
use super::BookState;
use crate::library::Book;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The playback speeds a book can have.
pub const SPEEDS: std::ops::RangeInclusive<f32> = 0.5..=3.0;

/// How a readaloud is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadaloudMode {
    /// In the reader, with the narration following the text.
    Read,
    /// In the player, without the pages.
    Listen,
}

/// `BookState::audio`. Read with `lenient`, which keeps every part that makes sense.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AudioState {
    /// None until something was played: a speed can be chosen before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<AudioPlace>,
    /// Within [`SPEEDS`]; None follows the app's setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_mode: Option<ReadaloudMode>,
    /// When a readaloud's page was last read, once listening moved
    /// `last_opened` past it (`BookState::text_at`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) text_at: Option<u64>,
}

/// A place in a book's audio.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AudioPlace {
    pub track_index: u32,
    /// The track's [`Track::name`]. New tracks and fixed tags shift the
    /// indexes, so the name finds the track first.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub track: String,
    pub position_ms: u64,
}

/// A track of a book, as places name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Track<'a> {
    /// The file's name in the book's folder. Empty for a single-file
    /// audiobook, so renaming the file keeps the place.
    pub name: &'a str,
    /// 0 when unknown.
    pub duration_ms: u64,
}

/// An audiobook's tracks in playing order. `book` is the library's: Home's
/// copy leaves the tracks out.
pub fn tracks(book: &Book) -> Vec<Track<'_>> {
    match &book.audio {
        Some(audio) => audio.tracks.iter().map(|t| Track { name: &t.file.name, duration_ms: t.duration_ms }).collect(),
        None => vec![Track { name: "", duration_ms: book.metadata.duration_ms }],
    }
}

impl AudioPlace {
    /// Where to play from now: the track (its index in `tracks`) and the
    /// milliseconds into it. A renamed track is found by its index, and a place
    /// past the end of the one there becomes its end. When the index is gone
    /// too, it is the start of the last track. None without tracks.
    pub fn find(&self, tracks: &[Track]) -> Option<(usize, u64)> {
        let last = tracks.len().checked_sub(1)?;
        // Its own track keeps the time as saved: the player got there, and the
        // length of an MP3 without a frame count is a guess that can be short.
        if let Some(index) = tracks.iter().position(|t| t.name == self.track) {
            return Some((index, self.position_ms));
        }
        let index = self.track_index as usize;
        let Some(track) = tracks.get(index) else { return Some((last, 0)) };
        let end = if track.duration_ms == 0 { u64::MAX } else { track.duration_ms };
        Some((index, self.position_ms.min(end)))
    }
}

/// `book`'s playing time: an audiobook's, else what a readaloud's package
/// states. 0 when unknown, and without audio.
pub fn playing_time_ms(book: &Book) -> u64 {
    match book.metadata.duration_ms {
        0 => book.metadata.audio_duration_secs.map_or(0, |secs| u64::from(secs) * 1000),
        ms => ms,
    }
}

/// The part of `duration_ms` still to play at `progress` (0–10000) of it.
pub fn time_left_ms(duration_ms: u64, progress: u32) -> u64 {
    let left = 10_000 - progress.min(10_000);
    (u128::from(duration_ms) * u128::from(left) / 10_000) as u64
}

/// A checkpoint of what was played, for `position::Writer::save_audio`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioPosition {
    pub place: AudioPlace,
    /// Of the whole book (0–10000).
    pub progress: u32,
    /// Unix seconds.
    pub at: u64,
}
impl AudioPosition {
    /// `position_ms` into track `index`. `duration_ms` is that track's as the
    /// player knows it, 0 to go by `tracks`. While any track's length is
    /// unknown, all count the same for progress.
    pub fn new(tracks: &[Track], index: usize, position_ms: u64, duration_ms: u64, at: u64) -> Self {
        let mut lengths: Vec<u64> = tracks.iter().map(|t| t.duration_ms).collect();
        if let Some(length) = lengths.get_mut(index)
            && duration_ms > 0
        {
            *length = duration_ms;
        }
        let played = match lengths.get(index) {
            Some(&length) if length > 0 => (position_ms as f64 / length as f64).min(1.0),
            _ => 0.0,
        };
        if lengths.contains(&0) {
            lengths.fill(1);
        }
        let sum = |lengths: &[u64]| lengths.iter().map(|&l| l as f64).sum::<f64>();
        let before = sum(&lengths[..index.min(lengths.len())]);
        let this = lengths.get(index).map_or(0.0, |&l| l as f64);
        let progress = ((before + played * this) / sum(&lengths).max(1.0) * 10_000.0) as u32;
        let track = tracks.get(index).map(|t| t.name.to_owned()).unwrap_or_default();
        Self { place: AudioPlace { track_index: index as u32, track, position_ms }, progress: progress.min(10_000), at }
    }
}

/// Whether a place is near the book's beginning, where playing on after its
/// end is playing it again: the first tenth of its playing time. While a
/// length is unknown, the first of several tracks, or a file's first 10
/// minutes. Parameters as for [`AudioPosition::new`].
pub fn near_start(tracks: &[Track], index: usize, position_ms: u64, duration_ms: u64) -> bool {
    let known = tracks.iter().enumerate().all(|(i, t)| t.duration_ms > 0 || i == index && duration_ms > 0);
    match tracks.len() {
        _ if known => AudioPosition::new(tracks, index, position_ms, duration_ms, 0).progress < 1_000,
        1 => position_ms < 10 * 60_000,
        _ => index == 0,
    }
}

/// A usable speed, brought within [`SPEEDS`]; None for anything that is no speed.
fn speed(speed: f64) -> Option<f32> {
    (speed.is_finite() && speed > 0.0).then(|| (speed as f32).clamp(*SPEEDS.start(), *SPEEDS.end()))
}

/// `BookState::audio` as read: a bad value costs only itself, never the rest
/// of the record.
pub(super) fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<AudioState>, D::Error> {
    let value = Value::deserialize(d)?;
    let place = &value["place"];
    let (index, track, ms) = (place["track_index"].as_u64(), place["track"].as_str(), place["position_ms"].as_u64());
    let known = index.is_some() || track.is_some() || ms.is_some();
    let state = AudioState {
        place: known.then(|| AudioPlace {
            track_index: index.and_then(|i| i.try_into().ok()).unwrap_or(0),
            track: track.unwrap_or_default().to_owned(),
            position_ms: ms.unwrap_or(0),
        }),
        speed: value["speed"].as_f64().and_then(speed),
        last_mode: ReadaloudMode::deserialize(&value["last_mode"]).ok(),
        text_at: value["text_at"].as_u64(),
    };
    Ok(Some(state).filter(|s| *s != AudioState::default()))
}

impl BookState {
    /// Whether there is a place to go on from, in the text or the audio.
    pub fn has_place(&self) -> bool {
        !self.position.0.is_empty() || self.audio.as_ref().is_some_and(|a| a.place.is_some())
    }
    /// Whether `progress` is where the audio is, not a page's: in a book only
    /// ever listened to, and in a readaloud used in `Listen` mode.
    pub fn progress_is_audio(&self) -> bool {
        self.audio.as_ref().is_some_and(|a| {
            a.place.is_some() && (self.position.0.is_empty() || a.last_mode == Some(ReadaloudMode::Listen))
        })
    }
    /// When the text was last read here (Unix seconds, 0 = never):
    /// `last_opened` without later listening. Positions from KOReader and sync
    /// servers are weighed against this, and sent with it.
    pub fn text_at(&self) -> u64 {
        match &self.audio {
            Some(audio) if audio.place.is_some() && self.position.0.is_empty() => audio.text_at.unwrap_or(0),
            Some(audio) => audio.text_at.unwrap_or(self.last_opened),
            None => self.last_opened,
        }
    }
    /// The text was read at `at`, here or in another app: the book was opened
    /// then, unless it was listened to later.
    pub(crate) fn text_read(&mut self, at: u64) {
        match &mut self.audio {
            Some(audio) if audio.place.is_some() && self.last_opened > at => audio.text_at = Some(at),
            audio => {
                if let Some(audio) = audio {
                    audio.text_at = None;
                }
                self.last_opened = at;
            }
        }
    }
    /// The audio was played up to `p`.
    pub(crate) fn listened(&mut self, p: &AudioPosition, fresh_open: bool) {
        let has_text = !self.position.0.is_empty();
        let audio = self.audio.get_or_insert_default();
        audio.place = Some(p.place.clone());
        if has_text {
            audio.text_at.get_or_insert(self.last_opened);
        }
        if !has_text {
            self.progress = p.progress;
        } else if audio.last_mode == Some(ReadaloudMode::Listen) {
            self.raw_progress.get_or_insert(self.progress);
            self.progress = p.progress;
            // The chapter and time left were the page's.
            self.reading_info = None;
        }
        self.last_opened = p.at;
        if fresh_open {
            self.hidden_from_continue = false;
        }
    }
    pub(super) fn set_audio_speed(&mut self, chosen: Option<f32>) {
        self.edit_audio(|audio| audio.speed = chosen.and_then(|s| speed(s.into())));
    }
    pub(super) fn set_readaloud_mode(&mut self, mode: ReadaloudMode) {
        self.edit_audio(|audio| audio.last_mode = Some(mode));
    }
    /// Leaves no empty `audio` behind.
    fn edit_audio(&mut self, edit: impl FnOnce(&mut AudioState)) {
        let mut audio = self.audio.take().unwrap_or_default();
        edit(&mut audio);
        self.audio = Some(audio).filter(|a| *a != AudioState::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Position;
    use crate::library::audiobook::{AudioBookMeta, AudioTrack, TrackFile};

    fn read(audio: &str) -> BookState {
        serde_json::from_str(&format!(r#"{{"position":"/p","page":3,"audio":{audio},"finished":true}}"#)).unwrap()
    }

    #[test]
    fn a_bad_audio_value_costs_only_itself() {
        let place =
            |track_index, track: &str, position_ms| Some(AudioPlace { track_index, track: track.into(), position_ms });
        let good = AudioState {
            place: place(2, "b.mp3", 61_000),
            speed: Some(1.25),
            last_mode: Some(ReadaloudMode::Listen),
            text_at: Some(7),
        };
        let json = r#"{"place":{"track_index":2,"track":"b.mp3","position_ms":61000},"speed":1.25,"last_mode":"listen","text_at":7}"#;
        assert_eq!(serde_json::to_string(&good).unwrap(), json);
        assert_eq!(read(json).audio.as_ref(), Some(&good));
        for (from, to, expected) in [
            ("1.25", "null", AudioState { speed: None, ..good.clone() }), // how JSON has NaN
            ("1.25", "0.0", AudioState { speed: None, ..good.clone() }),
            ("1.25", "-1", AudioState { speed: None, ..good.clone() }),
            ("1.25", r#""fast""#, AudioState { speed: None, ..good.clone() }),
            ("1.25", "1e300", AudioState { speed: Some(3.0), ..good.clone() }),
            ("1.25", "0.1", AudioState { speed: Some(0.5), ..good.clone() }),
            ("61000", "-5", AudioState { place: place(2, "b.mp3", 0), ..good.clone() }),
            ("61000", "99999999999999999999999", AudioState { place: place(2, "b.mp3", 0), ..good.clone() }),
            (r#""b.mp3""#, "[1]", AudioState { place: place(2, "", 61_000), ..good.clone() }),
            (
                r#""track_index":2"#,
                r#""track_index":5000000000"#,
                AudioState { place: place(0, "b.mp3", 61_000), ..good.clone() },
            ),
            (r#""listen""#, r#""sing""#, AudioState { last_mode: None, ..good.clone() }),
            (r#""text_at":7"#, r#""text_at":{}"#, AudioState { text_at: None, ..good.clone() }),
        ] {
            let state = read(&json.replacen(from, to, 1));
            assert_eq!(state.audio, Some(expected), "{from} -> {to}");
            assert_eq!((state.position.0.as_str(), state.page, state.finished), ("/p", 3, true), "{to}");
        }
        for none in ["null", "3", "[]", r#""x""#, "{}", r#"{"place":4,"speed":[]}"#] {
            let state = read(none);
            assert_eq!((state.audio, state.page, state.finished), (None, 3, true), "{none}");
        }
        // Books without audio keep their records as they were.
        let mut plain = BookState::default();
        assert!(!serde_json::to_string(&plain).unwrap().contains("audio"));
        plain.set_audio_speed(Some(2.0));
        assert!(!plain.has_place() && plain.audio.is_some(), "a speed alone is no place");
        plain.set_audio_speed(Some(f32::NAN));
        assert_eq!(plain.audio, None);
    }

    #[test]
    fn a_place_finds_its_track_by_name_then_by_index() {
        let tracks = [("a", 100), ("b", 200), ("c", 0)].map(|(name, duration_ms)| Track { name, duration_ms });
        for (index, track, ms, expected, what) in [
            (0, "b", 150, (1, 150), "moved"),
            (1, "b", 250, (1, 250), "past the length read from its tags"),
            (1, "renamed", 150, (1, 150), "renamed"),
            (0, "gone", 150, (0, 100), "gone, shorter"),
            (7, "gone", 150, (2, 0), "gone with its index"),
            (2, "c", 900, (2, 900), "unknown length"),
        ] {
            let place = AudioPlace { track_index: index, track: track.into(), position_ms: ms };
            assert_eq!(place.find(&tracks), Some(expected), "{what}");
            assert_eq!(place.find(&[]), None);
        }
        // A folder's tracks go by file name, a single file by none.
        let mut book = crate::library::selection_tests::book(1);
        book.metadata.duration_ms = 500;
        assert_eq!(super::tracks(&book), [Track { name: "", duration_ms: 500 }]);
        let track = |name: &str| AudioTrack {
            file: TrackFile { name: name.into(), ..Default::default() },
            duration_ms: 9,
            ..Default::default()
        };
        book.audio =
            Some(Box::new(AudioBookMeta { tracks: vec![track("1.mp3"), track("2.mp3")], ..Default::default() }));
        assert_eq!(super::tracks(&book)[1], Track { name: "2.mp3", duration_ms: 9 });
    }

    #[test]
    fn progress_goes_by_time_and_by_tracks_while_a_length_is_unknown() {
        let of = |lengths: &[u64], index, ms, duration_ms| {
            let tracks: Vec<_> = lengths.iter().map(|&duration_ms| Track { name: "t", duration_ms }).collect();
            AudioPosition::new(&tracks, index, ms, duration_ms, 1).progress
        };
        assert_eq!(of(&[100, 300], 1, 100, 0), 5000);
        assert_eq!(of(&[100, 300], 1, 300, 0), 10_000);
        assert_eq!(of(&[100, 300], 1, 900, 0), 10_000);
        assert_eq!(of(&[100, 0], 1, 150, 300), 6250, "the player knows the length");
        assert_eq!(of(&[100, 0, 0, 0], 1, 50, 100), 3750, "a track is a quarter");
        assert_eq!(of(&[0], 0, 50, 0), 0);
        assert_eq!(of(&[], 0, 50, 0), 0);
    }

    #[test]
    fn the_start_is_a_tenth_of_the_book_or_a_guess_while_a_length_is_unknown() {
        for (lengths, index, ms, duration_ms, expected) in [
            (&[100, 300][..], 0, 39, 0, true),
            (&[100, 300], 0, 41, 0, false),
            (&[10, 990], 1, 20, 0, true),
            (&[0], 0, 99, 1_000, true),
            (&[0], 0, 101, 1_000, false),
            (&[0], 0, 599_999, 0, true),
            (&[0], 0, 600_000, 0, false),
            (&[100, 0], 0, 99, 0, true),
            (&[100, 0], 1, 0, 0, false),
        ] {
            let tracks: Vec<_> = lengths.iter().map(|&duration_ms| Track { name: "t", duration_ms }).collect();
            assert_eq!(near_start(&tracks, index, ms, duration_ms), expected, "{lengths:?} {index} {ms}");
        }
    }

    #[test]
    fn listening_keeps_the_page_its_progress_and_its_time() {
        let heard = |progress, at| AudioPosition { place: AudioPlace::default(), progress, at };
        let read = BookState { position: Position("/p".into()), progress: 3000, last_opened: 10, ..Default::default() };
        // Read mode: the page holds the progress.
        let mut state = read.clone();
        state.listened(&heard(3500, 20), true);
        assert_eq!((state.position.0.as_str(), state.progress, state.raw_progress()), ("/p", 3000, 3000));
        assert_eq!((state.last_opened, state.text_at()), (20, 10));
        assert!(!state.progress_is_audio(), "the page's");
        // Listen mode moves it on, but not what reopening and sync read.
        state.set_readaloud_mode(ReadaloudMode::Listen);
        state.listened(&heard(4000, 30), false);
        state.listened(&heard(4500, 40), false);
        assert_eq!((state.position.0.as_str(), state.progress, state.raw_progress()), ("/p", 4500, 3000));
        assert_eq!((state.last_opened, state.text_at()), (40, 10));
        assert!(state.progress_is_audio());
        assert_eq!(time_left_ms(60_000, state.progress), 33_000);
        // Read elsewhere before the listening, then after it.
        state.text_read(35);
        assert_eq!((state.last_opened, state.text_at()), (40, 35));
        state.text_read(50);
        assert_eq!((state.last_opened, state.text_at()), (50, 50));
        // Only ever listened to: the text was never read.
        let mut audiobook = BookState::default();
        audiobook.listened(&heard(4000, 30), true);
        assert_eq!((audiobook.progress, audiobook.last_opened, audiobook.text_at()), (4000, 30, 0));
        assert!(audiobook.has_place() && audiobook.continues() && audiobook.progress_is_audio());
    }
}
