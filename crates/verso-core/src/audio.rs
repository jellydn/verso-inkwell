//! What playing audiobooks needs beyond the library and the store
//! (`audio` feature). `handoff` carries a place between an ebook and its
//! audiobook, `smil` reads EPUB Media Overlays, and `mp4_index` keeps a
//! compact sample table for MP4/M4B/M4A playback. Reading audio files is
//! `library::audio`.

pub mod handoff;
pub mod mp4_index;
pub mod smil;
