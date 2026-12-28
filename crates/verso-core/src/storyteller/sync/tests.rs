//! Tests for Storyteller v2 bidirectional position sync: Readium ↔ crengine
//! locator conversion, last-update-wins conflict resolution, offline pending
//! queue with backoff and reconnect, and 401 pausing auto-sync.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::device::Waker;
use crate::document::{CreEngine, Document, Layout, typography::Typography};
use crate::net::test_server::{Reply, Server};
use crate::network::{Hold, Link, Network};
use crate::page_layout::PageLayout;
use crate::storyteller::Edition;

const UUID: &str = "0b9f2a51-6c1e-4b7e-9d0a-3f1c2e4d5a6b";
const SERVER_ID: &str = "server-7";

fn source() -> StorytellerSource {
    StorytellerSource { server_id: SERVER_ID.into(), book_uuid: UUID.into(), edition: Edition::Readaloud }
}

fn pos(href: &str, id: Option<&str>, total_progression: Option<f64>, timestamp: u64) -> StorytellerPosition {
    StorytellerPosition {
        locator: ReadiumLocator {
            href: href.into(),
            media_type: "application/xhtml+xml".into(),
            title: None,
            locations: Some(ReadiumLocations {
                fragments: id.map(|s| vec![s.into()]),
                css_selector: id.map(|s| format!("#{s}")),
                total_progression,
                progression: None,
                position: None,
            }),
        },
        timestamp,
    }
}

struct ToggleNetwork {
    online: AtomicBool,
}

impl ToggleNetwork {
    fn new(online: bool) -> Arc<Self> {
        Arc::new(Self { online: AtomicBool::new(online) })
    }
    fn set(&self, online: bool) {
        self.online.store(online, Ordering::SeqCst);
    }
}

impl Network for ToggleNetwork {
    fn link(&self) -> anyhow::Result<Link> {
        Ok(if self.online.load(Ordering::SeqCst) { Link::Connected } else { Link::Off })
    }
    fn auto_hold(&self, _: &'static str) -> Option<Hold> {
        None
    }
}

