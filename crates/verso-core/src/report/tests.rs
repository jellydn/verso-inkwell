use super::*;
use crate::net::test_server::{Reply, Server};
use flate2::read::GzDecoder;
use serde_json::json;

fn report() -> ReportEnvelope {
    ReportEnvelope {
        schema: 1,
        platform: Platform::Android,
        kind: ReportKind::Crash,
        app_version: "0.6.8".into(),
        build_id: "680:a1b2c3d".into(),
        created_at_unix: 1798400000,
        device: DeviceInfo { model: "Pixel".into(), os: "15".into(), abi: "arm64".into(), low_ram: Some(false) },
        feedback: None,
        files: vec![Attachment::text("crash.txt", "oops".into())],
    }
}

fn decode(bytes: &[u8]) -> ReportEnvelope {
    assert!(bytes.len() <= MAX_GZIP);
    let mut json = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut json).unwrap();
    assert!(json.len() <= MAX_JSON);
    serde_json::from_slice(&json).unwrap()
}

#[test]
fn wire_format_redacts_only_text_attachments() {
    let mut r = report();
    r.files.push(Attachment::tombstone(&[251, 255]).unwrap());
    let bytes = r.encode(&Redactor::new(&["oops", "+/8="], &[])).unwrap();
    assert_eq!(
        serde_json::to_value(decode(&bytes)).unwrap(),
        json!({
            "schema":1, "platform":"android","kind":"crash","created_at_unix":1798400000,
            "app_version":"0.6.8","build_id":"680:a1b2c3d",
            "device":{"model":"Pixel","os":"15","abi":"arm64","low_ram":false},
            "files":[{"name":"crash.txt","encoding":"utf8","content":"<redacted>"},
                     {"name":"tombstone.pb","encoding":"base64","content":"+/8="}]
        })
    );
}

#[test]
fn rejects_invalid_files() {
    assert!(Attachment::tombstone(&vec![1; 256 * 1024 + 1]).is_err());
    for file in [
        Attachment::text("other", String::new()),
        Attachment::text("crash.txt", String::new()),
        Attachment::text("tombstone.pb", "oops".into()),
        Attachment::text("panic.txt", "a".repeat(512 * 1024 + 1)),
    ] {
        let mut r = report();
        r.files.push(file);
        assert!(r.encode(&Redactor::default()).is_err());
    }
}

#[test]
fn sanitizes_by_unicode_scalar_and_requires_nonblank_feedback_even_after_cleaning() {
    let mut r = report();
    r.kind = ReportKind::Feedback;
    r.files.clear();
    for message in [None, Some(" \n\t\u{7}"), Some("")] {
        r.feedback = message.map(|m| Feedback { message: m.into(), contact: None });
        assert!(r.sanitize().is_err());
    }
    r.app_version = "\n🚀".repeat(40);
    r.build_id = "\0🛠".repeat(80);
    r.device.model = "\u{85}é".repeat(150);
    r.feedback = Some(Feedback { message: "a\r\n\t\0".repeat(1100), contact: Some("\t📞".repeat(250)) });
    let r = decode(&r.encode(&Redactor::default()).unwrap());
    assert_eq!(r.app_version, "🚀".repeat(32));
    assert_eq!(r.build_id, "🛠".repeat(64));
    assert_eq!(r.device.model, "é".repeat(128));
    let f = r.feedback.unwrap();
    assert_eq!(f.message, "a\r\n\t".repeat(1000));
    assert_eq!(f.contact.unwrap(), "📞".repeat(200));
}

#[test]
fn tails_both_logs_at_line_or_utf8_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("Authorization: Bearer private🚀{}\n", "b".repeat(LOG_LIMIT - 3));
    std::fs::write(dir.path().join("verso.log"), &long).unwrap();
    let mut old = vec![b'x'; LOG_LIMIT + 10];
    old.extend_from_slice(b"\nlatest\xff\n");
    std::fs::write(dir.path().join("verso.log.old"), old).unwrap();
    let mut r = report();
    r.attach_logs(dir.path()).unwrap();
    assert!(r.files[1].content.is_empty());
    assert_eq!(r.files[2].content, "latest�\n");
    assert_eq!(complete_tail("abc\nok\n", 3), "ok\n");
    assert_eq!(tail(&long, LOG_LIMIT), format!("{}\n", "b".repeat(LOG_LIMIT - 3)));
    r.files[1].content = format!("private{}", "x".repeat(LOG_LIMIT - 4));
    r.files[2].content = "b ".repeat(LOG_LIMIT / 2);
    let bytes = r.encode(&Redactor::new(&["private", "b"], &[])).unwrap();
    let decoded = decode(&bytes);
    assert!(decoded.files[1].content.is_empty());
    assert!(decoded.files[2].content.len() <= LOG_LIMIT);
    assert!(decoded.files[2].content.ends_with("<redacted> "));
}

