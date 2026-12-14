//! A breakdown of the process's memory and threads, appended to a file when the app is started with `--mem-report`
//! (or `CLOUDCORD_MEM_REPORT=1`): before the window opens, when the main view is built, 5 and 20 seconds later, then
//! every minute. It holds the process counters, the heaps, the address space by kind, the large private allocations
//! outside the heaps and thread stacks, the threads with the processor time each used since the last report, the
//! largest loaded modules, and what each cache and store holds (`ui::mem_report`). It names no account, person,
//! server or message: only counts, bytes, thread names and module file names.
//!
//! Each row says how it was counted: `exact` (the bytes the container holds, counted by the container), `estimate`
//! (a close measure, such as the length of a serialized body), `shallow` (elements at their own size, without the
//! strings and lists they point to) or `count` (elements only).

use crate::mem_size::Size;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::Duration;

/// How often the report is written once the app has settled.
pub(crate) const PERIOD: Duration = Duration::from_secs(60);

/// Private allocations at least this large are listed one by one.
const LISTED_BLOCK: u64 = 1 << 20;

/// How many of the largest loaded modules are listed.
const LISTED_MODULES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Accuracy {
    Exact,
    Estimate,
    Shallow,
    Count,
}

impl Accuracy {
    fn label(self) -> &'static str {
        match self {
            Accuracy::Exact => "exact",
            Accuracy::Estimate => "estimate",
            Accuracy::Shallow => "shallow",
            Accuracy::Count => "count",
        }
    }
}

/// One cache or store of the report.
pub(crate) struct Row {
    pub name: &'static str,
    pub size: Size,
    pub accuracy: Accuracy,
    /// Breakdown sub-row or non-heap (e.g. file-backed) row (printed, excluded from heap `counted above`).
    pub detail: bool,
}

/// Where the report goes when it was asked for: `mem-report.txt` in the app's data folder.
pub(crate) fn requested_path() -> Option<PathBuf> {
    let asked = std::env::args().any(|arg| arg == "--mem-report")
        || std::env::var("CLOUDCORD_MEM_REPORT").as_deref() == Ok("1");
    if !asked {
        return None;
    }
    // The reports count their seconds from the first time this is asked, just before the window opens.
    uptime_secs();
    Some(crate::storage::data_dir()?.join("mem-report.txt"))
}

/// Appends one report to `path`; `stage` says when it was taken.
pub(crate) fn write(path: &std::path::Path, rows: &[Row], unfocused: bool, stage: &str) {
    let text = render(&process(), rows, unfocused, uptime_secs(), stage);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(text.as_bytes());
    }
}

fn uptime_secs() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs()
}

/// What a private allocation is, as far as the process can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockKind {
    /// A segment or large block of one of the process heaps.
    Heap,
    /// A thread's stack (it holds a guard page).
    Stack,
    /// Anything else: graphics driver memory, buffers mapped by system libraries, direct allocations.
    Other,
}

/// One private allocation (all regions sharing an allocation base).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Block {
    pub committed: u64,
    /// Of `committed`, the pages in the working set that are not shared: what the private working set counts.
    pub resident: u64,
    /// The protections of its committed regions, combined (`PAGE_*` flags).
    pub protect: u32,
    pub kind: BlockKind,
}

/// The threads that share a name and a start module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ThreadGroup {
    pub name: String,
    pub module: String,
    pub count: usize,
    /// Processor time (kernel and user) used since the previous report, all threads of the group together.
    pub cpu_ms: u64,
    /// The most any one thread of the group used since the previous report.
    pub busiest_ms: u64,
}