#[test]
fn css_selector_and_locator_helpers() {
    assert_eq!(extract_css_id("#s1").as_deref(), Some("s1"));
    assert_eq!(extract_css_id("p#s1").as_deref(), Some("s1"));
    assert_eq!(extract_css_id("body > section#ch1 > p#para-42.active").as_deref(), Some("para-42"));
    assert_eq!(extract_css_id(r##"p#para1 > a[href="#note"]"##).as_deref(), Some("para1"));
    assert_eq!(extract_css_id(r"#sec\.1").as_deref(), Some("sec.1"));
    assert_eq!(extract_css_id(r"p#p\:2.lead").as_deref(), Some("p:2"));
    assert_eq!(extract_css_id(r"#\31 23").as_deref(), Some("123"));
    assert_eq!(extract_css_id("a[href='#top']"), None);
    assert_eq!(extract_css_id("body > p:nth-child(2)"), None);
    assert_eq!(extract_css_id("#"), None);

    // Media fragments (t=..., char=...) are not element IDs.
    let audio = ReadiumLocator {
        href: "audio/track1.mp3".into(),
        media_type: "audio/mpeg".into(),
        title: None,
        locations: Some(ReadiumLocations {
            fragments: Some(vec!["t=12.5".into()]),
            total_progression: Some(0.25),
            ..Default::default()
        }),
    };
    assert_eq!(audio.element_id(), None);
    assert_eq!(audio.total_progression(), Some(0.25));

    // SpineMap matches exact, leading slash, percent-encoded, and OPF-relative suffix.
    let spine = SpineMap::new(vec!["OEBPS/Text/ch1.xhtml".into(), "OEBPS/Text/ch%202.xhtml".into()]);
    assert_eq!(spine.spine_for_href("OEBPS/Text/ch1.xhtml"), Some(0));
    assert_eq!(spine.spine_for_href("/OEBPS/Text/ch1.xhtml#s1"), Some(0));
    assert_eq!(spine.spine_for_href("Text/ch1.xhtml"), Some(0));
    assert_eq!(spine.spine_for_href("ch1.xhtml"), Some(0));
    assert_eq!(spine.spine_for_href("OEBPS/Text/ch%202.xhtml"), Some(1));
    assert_eq!(spine.spine_for_href("OEBPS/Text/ch 2.xhtml"), Some(1));
    assert_eq!(spine.spine_for_href("missing.xhtml"), None);

    // Untrusted payload bounds and NaN sanitization.
    let mut bad = ReadiumLocator {
        href: "a".repeat(MAX_HREF_BYTES + 1),
        media_type: "application/xhtml+xml".into(),
        ..Default::default()
    };
    assert!(!bad.sanitize());
    let mut nan = ReadiumLocator {
        href: "ch1.xhtml".into(),
        media_type: "application/xhtml+xml".into(),
        locations: Some(ReadiumLocations { total_progression: Some(f64::NAN), ..Default::default() }),
        ..Default::default()
    };
    assert!(nan.sanitize());
    assert_eq!(nan.total_progression(), None);
}

/// Called from `document::tests::opens_draws_and_relays_out_a_book` so only one
/// `CreEngine` instance runs in the test binary.
pub(crate) fn crengine_locator_round_trips(engine: &CreEngine, layout: &Layout) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spoken.epub");
    let _timeline = crate::audio::smil::tests::fixture(&path);
    let spine = SpineMap::from_epub(&path).unwrap();
    assert!(spine.href_for_spine(0).is_some());
    assert!(spine.href_for_spine(1).is_some());

    let pages = PageLayout::default();
    let mut doc = engine.open(&path, layout, Some((&Typography::default(), &pages))).unwrap();

    // 1. Round-trip by href + element ID (cssSelector + fragments).
    let target = doc.resolve_id(1, "s1").unwrap();
    let locator = to_readium_locator(&mut doc, &spine, &target.range.start, 0.55, Some("Chapter 2".into()));
    assert_eq!(locator.href, spine.href_for_spine(1).unwrap());
    assert_eq!(locator.element_id().as_deref(), Some("s1"));
    assert_eq!(locator.locations.as_ref().and_then(|l| l.css_selector.as_deref()), Some("#s1"));
    assert_eq!(locator.total_progression(), Some(0.55));

    let resolved = resolve_readium_locator(&mut doc, &spine, &locator).unwrap();
    assert_eq!(resolved, ResolvedLocator::Element { position: target.range.start, page: target.first_page });

    // 2. Fallback to totalProgression when element ID is missing from DOM.
    let missing_id = pos(spine.href_for_spine(1).unwrap(), Some("does-not-exist"), Some(0.75), 1000);
    let fallback = resolve_readium_locator(&mut doc, &spine, &missing_id.locator).unwrap();
    let (expected_page, expected_progress) = page_by_progress(0.75, doc.page_count());
    assert_eq!(fallback, ResolvedLocator::TotalProgression { page: expected_page, progress: expected_progress });

    // 3. Fallback to totalProgression when href is unknown.
    let unknown_href = pos("unknown/chapter.xhtml", Some("s1"), Some(0.5), 1000);
    let fallback2 = resolve_readium_locator(&mut doc, &spine, &unknown_href.locator).unwrap();
    let (expected_page, expected_progress) = page_by_progress(0.5, doc.page_count());
    assert_eq!(fallback2, ResolvedLocator::TotalProgression { page: expected_page, progress: expected_progress });

    // 4. Href-only fallback (no element ID, no totalProgression) resolves to start of spine item.
    let href_only = ReadiumLocator {
        href: spine.href_for_spine(1).unwrap().into(),
        media_type: "application/xhtml+xml".into(),
        title: None,
        locations: None,
    };
    let chapter_start = doc.resolve_id(1, "").unwrap();
    assert_eq!(
        resolve_readium_locator(&mut doc, &spine, &href_only),
        Some(ResolvedLocator::Element { position: chapter_start.range.start, page: chapter_start.first_page })
    );
}

#[test]
fn last_update_wins_conflict_resolution_and_http_protocol() {
    assert_eq!(resolve_conflict(2000, 1000), Resolution::PushLocal);
    assert_eq!(resolve_conflict(1000, 2000), Resolution::TakeRemote);
    assert_eq!(resolve_conflict(1500, 1500), Resolution::Equal);

    // Mock server holding a single position with Storyteller v2 semantics:
    // GET -> 404 when empty, 200 JSON when present;
    // POST -> 204 when saved (newer or empty), 409 when server's timestamp is later or equal-differing.
    let stored: Arc<Mutex<Option<StorytellerPosition>>> = Arc::new(Mutex::new(None));
    let stored_srv = stored.clone();
    let server = Server::answering(move |r| match (r.method.as_str(), r.path.as_str()) {
        ("GET", p) if p == format!("/api/v2/books/{UUID}/positions") => match stored_srv.lock_unpoisoned().as_ref() {
            Some(pos) => Reply::Ok(serde_json::to_vec(pos).unwrap()),
            None => Reply::Status(404),
        },
        ("POST", p) if p == format!("/api/v2/books/{UUID}/positions") => {
            let incoming: StorytellerPosition = serde_json::from_str(&r.body).unwrap();
            let mut slot = stored_srv.lock_unpoisoned();
            if let Some(existing) = slot.as_ref()
                && (existing.timestamp > incoming.timestamp
                    || (existing.timestamp == incoming.timestamp && existing.locator != incoming.locator))
            {
                return Reply::Status(409);
            }
            *slot = Some(incoming);
            Reply::Status(204)
        }
        _ => Reply::Status(404),
    });

    let login = Login { address: server.base.clone(), token: "tok".into() };
    let client = Client::new(&login);
    // 404 -> None
    assert_eq!(client.get_position(UUID), Ok(None));

    // POST -> 204 Saved
    let p1 = pos("ch1.xhtml", Some("s1"), Some(0.1), 1000);
    assert_eq!(client.post_position(UUID, &p1), Ok(PushOutcome::Saved));
    assert_eq!(client.get_position(UUID), Ok(Some(p1.clone())));

    // Older POST -> 409 Conflict
    let older = pos("ch1.xhtml", Some("s0"), Some(0.05), 900);
    assert_eq!(client.post_position(UUID, &older), Ok(PushOutcome::Conflict));

    // End-to-end worker test: server has newer position (3000), worker pushes older (2000) -> 409 -> GET -> Offer!
    *stored.lock_unpoisoned() = Some(pos("ch2.xhtml", Some("s9"), Some(0.6), 3000));
    let dir = tempfile::tempdir().unwrap();
    let net = ToggleNetwork::new(true);
    let creds = SyncCredentials { login, server_id: SERVER_ID.into(), enabled: true };
    let service = SyncService::with_hooks(
        SyncState::path(dir.path()),
        net,
        Waker::new(|| {}),
        Box::new(move || Some(creds.clone())),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );

    // Push older -> 409 -> worker fetches 3000 and emits Offer.
    service.send(SyncJob::Push {
        book_id: "book-1".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s2"), Some(0.2), 2000),
    });
    service.drain();
    let events = service.take_events();
    assert_eq!(
        events,
        vec![SyncEvent::Offer {
            book_id: "book-1".into(),
            book_uuid: UUID.into(),
            generation: None,
            position: Box::new(pos("ch2.xhtml", Some("s9"), Some(0.6), 3000)),
        }]
    );
    assert_eq!(service.status().pending_count, 0);

    // Equal timestamp pull -> no offer.
    service.send(SyncJob::Pull {
        book_id: "book-1".into(),
        source: source(),
        local_timestamp_ms: Some(3000),
        generation: 1,
    });
    service.drain();
    assert!(service.take_events().is_empty());

    // Local newer pull -> no offer.
    service.send(SyncJob::Pull {
        book_id: "book-1".into(),
        source: source(),
        local_timestamp_ms: Some(4000),
        generation: 2,
    });
    service.drain();
    assert!(service.take_events().is_empty());

    service.quit();
}

#[test]
fn offline_pending_queue_persists_backs_off_and_flushes_on_reconnect() {
    let posts = Arc::new(AtomicUsize::new(0));
    let last_body: Arc<Mutex<Option<StorytellerPosition>>> = Arc::new(Mutex::new(None));
    let posts_srv = posts.clone();
    let last_srv = last_body.clone();
    let server = Server::answering(move |r| match (r.method.as_str(), r.path.as_str()) {
        ("POST", p) if p == format!("/api/v2/books/{UUID}/positions") => {
            posts_srv.fetch_add(1, Ordering::SeqCst);
            *last_srv.lock_unpoisoned() = Some(serde_json::from_str(&r.body).unwrap());
            Reply::Status(204)
        }
        _ => Reply::Status(404),
    });

    let dir = tempfile::tempdir().unwrap();
    let state_path = SyncState::path(dir.path());
    let net = ToggleNetwork::new(false);
    let login = Login { address: server.base.clone(), token: "tok".into() };
    let creds = SyncCredentials { login: login.clone(), server_id: SERVER_ID.into(), enabled: true };
    let creds_for_first = creds.clone();
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_first = wakes.clone();
    let service = SyncService::with_hooks(
        state_path.clone(),
        net.clone(),
        Waker::new(move || {
            wakes_first.fetch_add(1, Ordering::SeqCst);
        }),
        Box::new(move || Some(creds_for_first.clone())),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );

    // Two pushes while offline: coalesced to the newer timestamp, persisted, and wakes UI.
    service.send(SyncJob::Push {
        book_id: "book-1".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s1"), Some(0.1), 1000),
    });
    service.send(SyncJob::Push {
        book_id: "book-1".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s4"), Some(0.4), 2000),
    });
    service.drain();
    assert_eq!(posts.load(Ordering::SeqCst), 0);
    assert_eq!(service.status().pending_count, 1);
    assert!(matches!(service.status().last_error, Some(PositionSyncError::Network(_))));
    assert!(wakes.load(Ordering::SeqCst) > 0, "status change must wake bridge");
    service.quit();

    // Restart worker from disk: pending queue survives restart, then flushes on Reconnected.
    net.set(true);
    let wakes2 = Arc::new(AtomicUsize::new(0));
    let wakes_second = wakes2.clone();
    let service2 = SyncService::with_hooks(
        state_path,
        net,
        Waker::new(move || {
            wakes_second.fetch_add(1, Ordering::SeqCst);
        }),
        Box::new(move || Some(creds.clone())),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );
    service2.drain();
    let before_reconnect = wakes2.load(Ordering::SeqCst);
    assert_eq!(service2.status().pending_count, 1);
    service2.send(SyncJob::Reconnected);
    service2.drain();
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert_eq!(service2.status().pending_count, 0);
    assert_eq!(last_body.lock_unpoisoned().as_ref().map(|p| p.timestamp), Some(2000));
    assert!(wakes2.load(Ordering::SeqCst) > before_reconnect, "flush status clear must wake bridge");
    service2.quit();
}

#[test]
fn unauthorized_401_pauses_auto_sync_until_credentials_change() {
    let requests = Arc::new(AtomicUsize::new(0));
    let req_srv = requests.clone();
    let server = Server::answering(move |r| {
        req_srv.fetch_add(1, Ordering::SeqCst);
        if r.authorization == "Bearer fresh-token" {
            match r.method.as_str() {
                "POST" => Reply::Status(204),
                "GET" => Reply::Status(404),
                _ => Reply::Status(404),
            }
        } else {
            Reply::Status(401)
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let net = ToggleNetwork::new(true);
    let creds = Arc::new(Mutex::new(Some(SyncCredentials {
        login: Login { address: server.base.clone(), token: "expired-token".into() },
        server_id: SERVER_ID.into(),
        enabled: true,
    })));
    let creds_hook = creds.clone();
    let service = SyncService::with_hooks(
        SyncState::path(dir.path()),
        net,
        Waker::new(|| {}),
        Box::new(move || creds_hook.lock_unpoisoned().clone()),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );

    // First push hits 401 -> pauses auto-sync, keeps pending queued, emits AuthPaused.
    service.send(SyncJob::Push {
        book_id: "book-1".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s1"), Some(0.2), 1000),
    });
    service.drain();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(service.status().auth_paused);
    assert_eq!(service.status().pending_count, 1);
    assert_eq!(service.take_events(), vec![SyncEvent::AuthPaused]);

    // Subsequent automatic triggers make ZERO HTTP requests while still coalescing local pushes.
    service.send(SyncJob::Push {
        book_id: "book-1".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s2"), Some(0.3), 2000),
    });
    service.send(SyncJob::Pull {
        book_id: "book-1".into(),
        source: source(),
        local_timestamp_ms: Some(2000),
        generation: 1,
    });
    service.send(SyncJob::Flush);
    service.send(SyncJob::Reconnected);
    service.drain();
    assert_eq!(requests.load(Ordering::SeqCst), 1, "401 must pause all automatic sync traffic");
    assert_eq!(service.status().pending_count, 1);

    // Changing token + CredentialsChanged lifts the pause and flushes the queued push.
    creds.lock_unpoisoned().as_mut().unwrap().login.token = "fresh-token".into();
    service.send(SyncJob::CredentialsChanged);
    service.drain();
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    assert!(!service.status().auth_paused);
    assert_eq!(service.status().pending_count, 0);

    service.quit();
}

#[test]
fn rejected_book_400_or_422_drops_only_that_book_and_flushes_rest() {
    let bad_uuid = "11111111-1111-1111-1111-111111111111";
    let good_posts = Arc::new(AtomicUsize::new(0));
    let good_srv = good_posts.clone();
    let server = Server::answering(move |r| match (r.method.as_str(), r.path.as_str()) {
        ("POST", p) if p == format!("/api/v2/books/{bad_uuid}/positions") => Reply::Status(422),
        ("POST", p) if p == format!("/api/v2/books/{UUID}/positions") => {
            good_srv.fetch_add(1, Ordering::SeqCst);
            Reply::Status(204)
        }
        _ => Reply::Status(404),
    });

    let dir = tempfile::tempdir().unwrap();
    let net = ToggleNetwork::new(false);
    let login = Login { address: server.base.clone(), token: "tok".into() };
    let creds = SyncCredentials { login, server_id: SERVER_ID.into(), enabled: true };
    let service = SyncService::with_hooks(
        SyncState::path(dir.path()),
        net.clone(),
        Waker::new(|| {}),
        Box::new(move || Some(creds.clone())),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );

    // Queue a book that sorts first and gets 422, followed by a good book.
    service.send(SyncJob::Push {
        book_id: "a-bad".into(),
        source: StorytellerSource { server_id: SERVER_ID.into(), book_uuid: bad_uuid.into(), edition: Edition::Ebook },
        position: pos("ch1.xhtml", None, Some(0.1), 1000),
    });
    service.send(SyncJob::Push {
        book_id: "b-good".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s1"), Some(0.2), 2000),
    });
    service.drain();
    assert_eq!(service.status().pending_count, 2);

    net.set(true);
    service.send(SyncJob::Reconnected);
    service.drain();
    assert_eq!(good_posts.load(Ordering::SeqCst), 1);
    assert_eq!(service.status().pending_count, 0);
    service.quit();
}

#[test]
fn get_position_rejects_cross_origin_redirect_oversized_body_and_future_timestamp() {
    let server = Server::answering(move |r| match r.path.as_str() {
        p if p == format!("/api/v2/books/{UUID}/positions") && r.authorization == "Bearer redirect" => {
            Reply::Redirect("https://evil.example/positions".into())
        }
        p if p == format!("/api/v2/books/{UUID}/positions") && r.authorization == "Bearer huge" => {
            Reply::Ok(vec![b' '; (MAX_POSITION_BYTES as usize) + 128])
        }
        p if p == format!("/api/v2/books/{UUID}/positions") && r.authorization == "Bearer future" => {
            let bad = pos("ch1.xhtml", Some("s1"), Some(0.5), MAX_TIMESTAMP_MS + 1);
            Reply::Ok(serde_json::to_vec(&bad).unwrap())
        }
        _ => Reply::Status(404),
    });

    let redirect_client = Client::new(&Login { address: server.base.clone(), token: "redirect".into() });
    assert_eq!(redirect_client.get_position(UUID), Err(PositionSyncError::Elsewhere));

    let huge_client = Client::new(&Login { address: server.base.clone(), token: "huge".into() });
    assert_eq!(huge_client.get_position(UUID), Err(PositionSyncError::TooLarge));

    let future_client = Client::new(&Login { address: server.base.clone(), token: "future".into() });
    assert_eq!(future_client.get_position(UUID), Err(PositionSyncError::Malformed));
}

#[test]
fn sync_now_skips_double_get_on_409_conflict_and_persists_settled_and_sign_out() {
    let gets = Arc::new(AtomicUsize::new(0));
    let gets_srv = gets.clone();
    let remote = pos("ch2.xhtml", Some("s9"), Some(0.6), 5_000);
    let remote_srv = remote.clone();
    let server = Server::answering(move |r| match (r.method.as_str(), r.path.as_str()) {
        ("POST", p) if p == format!("/api/v2/books/{UUID}/positions") => Reply::Status(409),
        ("GET", p) if p == format!("/api/v2/books/{UUID}/positions") => {
            gets_srv.fetch_add(1, Ordering::SeqCst);
            Reply::Ok(serde_json::to_vec(&remote_srv).unwrap())
        }
        _ => Reply::Status(404),
    });

    let dir = tempfile::tempdir().unwrap();
    let state_path = SyncState::path(dir.path());
    let net = ToggleNetwork::new(true);
    let login = Login { address: server.base.clone(), token: "tok".into() };
    let creds = SyncCredentials { login, server_id: SERVER_ID.into(), enabled: true };
    let creds_first = creds.clone();
    let service = SyncService::with_hooks(
        state_path.clone(),
        net.clone(),
        Waker::new(|| {}),
        Box::new(move || Some(creds_first.clone())),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );

    // SyncNow with an open book whose local push hits 409 must GET only once (not twice).
    service.send(SyncJob::SyncNow {
        request_id: 7,
        open: Some(OpenBookSync {
            book_id: "book-1".into(),
            source: source(),
            generation: 42,
            local: Some(pos("ch1.xhtml", Some("s1"), Some(0.1), 1_000)),
        }),
    });
    service.drain();
    assert_eq!(gets.load(Ordering::SeqCst), 1, "409 conflict must not trigger a second GET in SyncNow");
    let events = service.take_events();
    assert!(events.contains(&SyncEvent::Offer {
        book_id: "book-1".into(),
        book_uuid: UUID.into(),
        generation: Some(42),
        position: Box::new(remote.clone()),
    }));
    assert!(events.contains(&SyncEvent::SyncNowDone { request_id: 7, result: Ok(()) }));

    // Settling the offer persists `seen` across restart so pulling the same remote doesn't re-offer it.
    service.send(SyncJob::Settled { book_id: "book-1".into(), timestamp_ms: 5_000, taken: false });
    service.drain();
    service.quit();

    let creds_second = creds.clone();
    let service2 = SyncService::with_hooks(
        state_path.clone(),
        net.clone(),
        Waker::new(|| {}),
        Box::new(move || Some(creds_second.clone())),
        Box::new(Instant::now),
        Box::new(|| Duration::ZERO),
        vec![Duration::from_secs(60)],
    );
    service2.send(SyncJob::Pull {
        book_id: "book-1".into(),
        source: source(),
        local_timestamp_ms: Some(1_000),
        generation: 43,
    });
    service2.drain();
    assert!(service2.take_events().is_empty(), "settled timestamp must survive restart");

    // SignOut clears persisted state across restart.
    service2.send(SyncJob::SignOut);
    service2.drain();
    service2.quit();

    let reloaded = SyncState::load(&state_path);
    assert!(reloaded.seen.is_empty());
    assert!(reloaded.offers.is_empty());
    assert!(reloaded.pending.is_empty());
    assert!(reloaded.server_key.is_empty());
}

#[test]
fn sleep_aware_backoff_and_sync_now_panic_recovery() {
    let posts = Arc::new(AtomicUsize::new(0));
    let posts_srv = posts.clone();
    let server = Server::answering(move |r| match (r.method.as_str(), r.path.as_str()) {
        ("POST", p) if p == format!("/api/v2/books/{UUID}/positions") => {
            if posts_srv.fetch_add(1, Ordering::SeqCst) == 0 { Reply::Status(503) } else { Reply::Status(204) }
        }
        _ => Reply::Status(404),
    });

    let dir = tempfile::tempdir().unwrap();
    let net = ToggleNetwork::new(true);
    let now = Instant::now();
    let asleep = Arc::new(Mutex::new(Duration::ZERO));
    let asleep_hook = asleep.clone();
    let creds = SyncCredentials {
        login: Login { address: server.base.clone(), token: "tok".into() },
        server_id: SERVER_ID.into(),
        enabled: true,
    };
    let service = SyncService::with_hooks(
        SyncState::path(dir.path()),
        net.clone(),
        Waker::new(|| {}),
        Box::new(move || Some(creds.clone())),
        Box::new(move || now),
        Box::new(move || *asleep_hook.lock_unpoisoned()),
        vec![Duration::from_secs(60)],
    );

    // First push hits 503 -> enters 60s backoff.
    service.send(SyncJob::Push {
        book_id: "book-1".into(),
        source: source(),
        position: pos("ch1.xhtml", Some("s1"), Some(0.2), 1_000),
    });
    service.drain();
    assert_eq!(posts.load(Ordering::SeqCst), 1);

    // Flush while still in backoff does nothing.
    service.send(SyncJob::Flush);
    service.drain();
    assert_eq!(posts.load(Ordering::SeqCst), 1);

    // Device sleeps 65s (monotonic clock frozen) -> backoff expires and Flush succeeds.
    *asleep.lock_unpoisoned() = Duration::from_secs(65);
    service.send(SyncJob::Flush);
    service.drain();
    assert_eq!(posts.load(Ordering::SeqCst), 2, "time asleep must advance backoff deadline");
    assert_eq!(service.status().pending_count, 0);
    service.quit();

    // A panic inside the worker settles a waiting SyncNow with WorkerGone, and wakes
    // the bridge also when nobody waited.
    let gone = SyncEvent::SyncNowDone { request_id: 99, result: Err(PositionSyncError::WorkerGone) };
    for (job, events) in [(SyncJob::SyncNow { request_id: 99, open: None }, vec![gone]), (SyncJob::Flush, vec![])] {
        let (woken, wakes) = std::sync::mpsc::channel();
        let panicking = SyncService::with_hooks(
            SyncState::path(dir.path()),
            net.clone(),
            Waker::new(move || {
                let _ = woken.send(());
            }),
            Box::new(|| panic!("boom")),
            Box::new(Instant::now),
            Box::new(|| Duration::ZERO),
            vec![Duration::from_secs(60)],
        );
        assert!(panicking.send(job));
        wakes.recv_timeout(Duration::from_secs(5)).expect("a wake once the worker is gone");
        assert_eq!(panicking.take_events(), events);
        assert!(!panicking.send(SyncJob::Flush), "dead worker must reject subsequent sends");
    }
}

#[test]
fn sync_state_load_rejects_oversized_file_and_bounds_maps() {
    let dir = tempfile::tempdir().unwrap();
    let path = SyncState::path(dir.path());
    std::fs::write(&path, vec![b' '; (MAX_STATE_BYTES as usize) + 64]).unwrap();
    let loaded = SyncState::load(&path);
    assert_eq!(loaded, SyncState::default());

    let mut state = SyncState::default();
    for i in 0..(MAX_PENDING + 5) {
        state.record_pending(
            format!("b{i}"),
            PendingPush {
                book_id: format!("b{i}"),
                book_uuid: UUID.into(),
                server_id: SERVER_ID.into(),
                position: pos("ch1.xhtml", None, Some(0.1), i as u64 + 1),
            },
        );
    }
    assert_eq!(state.pending.len(), MAX_PENDING);
    assert!(!state.pending.contains_key("b0"), "oldest pending push evicted");
}
