//! Capture-only performance counters for the perf harness steps: process memory, CPU time, thread count, the moments the
//! first content showed, frame-time statistics and cache sizes. Nothing here is built into a normal build.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
#[cfg(windows)]
use windows::Win32::Foundation::{FILETIME, HANDLE};
#[cfg(windows)]
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
#[cfg(windows)]
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
#[cfg(windows)]
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
#[cfg(windows)]
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetProcessTimes, GetThreadTimes,
};

#[cfg(not(windows))]
mod linux;
#[cfg(all(windows, target_arch = "x86_64"))]
pub mod prof;
#[cfg(not(windows))]
pub use linux::{
    committed, cpu_ms, heap_summary, memory, private_working_set, since_process_start_ms,
    thread_cpu_ms, thread_times, threads, working_set_report,
};

/// Milliseconds since the process started when the first messages were in, and when the loading screen was gone.
/// Zero until it happened.
pub static CONTENT_MS: AtomicU64 = AtomicU64::new(0);
pub static SPLASH_DONE_MS: AtomicU64 = AtomicU64::new(0);
/// The fonts loaded, the window opened and the gateway's READY applied, the same way.
pub static FONTS_MS: AtomicU64 = AtomicU64::new(0);
pub static WINDOW_MS: AtomicU64 = AtomicU64::new(0);
pub static READY_MS: AtomicU64 = AtomicU64::new(0);
/// Counts the bytes the Rust heap holds, so a run can tell its own allocations from what the graphics driver and the
/// system libraries keep in the process. Only the capture build uses it.
pub struct CountingAlloc;

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

static HEAP_LIVE: AtomicUsize = AtomicUsize::new(0);
static HEAP_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Bytes allocated so far by size: under 16 KiB, under 256 KiB, under 1 MiB, 1 MiB and more.
static CLASSES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn count_class(size: usize) {
    let class = match size {
        0..16_384 => 0,
        16_384..262_144 => 1,
        262_144..1_048_576 => 2,
        _ => 3,
    };
    CLASSES[class].fetch_add(size as u64, Ordering::Relaxed);
}

fn classes() -> String {
    let mb = |class: usize| CLASSES[class].load(Ordering::Relaxed) / 1_048_576;
    format!("alloc_mb=[{} {} {} {}]", mb(0), mb(1), mb(2), mb(3))
}

/// With `CLOUDCORD_HEAP_PROFILE=1` the allocator remembers a sample of live allocations with the stack that made
/// them: one for about every `INTERVAL` bytes allocated, and every allocation of at least that size, until it is
/// freed. A sample stands for `max(size, INTERVAL)` bytes.
const INTERVAL: usize = 32 * 1024;

static PROFILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

type SampleMap =
    std::sync::Mutex<Option<std::collections::HashMap<usize, (usize, std::backtrace::Backtrace)>>>;
static SAMPLES: SampleMap = std::sync::Mutex::new(None);