/// The process as the system sees it, in bytes.
#[derive(Default, Debug)]
pub(crate) struct Process {
    pub working_set: u64,
    /// The part of the working set private to the process.
    pub private_working_set: u64,
    pub private: u64,
    pub peak_private: u64,
    /// Bytes the process heaps have committed and handed out (`HeapSummary`), the Rust heap among them.
    pub heap_committed: u64,
    pub heap_allocated: u64,
    pub heaps: usize,
    /// Committed address space by kind.
    pub image: u64,
    pub mapped: u64,
    pub private_committed: u64,
    /// Private committed allocations (by allocation base) by size: at least 16 MiB, 1 to 16 MiB, 256 KiB to 1 MiB,
    /// smaller; count and bytes each.
    pub private_by_size: [Size; 4],
    /// Private allocations by kind: heaps, thread stacks, other.
    pub private_by_kind: [Size; 3],
    /// Private allocations of at least [`LISTED_BLOCK`] that are neither heap nor stack, largest first.
    pub large_other: Vec<Block>,
    pub threads: usize,
    pub thread_groups: Vec<ThreadGroup>,
    /// Milliseconds since the previous report, the base of the threads' processor share.
    pub cpu_window_ms: u64,
    /// The largest loaded modules: file name and mapped size.
    pub modules: Vec<(String, u64)>,
    /// The private working set by where its pages are: [`WsPart`] by part, then the modules whose written pages
    /// count most, largest first.
    pub ws_parts: [u64; 5],
    /// Each process heap's committed and allocated bytes, the default (Rust) heap first.
    pub heap_list: Vec<(u64, u64)>,
    pub ws_modules: Vec<(String, u64)>,
    /// Address space held without memory behind it (reserved, not committed): all of it, then per allocation that
    /// holds at least [`LISTED_RESERVE`], largest first.
    pub reserved: u64,
    pub large_reserves: Vec<Reserve>,
}

/// An allocation that reserves more address space than it commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reserve {
    pub reserved: u64,
    pub committed: u64,
    pub kind: ReserveKind,
}

/// What reserves the address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReserveKind {
    Heap,
    Stack,
    /// A mapped view (a section larger than what was touched).
    Mapped,
    Other,
}

/// The smallest reservation listed on its own.
pub(crate) const LISTED_RESERVE: u64 = 16 << 20;

/// The reservations of at least [`LISTED_RESERVE`], largest first, those of one size and kind together.
fn large_reserves(all: impl Iterator<Item = Reserve>) -> Vec<Reserve> {
    let mut listed: Vec<Reserve> = all
        .filter(|reserve| reserve.reserved >= LISTED_RESERVE)
        .collect();
    listed.sort_by_key(|reserve| std::cmp::Reverse(reserve.reserved));
    listed
}

/// Where a page of the private working set is, as [`Process::ws_parts`] orders them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WsPart {
    /// A written (copied) page of a loaded module.
    Image = 0,
    /// A private page of a mapped view.
    Mapped,
    Heap,
    Stack,
    /// Any other private allocation.
    Other,
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1_048_576.)
}

fn protection(protect: u32) -> String {
    const NAMES: [(u32, &str); 9] = [
        (0x01, "noaccess"),
        (0x02, "r"),
        (0x04, "rw"),
        (0x08, "wcopy"),
        (0x20, "rx"),
        (0x40, "rwx"),
        (0x100, "guard"),
        (0x200, "nocache"),
        (0x400, "writecombine"),
    ];
    let names: Vec<&str> = NAMES
        .iter()
        .filter(|(flag, _)| protect & flag != 0)
        .map(|(_, name)| *name)
        .collect();
    if names.is_empty() {
        format!("{protect:#x}")
    } else {
        names.join("+")
    }
}

