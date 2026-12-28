//! Font discovery without opening a book.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use verso_mobile::{App, AppConfig, Subsystem, Waker};

struct Wakes(Sender<u32>);

impl Waker for Wakes {
    fn wake(&self, dirty: u32) {
        let _ = self.0.send(dirty);
    }
}

#[test]
fn available_fonts_loads_the_configured_fonts_before_any_book_opens() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    let config = AppConfig {
        default_crash_reports: false,
        build_id: "test".into(),
        files_dir: files.display().to_string(),
        cache_dir: dir.path().join("cache").display().to_string(),
    };
    let (tx, wakes) = channel();
    let app = App::new(config, Arc::new(Wakes(tx))).unwrap();
    // Android extracts the bundled CSS and fonts before opening the host; do
    // the same here for the two faces this test expects.
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fonts = files.join("verso/fonts");
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::copy(repo.join("assets/fonts/Literata-Regular.ttf"), fonts.join("Literata-Regular.ttf")).unwrap();
    std::fs::copy(
        repo.join("mobile/androidApp/src/main/assets/engine/fonts/Lora-Regular.ttf"),
        fonts.join("Lora-Regular.ttf"),
    )
    .unwrap();
    // A font the user dropped into the app's own fonts folder.
    let user_fonts = files.join("fonts");
    std::fs::create_dir_all(&user_fonts).unwrap();
    std::fs::copy(repo.join("assets/fonts/Inter-Regular.ttf"), user_fonts.join("Inter-Regular.ttf")).unwrap();
    std::fs::create_dir_all(files.join("verso/cre/hyph")).unwrap();

    // As Kotlin does: asks, then again only when the fonts are woken for. The
    // same thread draws the reader's pages.
    let mut listed = app.available_fonts(None).unwrap();
    while listed.is_empty() {
        let dirty = wakes.recv_timeout(Duration::from_secs(20)).expect("a wake once the fonts registered");
        assert_eq!(dirty, Subsystem::Fonts as u32 | Subsystem::Reader as u32);
        listed = app.available_fonts(None).unwrap();
    }
    let names: Vec<_> = listed.iter().map(|font| font.name.as_str()).collect();
    assert!(names.contains(&"Lora"), "{listed:?}");
    assert!(names.contains(&"Literata"), "{listed:?}");
    assert!(names.contains(&"Inter"), "user's own font: {listed:?}");
    let user = listed.iter().find(|font| font.name == "Inter").unwrap();
    assert_eq!(
        user.file.as_deref(),
        Some(user_fonts.join("Inter-Regular.ttf").to_string_lossy().as_ref()),
        "user font file: {listed:?}"
    );
    assert_eq!(user.index, 0);
    assert!(names.windows(2).all(|pair| pair[0] <= pair[1]), "sorted: {listed:?}");
    // A Chinese book keeps the user's own and bundled fonts too.
    let zh: Vec<_> = app.available_fonts(Some("zh".into())).unwrap().into_iter().map(|font| font.name).collect();
    assert!(zh.iter().any(|name| name == "Lora"), "{zh:?}");
    assert!(zh.iter().any(|name| name == "Literata"), "{zh:?}");
    assert!(zh.iter().any(|name| name == "Inter"), "{zh:?}");
}