thread_local! {
    /// Set while the allocator itself allocates (the stack capture and the table), so that is not sampled again.
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CREDIT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Starts the heap profile when the environment asks for it.
pub fn start_heap_profile() {
    if std::env::var_os("CLOUDCORD_HEAP_PROFILE").is_some() {
        PROFILE.store(true, Ordering::Relaxed);
    }
}

fn track_big(pointer: *mut u8, size: usize) {
    if !PROFILE.load(Ordering::Relaxed) {
        return;
    }
    let weight = if size >= INTERVAL {
        size
    } else {
        let due = CREDIT
            .try_with(|credit| {
                let total = credit.get() + size;
                if total >= INTERVAL {
                    credit.set(total - INTERVAL);
                    true
                } else {
                    credit.set(total);
                    false
                }
            })
            .unwrap_or(false);
        if !due {
            return;
        }
        INTERVAL
    };
    if INSIDE
        .try_with(|inside| inside.replace(true))
        .unwrap_or(true)
    {
        return;
    }
    let stack = std::backtrace::Backtrace::force_capture();
    if let Ok(mut samples) = SAMPLES.lock() {
        samples
            .get_or_insert_with(Default::default)
            .insert(pointer as usize, (weight, stack));
    }
    let _ = INSIDE.try_with(|inside| inside.set(false));
}

fn untrack_big(pointer: *mut u8, _size: usize) {
    if !PROFILE.load(Ordering::Relaxed) {
        return;
    }
    if INSIDE
        .try_with(|inside| inside.replace(true))
        .unwrap_or(true)
    {
        return;
    }
    if let Ok(mut samples) = SAMPLES.lock()
        && let Some(samples) = samples.as_mut()
    {
        drop(samples.remove(&(pointer as usize)));
    }
    let _ = INSIDE.try_with(|inside| inside.set(false));
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let now = HEAP_LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            HEAP_PEAK.fetch_max(now, Ordering::Relaxed);
            count_class(layout.size());
            track_big(pointer, layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            let now = HEAP_LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            HEAP_PEAK.fetch_max(now, Ordering::Relaxed);
            count_class(layout.size());
            track_big(pointer, layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        untrack_big(pointer, layout.size());
        unsafe { System.dealloc(pointer, layout) };
        HEAP_LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        untrack_big(pointer, layout.size());
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if moved.is_null() {
            track_big(pointer, layout.size());
        } else {
            HEAP_LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            let now = HEAP_LIVE.fetch_add(new_size, Ordering::Relaxed) + new_size;
            HEAP_PEAK.fetch_max(now, Ordering::Relaxed);
            count_class(new_size);
            track_big(moved, new_size);
        }
        moved
    }
}

/// The sampled live allocations grouped by the first frames of the stack that made them, largest first:
/// `bytes x samples: frame < frame < frame`. Empty unless the heap profile is on.
pub fn big_allocations() -> Vec<String> {
    let entries: Vec<(usize, String)> = {
        let Ok(samples) = SAMPLES.lock() else {
            return Vec::new();
        };
        let Some(samples) = samples.as_ref() else {
            return Vec::new();
        };
        let _ = INSIDE.try_with(|inside| inside.set(true));
        let rendered = samples
            .values()
            .map(|(weight, stack)| (*weight, stack.to_string()))
            .collect();
        let _ = INSIDE.try_with(|inside| inside.set(false));
        rendered
    };
    let _ = INSIDE.try_with(|inside| inside.set(true));
    // `CLOUDCORD_HEAP_DEPTH`: how many frames name a group (6), more to tell apart the callers of a shared helper.
    let depth = std::env::var("CLOUDCORD_HEAP_DEPTH")
        .ok()
        .and_then(|depth| depth.parse().ok())
        .unwrap_or(6);
    let mut groups: std::collections::HashMap<String, (usize, usize)> = Default::default();
    for (size, text) in entries {
        let frames: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("at "))
            .map(|line| line.split_once(':').map_or(line, |(_, rest)| rest).trim())
            .filter(|frame| {
                !(frame.starts_with("cloudcord::perf::")
                    || frame.starts_with("<cloudcord::perf::")
                    || frame.starts_with("alloc::")
                    || frame.starts_with("core::")
                    || frame.starts_with("std::")
                    || frame.starts_with("<alloc::")
                    || frame.starts_with("<core::")
                    || frame.starts_with("<std::")
                    || frame.starts_with("hashbrown::")
                    || frame.starts_with("__rust")
                    || frame.starts_with("<hashbrown::")
                    || frame.starts_with("_RNv")
                    || frame.starts_with("<indexmap::")
                    || frame.starts_with("<serde_json::value::")
                    || frame.starts_with("<[indexmap::")
                    || frame.starts_with("<T as"))
            })
            .take(depth)
            .collect();
        let entry = groups.entry(frames.join(" < ")).or_default();
        entry.0 += size;
        entry.1 += 1;
    }
    let mut rows: Vec<(String, (usize, usize))> = groups.into_iter().collect();
    rows.sort_by_key(|(_, (bytes, _))| std::cmp::Reverse(*bytes));
    let lines = rows
        .into_iter()
        .take(40)
        .map(|(stack, (bytes, count))| format!("{bytes} x{count}: {stack}"))
        .collect();
    let _ = INSIDE.try_with(|inside| inside.set(false));
    lines
}

/// The working set split by what backs it: the largest mapped modules, files and private memory, as
/// `megabytes kind name` lines. Tells the process's own memory from what the system libraries and the driver keep.
#[cfg(windows)]
pub fn working_set_report() -> Vec<String> {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    use windows::Win32::System::ProcessStatus::{GetMappedFileNameW, QueryWorkingSet};
    let process = unsafe { GetCurrentProcess() };
    // Every committed region: start, size, kind (0 private, 1 image, 2 mapped).
    let mut regions: Vec<(usize, usize, u8)> = Vec::new();
    let mut address = 0usize;
    loop {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let read = unsafe {
            VirtualQuery(
                Some(address as *const _),
                &mut info,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if read == 0 {
            break;
        }
        if info.State == MEM_COMMIT {
            let kind = if info.Type == MEM_IMAGE {
                1
            } else if info.Type == MEM_MAPPED {
                2
            } else {
                0
            };
            regions.push((info.BaseAddress as usize, info.RegionSize, kind));
        }
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= address {
            break;
        }
        address = next;
    }
    let mut buffer = vec![0usize; 1 << 21];
    let bytes = (buffer.len() * std::mem::size_of::<usize>()) as u32;
    if unsafe { QueryWorkingSet(process, buffer.as_mut_ptr().cast(), bytes) }.is_err() {
        return vec!["working set query failed".to_owned()];
    }
    let count = buffer[0].min(buffer.len() - 1);
    let mut by_name: std::collections::HashMap<String, usize> = Default::default();
    let mut names: std::collections::HashMap<usize, String> = Default::default();
    for flags in &buffer[1..=count] {
        let page = (flags >> 12) << 12;
        let at = regions.partition_point(|region| region.0 + region.1 <= page);
        let Some(&(base, _, kind)) = regions.get(at).filter(|region| region.0 <= page) else {
            continue;
        };
        let name = match kind {
            0 => "private".to_owned(),
            _ => names
                .entry(base)
                .or_insert_with(|| {
                    let mut path = [0u16; 512];
                    let length = unsafe { GetMappedFileNameW(process, base as *const _, &mut path) }
                        as usize;
                    let text = String::from_utf16_lossy(&path[..length]);
                    let file = text.rsplit('\\').next().unwrap_or("").to_owned();
                    if file.is_empty() {
                        if kind == 1 {
                            "image".to_owned()
                        } else {
                            "mapped".to_owned()
                        }
                    } else {
                        file
                    }
                })
                .clone(),
        };
        *by_name.entry(name).or_default() += 4096;
    }
    let mut rows: Vec<(String, usize)> = by_name.into_iter().collect();
    rows.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    rows.into_iter()
        .take(16)
        .map(|(name, bytes)| format!("{:.1} {name}", bytes as f64 / 1048576.))
        .collect()
}

/// Heap and working set at named moments of the start, read by `perf start`.
static CHECKPOINTS: std::sync::Mutex<Vec<(&'static str, usize, u64, u64)>> =
    std::sync::Mutex::new(Vec::new());

pub fn checkpoint(name: &'static str) {
    let (working, _, _) = memory();
    if let Ok(mut list) = CHECKPOINTS.lock() {
        list.push((name, heap().0, working, since_process_start_ms()));
    }
}

pub fn checkpoints() -> String {
    let Ok(list) = CHECKPOINTS.lock() else {
        return String::new();
    };
    list.iter()
        .map(|(name, heap, working, ms)| {
            format!("cp_{name}_ms={ms} cp_{name}_heap={heap} cp_{name}_ws={working}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bytes the Rust heap holds now, and its high-water mark.
pub fn heap() -> (usize, usize) {
    (
        HEAP_LIVE.load(Ordering::Relaxed),
        HEAP_PEAK.load(Ordering::Relaxed),
    )
}

/// Committed bytes of the address space by kind: executable images, mapped files and sections, private memory. The
/// first three are the committed totals; the last is the largest private regions, `size@kind`.
#[cfg(windows)]
pub fn committed() -> (u64, u64, u64) {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    let (mut image, mut mapped, mut private) = (0u64, 0u64, 0u64);
    let mut address = 0usize;
    loop {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let read = unsafe {
            VirtualQuery(
                Some(address as *const _),
                &mut info,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if read == 0 {
            break;
        }
        if info.State == MEM_COMMIT {
            let size = info.RegionSize as u64;
            if info.Type == MEM_IMAGE {
                image += size;
            } else if info.Type == MEM_MAPPED {
                mapped += size;
            } else {
                private += size;
            }
        }
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= address {
            break;
        }
        address = next;
    }
    (image, mapped, private)
}

/// Whether this run is a perf measurement (its script starts with `perf`): it behaves as the app does where a capture
/// build would keep something only for later captures.
static MEASURING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn measuring() -> bool {
    MEASURING.load(Ordering::Relaxed)
}

pub fn set_measuring(script: &str) {
    MEASURING.store(script.trim_start().starts_with("perf"), Ordering::Relaxed);
}

/// Root renders so far: the count between two samples says whether an idle window keeps redrawing.
pub static RENDERS: AtomicU64 = AtomicU64::new(0);

/// Time spent building the main view's element tree (`Root::render`) and its message rows, and how many of each, so a
/// frame's cost can be split into what the app builds and what the framework lays out and paints.
pub static BUILD_NS: AtomicU64 = AtomicU64::new(0);
pub static BUILD_COUNT: AtomicU64 = AtomicU64::new(0);
pub static ROWS_NS: AtomicU64 = AtomicU64::new(0);
pub static ROWS_COUNT: AtomicU64 = AtomicU64::new(0);

/// Adds the time from its creation to its drop to a pair of counters.
pub struct Timer {
    started: std::time::Instant,
    nanos: &'static AtomicU64,
    count: &'static AtomicU64,
}

impl Timer {
    /// Times one `Root::render`.
    pub fn build() -> Self {
        Self::on(&BUILD_NS, &BUILD_COUNT)
    }

    /// Times one message row.
    pub fn row() -> Self {
        Self::on(&ROWS_NS, &ROWS_COUNT)
    }

    fn on(nanos: &'static AtomicU64, count: &'static AtomicU64) -> Self {
        Self {
            started: std::time::Instant::now(),
            nanos,
            count,
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.nanos
            .fetch_add(self.started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

/// The counters so far as (renders, ms in renders, rows, ms in rows).
pub fn build_totals() -> (u64, f64, u64, f64) {
    (
        BUILD_COUNT.load(Ordering::Relaxed),
        BUILD_NS.load(Ordering::Relaxed) as f64 / 1e6,
        ROWS_COUNT.load(Ordering::Relaxed),
        ROWS_NS.load(Ordering::Relaxed) as f64 / 1e6,
    )
}

/// Whether the run asked for the behaviour a fix replaced (`CLOUDCORD_PERF_LEGACY=members,blink,badge`), so a
/// before and an after can be measured with one binary.
pub fn legacy(name: &str) -> bool {
    static LIST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LIST.get_or_init(|| std::env::var("CLOUDCORD_PERF_LEGACY").unwrap_or_default())
        .split(',')
        .any(|item| item == name)
}

static TALLIES: std::sync::Mutex<std::collections::BTreeMap<&'static str, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Counts one occurrence of `name`; `perf ticks` reports each name's rate as `why_<name>_per_s`.
pub fn tally(name: &'static str) {
    *TALLIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(name)
        .or_default() += 1;
}

/// Counts one occurrence under `<what>@<file>:<line>` of the caller's caller: which line of the program woke a view.
pub fn tally_at(what: &'static str, at: &'static std::panic::Location<'static>) {
    static NAMES: std::sync::Mutex<
        std::collections::BTreeMap<(&'static str, &'static str, u32), &'static str>,
    > = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let name = *NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry((what, at.file(), at.line()))
        .or_insert_with(|| {
            let file = at.file().rsplit(['/', '\\']).next().unwrap_or_default();
            Box::leak(format!("{what}@{file}:{}", at.line()).into_boxed_str())
        });
    tally(name);
}

pub fn tallies() -> std::collections::BTreeMap<&'static str, u64> {
    TALLIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(windows)]
fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// Milliseconds since this process was created, from the operating system's own creation time.
#[cfg(windows)]
pub fn since_process_start_ms() -> u64 {
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let started = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if started.is_err() {
        return 0;
    }
    let now = ticks(unsafe { GetSystemTimeAsFileTime() });
    now.saturating_sub(ticks(created)) / 10_000
}

/// Records `slot` once, the first time it is asked.
pub fn mark(slot: &AtomicU64) {
    if slot.load(Ordering::Relaxed) == 0 {
        slot.store(since_process_start_ms().max(1), Ordering::Relaxed);
    }
}

/// CPU time of the process, kernel and user together, in milliseconds.
#[cfg(windows)]
pub fn cpu_ms() -> u64 {
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .is_err()
    {
        return 0;
    }
    (ticks(kernel) + ticks(user)) / 10_000
}

/// Kernel and user time of the calling thread in milliseconds (the harness runs on the UI thread, so this is the UI
/// thread's share of `cpu_ms`).
#[cfg(windows)]
pub fn thread_cpu_ms() -> u64 {
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .is_err()
    {
        return 0;
    }
    (ticks(kernel) + ticks(user)) / 10_000
}

/// CPU milliseconds of every thread of the process by thread id, with the name it gave itself (empty when it has none).
#[cfg(windows)]
pub fn thread_times() -> std::collections::HashMap<u32, (u64, String)> {
    use windows::Win32::System::Threading::{
        GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };
    let mut out = std::collections::HashMap::new();
    let process = unsafe { GetCurrentProcessId() };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return out;
    };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Thread32First(snapshot, &mut entry) }.is_ok();
    while more {
        if entry.th32OwnerProcessID == process
            && let Ok(thread) =
                unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID) }
        {
            let (mut created, mut exit, mut kernel, mut user) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            if unsafe { GetThreadTimes(thread, &mut created, &mut exit, &mut kernel, &mut user) }
                .is_ok()
            {
                let name = unsafe { GetThreadDescription(thread) }
                    .ok()
                    .map(|name| unsafe { name.to_string().unwrap_or_default() })
                    .unwrap_or_default();
                out.insert(
                    entry.th32ThreadID,
                    ((ticks(kernel) + ticks(user)) / 10_000, name),
                );
            }
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(thread) };
        }
        more = unsafe { Thread32Next(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(HANDLE(snapshot.0)) };
    out
}

static THREAD_BASE: std::sync::Mutex<Option<std::collections::HashMap<u32, (u64, String)>>> =
    std::sync::Mutex::new(None);

/// CPU cycles of every thread of the process by thread id. Thread times move in scheduler ticks (15.6 ms), so a thread
/// that wakes briefly and often shows 0 ms; its cycles still count.
#[cfg(windows)]
fn thread_cycles() -> std::collections::HashMap<u32, u64> {
    use windows::Win32::System::Threading::{OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> i32;
    }
    let mut out = std::collections::HashMap::new();
    let process = unsafe { GetCurrentProcessId() };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return out;
    };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Thread32First(snapshot, &mut entry) }.is_ok();
    while more {
        if entry.th32OwnerProcessID == process
            && let Ok(thread) =
                unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID) }
        {
            let mut cycles = 0u64;
            if unsafe { QueryThreadCycleTime(thread, &mut cycles) } != 0 {
                out.insert(entry.th32ThreadID, cycles);
            }
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(thread) };
        }
        more = unsafe { Thread32Next(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(HANDLE(snapshot.0)) };
    out
}

#[cfg(not(windows))]
fn thread_cycles() -> std::collections::HashMap<u32, u64> {
    std::collections::HashMap::new()
}

/// Context switches of every thread of the process by thread id: how often each was woken, however little it did.
/// From `NtQuerySystemInformation(SystemProcessInformation)`, whose x64 records are a `SYSTEM_PROCESS_INFORMATION` of
/// 0x100 bytes (the process id at 0x50) followed by its threads' `SYSTEM_THREAD_INFORMATION` of 0x50 bytes each (the
/// thread id at 0x30, the context switches at 0x40).
#[cfg(all(windows, target_pointer_width = "64"))]
fn thread_switches() -> std::collections::HashMap<u32, u32> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(
            class: u32,
            buffer: *mut u8,
            length: u32,
            returned: *mut u32,
        ) -> i32;
    }
    const SYSTEM_PROCESS_INFORMATION: u32 = 5;
    const PROCESS_RECORD: usize = 0x100;
    const THREAD_RECORD: usize = 0x50;
    let mut out = std::collections::HashMap::new();
    let process = u64::from(unsafe { GetCurrentProcessId() });
    let mut buffer = vec![0u8; 4 << 20];
    let mut returned = 0u32;
    loop {
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut returned,
            )
        };
        // STATUS_INFO_LENGTH_MISMATCH: the list grew; try again with more room.
        if status == 0xC000_0004_u32 as i32 && buffer.len() < 64 << 20 {
            buffer = vec![0u8; buffer.len() * 2];
            continue;
        }
        if status != 0 {
            return out;
        }
        break;
    }
    let read_u32 =
        |at: usize| u32::from_le_bytes(buffer[at..at + 4].try_into().unwrap_or_default());
    let read_u64 =
        |at: usize| u64::from_le_bytes(buffer[at..at + 8].try_into().unwrap_or_default());
    let mut at = 0usize;
    while at + PROCESS_RECORD <= buffer.len() {
        let next = read_u32(at) as usize;
        let threads = read_u32(at + 4) as usize;
        if read_u64(at + 0x50) == process {
            for index in 0..threads {
                let thread = at + PROCESS_RECORD + index * THREAD_RECORD;
                if thread + THREAD_RECORD > buffer.len() {
                    break;
                }
                out.insert(read_u64(thread + 0x30) as u32, read_u32(thread + 0x40));
            }
            break;
        }
        if next == 0 {
            break;
        }
        at += next;
    }
    out
}

#[cfg(not(all(windows, target_pointer_width = "64")))]
fn thread_switches() -> std::collections::HashMap<u32, u32> {
    std::collections::HashMap::new()
}

/// The thread of the process, other than the calling one, woken most often during `probe`.
pub fn busiest_waker(probe: std::time::Duration) -> Option<u32> {
    let before = thread_switches();
    std::thread::sleep(probe);
    let me = current_thread_id();
    thread_switches()
        .into_iter()
        .filter(|(id, _)| *id != me)
        .max_by_key(|(id, count)| count.saturating_sub(before.get(id).copied().unwrap_or(0)))
        .map(|(id, _)| id)
}

#[cfg(windows)]
fn current_thread_id() -> u32 {
    unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
}

#[cfg(not(windows))]
fn current_thread_id() -> u32 {
    0
}

static SWITCH_BASE: std::sync::Mutex<Option<std::collections::HashMap<u32, u32>>> =
    std::sync::Mutex::new(None);

/// The threads woken most often since `perf threads begin`, as `id:name=switches`.
fn switches_report(begin: bool, names: &std::collections::HashMap<u32, (u64, String)>) -> String {
    let now = thread_switches();
    let Ok(mut base) = SWITCH_BASE.lock() else {
        return String::new();
    };
    if begin {
        *base = Some(now);
        return String::new();
    }
    let Some(before) = base.take() else {
        return String::new();
    };
    let mut woken: Vec<(u32, u32)> = now
        .into_iter()
        .map(|(id, count)| {
            (
                count.saturating_sub(before.get(&id).copied().unwrap_or(0)),
                id,
            )
        })
        .filter(|(count, _)| *count > 0)
        .collect();
    woken.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let total: u64 = woken.iter().map(|(count, _)| u64::from(*count)).sum();
    let mut line = format!(" total_switches={total} by_switches=[");
    for (count, id) in woken.iter().take(16) {
        let name = names.get(id).map_or("", |(_, name)| name.as_str());
        line.push_str(&format!("{id}:{name}={count}; "));
    }
    line.push(']');
    line
}

static CYCLE_BASE: std::sync::Mutex<Option<std::collections::HashMap<u32, u64>>> =
    std::sync::Mutex::new(None);

/// The threads that used the most cycles since `perf threads begin`, as `id:name=Mcycles`.
fn cycles_report(begin: bool, names: &std::collections::HashMap<u32, (u64, String)>) -> String {
    let now = thread_cycles();
    let Ok(mut base) = CYCLE_BASE.lock() else {
        return String::new();
    };
    if begin {
        *base = Some(now);
        return String::new();
    }
    let Some(before) = base.take() else {
        return String::new();
    };
    let mut used: Vec<(u64, u32)> = now
        .into_iter()
        .map(|(id, cycles)| {
            (
                cycles.saturating_sub(before.get(&id).copied().unwrap_or(0)),
                id,
            )
        })
        .filter(|(cycles, _)| *cycles > 0)
        .collect();
    used.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let total: u64 = used.iter().map(|(cycles, _)| cycles).sum();
    let mut line = format!(" total_mcycles={} by_cycles=[", total / 1_000_000);
    for (cycles, id) in used.iter().take(12) {
        let name = names.get(id).map_or("", |(_, name)| name.as_str());
        line.push_str(&format!("{id}:{name}={:.1}M; ", *cycles as f64 / 1e6));
    }
    line.push(']');
    line
}

/// `perf threads begin` remembers every thread's CPU time; `perf threads end` says which threads used the most since.
pub fn threads_report(begin: bool) -> String {
    let now = thread_times();
    let cycles = cycles_report(begin, &now) + &switches_report(begin, &now);
    let Ok(mut base) = THREAD_BASE.lock() else {
        return String::new();
    };
    if begin {
        *base = Some(now);
        return "threads: baseline taken".to_owned();
    }
    let Some(before) = base.take() else {
        return "threads: no baseline".to_owned();
    };
    let mut used: Vec<(u64, u32, String)> = now
        .into_iter()
        .map(|(id, (ms, name))| {
            (
                ms.saturating_sub(before.get(&id).map_or(0, |(old, _)| *old)),
                id,
                name,
            )
        })
        .filter(|(ms, _, _)| *ms > 0)
        .collect();
    used.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let total: u64 = used.iter().map(|(ms, _, _)| ms).sum();
    let mut line = format!("threads: total_cpu_ms={total} top=[");
    for (ms, id, name) in used.iter().take(8) {
        line.push_str(&format!("{id}:{name}={ms}ms; "));
    }
    line.push(']');
    line.push_str(&cycles);
    line
}

/// Working set, private bytes and the most private bytes the process has had.
#[cfg(windows)]
pub fn memory() -> (u64, u64, u64) {
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let read = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if read.is_err() {
        return (0, 0, 0);
    }
    // The pagefile usage of a process is its private (committed) bytes.
    (
        counters.WorkingSetSize as u64,
        counters.PagefileUsage as u64,
        counters.PeakPagefileUsage as u64,
    )
}

/// Bytes of the working set that are private to the process (`PrivateWorkingSetSize`).
#[cfg(windows)]
pub fn private_working_set() -> u64 {
    use windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let read = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    if read.is_err() {
        return 0;
    }
    counters.PrivateWorkingSetSize as u64
}

/// Threads in this process.
#[cfg(windows)]
pub fn threads() -> usize {
    let process = unsafe { GetCurrentProcessId() };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return 0;
    };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut count = 0;
    let mut more = unsafe { Thread32First(snapshot, &mut entry) }.is_ok();
    while more {
        if entry.th32OwnerProcessID == process {
            count += 1;
        }
        more = unsafe { Thread32Next(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(HANDLE(snapshot.0)) };
    count
}

pub use crate::mem_size::Size;

/// Median, 95th percentile and worst of `samples`, in milliseconds, with the count over `limit`.
pub fn summary(samples: &mut [f64], limit: f64) -> String {
    if samples.is_empty() {
        return "n=0".to_owned();
    }
    samples.sort_by(f64::total_cmp);
    let at = |share: f64| samples[((samples.len() - 1) as f64 * share).round() as usize];
    let over = samples.iter().filter(|value| **value > limit).count();
    format!(
        "n={} median_ms={:.2} p95_ms={:.2} worst_ms={:.2} over_{limit:.1}ms={over}",
        samples.len(),
        at(0.5),
        at(0.95),
        samples[samples.len() - 1],
    )
}

/// The heaps of the process: bytes committed and bytes handed out, all heaps together (`HeapSummary`).
#[cfg(windows)]
pub fn heap_summary() -> (u64, u64) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Memory::{GetProcessHeaps, HEAP_SUMMARY, HeapSummary};
    let mut heaps = vec![HANDLE::default(); 64];
    let count = unsafe { GetProcessHeaps(&mut heaps) } as usize;
    let (mut committed, mut allocated) = (0u64, 0u64);
    for heap in heaps.iter().take(count.min(heaps.len())) {
        let mut summary = HEAP_SUMMARY {
            cb: std::mem::size_of::<HEAP_SUMMARY>() as u32,
            ..Default::default()
        };
        if unsafe { HeapSummary(*heap, 0, &mut summary) }.as_bool() {
            committed += summary.cbCommitted as u64;
            allocated += summary.cbAllocated as u64;
        }
    }
    (committed, allocated)
}

/// `perf watch begin` / `perf watch end`: what the private bytes were made of at their highest point in between,
/// sampled every 10 ms on a thread of its own.
static WATCH: std::sync::Mutex<
    Option<(
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<String>,
    )>,
> = std::sync::Mutex::new(None);

pub fn watch_begin() {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let handle = std::thread::spawn(move || {
        let mut best = 0u64;
        let mut last = 0u64;
        let mut series = Vec::new();
        let mut line = String::new();
        while !flag.load(Ordering::Relaxed) {
            let (_, private, _) = memory();
            if private.abs_diff(last) > 8 * 1024 * 1024 {
                last = private;
                let (heap_committed, heap_allocated) = heap_summary();
                series.push(format!(
                    "{}ms:{}/{}/{}/{} {}",
                    since_process_start_ms(),
                    private >> 20,
                    heap_committed >> 20,
                    heap_allocated >> 20,
                    HEAP_LIVE.load(Ordering::Relaxed) >> 20,
                    classes()
                ));
            }
            if private > best + 4 * 1024 * 1024 {
                best = private;
                let (heap_committed, heap_allocated) = heap_summary();
                let (image, mapped, committed_private) = committed();
                line = format!(
                    "private={private} rust_live={} heap_committed={heap_committed} heap_allocated={heap_allocated} commit_private={committed_private} commit_mapped={mapped} commit_image={image}",
                    HEAP_LIVE.load(Ordering::Relaxed)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        format!(
            "{line} | series private/heap_committed/heap_allocated/rust MB: {}",
            series.join(" ")
        )
    });
    if let Ok(mut slot) = WATCH.lock() {
        *slot = Some((stop, handle));
    }
}

pub fn watch_end() -> String {
    let Some((stop, handle)) = WATCH.lock().ok().and_then(|mut slot| slot.take()) else {
        return "not watching".to_owned();
    };
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reads_the_percentiles() {
        let mut values: Vec<f64> = (1..=100).map(f64::from).collect();
        let line = summary(&mut values, 50.);
        assert!(line.contains("n=100"));
        assert!(line.contains("worst_ms=100.00"));
        assert!(line.contains("over_50.0ms=50"));
    }

    #[test]
    fn counters_read_something() {
        let (working, private, _) = memory();
        assert!(working > 0 && private > 0);
        assert!(threads() >= 1);
    }
}