/// The text of one report.
pub(crate) fn render(
    process: &Process,
    rows: &[Row],
    unfocused: bool,
    uptime: u64,
    stage: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "== memory report, {stage}, {uptime} s after start, window {}\n",
        if unfocused { "unfocused" } else { "focused" }
    ));
    out.push_str(&format!(
        "process: private {} (peak {}), working set {} (private {}), threads {}\n",
        mib(process.private),
        mib(process.peak_private),
        mib(process.working_set),
        mib(process.private_working_set),
        process.threads
    ));
    out.push_str(&format!(
        "heaps (exact): {} heaps, committed {}, allocated {}, committed but free {}\n",
        process.heaps,
        mib(process.heap_committed),
        mib(process.heap_allocated),
        mib(process
            .heap_committed
            .saturating_sub(process.heap_allocated))
    ));
    if !process.heap_list.is_empty() {
        let listed: Vec<String> = process
            .heap_list
            .iter()
            .map(|(committed, allocated)| format!("{}/{}", mib(*allocated), mib(*committed)))
            .collect();
        out.push_str(&format!(
            "heaps allocated/committed, the process heap first: {}\n",
            listed.join(", ")
        ));
    }
    out.push_str(&format!(
        "address space (exact): images {}, mapped {}, private {}\n",
        mib(process.image),
        mib(process.mapped),
        mib(process.private_committed)
    ));
    if process.reserved > 0 {
        let listed: Vec<String> = process
            .large_reserves
            .iter()
            .map(|reserve| {
                format!(
                    "{} {} ({} committed)",
                    mib(reserve.reserved),
                    match reserve.kind {
                        ReserveKind::Heap => "heap",
                        ReserveKind::Stack => "stack",
                        ReserveKind::Mapped => "mapped",
                        ReserveKind::Other => "other",
                    },
                    mib(reserve.committed)
                )
            })
            .collect();
        out.push_str(&format!(
            "reserved without memory behind it (exact): {}; allocations holding 16 MiB or more: {}
",
            mib(process.reserved),
            if listed.is_empty() {
                "none".to_string()
            } else {
                listed.join(", ")
            }
        ));
    }
    let labels = [">=16MiB", "1-16MiB", "256KiB-1MiB", "<256KiB"];
    let by_size: Vec<String> = labels
        .iter()
        .zip(process.private_by_size.iter())
        .map(|(label, size)| format!("{label} {} in {}", mib(size.bytes as u64), size.items))
        .collect();
    out.push_str(&format!(
        "private allocations by size (exact): {}\n",
        by_size.join(", ")
    ));
    let [heap, stack, other] = process.private_by_kind;
    out.push_str(&format!(
        "private allocations by kind (exact): heaps {} in {}, thread stacks {} in {}, other {} in {}\n",
        mib(heap.bytes as u64),
        heap.items,
        mib(stack.bytes as u64),
        stack.items,
        mib(other.bytes as u64),
        other.items
    ));
    if process.ws_parts.iter().any(|bytes| *bytes > 0) {
        let [image, mapped, heap, stack, other] = process.ws_parts;
        out.push_str(&format!(
            "private working set by place (exact): module pages {}, mapped {}, heaps {}, thread stacks {}, other {}\n",
            mib(image),
            mib(mapped),
            mib(heap),
            mib(stack),
            mib(other)
        ));
        let listed: Vec<String> = process
            .ws_modules
            .iter()
            .map(|(name, bytes)| format!("{name} {}", mib(*bytes)))
            .collect();
        out.push_str(&format!(
            "private working set in modules: {}\n",
            listed.join(", ")
        ));
    }
    if !process.large_other.is_empty() {
        let listed: Vec<String> = process
            .large_other
            .iter()
            .map(|block| {
                format!(
                    "{} {} ({} in the working set)",
                    mib(block.committed),
                    protection(block.protect),
                    mib(block.resident)
                )
            })
            .collect();
        out.push_str(&format!(
            "other private allocations of 1 MiB or more: {}\n",
            listed.join(", ")
        ));
    }
    if !process.thread_groups.is_empty() {
        out.push_str(&format!(
            "threads by processor time over the last {} ms (name | start module: count, total ms, busiest ms):\n",
            process.cpu_window_ms
        ));
        for group in &process.thread_groups {
            let share = if process.cpu_window_ms == 0 {
                0.
            } else {
                group.cpu_ms as f64 * 100. / process.cpu_window_ms as f64
            };
            out.push_str(&format!(
                "  {:<28} | {:<24} x{:<3} {:>7} ms {:>6.2}% busiest {} ms\n",
                group.name, group.module, group.count, group.cpu_ms, share, group.busiest_ms
            ));
        }
    }
    if !process.modules.is_empty() {
        let listed: Vec<String> = process
            .modules
            .iter()
            .map(|(name, bytes)| format!("{name} {}", mib(*bytes)))
            .collect();
        out.push_str(&format!("largest modules: {}\n", listed.join(", ")));
    }
    let mut counted = 0u64;
    for row in rows {
        if !row.detail {
            counted += row.size.bytes as u64;
        }
        out.push_str(&format!(
            "  {:<32} {:>8} items {:>12} ({})\n",
            row.name,
            row.size.items,
            mib(row.size.bytes as u64),
            row.accuracy.label()
        ));
    }
    out.push_str(&format!(
        "counted above: {}; heap allocated but not counted: {}; private outside the heaps: {}\n\n",
        mib(counted),
        mib(process.heap_allocated.saturating_sub(counted)),
        mib(process.private.saturating_sub(process.heap_committed))
    ));
    out
}

