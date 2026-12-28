//! Phone logging: Rust's `log` records go to `<data>/verso.log` and, on
//! Android, to logcat under the `Verso` tag. The Kotlin side appends its own
//! lines to the same file. One append handle is opened in `init` and kept
//! for the process; Kotlin rotates the file before the Rust App opens.
//! The first panic also leaves a marker in the current data folder. The
//! next launch can report it even when only a background worker died. The
//! marker starts with the build that panicked (`CapturedBuild::marker_line`)
//! and on Android ends with the stack's addresses (`stack.rs`).
//!
//! First means of this run: an earlier run's `pending-panic.txt` is
//! overwritten. So the next launch renames that file before reading it, and
//! deletes only the renamed one: a panic in the meantime leaves a new marker.

use std::fs::File;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::time::{SystemTime, UNIX_EPOCH};

use log::{LevelFilter, Log, Metadata, Record};

use crate::reports::CapturedBuild;

static LOG_FILE: Mutex<Option<File>> = Mutex::new(None);
static INSTALL: Once = Once::new();

struct PhoneLogger;

impl Log for PhoneLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("{} {:<5} {}: {}", timestamp_millis(), record.level(), record.target(), record.args());
        {
            let mut log_file = LOG_FILE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(file) = log_file.as_mut() {
                let _ = writeln!(file, "{line}");
            }
        }
        #[cfg(target_os = "android")]
        android::logcat(record.level(), &line);
    }

    fn flush(&self) {}
}

/// Opens `data_dir/verso.log` for appending and installs the process logger.
pub(crate) fn init(data_dir: &Path, build: &CapturedBuild) {
    with_marker(|marker| marker.activate(data_dir, build));
    let path = data_dir.join("verso.log");
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
    *LOG_FILE.lock().unwrap_or_else(|e| e.into_inner()) = file;
    log::set_max_level(if cfg!(debug_assertions) { LevelFilter::Debug } else { LevelFilter::Info });
    INSTALL.call_once(|| {
        let _ = log::set_boxed_logger(Box::new(PhoneLogger));
        // A worker thread's panic would otherwise reach only stderr, which
        // Android discards (the Kindle's launcher keeps stderr in verso.log).
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("unnamed");
            if let Some((dir, build_line)) = with_marker(PanicMarker::claim) {
                write_marker(&dir, build_line, name, info);
            }
            log::error!("thread {name} {info}");
            previous(info);
        }));
    });
}

const MARKER_LIMIT: usize = 64 * 1024;

#[derive(Default)]
struct PanicMarker {
    /// The folder, and the marker's first line, made before anything fails.
    target: Option<(PathBuf, String)>,
    captured: bool,
}

#[cfg(not(test))]
fn with_marker<T: Default>(f: impl FnOnce(&mut PanicMarker) -> T) -> T {
    static MARKER: Mutex<PanicMarker> = Mutex::new(PanicMarker { target: None, captured: false });
    f(&mut MARKER.lock().unwrap_or_else(|err| err.into_inner()))
}

// The hook is process-wide. A test panicking on another thread must never
// write to the directory selected by this test.
#[cfg(test)]
fn with_marker<T: Default>(f: impl FnOnce(&mut PanicMarker) -> T) -> T {
    thread_local! { static MARKER: std::cell::RefCell<PanicMarker> = Default::default(); }
    MARKER.try_with(|marker| f(&mut marker.borrow_mut())).unwrap_or_default()
}

impl PanicMarker {
    fn activate(&mut self, data_dir: &Path, build: &CapturedBuild) {
        self.target = Some((data_dir.join("reports"), build.marker_line()));
    }

    fn claim(&mut self) -> Option<(PathBuf, String)> {
        if self.captured {
            return None;
        }
        let target = self.target.take()?;
        self.captured = true;
        Some(target)
    }
}

fn write_marker(dir: &Path, build_line: String, name: &str, info: &PanicHookInfo<'_>) {
    let mut text = build_line;
    if info.payload_as_str().is_some_and(|message| message.len() > MARKER_LIMIT / 2) {
        // Don't expose a partial secret in a clipped panic message.
        text.push_str(&format!(
            "thread {name} panicked at {} (message too long)",
            info.location().map(|location| location.to_string()).unwrap_or_default()
        ));
    } else {
        text.push_str(&format!("thread {name} {info}"));
    }
    text.push_str(&format!("\nBacktrace:\n{}", backtrace()));
    text.truncate(text.floor_char_boundary(MARKER_LIMIT));
    let _ = verso_core::store::atomic_bytes(&dir.join("pending-panic.txt"), text.as_bytes());
}

#[cfg(target_os = "android")]
fn backtrace() -> String {
    crate::stack::capture()
}

#[cfg(not(target_os = "android"))]
fn backtrace() -> std::backtrace::Backtrace {
    std::backtrace::Backtrace::force_capture()
}

#[test]
fn first_panic_records_a_bounded_backtrace_in_the_active_folder() {
    let old = tempfile::tempdir().unwrap();
    let active = tempfile::tempdir().unwrap();
    let build = CapturedBuild::running("7:abc");
    init(old.path(), &build);
    init(active.path(), &build);
    let path = active.path().join("reports/pending-panic.txt");
    let _ = std::panic::catch_unwind(|| panic!("first panic"));
    let first = std::fs::read_to_string(&path).unwrap();
    assert!(first.contains("first panic") && first.contains("logging.rs"));
    let (named, rest) = CapturedBuild::split_marker(first.clone());
    assert_eq!(named, Some(build.clone()));
    assert!(rest.starts_with("thread "));
    assert!(first.contains(std::thread::current().name().unwrap()));
    assert!(first.contains("Backtrace:\n   0:"));
    assert!(!old.path().join("reports").exists());
    let _ = std::panic::catch_unwind(|| panic!("again"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);

    // The next run sets the marker aside to read it, and panics meanwhile.
    let reading = path.with_file_name("reading");
    std::fs::rename(&path, &reading).unwrap();
    with_marker(|marker| marker.captured = false);
    init(active.path(), &build);
    let _ = std::panic::catch_unwind(|| panic!("{}", "長".repeat(MARKER_LIMIT)));
    let long = std::fs::read_to_string(&path).unwrap();
    assert!(long.len() <= MARKER_LIMIT && long.contains("message too long") && long.contains("Backtrace:"));
    assert_eq!(std::fs::read_to_string(&reading).unwrap(), first);
}

fn timestamp_millis() -> String {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = elapsed.as_secs() as i64;
    let millis = elapsed.subsec_millis();
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(target_os = "android")]
mod android {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    pub(super) fn logcat(level: log::Level, line: &str) {
        let prio: c_int = match level {
            log::Level::Error => 6,
            log::Level::Warn => 5,
            log::Level::Info => 4,
            log::Level::Debug => 3,
            log::Level::Trace => 2,
        };
        let text = CString::new(line.replace('\0', " ")).unwrap_or_default();
        // SAFETY: the tag and text are valid NUL-terminated strings for this call.
        unsafe {
            __android_log_write(prio, c"Verso".as_ptr(), text.as_ptr());
        }
    }
}
