//! The same counters read from `/proc` on Linux. Times in `/proc/<pid>/stat` are in clock ticks of `USER_HZ`, which the
//! kernel fixes at 100 for user space on every architecture cloudcord builds for.

use std::collections::HashMap;

const USER_HZ: u64 = 100;

/// Fields after the `(comm)` of a `stat` line, so a name with spaces or parentheses cannot shift them.
fn stat_fields(text: &str) -> Vec<&str> {
    text.rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default()
}

/// User and system time of a `stat` file in milliseconds (fields 14 and 15, the 12th and 13th after the name).
fn stat_cpu_ms(path: &str) -> u64 {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let fields = stat_fields(&text);
    let ticks = |index: usize| {
        fields
            .get(index)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (ticks(11) + ticks(12)) * 1000 / USER_HZ
}

/// A `kB` line of `/proc/self/status`, in bytes.
fn status_bytes(status: &str, key: &str) -> u64 {
    status
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kib| kib * 1024)
}

/// Milliseconds since this process was created: `/proc/self` is made with the process.
pub fn since_process_start_ms() -> u64 {
    std::fs::metadata("/proc/self")
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|created| created.elapsed().ok())
        .map_or(0, |age| age.as_millis() as u64)
}

/// CPU time of the process, kernel and user together, in milliseconds.
pub fn cpu_ms() -> u64 {
    stat_cpu_ms("/proc/self/stat")
}

/// Kernel and user time of the calling thread in milliseconds.
pub fn thread_cpu_ms() -> u64 {
    stat_cpu_ms("/proc/thread-self/stat")
}

/// CPU milliseconds of every thread of the process by thread id, with its name.
pub fn thread_times() -> HashMap<u32, (u64, String)> {
    let mut out = HashMap::new();
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return out;
    };
    for task in tasks.flatten() {
        let Some(id) = task.file_name().to_str().and_then(|id| id.parse().ok()) else {
            continue;
        };
        let dir = task.path();
        let ms = stat_cpu_ms(&dir.join("stat").to_string_lossy());
        let name = std::fs::read_to_string(dir.join("comm"))
            .map(|name| name.trim_end().to_owned())
            .unwrap_or_default();
        out.insert(id, (ms, name));
    }
    out
}

/// Resident set, private (anonymous) resident bytes and the highest resident set the process has had. A kernel or
/// compatibility layer without `RssAnon` gives the private data size (`VmData`) instead, or failing that the size of
/// the anonymous mappings; one that keeps no peak gives the current resident set as the peak.
pub fn memory() -> (u64, u64, u64) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (0, 0, 0);
    };
    let resident = status_bytes(&status, "VmRSS");
    let private = [
        status_bytes(&status, "RssAnon"),
        status_bytes(&status, "VmData"),
    ]
    .into_iter()
    .find(|bytes| *bytes > 0)
    .unwrap_or_else(|| committed().2);
    (
        resident,
        private,
        status_bytes(&status, "VmHWM").max(resident),
    )
}

/// Private resident bytes: the anonymous resident pages (`RssAnon`).
pub fn private_working_set() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("RssAnon:"))
                .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        })
        .map_or(0, |kib| kib * 1024)
}

/// Threads in this process.
pub fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").map_or(0, |tasks| tasks.count())
}

/// One mapping of `/proc/self/smaps`: its size, resident bytes and what backs it.
struct Mapping {
    size: u64,
    rss: u64,
    executable: bool,
    file: Option<String>,
}

fn mappings() -> Vec<Mapping> {
    let Ok(text) = std::fs::read_to_string("/proc/self/smaps") else {
        return Vec::new();
    };
    let mut out: Vec<Mapping> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        if let Some((start, end)) = first.split_once('-')
            && let (Ok(start), Ok(end)) =
                (u64::from_str_radix(start, 16), u64::from_str_radix(end, 16))
        {
            let permissions = parts.next().unwrap_or("");
            let path = parts.nth(3).filter(|path| path.starts_with('/'));
            out.push(Mapping {
                size: end.saturating_sub(start),
                rss: 0,
                executable: permissions.contains('x'),
                file: path.map(str::to_owned),
            });
        } else if first == "Rss:"
            && let Some(last) = out.last_mut()
        {
            last.rss = parts
                .next()
                .and_then(|kib| kib.parse::<u64>().ok())
                .map_or(0, |kib| kib * 1024);
        }
    }
    out
}

/// Mapped bytes by kind: executable file mappings, other file mappings, anonymous memory.
pub fn committed() -> (u64, u64, u64) {
    let (mut image, mut mapped, mut private) = (0, 0, 0);
    for mapping in mappings() {
        match (&mapping.file, mapping.executable) {
            (Some(_), true) => image += mapping.size,
            (Some(_), false) => mapped += mapping.size,
            (None, _) => private += mapping.size,
        }
    }
    (image, mapped, private)
}

/// The resident set split by what backs it, as `megabytes name` lines: the largest files and private memory.
pub fn working_set_report() -> Vec<String> {
    let mut by_name: HashMap<String, u64> = HashMap::new();
    for mapping in mappings() {
        let name = mapping
            .file
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .unwrap_or("private")
            .to_owned();
        *by_name.entry(name).or_default() += mapping.rss;
    }
    let mut rows: Vec<(String, u64)> = by_name.into_iter().collect();
    rows.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    rows.into_iter()
        .take(16)
        .map(|(name, bytes)| format!("{:.1} {name}", bytes as f64 / 1048576.))
        .collect()
}

/// The C heap has no per-process summary here; the Rust heap's own counters are `heap()`.
pub fn heap_summary() -> (u64, u64) {
    (0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_is_read_past_a_name_with_spaces() {
        let fields = stat_fields("42 (a (b) c) S 1 2 3 4 5 6 7 8 9 10 250 50 0 0");
        assert_eq!(fields[0], "S");
        assert_eq!((fields[11], fields[12]), ("250", "50"));
    }

    #[test]
    fn the_process_counters_read_something() {
        assert!(threads() >= 1);
        assert!(!thread_times().is_empty());
        let (resident, private, peak) = memory();
        assert!(resident > 0 && private > 0 && peak >= resident);
        let (image, _, private) = committed();
        assert!(image > 0 && private > 0);
        assert!(!working_set_report().is_empty());
    }
}