#[cfg(windows)]
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationThread(
        thread: windows::Win32::Foundation::HANDLE,
        class: u32,
        info: *mut core::ffi::c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

#[cfg(windows)]
pub(crate) fn process() -> Process {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Memory::{
        GetProcessHeap, GetProcessHeaps, HEAP_SUMMARY, HeapLock, HeapSummary, HeapUnlock, HeapWalk,
        MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_GUARD,
        PROCESS_HEAP_ENTRY, VirtualQuery,
    };
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetThreadDescription, GetThreadTimes, OpenThread,
        THREAD_QUERY_INFORMATION,
    };

    fn allocation_base(address: usize) -> Option<usize> {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let read = unsafe {
            VirtualQuery(
                Some(address as *const _),
                &mut info,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        (read != 0).then_some(info.AllocationBase as usize)
    }

    let mut process = Process::default();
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
    if read.is_ok() {
        process.working_set = counters.WorkingSetSize as u64;
        // The pagefile usage of a process is its private (committed) bytes.
        process.private = counters.PagefileUsage as u64;
        process.peak_private = counters.PeakPagefileUsage as u64;
        process.private_working_set = counters.PrivateWorkingSetSize as u64;
    }

    let mut heaps = vec![HANDLE::default(); 64];
    let count = unsafe { GetProcessHeaps(&mut heaps) } as usize;
    let heaps = &heaps[..count.min(heaps.len())];
    process.heaps = heaps.len();
    // A heap's handle is the base of its first segment.
    let mut heap_bases: std::collections::HashSet<usize> =
        heaps.iter().map(|heap| heap.0 as usize).collect();
    let default_heap_handle = unsafe { GetProcessHeap() }.ok();
    for heap in heaps {
        let mut summary = HEAP_SUMMARY {
            cb: std::mem::size_of::<HEAP_SUMMARY>() as u32,
            ..Default::default()
        };
        if unsafe { HeapSummary(*heap, 0, &mut summary) }.as_bool() {
            process.heap_committed += summary.cbCommitted as u64;
            process.heap_allocated += summary.cbAllocated as u64;
            let entry = (summary.cbCommitted as u64, summary.cbAllocated as u64);
            if Some(*heap) == default_heap_handle {
                process.heap_list.insert(0, entry);
            } else {
                process.heap_list.push(entry);
            }
        }
    }
    // The default heap (the Rust heap) is walked for its further segments and the large blocks it took straight from
    // the system. Nothing may be allocated during the walk, so the addresses go into room set aside before it.
    if let Ok(default_heap) = unsafe { GetProcessHeap() } {
        const ROOM: usize = 16_384;
        const PROCESS_HEAP_REGION: u16 = 0x0001;
        const PROCESS_HEAP_ENTRY_BUSY: u16 = 0x0004;
        let mut found: Vec<usize> = Vec::with_capacity(ROOM);
        if unsafe { HeapLock(default_heap) }.is_ok() {
            let mut entry = PROCESS_HEAP_ENTRY::default();
            while unsafe { HeapWalk(default_heap, &mut entry) }.is_ok() {
                let region = entry.wFlags & PROCESS_HEAP_REGION != 0;
                let large =
                    entry.wFlags & PROCESS_HEAP_ENTRY_BUSY != 0 && entry.cbData as u64 >= 1 << 18;
                if (region || large) && found.len() < ROOM {
                    found.push(entry.lpData as usize);
                }
            }
            let _ = unsafe { HeapUnlock(default_heap) };
        }
        heap_bases.extend(found.into_iter().filter_map(allocation_base));
    }

    // Private committed bytes by allocation, so a few large blocks (graphics driver heaps, big buffers) show apart
    // from the many small ones.
    let mut private_blocks: std::collections::HashMap<usize, Block> = Default::default();
    let mut regions: Vec<(
        usize,
        usize,
        windows::Win32::System::Memory::PAGE_TYPE,
        usize,
    )> = Vec::with_capacity(8192);
    // Reserved bytes by allocation, and whether the allocation is a mapped view.
    let mut reserves: std::collections::HashMap<usize, (u64, bool)> = Default::default();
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
            regions.push((
                info.BaseAddress as usize,
                info.RegionSize,
                info.Type,
                info.AllocationBase as usize,
            ));
            let size = info.RegionSize as u64;
            if info.Type == MEM_IMAGE {
                process.image += size;
            } else if info.Type == MEM_MAPPED {
                process.mapped += size;
            } else {
                process.private_committed += size;
                let block = private_blocks
                    .entry(info.AllocationBase as usize)
                    .or_insert(Block {
                        committed: 0,
                        resident: 0,
                        protect: 0,
                        kind: BlockKind::Other,
                    });
                block.committed += size;
                block.protect |= info.Protect.0;
                if info.Protect.0 & PAGE_GUARD.0 != 0 {
                    block.kind = BlockKind::Stack;
                }
            }
        }
        if info.State == MEM_RESERVE {
            let size = info.RegionSize as u64;
            process.reserved += size;
            let held = reserves.entry(info.AllocationBase as usize).or_default();
            held.0 += size;
            held.1 = info.Type == MEM_MAPPED;
        }
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= address {
            break;
        }
        address = next;
    }
    for (base, block) in private_blocks.iter_mut() {
        if heap_bases.contains(base) {
            block.kind = BlockKind::Heap;
        }
    }
    process.large_reserves = large_reserves(reserves.iter().map(|(base, &(reserved, mapped))| {
        let block = private_blocks.get(base);
        Reserve {
            reserved,
            committed: block.map_or(0, |block| block.committed),
            kind: match block.map(|block| block.kind) {
                _ if mapped => ReserveKind::Mapped,
                Some(BlockKind::Heap) => ReserveKind::Heap,
                Some(BlockKind::Stack) => ReserveKind::Stack,
                _ if heap_bases.contains(base) => ReserveKind::Heap,
                _ => ReserveKind::Other,
            },
        }
    }));
    let own = unsafe { GetCurrentProcessId() };
    let modules = snapshot_modules(own);

    // Which committed pages count in the private working set: in the working set and not shared.
    let resident = private_resident(&regions);
    let mut by_module: std::collections::HashMap<usize, u64> = Default::default();
    for ((_, _, kind, alloc_base), bytes) in regions.iter().zip(resident) {
        if bytes == 0 {
            continue;
        }
        if *kind == MEM_IMAGE {
            process.ws_parts[WsPart::Image as usize] += bytes;
            let module = modules
                .iter()
                .position(|(_, base, size)| {
                    *alloc_base >= *base && *alloc_base < base + *size as usize
                })
                .unwrap_or(usize::MAX);
            *by_module.entry(module).or_default() += bytes;
        } else if *kind == MEM_MAPPED {
            process.ws_parts[WsPart::Mapped as usize] += bytes;
        } else if let Some(block) = private_blocks.get_mut(alloc_base) {
            block.resident += bytes;
            let part = match block.kind {
                BlockKind::Heap => WsPart::Heap,
                BlockKind::Stack => WsPart::Stack,
                BlockKind::Other => WsPart::Other,
            };
            process.ws_parts[part as usize] += bytes;
        }
    }
    let mut ws_modules: Vec<(String, u64)> = by_module
        .into_iter()
        .map(|(index, bytes)| {
            let name = modules
                .get(index)
                .map(|(name, _, _)| name.clone())
                .unwrap_or_else(|| "?".to_string());
            (name, bytes)
        })
        .collect();
    ws_modules.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    ws_modules.truncate(LISTED_MODULES);
    process.ws_modules = ws_modules;

    process.private_by_size = by_size(private_blocks.values().map(|block| block.committed));
    process.private_by_kind = by_kind(private_blocks.values());
    process.large_other = large_other(private_blocks.values());

    let mut threads: Vec<(String, String, u32, u64)> = Vec::new();
    if let Ok(snapshot) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) } {
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = unsafe { Thread32First(snapshot, &mut entry) }.is_ok();
        while more {
            if entry.th32OwnerProcessID == own {
                process.threads += 1;
                if let Ok(thread) =
                    unsafe { OpenThread(THREAD_QUERY_INFORMATION, false, entry.th32ThreadID) }
                {
                    let name = unsafe { GetThreadDescription(thread) }
                        .ok()
                        .map(|text| {
                            let name = unsafe { text.to_string() }.unwrap_or_default();
                            unsafe {
                                windows::Win32::Foundation::LocalFree(Some(
                                    windows::Win32::Foundation::HLOCAL(text.0.cast()),
                                ))
                            };
                            name
                        })
                        .unwrap_or_default();
                    let mut start = 0usize;
                    // ThreadQuerySetWin32StartAddress
                    unsafe {
                        NtQueryInformationThread(
                            thread,
                            9,
                            (&mut start as *mut usize).cast(),
                            std::mem::size_of::<usize>() as u32,
                            std::ptr::null_mut(),
                        )
                    };
                    let module = modules
                        .iter()
                        .find(|(_, base, size)| start >= *base && start < base + *size as usize)
                        .map(|(name, _, _)| name.clone())
                        .unwrap_or_else(|| "?".to_string());
                    let mut times = [windows::Win32::Foundation::FILETIME::default(); 4];
                    let [created, exited, kernel, user] = &mut times;
                    let cpu_ms = if unsafe { GetThreadTimes(thread, created, exited, kernel, user) }
                        .is_ok()
                    {
                        (filetime(kernel) + filetime(user)) / 10_000
                    } else {
                        0
                    };
                    threads.push((name, module, entry.th32ThreadID, cpu_ms));
                    let _ = unsafe { CloseHandle(thread) };
                }
            }
            more = unsafe { Thread32Next(snapshot, &mut entry) }.is_ok();
        }
        let _ = unsafe { CloseHandle(snapshot) };
    }
    let (groups, window_ms) = group_threads(threads);
    process.thread_groups = groups;
    process.cpu_window_ms = window_ms;
    let mut largest: Vec<(String, u64)> = modules
        .into_iter()
        .map(|(name, _, size)| (name, size as u64))
        .collect();
    largest.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    largest.truncate(LISTED_MODULES);
    process.modules = largest;
    process
}

