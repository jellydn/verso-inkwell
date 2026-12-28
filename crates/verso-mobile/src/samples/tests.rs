//! Tests for the Android sample Readaloud catalog, downloader, persistence,
//! cancellation, and bridge wiring.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use verso_core::library::intake;
use verso_core::net::Timeouts;
use verso_core::net::test_server::{Gate, Reply, Server};

use super::catalog::{
    MAX_MANIFEST_BYTES, MAX_SAMPLE_BYTES, MAX_SAMPLE_DURATION_SECONDS, MAX_SAMPLE_ID_BYTES, MAX_SAMPLES, MAX_URL_BYTES,
    SampleSource, parse_manifest,
};
use super::*;
use crate::app::NetworkLink;
use crate::bridge::{Subsystem, dirty};
use crate::library::LibraryEvent;
use crate::library::tests::{TestWaker, fixture, import_file, test_app, wait_event};

fn fixture_epub_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    fixture("reader.epub").read_to_end(&mut bytes).unwrap();
    bytes
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = intake::Hasher::new();
    hasher.update(bytes);
    hasher.finish()
}

fn manifest_json(samples: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "samples": samples,
    }))
    .unwrap()
}

fn valid_entry(url: &str, size_bytes: u64, sha256: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "speckled-band",
        "title": "The Adventure of the Speckled Band",
        "author": "Arthur Conan Doyle",
        "description": "Readaloud sample",
        "language": "en",
        "duration_seconds": 3600,
        "filename": "The Adventure of the Speckled Band.epub",
        "size_bytes": size_bytes,
        "sha256": sha256,
        "url": url,
    })
}

fn test_timeouts() -> Timeouts {
    Timeouts {
        connect: Duration::from_secs(2),
        total: Duration::from_secs(5),
        idle: Duration::from_secs(5),
        ..Timeouts::default()
    }
}

