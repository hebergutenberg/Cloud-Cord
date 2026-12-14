//! The memory pressure of the whole system, as the official client reads it: a thread of its own reads
//! `GlobalMemoryStatusEx` every 10 seconds and takes the available physical memory as a percentage of all of it. Under
//! 5 % is critical, under 10 % moderate. A level is sent when the pressure begins or grows from moderate to critical,
//! and again every minute while it lasts; the end of the pressure sends nothing. The main view releases its caches by
//! level (`ui::memory_release`).

use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

/// Between two readings.
const POLL: Duration = Duration::from_secs(10);
/// A level that lasts is sent again after this many milliseconds.
const RESEND_MS: u64 = 60_000;
/// Under this percentage of the physical memory available: critical.
const CRITICAL_PERCENT: u64 = 5;
/// Under this one: moderate.
const MODERATE_PERCENT: u64 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Normal,
    Moderate,
    Critical,
}

/// The level for `available` of `total` bytes of physical memory. A failed reading or a total of zero is normal.
pub(crate) fn level(reading: Option<(u64, u64)>) -> Level {
    let Some((available, total)) = reading else {
        return Level::Normal;
    };
    if total == 0 {
        return Level::Normal;
    }
    // Integer and truncating, the product saturating, as the official reader computes it.
    let percent = available.saturating_mul(100) / total;
    if percent < CRITICAL_PERCENT {
        Level::Critical
    } else if percent < MODERATE_PERCENT {
        Level::Moderate
    } else {
        Level::Normal
    }
}

/// Whether `now` is sent after `previous` (the last reading's level), `since_sent_ms` after the last send (`None`
/// before the first).
pub(crate) fn sends(previous: Level, now: Level, since_sent_ms: Option<u64>) -> bool {
    if now == Level::Normal {
        return false;
    }
    previous == Level::Normal
        || (previous == Level::Moderate && now == Level::Critical)
        || since_sent_ms.is_none_or(|since| since >= RESEND_MS)
}

/// Starts the thread; the levels it sends come out of the receiver.
pub(crate) fn start() -> UnboundedReceiver<Level> {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let _ = std::thread::Builder::new()
        .name("memory-monitor".to_owned())
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut previous = Level::Normal;
            let mut sent: Option<std::time::Instant> = None;
            loop {
                std::thread::sleep(POLL);
                let now = level(reading());
                let since = sent.map(|at| at.elapsed().as_millis() as u64);
                if sends(previous, now, since) {
                    if sender.send(now).is_err() {
                        break;
                    }
                    sent = Some(std::time::Instant::now());
                }
                previous = now;
            }
        });
    receiver
}

/// Available and total physical memory, in bytes.
#[cfg(windows)]
fn reading() -> Option<(u64, u64)> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some((status.ullAvailPhys, status.ullTotalPhys))
}

/// Available and total physical memory, in bytes (`MemAvailable` and `MemTotal`).
#[cfg(not(windows))]
fn reading() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| {
                rest.trim()
                    .trim_end_matches("kB")
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .map(|kib| kib * 1024)
    };
    Some((field("MemAvailable:")?, field("MemTotal:")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn the_levels_follow_the_available_percentage() {
        assert_eq!(level(Some((GIB, 16 * GIB))), Level::Moderate);
        assert_eq!(level(Some((2 * GIB, 16 * GIB))), Level::Normal);
        // 0.799 GiB of 16: 4 % once truncated.
        assert_eq!(level(Some((GIB * 4 / 5, 16 * GIB))), Level::Critical);
        assert_eq!(level(Some((5, 100))), Level::Moderate);
        assert_eq!(level(Some((4, 100))), Level::Critical);
        assert_eq!(level(Some((9, 100))), Level::Moderate);
        assert_eq!(level(Some((10, 100))), Level::Normal);
    }

    #[test]
    fn a_failed_or_empty_reading_is_normal() {
        assert_eq!(level(None), Level::Normal);
        assert_eq!(level(Some((0, 0))), Level::Normal);
    }

    #[test]
    fn a_level_is_sent_when_it_begins_grows_or_lasts_a_minute() {
        use Level::*;
        assert!(sends(Normal, Moderate, None));
        assert!(sends(Normal, Critical, Some(1_000)));
        assert!(sends(Moderate, Critical, Some(10_000)));
        assert!(!sends(Moderate, Moderate, Some(10_000)));
        assert!(!sends(Critical, Moderate, Some(10_000)));
        assert!(!sends(Critical, Critical, Some(59_999)));
        assert!(sends(Critical, Critical, Some(60_000)));
        assert!(sends(Moderate, Moderate, Some(60_000)));
        assert!(!sends(Critical, Normal, Some(120_000)));
        assert!(!sends(Normal, Normal, None));
    }
}