#[test]
fn sheds_old_log_then_halves_current_log_down_to_the_floor() {
    for (room, expected) in [(130, Some(128)), (80, Some(64)), (18, Some(16)), (10, None)] {
        let mut r = report();
        for name in ["verso.log", "verso.log.old"] {
            r.files.push(Attachment::text(name, "x".repeat(LOG_LIMIT)));
        }
        // Each NUL costs six bytes of escaped JSON.
        r.files[0].content = "\0".repeat((MAX_JSON - room * 1024) / 6);
        let bytes = r.encode(&Redactor::default());
        if let Some(kib) = expected {
            let r = decode(&bytes.unwrap());
            assert_eq!(r.files.len(), 2);
            assert_eq!(r.files[1].name, "verso.log");
            assert_eq!(r.files[1].content.len(), kib * 1024);
        } else {
            assert!(bytes.is_err());
        }
    }
}

#[test]
fn compressed_size_also_triggers_shedding() {
    let mut seed = 7u32;
    let mut noise = |n| {
        STANDARD.encode(
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 24) as u8
                })
                .collect::<Vec<_>>(),
        )
    };
    let mut r = report();
    r.files[0].content = noise(350 * 1024);
    r.files.push(Attachment::text("anr.txt", noise(100 * 1024)));
    r.files.push(Attachment::text("verso.log", noise(96 * 1024)));
    let r = decode(&r.encode(&Redactor::default()).unwrap());
    assert_eq!(r.files[2].content.len(), 64 * 1024);
}