fn wait_snapshot(
    samples: &Samples,
    mut pred: impl FnMut(&SamplesSnapshot) -> bool,
) -> (SamplesSnapshot, Vec<SamplesEvent>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut all = Vec::new();
    loop {
        let drained = samples.drain().expect("drain");
        for ev in drained {
            all.push(ev);
        }
        let snap = samples.snapshot().expect("snapshot");
        if pred(&snap) {
            return (snap, all);
        }
        assert!(Instant::now() < deadline, "timed out waiting for snapshot; last={snap:?}, events={all:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Waits until the worker has read `samples.json` and the snapshot that brings is drained. The first drain always
/// gives a snapshot, often before that; from here on an idle worker has nothing left to tell.
fn wait_loaded(samples: &Samples) -> SamplesSnapshot {
    wait_snapshot(samples, |_| samples.runner.state.lock_unpoisoned().saved_loaded);
    samples.drain().expect("drain");
    samples.snapshot().expect("snapshot")
}

fn wait_events(samples: &Samples, mut pred: impl FnMut(&SamplesEvent) -> bool) -> Vec<SamplesEvent> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut all = Vec::new();
    loop {
        all.extend(samples.drain().expect("drain"));
        if all.iter().any(&mut pred) {
            return all;
        }
        assert!(Instant::now() < deadline, "timed out waiting for event; got={all:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_library_ready(library: &crate::library::Library) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        library.drain().unwrap();
        if library.worker().current_nowait().is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "library never became ready");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn part_files_in(dir: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    read.flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            intake::is_upload_part(&name).then_some(name)
        })
        .collect()
}

fn open_test_samples(
    app: &crate::app::App,
    waker: Arc<TestWaker>,
    server_url: &str,
) -> (Arc<crate::library::Library>, Arc<Samples>) {
    let library = app.library().unwrap();
    wait_library_ready(&library);
    let samples = Samples::open_with_timeouts(
        app.store.worker_clone(),
        library.worker().clone(),
        app.network().clone(),
        SampleSource::for_test(server_url),
        test_timeouts(),
        waker,
    )
    .unwrap();
    (library, samples)
}

#[test]
fn manifest_validation_enforces_origin_url_and_field_bounds() {
    let source = SampleSource::public();
    let hash = "a".repeat(64);
    let good_url = "https://updates.verso-reader.app/samples/speckled-band.epub";

    // Happy path
    let ok = parse_manifest(&manifest_json(serde_json::json!([valid_entry(good_url, 1024, &hash)])), &source).unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].info.id, "speckled-band");

    // Non-HTTPS, foreign host, userinfo, ports, path traversal, non-/samples/, control chars, > 1024 bytes
    let long_url = format!("https://updates.verso-reader.app/samples/{}.epub", "a".repeat(MAX_URL_BYTES));
    for bad_url in [
        "http://updates.verso-reader.app/samples/a.epub",
        "https://evil.example/samples/a.epub",
        "https://updates.verso-reader.app.evil.example/samples/a.epub",
        "https://user@updates.verso-reader.app/samples/a.epub",
        "https://user:pass@updates.verso-reader.app/samples/a.epub",
        "https://updates.verso-reader.app:443/samples/a.epub",
        "https://updates.verso-reader.app:8443/samples/a.epub",
        "https://updates.verso-reader.app/other/a.epub",
        "https://updates.verso-reader.app/samples/",
        "https://updates.verso-reader.app/samples/../secret.epub",
        "https://updates.verso-reader.app/samples/./a.epub",
        "https://updates.verso-reader.app/samples/%2e%2e/secret.epub",
        "https://updates.verso-reader.app/samples/a%2fb.epub",
        "https://updates.verso-reader.app/samples/a%c2%85b.epub",
        "https://updates.verso-reader.app/samples/a\nb.epub",
        "https://updates.verso-reader.app/samples/a.epub?foo=bar",
        "https://updates.verso-reader.app/samples/a.epub#frag",
        long_url.as_str(),
    ] {
        let body = manifest_json(serde_json::json!([valid_entry(bad_url, 1024, &hash)]));
        assert!(
            matches!(parse_manifest(&body, &source), Err(SampleError::CatalogInvalid { .. })),
            "expected rejection for URL: {bad_url}"
        );
    }

    // > 64 KiB manifest
    let oversized = vec![b' '; MAX_MANIFEST_BYTES as usize + 1];
    assert_eq!(parse_manifest(&oversized, &source), Err(SampleError::BadResponse));

    // > MAX_SAMPLES entries
    let too_many: Vec<_> = (0..=MAX_SAMPLES)
        .map(|i| {
            let mut e = valid_entry(good_url, 1024, &hash);
            e["id"] = serde_json::json!(format!("sample-{i}"));
            e
        })
        .collect();
    assert!(matches!(
        parse_manifest(&manifest_json(serde_json::Value::Array(too_many)), &source),
        Err(SampleError::CatalogInvalid { .. })
    ));

    // size_bytes == 0 or > 64 MiB
    for bad_size in [0, MAX_SAMPLE_BYTES + 1] {
        let body = manifest_json(serde_json::json!([valid_entry(good_url, bad_size, &hash)]));
        assert!(matches!(parse_manifest(&body, &source), Err(SampleError::CatalogInvalid { .. })));
    }

    // duration_seconds bounded to MAX_SAMPLE_DURATION_SECONDS
    let mut max_dur = valid_entry(good_url, 1024, &hash);
    max_dur["duration_seconds"] = serde_json::json!(MAX_SAMPLE_DURATION_SECONDS);
    assert!(parse_manifest(&manifest_json(serde_json::json!([max_dur])), &source).is_ok());
    for bad_dur in [MAX_SAMPLE_DURATION_SECONDS + 1, u64::MAX] {
        let mut entry = valid_entry(good_url, 1024, &hash);
        entry["duration_seconds"] = serde_json::json!(bad_dur);
        let body = manifest_json(serde_json::json!([entry]));
        assert!(
            matches!(parse_manifest(&body, &source), Err(SampleError::CatalogInvalid { .. })),
            "expected rejection for duration_seconds: {bad_dur}"
        );
    }

    // Bad filenames (non-epub, hidden, traversal)
    for bad_name in ["", ".hidden.epub", "../escape.epub", "book.pdf", "audio.mp3", "a/b.epub"] {
        let mut entry = valid_entry(good_url, 1024, &hash);
        entry["filename"] = serde_json::json!(bad_name);
        let body = manifest_json(serde_json::json!([entry]));
        assert!(
            matches!(parse_manifest(&body, &source), Err(SampleError::CatalogInvalid { .. })),
            "expected rejection for filename: {bad_name}"
        );
    }

    // Uppercase .EPUB extension is allowed (ASCII case-insensitive)
    let mut upper_ext = valid_entry(good_url, 1024, &hash);
    upper_ext["filename"] = serde_json::json!("Sample.EPUB");
    assert!(parse_manifest(&manifest_json(serde_json::json!([upper_ext])), &source).is_ok());

    // Malformed SHA-256
    for bad_sha in ["", &"a".repeat(63), &"a".repeat(65), &"A".repeat(64), &"g".repeat(64)] {
        let body = manifest_json(serde_json::json!([valid_entry(good_url, 1024, bad_sha)]));
        assert!(
            matches!(parse_manifest(&body, &source), Err(SampleError::CatalogInvalid { .. })),
            "expected rejection for sha256: {bad_sha}"
        );
    }

    // Invalid IDs
    let long_id = "a".repeat(MAX_SAMPLE_ID_BYTES + 1);
    for bad_id in ["", "-bad", "BadCase", "a/b", "a b", long_id.as_str()] {
        let mut entry = valid_entry(good_url, 1024, &hash);
        entry["id"] = serde_json::json!(bad_id);
        let body = manifest_json(serde_json::json!([entry]));
        assert!(
            matches!(parse_manifest(&body, &source), Err(SampleError::CatalogInvalid { .. })),
            "expected rejection for id: {bad_id}"
        );
    }
}

