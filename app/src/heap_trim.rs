//! Gives the free pages of the process heaps back to the system. Rust's allocator here is `System`, which is the
//! process heap (`HeapAlloc`); the C and C++ libraries and the system DLLs allocate from the same heap or from heaps of
//! their own. A heap keeps the pages it once committed after the blocks on them are freed, so memory used for a moment
//! (a decode, a parse, a screen that was left) stays counted against the process. The official client runs a thread
//! named `malloc-trim` that asks every heap of the process to decommit its free pages, `HeapSetInformation(NULL,
//! HeapOptimizeResources)`, every 5 seconds, unconditionally; this is the same thread. A release of caches
//! ([`wake`]) runs the call at once, so what was just freed leaves without waiting for the next tick.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Between two calls.
const INTERVAL: Duration = Duration::from_secs(5);

/// Calls made, their total and their longest time in microseconds.
static CALLS: AtomicU64 = AtomicU64::new(0);
static TOTAL_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
static THREAD: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();

/// Starts the thread, once.
pub(crate) fn start() {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("heaptrim") {
        return;
    }
    #[cfg(windows)]
    {
        if THREAD.get().is_some() {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("malloc-trim".to_owned())
            .stack_size(64 * 1024)
            .spawn(|| {
                windows_impl::lower_priority();
                loop {
                    // An early `wake` ends the wait; a spurious wake-up only trims sooner.
                    std::thread::park_timeout(INTERVAL);
                    let started = std::time::Instant::now();
                    windows_impl::optimize_heaps();
                    let us = started.elapsed().as_micros() as u64;
                    CALLS.fetch_add(1, Ordering::Relaxed);
                    TOTAL_US.fetch_add(us, Ordering::Relaxed);
                    LONGEST_US.fetch_max(us, Ordering::Relaxed);
                }
            });
        if let Ok(handle) = spawned {
            let _ = THREAD.set(handle.thread().clone());
        }
    }
}

/// Runs the call now on the thread, not on the caller's.
pub(crate) fn wake() {
    #[cfg(windows)]
    if let Some(thread) = THREAD.get() {
        thread.unpark();
    }
}

/// The calls so far, for the perf harness.
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub(crate) fn stats() -> String {
    format!(
        "heap_trim_calls={} heap_trim_total_us={} heap_trim_longest_us={}",
        CALLS.load(Ordering::Relaxed),
        TOTAL_US.load(Ordering::Relaxed),
        LONGEST_US.load(Ordering::Relaxed)
    )
}

#[cfg(windows)]
mod windows_impl {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };

    /// Below normal: under the UI and the audio threads. Not idle or background mode, so a call holding a heap's
    /// lock is never left waiting behind ordinary work while another thread waits for that lock.
    pub(super) fn lower_priority() {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }

    /// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`. Its fields are read by the system, through the pointer.
    #[repr(C)]
    #[allow(dead_code)]
    pub(super) struct OptimizeResources {
        pub(super) version: u32,
        pub(super) flags: u32,
    }

    /// `HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION`.
    pub(super) const VERSION: u32 = 1;

    /// `HeapSetInformation(NULL, HeapOptimizeResources, &{Version = 1}, 8)`: a null heap is every heap of the process.
    pub(super) fn optimize_heaps() {
        let info = OptimizeResources {
            version: VERSION,
            flags: 0,
        };
        unsafe {
            let _ = HeapSetInformation(
                None,
                HeapOptimizeResources,
                Some(std::ptr::from_ref(&info).cast()),
                std::mem::size_of::<OptimizeResources>(),
            );
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::windows_impl::{OptimizeResources, VERSION, optimize_heaps};

    #[test]
    fn the_call_passes_version_1_in_8_bytes() {
        assert_eq!(VERSION, 1);
        assert_eq!(std::mem::size_of::<OptimizeResources>(), 8);
        optimize_heaps();
    }
}
