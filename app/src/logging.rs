//! The log file behind Debug Logging (Voice & Video > Advanced): "Saves debug logs to voice module folder that you can
//! upload to Discord Support". The official switch lives in the native voice module; here it switches a file logger
//! on and off while the app runs, writing the debug events of cloudcord's own crates into a file of the voice folder.
//! `--log <file>` (runs driven from outside) keeps writing every debug event to its file, as before.
//!
//! Debug events may name user ids, so the files stay on this machine unless the user uploads them (Upload Logs).
//! Addresses are written as scheme, host and path only: every line passes `dc_http::redact::text` on its way into a
//! file, so no query string, fragment or user name and password of an address reaches one. cloudcord's own log lines
//! print no request or response header.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::Level;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, filter::filter_fn, fmt};

/// How many log files the voice folder keeps (the newest).
pub const KEEP_FILES: usize = 5;
/// A tester log file is closed and a new one started past this size, so a long session cannot fill the disk; with
/// [`KEEP_FILES`] the folder stays under 160 MiB.
pub const TESTER_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// The always-on log of a tester build (`updater::tester_build`): its folder and the open file.
struct TesterSink {
    folder: PathBuf,
    file: File,
    written: u64,
}

struct Sinks {
    command_line: Option<File>,
    debug: Option<File>,
    tester: Option<TesterSink>,
}

static SINKS: Mutex<Sinks> = Mutex::new(Sinks {
    command_line: None,
    debug: None,
    tester: None,
});
static COMMAND_LINE: AtomicBool = AtomicBool::new(false);
static DEBUG: AtomicBool = AtomicBool::new(false);
static TESTER: AtomicBool = AtomicBool::new(false);

struct Writer;

/// One formatted event as it goes into a file: every address in it cut to scheme, host and path
/// (`dc_http::redact::text`), whichever crate wrote the line. The fmt layer hands over a whole event per write.
fn redacted(buffer: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    match std::str::from_utf8(buffer) {
        Ok(text) => match dc_http::redact::text(text) {
            std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(buffer),
            std::borrow::Cow::Owned(safe) => std::borrow::Cow::Owned(safe.into_bytes()),
        },
        Err(_) => std::borrow::Cow::Owned(
            dc_http::redact::text(&String::from_utf8_lossy(buffer))
                .into_owned()
                .into_bytes(),
        ),
    }
}