#[test]
fn rejects_redirects_on_manifest_and_download() {
    let epub = fixture_epub_bytes();
    let hash = sha256_hex(&epub);

    // 1. Redirect on manifest
    let server_manifest_redir =
        Server::start(vec![("/samples/catalog.json", Reply::Redirect("/samples/other.json".into()))]);
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Connected).unwrap();
    let (_lib, samples) = open_test_samples(&app, waker.clone(), &server_manifest_redir.url(""));
    samples.refresh().unwrap();
    let (snap, _) = wait_snapshot(&samples, |s| !s.fetching && s.catalog_error.is_some());
    assert_eq!(snap.catalog_error, Some(SampleError::HttpStatus { status: 302 }));
    assert_eq!(server_manifest_redir.paths(), ["/samples/catalog.json"]);

    // 2. Redirect on sample EPUB download
    let epub_len = epub.len() as u64;
    let server_dl_redir = Server::answering(move |req| {
        if req.path == "/samples/catalog.json" {
            let url = format!("http://{}/samples/book.epub", req.header("host").unwrap());
            Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
        } else {
            Reply::Redirect("/samples/redirected.epub".into())
        }
    });
    let waker2 = TestWaker::new();
    let (_dir2, app2) = test_app(waker2.clone());
    app2.set_network_link(NetworkLink::Connected).unwrap();
    let (_lib2, samples2) = open_test_samples(&app2, waker2, &server_dl_redir.url(""));
    samples2.refresh().unwrap();
    wait_snapshot(&samples2, |s| !s.fetching && s.samples.len() == 1);
    samples2.download("speckled-band".into()).unwrap();
    let (snap2, _) = wait_snapshot(&samples2, |s| s.working.is_none() && s.failed.is_some());
    assert_eq!(
        snap2.failed,
        Some(SampleFailure { sample_id: "speckled-band".into(), error: SampleError::HttpStatus { status: 302 } })
    );
    assert!(part_files_in(app2.paths.imports.as_ref().unwrap()).is_empty());
}