#[cfg(windows)]
fn filetime(time: &windows::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// For each committed region `(base, size, ..)`, the bytes of its pages that are in the working set and not shared
/// (`QueryWorkingSetEx`: valid bit 0, shared bit 15).
#[cfg(windows)]
fn private_resident<T, U>(regions: &[(usize, usize, T, U)]) -> Vec<u64> {
    use windows::Win32::System::ProcessStatus::QueryWorkingSetEx;
    use windows::Win32::System::Threading::GetCurrentProcess;
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Page {
        address: usize,
        attributes: usize,
    }
    const PAGE: usize = 4096;
    const BATCH: usize = 1 << 16;
    let mut out = vec![0u64; regions.len()];
    let mut batch: Vec<(usize, Page)> = Vec::with_capacity(BATCH);
    let flush = |batch: &mut Vec<(usize, Page)>, out: &mut Vec<u64>| {
        if batch.is_empty() {
            return;
        }
        let mut pages: Vec<Page> = batch.iter().map(|(_, page)| *page).collect();
        let read = unsafe {
            QueryWorkingSetEx(
                GetCurrentProcess(),
                pages.as_mut_ptr().cast(),
                (pages.len() * std::mem::size_of::<Page>()) as u32,
            )
        };
        if read.is_ok() {
            for ((region, _), page) in batch.iter().zip(&pages) {
                let valid = page.attributes & 1 != 0;
                let shared = page.attributes & (1 << 15) != 0;
                if valid && !shared {
                    out[*region] += PAGE as u64;
                }
            }
        }
        batch.clear();
    };
    for (index, (base, size, _, _)) in regions.iter().enumerate() {
        let mut address = *base;
        while address < base + size {
            batch.push((
                index,
                Page {
                    address,
                    attributes: 0,
                },
            ));
            if batch.len() == BATCH {
                flush(&mut batch, &mut out);
            }
            address += PAGE;
        }
    }
    flush(&mut batch, &mut out);
    out
}

/// The loaded modules: file name, base and size.
#[cfg(windows)]
fn snapshot_modules(own: u32) -> Vec<(String, usize, u32)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    };
    let mut modules = Vec::new();
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, own) }) else {
        return modules;
    };
    let mut entry = MODULEENTRY32W {
        dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Module32FirstW(snapshot, &mut entry) }.is_ok();
    while more {
        let len = entry
            .szModule
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szModule.len());
        modules.push((
            String::from_utf16_lossy(&entry.szModule[..len]),
            entry.modBaseAddr as usize,
            entry.modBaseSize,
        ));
        more = unsafe { Module32NextW(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    modules
}

#[cfg(not(windows))]
pub(crate) fn process() -> Process {
    Process::default()
}

/// Groups threads `(name, start module, id, processor ms so far)` by name and module, with the processor time each
/// used since the previous call, busiest first; also returns the milliseconds since that call.
fn group_threads(threads: Vec<(String, String, u32, u64)>) -> (Vec<ThreadGroup>, u64) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;
    static PREVIOUS: Mutex<Option<(Instant, HashMap<u32, u64>)>> = Mutex::new(None);
    let now = Instant::now();
    let mut previous = PREVIOUS.lock().unwrap_or_else(|poison| poison.into_inner());
    let (since, before) = previous.take().unwrap_or((now, HashMap::new()));
    let current: HashMap<u32, u64> = threads.iter().map(|(_, _, id, ms)| (*id, *ms)).collect();
    let used = threads
        .into_iter()
        .map(|(name, module, id, ms)| {
            let used = ms.saturating_sub(before.get(&id).copied().unwrap_or(0));
            (name, module, used)
        })
        .collect();
    *previous = Some((now, current));
    (
        group_used(used),
        now.duration_since(since).as_millis() as u64,
    )
}