#[test]
fn covers_overlapping_secrets_escaped_spellings_and_short_folder_names() {
    assert_eq!(Redactor::new(&["aba"], &[]).redact("ababa"), "<redacted>");
    assert_eq!(Redactor::new(&["a"], &[]).redact(&"a".repeat(LOG_LIMIT)), "<redacted>");
    assert_eq!(Redactor::new(&["https://private"], &[]).redact(r#"https:\/\/private"#), "<redacted>");
    let secret = "a\"\\\n\0";
    let redactor = Redactor::new(&["abc", "abcdef", "defgh", "red", "x", secret], &["SF", "日本語", "日本語版"]);
    assert_eq!(redactor.redact("abcdefgh x SF 日本語 日本語版"), "<redacted> <redacted> SF 日本語 <redacted>");
    assert_eq!(
        redactor.redact(&format!("{secret} {secret:?} {}", json!(secret))),
        r#"<redacted> "<redacted>" "<redacted>""#
    );
}

#[test]
fn scrubs_json_values_and_headers_without_known_secrets() {
    let redactor = Redactor::default();
    let text = r#"info {"api_key":"one\"two","auth_key":23,"userkey":["hidden"],"token":{"nested":true},
"authorization":"Bearer token","cookie":"abc","secr\u0065t":"secret","PASSWORD":"secret","DeepL-Auth-Key":"key","code":7}"#;
    let clean = redactor.redact(text);
    let json: serde_json::Value = serde_json::from_str(&clean[5..]).unwrap();
    for (key, value) in json.as_object().unwrap() {
        if key == "code" {
            assert_eq!(value, 7);
        } else {
            assert_eq!(value, "<redacted>");
        }
    }
    assert_eq!(
        redactor.redact("Authorization: Basic abc\r\n\nbearer secret\nDeepL-Auth-Key: XYZ"),
        "Authorization: <redacted>\r\n\nbearer <redacted>\nDeepL-Auth-Key: <redacted>"
    );
    assert_eq!(
        redactor.redact(r#"{"error":"got Authorization: Bearer private","file":"open /storage/Title.epub","code":7}"#),
        r#"{"error":"got Authorization: <redacted>","file":"open <path>.epub","code":7}"#
    );
}

#[test]
fn scrubs_names_in_raw_logs_from_earlier_readers() {
    for line in [
        r#"book "Private", authors "Private", language "EN""#,
        r#"library folders changed: ["Private"]"#,
        "web app: received Private.epub → /mnt/us/Private.epub",
        "web app: refusing Private.epub in /mnt/us/documents",
        "web app: writing highlights zip entry Private.md",
        "mDNS: advertising Private.local",
        r#"Wi-Fi transfer: Ready at Some(192.168.1.23) as Some("Private")"#,
        "web app: preparing a connection from 192.168.1.23:5000: bad",
    ] {
        let clean = Redactor::default().redact(line);
        assert!(!clean.contains("Private") && !clean.contains("192.168."), "{clean}");
    }
}

#[test]
fn paths_keep_only_known_book_extensions() {
    for (path, expected) in [
        ("content://provider/Private%20Title.epub", "<path>.epub"),
        ("/mnt/us/documents/My Book.epub", "<path>.epub"),
        ("/mnt/base-us/Private/Title.PDF", "<path>.PDF"),
        (r#"\/mnt\/onboard\/Private\/Book.epub"#, r#"<path>.epub"#),
        ("/mnt/sd/Private", "<path>"),
        ("/etc/foo /tmp/bar /proc/version /usr/bin", "/etc/foo /tmp/bar /proc/version /usr/bin"),
        ("/storage/emulated/0/My Book.PDF", "<path>.PDF"),
        (r#"/storage/A\"Private.epub"#, "<path>.epub"),
        ("/sdcard/Secret.folder", "<path>"),
        ("/data/user/0/app/files/books/Private Book.fb2.zip", "<path>.fb2.zip"),
        ("/data/user/0/app/files/verso/exports/Private (123).md", "<path>.md"),
        ("/data/user/0/app/cache/share/Private.txt", "<path>.txt"),
        ("/verso-linked/store/id/Secret/Book.epub", "<path>.epub"),
        (r#"content:\/\/provider\/Private.epub"#, "<path>.epub"),
        (r#"\/storage\/emulated\/0\/Private.pdf"#, "<path>.pdf"),
        (r#"\/data\/app\/files\/books\/Private.fb2"#, "<path>.fb2"),
        ("/data/user/0/app/files/dictionaries/Private/private.ifo", "<path>"),
        ("/data/user/0/app/files/verso/dictionaries/Private.ifo", "<path>"),
        ("/data/user/0/app/files/fonts/Private.ttf", "<path>"),
        (r#"\/data\/app\/files\/fonts\/Private.ttf"#, "<path>"),
        ("/data/user/0/app/files/verso/fonts/Literata.ttf", "/data/user/0/app/files/verso/fonts/Literata.ttf"),
        ("/mnt/media_rw/1A2B-3C4D/Private Book.epub", "<path>.epub"),
        ("primary:Books/Private.epub", "<path>.epub"),
        ("1A2B-3C4D:Private", "<path>"),
        ("primary: 3", "primary: 3"),
    ] {
        assert_eq!(
            Redactor::default().redact(&format!("open \"{path}\" failed")),
            format!("open \"{expected}\" failed")
        );
    }
    assert_eq!(
        Redactor::default().redact(r#"no chapters from /verso-linked/a/b/The "Private" Book.mp3: bad file"#),
        "no chapters from <path>"
    );
    // What Android says when a linked file is gone.
    assert_eq!(
        Redactor::default().redact(
            "track 1 stopped: java.io.FileNotFoundException: Missing file for primary:A/Private.mp3 at /storage/emulated/0/A/Private.mp3"
        ),
        "track 1 stopped: java.io.FileNotFoundException: Missing file for <path>.mp3"
    );
    assert_eq!(
        Redactor::default().redact("WARN Sharing: sharing Private Book.md failed: error\nnext"),
        "WARN Sharing: sharing <path>\nnext"
    );
}

#[test]
fn engine_errors_keep_no_names() {
    assert_eq!(
        Redactor::default().redact(
            "ERROR crengine: ldomDocCache::openExisting - File Private_Ti-thor.epub.571d7876.0.cr3 is not found\n\
             ERROR crengine: Cannot open stream by name images/Private name.jpg\nnext"
        ),
        "ERROR crengine: ldomDocCache::openExisting - File <cache> is not found\n\
         ERROR crengine: Cannot open stream by name <redacted>\nnext"
    );
}

/// Made by the Rust that builds this, so that a new wording is noticed.
#[test]
fn slicing_panics_keep_nothing_of_their_text() {
    let text = "Private `words`\nof 'a' bo\u{f6}k (bytes 1..2 of string)";
    let inside = text.find('\u{f6}').unwrap() + 1;
    let past = text.len() + 1;
    for (start, end) in [(inside, past - 1), (0, inside), (past, past), (0, past), (2, 1)] {
        let (start, end) = std::hint::black_box((start, end));
        let panic = std::panic::catch_unwind(|| text[start..end].len()).unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        let clean = Redactor::default()
            .redact(&format!("thread main panicked at a.rs:1:2:\n{message}\nBacktrace:\n   0: main"));
        for word in ["Private", "words", "'a'", "\u{f6}"] {
            assert!(!clean.contains(word), "{clean}");
        }
        assert!(clean.starts_with("thread main panicked at a.rs:1:2:\n"), "{clean}");
        assert!(clean.ends_with("\nBacktrace:\n   0: main"), "{clean}");
        assert_eq!(clean.contains("it is inside <redacted> (bytes "), message.contains('\u{f6}'), "{clean}");
    }
}

#[test]
fn upload_posts_gzip_and_only_accepts_202() {
    let server = Server::start(vec![
        ("/ok", Reply::Status(202)),
        ("/move", Reply::Redirect("/ok".into())),
        ("/bad", Reply::Status(400)),
        ("/large", Reply::Status(413)),
        ("/encoding", Reply::Status(415)),
        ("/busy", Reply::Answer(429, "Retry-After: 12\r\n".into(), vec![])),
        ("/full", Reply::Status(507)),
        ("/slow", Reply::Silent),
        ("/big", Reply::Ok(vec![0; 4097])),
        ("/other", Reply::Status(200)),
    ]);
    let bytes = report().encode(&Redactor::default()).unwrap();
    let timeout = Duration::from_secs(2);
    let client = Client::new(timeout, timeout, false);
    let send = |path| upload_to(&client, &server.url(path), &bytes);
    assert_eq!(send("/ok"), Ok(()));
    let req = server.request(0);
    assert_eq!(req.method, "POST");
    assert_eq!(req.content_type, "application/json");
    assert_eq!(req.header("content-encoding"), Some("gzip"));
    assert_eq!(req.body_bytes, bytes);
    for (path, status) in [("/bad", 400), ("/large", 413), ("/encoding", 415)] {
        assert_eq!(send(path), Err(UploadError::Rejected(status)));
    }
    for (path, status, delay) in
        [("/move", 302, None), ("/busy", 429, Some(12)), ("/full", 507, None), ("/other", 200, None)]
    {
        assert_eq!(send(path), Err(UploadError::Retry { error: FetchError::Status(status), retry_after: delay }));
    }
    assert_eq!(send("/big"), Err(UploadError::Retry { error: FetchError::TooLarge(4096), retry_after: None }));
    let fast = Client::new(timeout, Duration::from_millis(100), false);
    assert_eq!(
        upload_to(&fast, &server.url("/slow"), &bytes),
        Err(UploadError::Retry { error: FetchError::Timeout, retry_after: None })
    );
    let secure = Client::new(timeout, timeout, true);
    assert!(matches!(
        upload_to(&secure, &server.url("/ok"), &bytes),
        Err(UploadError::Retry { error: FetchError::Insecure(_), .. })
    ));
    assert_eq!(server.paths().iter().filter(|p| *p == "/ok").count(), 1);
}

#[test]
fn queued_bytes_must_match_the_known_sanitized_wire_format() {
    let valid = serde_json::to_string(&report()).unwrap();
    for bad in [
        valid.replace("crash.txt", "unknown.txt"),
        valid.replace("utf8", "base64"),
        valid.replace("crash.txt", "tombstone.pb").replace("utf8", "base64").replace("oops", "???"),
        valid.replace("0.6.8", "bad\\nversion"),
        valid.replace("{\"schema\"", "{\"extra\":true,\"schema\""),
    ] {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(bad.as_bytes()).unwrap();
        assert!(ReportEnvelope::decode(&gzip.finish().unwrap()).is_err(), "{bad}");
    }
}