#[test]
fn happy_path_download_verifies_sha256_imports_once_and_delete_resets() {
    let epub = fixture_epub_bytes();
    let hash = sha256_hex(&epub);
    let epub_len = epub.len() as u64;
    let gate = Gate::new();
    let gate_for_server = gate.clone();
    let epub_for_server = epub.clone();
    let server = Server::answering(move |req| match req.path.as_str() {
        "/samples/catalog.json" => {
            let url = format!("http://{}/samples/speckled-band.epub", req.header("host").unwrap());
            Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
        }
        "/samples/speckled-band.epub" => Reply::Gated(epub_for_server.clone(), 1024, gate_for_server.clone()),
        _ => Reply::Status(404),
    });

    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Connected).unwrap();
    let (library, samples) = open_test_samples(&app, waker.clone(), &server.url(""));

    // Invalid ID rejected at UniFFI boundary
    assert!(matches!(samples.download("a".repeat(MAX_SAMPLE_ID_BYTES + 1)), Err(MobileError::InvalidInput { .. })));
    assert!(matches!(samples.cancel("Bad/Id".into()), Err(MobileError::InvalidInput { .. })));

    samples.refresh().unwrap();
    wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);

    samples.download("speckled-band".into()).unwrap();
    // Deterministically observe paced Downloading progress mid-stream.
    let (mid_snap, _) = wait_snapshot(&samples, |s| {
        matches!(s.working, Some(SampleWorking { step: SampleStep::Downloading { done: 1024, .. }, .. }))
    });
    assert_eq!(
        mid_snap.working,
        Some(SampleWorking {
            id: "speckled-band".into(),
            step: SampleStep::Downloading { done: 1024, total: epub_len }
        })
    );
    gate.open();

    let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.installed.len() == 1);
    assert!(snap.failed.is_none());
    let installed = &snap.installed[0];
    assert_eq!(installed.sample_id, "speckled-band");
    assert!(!installed.book_id.is_empty());

    // Imported exactly once in library
    let index = library.worker().current();
    assert_eq!(index.books.iter().filter(|b| b.available).count(), 1);
    assert!(part_files_in(app.paths.imports.as_ref().unwrap()).is_empty());

    // verso/samples.json persisted with version 1
    let saved_raw = std::fs::read_to_string(app.paths.data.join("samples.json")).unwrap();
    let saved_json: serde_json::Value = serde_json::from_str(&saved_raw).unwrap();
    assert_eq!(saved_json["version"], 1);
    assert_eq!(saved_json["installed"]["speckled-band"]["book_id"], installed.book_id);

    // Deleting the imported book resets the sample to downloadable
    let book_id = installed.book_id.clone();
    while library.snapshot().unwrap().is_none_or(|s| !s.books.iter().any(|b| b.id == book_id)) {
        library.drain().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let del_req = library.delete(vec![book_id]).unwrap();
    wait_event(&library, |ev| matches!(ev, LibraryEvent::Deleted { request_id, .. } if *request_id == del_req));
    let (snap_after_del, _) = wait_snapshot(&samples, |s| s.installed.is_empty());
    assert!(snap_after_del.installed.is_empty());
}