/// Groups `(name, start module, processor ms used)` by name and module, busiest group first.
fn group_used(used: Vec<(String, String, u64)>) -> Vec<ThreadGroup> {
    let mut groups: Vec<ThreadGroup> = Vec::new();
    for (name, module, ms) in used {
        let name = if name.is_empty() {
            "(unnamed)".to_string()
        } else {
            name
        };
        match groups
            .iter_mut()
            .find(|group| group.name == name && group.module == module)
        {
            Some(group) => {
                group.count += 1;
                group.cpu_ms += ms;
                group.busiest_ms = group.busiest_ms.max(ms);
            }
            None => groups.push(ThreadGroup {
                name,
                module,
                count: 1,
                cpu_ms: ms,
                busiest_ms: ms,
            }),
        }
    }
    groups.sort_by(|a, b| {
        b.cpu_ms
            .cmp(&a.cpu_ms)
            .then(b.count.cmp(&a.count))
            .then(a.name.cmp(&b.name))
    });
    groups
}

/// Allocation sizes sorted into the report's four classes.
fn by_size(blocks: impl Iterator<Item = u64>) -> [Size; 4] {
    let mut classes = [Size::default(); 4];
    for bytes in blocks {
        let class = match bytes {
            16_777_216.. => 0,
            1_048_576..16_777_216 => 1,
            262_144..1_048_576 => 2,
            _ => 3,
        };
        classes[class].add(1, bytes as usize);
    }
    classes
}