thread_local! {
    /// Whether this thread is inside [`Writer::write`], holding the sinks: a panic there must not log again.
    static WRITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct WritingGuard;

impl WritingGuard {
    fn enter() -> Self {
        WRITING.with(|writing| writing.set(true));
        Self
    }
}

impl Drop for WritingGuard {
    fn drop(&mut self) {
        WRITING.with(|writing| writing.set(false));
    }
}

/// Writes a panic into the log file before the process goes down, on whichever thread it happened: what panicked
/// and where, and the thread's name. Skipped when the panic happened while this thread was writing a line.
pub fn record_panic(thread: &str, message: &str) {
    if WRITING.with(|writing| writing.get()) {
        return;
    }
    tracing::error!(target: "cloudcord::panic", thread, "panic: {}", without_ids(message));
}

impl Write for Writer {
    fn write(&mut self, written: &[u8]) -> std::io::Result<usize> {
        let _writing = WritingGuard::enter();
        let taken = written.len();
        let safe = redacted(written);
        let buffer: &[u8] = &safe;
        if let Ok(mut sinks) = SINKS.lock() {
            let Sinks {
                command_line,
                debug,
                tester,
            } = &mut *sinks;
            for file in [command_line, debug].into_iter().flatten() {
                let _ = file.write_all(buffer);
            }
            if let Some(sink) = tester {
                if sink.written + buffer.len() as u64 > TESTER_FILE_BYTES
                    && let Some((file, _)) = new_file(&sink.folder, "cloudcord")
                {
                    sink.file = file;
                    sink.written = 0;
                }
                if sink.file.write_all(buffer).is_ok() {
                    sink.written += buffer.len() as u64;
                }
            }
        }
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Writer {
    type Writer = Writer;

    fn make_writer(&'a self) -> Writer {
        Writer
    }
}

/// Whether a debug log file takes an event of this target: the app and its own crates, not the HTTP stack's chatter.
fn ours(target: &str) -> bool {
    target.starts_with("cloudcord") || target.starts_with("dc_") || target.starts_with("app")
}

/// Passes what gpui and its platform crates log through the `log` crate into the log file: their warnings and errors
/// (a draw that failed, a lost graphics device and its recovery), and the informational lines of the Windows
/// platform (sleep and resume, display and session changes, devices recreated). Without it these went nowhere, so a
/// window that stopped drawing left no trace in the log.
struct PlatformLog {
    sites: Mutex<SiteLimit>,
}

static PLATFORM_LOG: PlatformLog = PlatformLog {
    sites: Mutex::new(SiteLimit::new()),
};

/// At most one line per call site every `SITE_EVERY`: some platform errors repeat at every input event while the
/// desktop is locked (the cursor position cannot be read there), and would fill the file.
const SITE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// When each call site last wrote a line, and how many it held back since.
struct SiteLimit {
    sites: Vec<(String, std::time::Instant, u64)>,
}

impl SiteLimit {
    const MAX_SITES: usize = 64;

    const fn new() -> Self {
        Self { sites: Vec::new() }
    }

    /// `Some(held back)` when `site` may write a line at `now`, `None` when it is held back.
    fn allow(&mut self, site: &str, now: std::time::Instant) -> Option<u64> {
        if let Some(entry) = self.sites.iter_mut().find(|entry| entry.0 == site) {
            if now.duration_since(entry.1) < SITE_EVERY {
                entry.2 += 1;
                return None;
            }
            entry.1 = now;
            return Some(std::mem::take(&mut entry.2));
        }
        if self.sites.len() >= Self::MAX_SITES {
            self.sites.remove(0);
        }
        self.sites.push((site.to_owned(), now, 0));
        Some(0)
    }
}

/// The targets whose informational lines are kept; everything else passes at warning and above.
fn platform_info_kept(target: &str) -> bool {
    target.starts_with("gpui_windows")
}

impl log::Log for PlatformLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
            || (metadata.level() <= log::Level::Info && platform_info_kept(metadata.target()))
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let target = record.target();
        let site = format!(
            "{}:{}",
            record.file().unwrap_or(target),
            record.line().unwrap_or(0)
        );
        // Informational lines (sleep and resume, display and session changes) are rare and each one matters: only
        // warnings and errors are held back.
        let held = if record.level() > log::Level::Warn {
            Some(0)
        } else {
            match self.sites.lock() {
                Ok(mut sites) => sites.allow(&site, std::time::Instant::now()),
                Err(_) => Some(0),
            }
        };
        let Some(held) = held else {
            return;
        };
        // A platform error can quote an address or a path with an id in it (an avatar's, say): ids are cut out.
        let mut text = record.args().to_string();
        if held > 0 {
            text.push_str(&format!(" ({held} more like it not logged)"));
        }
        let message = without_ids(&text);
        match record.level() {
            log::Level::Error => {
                tracing::error!(target: "cloudcord::platform", "{target}: {message}")
            }
            log::Level::Warn => {
                tracing::warn!(target: "cloudcord::platform", "{target}: {message}")
            }
            _ => tracing::info!(target: "cloudcord::platform", "{target}: {message}"),
        }
    }

    fn flush(&self) {}
}

/// `text` with every run of 15 or more digits (a Discord id) written as `<id>`.
fn without_ids(text: &str) -> std::borrow::Cow<'_, str> {
    const ID_DIGITS: usize = 15;
    let bytes = text.as_bytes();
    let mut run = 0;
    let has_id = bytes.iter().any(|byte| {
        run = if byte.is_ascii_digit() { run + 1 } else { 0 };
        run >= ID_DIGITS
    });
    if !has_id {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut digits = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if digits.len() >= ID_DIGITS {
            out.push_str("<id>");
        } else {
            out.push_str(&digits);
        }
        digits.clear();
        out.push(c);
    }
    if digits.len() >= ID_DIGITS {
        out.push_str("<id>");
    } else {
        out.push_str(&digits);
    }
    std::borrow::Cow::Owned(out)
}

/// Installs the global subscriber. Nothing is written until a file is open.
pub fn init(command_line: Option<File>) {
    if log::set_logger(&PLATFORM_LOG).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    if let Ok(mut sinks) = SINKS.lock() {
        COMMAND_LINE.store(command_line.is_some(), Ordering::Release);
        sinks.command_line = command_line;
    }
    let filter = filter_fn(|meta| {
        *meta.level() <= Level::DEBUG
            // libDF warns of clipping on every 10 ms hop over full scale, and DeepFilterNet's input is raised to the
            // level it works at, past full scale on loud syllables, then taken back down.
            && !meta.target().starts_with("df::")
            && (COMMAND_LINE.load(Ordering::Acquire)
                || ((DEBUG.load(Ordering::Acquire) || TESTER.load(Ordering::Acquire))
                    && ours(meta.target())))
    });
    let _ = tracing_subscriber::registry()
        .with(
            fmt::layer()
                .with_writer(Writer)
                .with_ansi(false)
                .with_filter(filter),
        )
        .try_init();
}

/// The `.log` files of a folder, newest first.
pub fn log_files(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "log"))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    found.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    found.into_iter().map(|(_, path)| path).collect()
}

/// A new `<prefix>-<seconds>.log` in `folder`; the files beyond the newest [`KEEP_FILES`] are removed. The stamp gets
/// a counter when a file of that second exists already (a tester file rotating fast).
fn new_file(folder: &Path, prefix: &str) -> Option<(File, PathBuf)> {
    std::fs::create_dir_all(folder).ok()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let path = (0..100)
        .map(|count| match count {
            0 => folder.join(format!("{prefix}-{stamp}.log")),
            _ => folder.join(format!("{prefix}-{stamp}-{count}.log")),
        })
        .find(|path| !path.exists())?;
    let file = File::create(&path).ok()?;
    for old in log_files(folder).into_iter().skip(KEEP_FILES) {
        let _ = std::fs::remove_file(old);
    }
    Some((file, path))
}