#[test]
fn integrity_oversize_and_space_full_abort_and_delete_part_file() {
    let epub = fixture_epub_bytes();
    let good_hash = sha256_hex(&epub);
    let wrong_hash = "0".repeat(64);
    let epub_len = epub.len() as u64;

    // 1. SHA-256 mismatch
    {
        let body = epub.clone();
        let server = Server::answering(move |req| match req.path.as_str() {
            "/samples/catalog.json" => {
                let url = format!("http://{}/samples/a.epub", req.header("host").unwrap());
                Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &wrong_hash)])))
            }
            "/samples/a.epub" => Reply::Ok(body.clone()),
            _ => Reply::Status(404),
        });
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        app.set_network_link(NetworkLink::Connected).unwrap();
        let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.refresh().unwrap();
        wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
        samples.download("speckled-band".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.failed.is_some());
        assert_eq!(snap.failed.as_ref().unwrap().error, SampleError::IntegrityMismatch);
        assert!(part_files_in(app.paths.imports.as_ref().unwrap()).is_empty());

        app.set_network_link(NetworkLink::Off).unwrap();
        samples.refresh().unwrap();
        let (offline, _) = wait_snapshot(&samples, |s| !s.fetching);
        assert_eq!(offline.catalog_error, Some(SampleError::Offline));
        assert_eq!(offline.failed, snap.failed);

        app.set_network_link(NetworkLink::Connected).unwrap();
        samples.refresh().unwrap();
        let (fresh, _) = wait_snapshot(&samples, |s| !s.fetching);
        assert_eq!(fresh.samples, snap.samples);
        assert!(fresh.catalog_error.is_none() && fresh.failed.is_none() && fresh.working.is_none());
    }

    // 2. Byte-length mismatch (truncated stream)
    {
        let truncated = epub[..epub.len() / 2].to_vec();
        let hash = good_hash.clone();
        let server = Server::answering(move |req| match req.path.as_str() {
            "/samples/catalog.json" => {
                let url = format!("http://{}/samples/a.epub", req.header("host").unwrap());
                Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
            }
            "/samples/a.epub" => Reply::Ok(truncated.clone()),
            _ => Reply::Status(404),
        });
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        app.set_network_link(NetworkLink::Connected).unwrap();
        let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.refresh().unwrap();
        wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
        samples.download("speckled-band".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.failed.is_some());
        assert_eq!(snap.failed.unwrap().error, SampleError::IntegrityMismatch);
        assert!(part_files_in(app.paths.imports.as_ref().unwrap()).is_empty());
    }

    // 3. Mid-stream oversize (chunked stream longer than declared size_bytes)
    {
        let mut oversized = epub.clone();
        oversized.extend_from_slice(&[0u8; 4096]);
        let hash = good_hash.clone();
        let server = Server::answering(move |req| match req.path.as_str() {
            "/samples/catalog.json" => {
                let url = format!("http://{}/samples/a.epub", req.header("host").unwrap());
                Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
            }
            "/samples/a.epub" => Reply::Chunked(oversized.clone()),
            _ => Reply::Status(404),
        });
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        app.set_network_link(NetworkLink::Connected).unwrap();
        let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.refresh().unwrap();
        wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
        samples.download("speckled-band".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.failed.is_some());
        assert_eq!(snap.failed.unwrap().error, SampleError::TooLarge);
        assert!(part_files_in(app.paths.imports.as_ref().unwrap()).is_empty());
    }

    // 4. SpaceFull
    {
        let body = epub.clone();
        let hash = good_hash.clone();
        let server = Server::answering(move |req| match req.path.as_str() {
            "/samples/catalog.json" => {
                let url = format!("http://{}/samples/a.epub", req.header("host").unwrap());
                Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
            }
            "/samples/a.epub" => Reply::Ok(body.clone()),
            _ => Reply::Status(404),
        });
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        app.store.with_space_free(Arc::new(|_| Ok(0)));
        app.set_network_link(NetworkLink::Connected).unwrap();
        let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.refresh().unwrap();
        wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
        samples.download("speckled-band".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.failed.is_some());
        assert_eq!(snap.failed.as_ref().unwrap().error, SampleError::SpaceFull);
        assert!(part_files_in(app.paths.imports.as_ref().unwrap()).is_empty());
        samples.refresh().unwrap();
        let (fresh, _) = wait_snapshot(&samples, |s| !s.fetching);
        assert_eq!(fresh.failed, snap.failed);
    }
}

