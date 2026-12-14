//! Capture-only sampling profiler for one thread of the process (the UI thread by default): `perf prof begin [tid]`
//! samples its stack every millisecond until `perf prof end`, which names the functions that held it most, as leaf
//! (where the thread was) and inclusive (anywhere on its stack). It tells what a thread does when its CPU time says it
//! is busy but nothing on screen changes.
//!
//! The thread is suspended, its registers copied and its stack unwound with the x64 unwind tables
//! (`RtlLookupFunctionEntry` / `RtlVirtualUnwind`) into a fixed array, then resumed: nothing allocates while it is
//! suspended, so a heap lock it holds cannot stall the sampler. Symbols come from the executable's PDB through dbghelp
//! once sampling ended.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// An x64 `CONTEXT` (1232 bytes, 16-byte aligned), read by offset.
#[repr(C, align(16))]
struct Context([u8; 1232]);

const CONTEXT_FLAGS: usize = 0x30;
const RSP: usize = 0x98;
const RIP: usize = 0xF8;
/// `CONTEXT_AMD64 | CONTEXT_CONTROL | CONTEXT_INTEGER`.
const CONTEXT_CONTROL_INTEGER: u32 = 0x0010_0001 | 0x0010_0002;
const THREAD_ACCESS: u32 = 0x0002 /* SUSPEND_RESUME */ | 0x0008 /* GET_CONTEXT */ | 0x0040 /* QUERY_INFORMATION */;
const DEPTH: usize = 32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn SuspendThread(thread: *mut c_void) -> u32;
    fn ResumeThread(thread: *mut c_void) -> u32;
    fn GetThreadContext(thread: *mut c_void, context: *mut Context) -> i32;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcess() -> *mut c_void;
    fn RtlLookupFunctionEntry(pc: u64, image_base: *mut u64, history: *mut c_void) -> *mut c_void;
    fn RtlVirtualUnwind(
        handler_type: u32,
        image_base: u64,
        pc: u64,
        function: *mut c_void,
        context: *mut Context,
        handler_data: *mut *mut c_void,
        establisher_frame: *mut u64,
        context_pointers: *mut c_void,
    ) -> *mut c_void;
}

#[link(name = "dbghelp")]
unsafe extern "system" {
    fn SymSetOptions(options: u32) -> u32;
    fn SymInitializeW(process: *mut c_void, search_path: *const u16, invade: i32) -> i32;
    fn SymFromAddrW(
        process: *mut c_void,
        address: u64,
        displacement: *mut u64,
        symbol: *mut u8,
    ) -> i32;
    fn SymCleanup(process: *mut c_void) -> i32;
}

fn read_u64(context: &Context, at: usize) -> u64 {
    u64::from_le_bytes(context.0[at..at + 8].try_into().unwrap_or_default())
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static STACKS: Mutex<Option<HashMap<Vec<u64>, u32>>> = Mutex::new(None);
static SAMPLER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// Starts sampling `thread` (the calling thread when `None`). A second begin while running is ignored.
pub fn begin(thread: Option<u32>) -> String {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return "prof: already running".to_owned();
    }
    let id = thread.unwrap_or_else(|| unsafe { GetCurrentThreadId() });
    let handle = unsafe { OpenThread(THREAD_ACCESS, 0, id) } as usize;
    if handle == 0 {
        RUNNING.store(false, Ordering::Release);
        return format!("prof: thread {id} could not be opened");
    }
    if let Ok(mut stacks) = STACKS.lock() {
        *stacks = Some(HashMap::new());
    }
    let sampler = std::thread::Builder::new()
        .name("perf-prof".to_owned())
        .spawn(move || {
            let thread = handle as *mut c_void;
            let mut frames = [0u64; DEPTH];
            while RUNNING.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
                let depth = sample(thread, &mut frames);
                if depth > 0
                    && let Ok(mut stacks) = STACKS.lock()
                    && let Some(stacks) = stacks.as_mut()
                {
                    *stacks.entry(frames[..depth].to_vec()).or_default() += 1;
                }
            }
            unsafe { CloseHandle(thread) };
        });
    match sampler {
        Ok(sampler) => {
            if let Ok(mut slot) = SAMPLER.lock() {
                *slot = Some(sampler);
            }
            format!("prof: sampling thread {id}")
        }
        Err(error) => {
            RUNNING.store(false, Ordering::Release);
            format!("prof: no sampler thread: {error}")
        }
    }
}