/// Allocations by kind: heaps, stacks, other.
fn by_kind<'a>(blocks: impl Iterator<Item = &'a Block>) -> [Size; 3] {
    let mut kinds = [Size::default(); 3];
    for block in blocks {
        let kind = match block.kind {
            BlockKind::Heap => 0,
            BlockKind::Stack => 1,
            BlockKind::Other => 2,
        };
        kinds[kind].add(1, block.committed as usize);
    }
    kinds
}

/// The allocations of at least [`LISTED_BLOCK`] that are neither heap nor stack, largest first.
fn large_other<'a>(blocks: impl Iterator<Item = &'a Block>) -> Vec<Block> {
    let mut large: Vec<Block> = blocks
        .filter(|block| block.kind == BlockKind::Other && block.committed >= LISTED_BLOCK)
        .copied()
        .collect();
    large.sort_by_key(|block| std::cmp::Reverse(block.committed));
    large
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocations_fall_into_their_size_class() {
        let classes = by_size([20 << 20, 2 << 20, 512 << 10, 4096, 16 << 20].into_iter());
        assert_eq!(
            classes[0],
            Size {
                items: 2,
                bytes: (20 << 20) + (16 << 20)
            }
        );
        assert_eq!(
            classes[1],
            Size {
                items: 1,
                bytes: 2 << 20
            }
        );
        assert_eq!(
            classes[2],
            Size {
                items: 1,
                bytes: 512 << 10
            }
        );
        assert_eq!(
            classes[3],
            Size {
                items: 1,
                bytes: 4096
            }
        );
    }

    #[test]
    fn reservations_of_sixteen_mib_or_more_are_listed_largest_first() {
        let reserve = |mib: u64, kind| Reserve {
            reserved: mib << 20,
            committed: 1 << 20,
            kind,
        };
        let listed = large_reserves(
            [
                reserve(15, ReserveKind::Stack),
                reserve(32, ReserveKind::Heap),
                reserve(1024, ReserveKind::Other),
                reserve(16, ReserveKind::Mapped),
            ]
            .into_iter(),
        );
        let sizes: Vec<u64> = listed
            .iter()
            .map(|reserve| reserve.reserved >> 20)
            .collect();
        assert_eq!(sizes, [1024, 32, 16]);
    }

    #[test]
    fn only_large_allocations_outside_heaps_and_stacks_are_listed() {
        let block = |mib: u64, kind| Block {
            committed: mib << 20,
            resident: 0,
            protect: 0x04,
            kind,
        };
        let blocks = [
            block(3, BlockKind::Other),
            block(12, BlockKind::Other),
            block(40, BlockKind::Heap),
            block(2, BlockKind::Stack),
            Block {
                committed: 4096,
                resident: 0,
                protect: 0x04,
                kind: BlockKind::Other,
            },
        ];
        let listed = large_other(blocks.iter());
        assert_eq!(
            listed.iter().map(|b| b.committed >> 20).collect::<Vec<_>>(),
            [12, 3]
        );
        let kinds = by_kind(blocks.iter());
        assert_eq!(kinds[0].bytes, 40 << 20);
        assert_eq!(kinds[1].items, 1);
        assert_eq!(kinds[2].items, 3);
    }

    #[test]
    fn threads_group_by_name_and_module_busiest_first() {
        let used = vec![
            ("worker".into(), "app.exe".into(), 5),
            ("".into(), "driver.dll".into(), 40),
            ("worker".into(), "app.exe".into(), 7),
            ("worker".into(), "other.dll".into(), 1),
        ];
        let groups = group_used(used);
        assert_eq!(groups[0].name, "(unnamed)");
        assert_eq!(groups[0].cpu_ms, 40);
        assert_eq!(
            (groups[1].count, groups[1].cpu_ms, groups[1].busiest_ms),
            (2, 12, 7)
        );
        assert_eq!(groups[2].module, "other.dll");
    }

    #[test]
    fn the_report_names_rows_and_what_is_left_over() {
        let process = Process {
            private: 300 << 20,
            heap_committed: 120 << 20,
            heap_allocated: 100 << 20,
            large_other: vec![Block {
                committed: 12 << 20,
                resident: 3 << 20,
                protect: 0x404,
                kind: BlockKind::Other,
            }],
            ..Default::default()
        };
        let rows = [
            Row {
                name: "images.decoded",
                size: Size {
                    items: 3,
                    bytes: 40 << 20,
                },
                accuracy: Accuracy::Exact,
                detail: false,
            },
            Row {
                name: "images.encoded",
                size: Size {
                    items: 5,
                    bytes: 10 << 20,
                },
                accuracy: Accuracy::Exact,
                detail: false,
            },
            Row {
                name: "images.encoded.cells",
                size: Size {
                    items: 2,
                    bytes: 4 << 20,
                },
                accuracy: Accuracy::Exact,
                detail: true,
            },
            Row {
                name: "images.encoded.drawn",
                size: Size {
                    items: 2,
                    bytes: 4 << 20,
                },
                accuracy: Accuracy::Exact,
                detail: true,
            },
            Row {
                name: "images.encoded.not_drawn",
                size: Size {
                    items: 1,
                    bytes: 2 << 20,
                },
                accuracy: Accuracy::Exact,
                detail: true,
            },
        ];
        let text = render(&process, &rows, true, 61, "periodic");
        assert!(text.contains("periodic, 61 s after start, window unfocused"));
        assert!(text.contains("images.decoded"));
        assert!(text.contains("images.encoded.cells"));
        assert!(text.contains("(exact)"));
        assert!(text.contains("12.0 MiB rw+writecombine (3.0 MiB in the working set)"));
        assert!(text.contains("counted above: 50.0 MiB"));
        assert!(text.contains("heap allocated but not counted: 50.0 MiB"));
        assert!(text.contains("private outside the heaps: 180.0 MiB"));
    }
}