#[test]
fn cancel_deletes_part_file_and_allows_immediate_retry_and_ignores_duplicate() {
    let epub = fixture_epub_bytes();
    let hash = sha256_hex(&epub);
    let epub_len = epub.len() as u64;
    let gate = Gate::new();
    let downloads_started = Arc::new(AtomicUsize::new(0));
    let (gate_s, count_s, epub_s) = (gate.clone(), downloads_started.clone(), epub.clone());

    let server = Server::answering(move |req| match req.path.as_str() {
        "/samples/catalog.json" => {
            let url = format!("http://{}/samples/book.epub", req.header("host").unwrap());
            Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
        }
        "/samples/book.epub" => {
            let attempt = count_s.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                // First attempt stalls mid-stream behind `gate`
                Reply::Gated(epub_s.clone(), 1024, gate_s.clone())
            } else {
                // Immediate retry succeeds right away
                Reply::Ok(epub_s.clone())
            }
        }
        _ => Reply::Status(404),
    });

    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Connected).unwrap();
    let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
    samples.refresh().unwrap();
    wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);

    // Start download and wait until mid-stream Downloading progress is reported
    samples.download("speckled-band".into()).unwrap();
    wait_snapshot(&samples, |s| matches!(s.working, Some(SampleWorking { step: SampleStep::Downloading { .. }, .. })));

    // Duplicate download(id) while active is ignored
    samples.download("speckled-band".into()).unwrap();
    assert_eq!(downloads_started.load(Ordering::SeqCst), 1);

    // Cancel while still blocked on `gate`: reservation is released immediately
    // while the abandoned thread retains its own part file until exit, so an
    // immediate retry safely gets a separate part file without truncation.
    let imports_dir = app.paths.imports.as_ref().unwrap();
    samples.cancel("speckled-band".into()).unwrap();
    let (cancelled_snap, _) = wait_snapshot(&samples, |s| s.working.is_none());
    assert_eq!(cancelled_snap.failed.unwrap().error, SampleError::Cancelled);
    assert_eq!(part_files_in(imports_dir).len(), 1);

    // Immediate retry succeeds while first socket is still gated (using a second part file)
    samples.download("speckled-band".into()).unwrap();
    let (done_snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.installed.len() == 1);
    assert!(done_snap.failed.is_none());
    assert_eq!(downloads_started.load(Ordering::SeqCst), 2);

    // Unblock abandoned thread and verify all `.part` files are deleted once it exits
    gate.open();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !part_files_in(imports_dir).is_empty() {
        assert!(Instant::now() < deadline, "abandoned part file was not cleaned up");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn existing_matching_book_deduplicates_without_downloading_again() {
    let epub = fixture_epub_bytes();
    let hash = sha256_hex(&epub);
    let epub_len = epub.len() as u64;
    let download_hits = Arc::new(AtomicUsize::new(0));
    let hits_s = download_hits.clone();
    let epub_s = epub.clone();

    let server = Server::answering(move |req| match req.path.as_str() {
        "/samples/catalog.json" => {
            let url = format!("http://{}/samples/book.epub", req.header("host").unwrap());
            Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
        }
        "/samples/book.epub" => {
            hits_s.fetch_add(1, Ordering::SeqCst);
            Reply::Ok(epub_s.clone())
        }
        _ => Reply::Status(404),
    });

    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Connected).unwrap();
    let (library, samples) = open_test_samples(&app, waker, &server.url(""));

    // Pre-import the same EPUB into the library
    let (_, imported_events) = import_file(&library, fixture("reader.epub"), "reader.epub", None);
    let existing_id = imported_events
        .iter()
        .find_map(|ev| match ev {
            LibraryEvent::Imported { book, .. } => Some(book.id.clone()),
            _ => None,
        })
        .unwrap();

    samples.refresh().unwrap();
    let (refreshed, _) = wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
    // Pre-existing fingerprinted book matches immediately in reconcile_installed.
    assert_eq!(
        refreshed.installed,
        vec![InstalledSample { sample_id: "speckled-band".into(), book_id: existing_id.clone() }]
    );

    samples.download("speckled-band".into()).unwrap();
    let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.installed.len() == 1);
    assert_eq!(snap.installed[0].book_id, existing_id);
    assert_eq!(download_hits.load(Ordering::SeqCst), 0, "pre-check should skip downloading");
    assert_eq!(library.worker().current().books.iter().filter(|b| b.available).count(), 1);
}

#[test]
fn corrupt_samples_json_falls_back_cleanly() {
    let server = Server::start(vec![]);
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    std::fs::write(app.paths.data.join("samples.json"), b"{not valid json").unwrap();

    let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
    let snap = wait_loaded(&samples);
    assert!(snap.installed.is_empty());
    assert!(snap.catalog_error.is_none());
}

#[test]
fn offline_fetch_reports_offline_and_bridge_dirty_masks_include_samples() {
    assert_ne!(dirty::NETWORK & (Subsystem::Samples as u32), 0);
    assert_ne!(dirty::BOOKS_CHANGED & (Subsystem::Samples as u32), 0);

    let server = Server::start(vec![]);
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Off).unwrap();

    let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
    samples.refresh().unwrap();
    let (snap, _) = wait_snapshot(&samples, |s| !s.fetching && s.catalog_error.is_some());
    assert!(snap.offline);
    assert_eq!(snap.catalog_error, Some(SampleError::Offline));
    assert!(server.paths().is_empty());
}

#[test]
fn worker_death_emits_worker_gone_and_closes_object() {
    let server = Server::start(vec![]);
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));

    samples.kill_for_test();
    let events = wait_events(&samples, |ev| matches!(ev, SamplesEvent::WorkerGone));
    assert!(events.contains(&SamplesEvent::WorkerGone));
    assert!(samples.is_closed());
    assert!(matches!(samples.snapshot(), Err(MobileError::Closed)));
}