/// Switches the debug log file on: a new file in `folder`, the older ones beyond [`KEEP_FILES`] removed.
pub fn start_file(folder: &Path) -> Option<PathBuf> {
    let (file, path) = new_file(folder, "cloudcord-voice")?;
    let mut sinks = SINKS.lock().ok()?;
    sinks.debug = Some(file);
    DEBUG.store(true, Ordering::Release);
    drop(sinks);
    tracing::callsite::rebuild_interest_cache();
    Some(path)
}

/// A tester build's log, on from start to exit: the debug events of cloudcord's own crates in a new
/// `cloudcord-<seconds>.log` of `folder`, a new file every [`TESTER_FILE_BYTES`], the newest [`KEEP_FILES`] kept.
/// Addresses in it have no queries (`dc_http::redact`) and tokens are never logged. Lines can still name user ids
/// and the paths of requests (a channel or message id), so read a file before posting it publicly.
pub fn start_tester_file(folder: &Path) -> Option<PathBuf> {
    let (file, path) = new_file(folder, "cloudcord")?;
    let mut sinks = SINKS.lock().ok()?;
    sinks.tester = Some(TesterSink {
        folder: folder.to_owned(),
        file,
        written: 0,
    });
    TESTER.store(true, Ordering::Release);
    drop(sinks);
    tracing::callsite::rebuild_interest_cache();
    Some(path)
}

/// Switches the tester log off (Report a Bug's "Keep a log file" in a build that is not a tester build).
pub fn stop_tester_file() {
    TESTER.store(false, Ordering::Release);
    if let Ok(mut sinks) = SINKS.lock() {
        sinks.tester = None;
    }
    tracing::callsite::rebuild_interest_cache();
}

/// Whether this start keeps a log file: always in a tester build, otherwise when Report a Bug's switch (the
/// `logging.keep` storage key) is on.
pub fn keep_log() -> bool {
    crate::updater::tester_build()
        || crate::storage::get("logging.keep").is_some_and(|value| value.as_bool() == Some(true))
}

/// The folder of the tester log, when it is on.
pub fn tester_folder() -> Option<PathBuf> {
    SINKS
        .lock()
        .ok()?
        .tester
        .as_ref()
        .map(|sink| sink.folder.clone())
}

/// Switches it off and closes the file.
pub fn stop_file() {
    DEBUG.store(false, Ordering::Release);
    if let Ok(mut sinks) = SINKS.lock() {
        sinks.debug = None;
    }
    tracing::callsite::rebuild_interest_cache();
}

pub fn file_open() -> bool {
    DEBUG.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log line reaches a file without the query, fragment or credentials of any address in it, and a line without
    /// an address is written as it is.
    #[test]
    fn a_log_line_is_written_without_queries() {
        let line = b"WARN dc_http: cdn fetch failed: error sending request for url \
                     (https://media.example.com/a.gif?sig=secret#frag) /guilds/1/search\n";
        let safe = String::from_utf8(redacted(line).into_owned()).unwrap();
        assert_eq!(
            safe,
            "WARN dc_http: cdn fetch failed: error sending request for url \
             (https://media.example.com/a.gif) /guilds/1/search\n"
        );
        let plain = b"INFO app: voice connected\n";
        assert!(matches!(redacted(plain), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn platform_lines_lose_their_ids() {
        assert_eq!(
            without_ids("loading /avatars/123456789012345678/a.png failed after 350 ms"),
            "loading /avatars/<id>/a.png failed after 350 ms"
        );
        assert_eq!(without_ids("ends in 1234567890123456"), "ends in <id>");
        assert!(matches!(
            without_ids("device removed: 0x887a0005"),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn platform_warnings_pass_and_only_the_windows_platform_says_more() {
        use log::Log;
        let at = |level, target| {
            PLATFORM_LOG.enabled(&log::Metadata::builder().level(level).target(target).build())
        };
        assert!(at(log::Level::Error, "gpui::window"));
        assert!(at(log::Level::Warn, "gpui_windows::window"));
        assert!(at(log::Level::Info, "gpui_windows::platform"));
        assert!(!at(log::Level::Info, "gpui::window"));
        assert!(!at(log::Level::Debug, "gpui_windows::events"));
    }

    #[test]
    fn a_repeating_platform_line_is_written_once_per_interval_with_the_count_held_back() {
        let start = std::time::Instant::now();
        let mut limit = SiteLimit::new();
        assert_eq!(limit.allow("window.rs:10", start), Some(0));
        assert_eq!(limit.allow("window.rs:10", start + SITE_EVERY / 2), None);
        assert_eq!(limit.allow("window.rs:10", start + SITE_EVERY / 2), None);
        // Another call site is not held back by the first.
        assert_eq!(limit.allow("events.rs:20", start + SITE_EVERY / 2), Some(0));
        assert_eq!(limit.allow("window.rs:10", start + SITE_EVERY), Some(2));
        assert_eq!(limit.allow("window.rs:10", start + SITE_EVERY), None);
    }
}