/// One stack of the suspended thread into `frames`, innermost first; how many frames. Allocates nothing.
fn sample(thread: *mut c_void, frames: &mut [u64; DEPTH]) -> usize {
    let mut context = Context([0; 1232]);
    context.0[CONTEXT_FLAGS..CONTEXT_FLAGS + 4]
        .copy_from_slice(&CONTEXT_CONTROL_INTEGER.to_le_bytes());
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return 0;
    }
    let mut depth = 0;
    if unsafe { GetThreadContext(thread, &mut context) } != 0 {
        while depth < DEPTH {
            let pc = read_u64(&context, RIP);
            if pc == 0 {
                break;
            }
            frames[depth] = pc;
            depth += 1;
            let mut image_base = 0u64;
            let function =
                unsafe { RtlLookupFunctionEntry(pc, &mut image_base, std::ptr::null_mut()) };
            if function.is_null() {
                // A leaf function without unwind data: its return address is at the top of the stack.
                let rsp = read_u64(&context, RSP);
                if rsp == 0 {
                    break;
                }
                let ret = unsafe { std::ptr::read_unaligned(rsp as *const u64) };
                context.0[RIP..RIP + 8].copy_from_slice(&ret.to_le_bytes());
                context.0[RSP..RSP + 8].copy_from_slice(&(rsp + 8).to_le_bytes());
                continue;
            }
            let mut handler_data = std::ptr::null_mut();
            let mut frame = 0u64;
            unsafe {
                RtlVirtualUnwind(
                    0,
                    image_base,
                    pc,
                    function,
                    &mut context,
                    &mut handler_data,
                    &mut frame,
                    std::ptr::null_mut(),
                )
            };
        }
    }
    unsafe { ResumeThread(thread) };
    depth
}

/// Stops sampling and names the functions that held the thread: `prof leaf:` and `prof incl:` lines, share of samples
/// and function, the `top` largest of each, then the `top` heaviest stacks cut to their first `cut` frames.
pub fn end(top: usize) -> Vec<String> {
    RUNNING.store(false, Ordering::Release);
    if let Ok(mut slot) = SAMPLER.lock()
        && let Some(sampler) = slot.take()
    {
        let _ = sampler.join();
    }
    let Some(stacks) = STACKS.lock().ok().and_then(|mut stacks| stacks.take()) else {
        return vec!["prof: not running".to_owned()];
    };
    let total: u32 = stacks.values().sum();
    if total == 0 {
        return vec!["prof: no samples".to_owned()];
    }
    let process = unsafe { GetCurrentProcess() };
    unsafe {
        // SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS
        SymSetOptions(0x2 | 0x4);
    }
    // The PDB sits beside the executable; the image names it without a folder.
    let search: Option<Vec<u16>> = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.as_os_str().to_owned()))
        .map(|dir| {
            use std::os::windows::ffi::OsStrExt;
            dir.encode_wide().chain([0]).collect()
        });
    unsafe {
        SymInitializeW(
            process,
            search
                .as_ref()
                .map_or(std::ptr::null(), |path| path.as_ptr()),
            1,
        );
    }
    let mut names: HashMap<u64, String> = HashMap::new();
    let mut name = |address: u64| -> String {
        names
            .entry(address)
            .or_insert_with(|| symbol(process, address))
            .clone()
    };
    let mut leaf: HashMap<String, u32> = HashMap::new();
    let mut inclusive: HashMap<String, u32> = HashMap::new();
    let mut paths: HashMap<String, u32> = HashMap::new();
    for (stack, count) in &stacks {
        let named: Vec<String> = stack.iter().map(|address| name(*address)).collect();
        if let Some(first) = named.first() {
            *leaf.entry(first.clone()).or_default() += count;
        }
        let mut seen = std::collections::HashSet::new();
        for function in &named {
            if seen.insert(function.as_str()) {
                *inclusive.entry(function.clone()).or_default() += count;
            }
        }
        let path: Vec<&str> = named
            .iter()
            .map(String::as_str)
            .filter(|function| !is_plumbing(function))
            .take(6)
            .collect();
        *paths.entry(path.join(" < ")).or_default() += count;
    }
    unsafe { SymCleanup(process) };
    let mut out = vec![format!("prof: samples={total}")];
    for (label, table) in [("leaf", &leaf), ("incl", &inclusive), ("path", &paths)] {
        let mut rows: Vec<(&String, &u32)> = table.iter().collect();
        rows.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (function, count) in rows.into_iter().take(top) {
            out.push(format!(
                "prof {label}: {:5.1}% {count} {function}",
                100. * f64::from(*count) / f64::from(total)
            ));
        }
    }
    out
}

/// Frames that say nothing about who asked for the work: the runtime, the allocator, the message loop.
fn is_plumbing(function: &str) -> bool {
    [
        "core::",
        "alloc::",
        "std::",
        "ntdll!",
        "KERNELBASE!",
        "kernel32!",
        "user32!",
        "win32u!",
        "hashbrown::",
        "<core::",
        "<alloc::",
        "<std::",
        "async_task::",
        "<async_task::",
    ]
    .iter()
    .any(|prefix| function.starts_with(prefix))
}

/// `module!function` for an address, or the bare address when dbghelp has no name for it.
fn symbol(process: *mut c_void, address: u64) -> String {
    const MAX_NAME: usize = 512;
    // SYMBOL_INFOW: 88 bytes, then the name; SizeOfStruct at 0, NameLen at 76, MaxNameLen at 80, Name at 84.
    let mut buffer = vec![0u8; 88 + 2 * MAX_NAME];
    buffer[0..4].copy_from_slice(&88u32.to_le_bytes());
    buffer[80..84].copy_from_slice(&(MAX_NAME as u32).to_le_bytes());
    let mut displacement = 0u64;
    if unsafe { SymFromAddrW(process, address, &mut displacement, buffer.as_mut_ptr()) } == 0 {
        return format!("{address:#x}");
    }
    let length =
        (u32::from_le_bytes(buffer[76..80].try_into().unwrap_or_default()) as usize).min(MAX_NAME);
    let units: Vec<u16> = buffer[84..84 + 2 * length]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}