#[test]
fn app_samples_is_lazy_and_reuses_live_instance() {
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    let s1 = app.samples().unwrap();
    let s2 = app.samples().unwrap();
    assert!(Arc::ptr_eq(&s1, &s2));
}

#[test]
fn invalid_book_frozen_store_and_not_found_fail_cleanly() {
    let epub = fixture_epub_bytes();
    let epub_hash = sha256_hex(&epub);
    let epub_len = epub.len() as u64;

    // 1. InvalidBook (non-EPUB / corrupt bytes with matching SHA-256)
    {
        let garbage = b"not a zip or epub at all, just plain text bytes".to_vec();
        let garbage_hash = sha256_hex(&garbage);
        let garbage_len = garbage.len() as u64;
        let body = garbage.clone();
        let server = Server::answering(move |req| match req.path.as_str() {
            "/samples/catalog.json" => {
                let url = format!("http://{}/samples/bad.epub", req.header("host").unwrap());
                Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, garbage_len, &garbage_hash)])))
            }
            "/samples/bad.epub" => Reply::Ok(body.clone()),
            _ => Reply::Status(404),
        });
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        app.set_network_link(NetworkLink::Connected).unwrap();
        let (library, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.refresh().unwrap();
        wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
        samples.download("speckled-band".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.failed.is_some());
        assert!(matches!(snap.failed.unwrap().error, SampleError::InvalidBook { .. }));
        assert!(part_files_in(app.paths.imports.as_ref().unwrap()).is_empty());
        assert_eq!(library.worker().current().books.len(), 0);
    }

    // 2. Frozen store aborts without writing book or samples.json
    {
        let body = epub.clone();
        let hash = epub_hash.clone();
        let server = Server::answering(move |req| match req.path.as_str() {
            "/samples/catalog.json" => {
                let url = format!("http://{}/samples/book.epub", req.header("host").unwrap());
                Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
            }
            "/samples/book.epub" => Reply::Ok(body.clone()),
            _ => Reply::Status(404),
        });
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        app.set_network_link(NetworkLink::Connected).unwrap();
        let (library, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.refresh().unwrap();
        wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 1);
        app.store.freeze();
        samples.download("speckled-band".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.working.is_none() && s.failed.is_some());
        assert_eq!(snap.failed.unwrap().error, SampleError::Frozen);
        assert!(!app.paths.data.join("samples.json").exists());
        assert_eq!(library.worker().current().books.len(), 0);
    }

    // 3. NotFound for unknown sample ID
    {
        let server = Server::start(vec![]);
        let waker = TestWaker::new();
        let (_dir, app) = test_app(waker.clone());
        let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));
        samples.download("unknown-id".into()).unwrap();
        let (snap, _) = wait_snapshot(&samples, |s| s.failed.is_some());
        assert_eq!(snap.failed, Some(SampleFailure { sample_id: "unknown-id".into(), error: SampleError::NotFound }));
    }
}

#[test]
fn valid_samples_json_reloads_across_fresh_instance_reconciled_with_library() {
    let epub = fixture_epub_bytes();
    let hash = sha256_hex(&epub);
    let epub_len = epub.len() as u64;
    let epub_s = epub.clone();
    let server = Server::answering(move |req| match req.path.as_str() {
        "/samples/catalog.json" => {
            let url = format!("http://{}/samples/book.epub", req.header("host").unwrap());
            Reply::Ok(manifest_json(serde_json::json!([valid_entry(&url, epub_len, &hash)])))
        }
        "/samples/book.epub" => Reply::Ok(epub_s.clone()),
        _ => Reply::Status(404),
    });

    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Connected).unwrap();
    let (library, samples1) = open_test_samples(&app, waker.clone(), &server.url(""));
    samples1.refresh().unwrap();
    wait_snapshot(&samples1, |s| !s.fetching && s.samples.len() == 1);
    samples1.download("speckled-band".into()).unwrap();
    let (done, _) = wait_snapshot(&samples1, |s| s.working.is_none() && s.installed.len() == 1);
    let book_id = done.installed[0].book_id.clone();
    drop(samples1);

    // Open a fresh Samples instance without refreshing the catalog: it loads
    // verso/samples.json and reconciles against the live library index.
    let samples2 = Samples::open_with_timeouts(
        app.store.worker_clone(),
        library.worker().clone(),
        app.network().clone(),
        SampleSource::for_test(&server.url("")),
        test_timeouts(),
        waker,
    )
    .unwrap();
    let (reloaded, _) = wait_snapshot(&samples2, |s| s.installed.len() == 1);
    assert_eq!(reloaded.installed, vec![InstalledSample { sample_id: "speckled-band".into(), book_id }]);
}

#[test]
fn cancel_queued_download_and_cancel_when_idle() {
    let epub = fixture_epub_bytes();
    let hash = sha256_hex(&epub);
    let epub_len = epub.len() as u64;
    let gate = Gate::new();
    let (gate_s, epub_s) = (gate.clone(), epub.clone());
    let server = Server::answering(move |req| match req.path.as_str() {
        "/samples/catalog.json" => {
            let host = req.header("host").unwrap();
            let mut first = valid_entry(&format!("http://{host}/samples/first.epub"), epub_len, &hash);
            first["id"] = serde_json::json!("first-sample");
            let mut second = valid_entry(&format!("http://{host}/samples/second.epub"), epub_len, &hash);
            second["id"] = serde_json::json!("second-sample");
            Reply::Ok(manifest_json(serde_json::json!([first, second])))
        }
        "/samples/first.epub" => Reply::Gated(epub_s.clone(), 1024, gate_s.clone()),
        "/samples/second.epub" => Reply::Ok(epub_s.clone()),
        _ => Reply::Status(404),
    });

    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Connected).unwrap();
    let (_lib, samples) = open_test_samples(&app, waker, &server.url(""));

    // Cancel when idle is a no-op (no failure emitted)
    let before_idle = wait_loaded(&samples);
    samples.cancel("speckled-band".into()).unwrap();
    assert!(samples.drain().unwrap().is_empty());
    assert!(samples.snapshot().unwrap().failed.is_none());
    assert_eq!(samples.snapshot().unwrap().revision, before_idle.revision);

    // Refresh, start first (gated), queue second, then cancel the queued second
    samples.refresh().unwrap();
    wait_snapshot(&samples, |s| !s.fetching && s.samples.len() == 2);
    samples.download("first-sample".into()).unwrap();
    wait_snapshot(
        &samples,
        |s| matches!(s.working, Some(SampleWorking { ref id, step: SampleStep::Downloading { .. } }) if id == "first-sample"),
    );
    samples.download("second-sample".into()).unwrap();
    samples.cancel("second-sample".into()).unwrap();

    let (snap, _) = wait_snapshot(&samples, |s| {
        s.failed.as_ref().is_some_and(|f| f.sample_id == "second-sample" && f.error == SampleError::Cancelled)
    });
    assert_eq!(snap.working.as_ref().map(|w| w.id.as_str()), Some("first-sample"));

    // Unblock first and let it finish; second must never have been requested
    gate.open();
    wait_snapshot(&samples, |s| s.working.is_none() && s.installed.iter().any(|i| i.sample_id == "first-sample"));
    assert!(!server.paths().iter().any(|p| p == "/samples/second.epub"));
}

#[test]
fn connectivity_transition_wakes_samples_and_clears_offline() {
    let server = Server::start(vec![]);
    let waker = TestWaker::new();
    let (_dir, app) = test_app(waker.clone());
    app.set_network_link(NetworkLink::Off).unwrap();

    let (_lib, samples) = open_test_samples(&app, waker.clone(), &server.url(""));
    let (offline_snap, _) = wait_snapshot(&samples, |s| s.offline);
    assert!(offline_snap.offline);
    waker.take();

    // Transition Off -> Connected wakes via dirty::NETWORK and clears snapshot.offline
    app.set_network_link(NetworkLink::Connected).unwrap();
    let wakes = waker.take();
    assert!(
        wakes.iter().any(|bits| (*bits & (Subsystem::Samples as u32)) != 0),
        "expected dirty::NETWORK wake covering Subsystem::Samples; got {wakes:?}"
    );
    let events = samples.drain().unwrap();
    assert!(
        events.iter().any(|ev| matches!(ev, SamplesEvent::Snapshot { snapshot } if !snapshot.offline)),
        "expected snapshot with offline=false; got {events:?}"
    );
}
