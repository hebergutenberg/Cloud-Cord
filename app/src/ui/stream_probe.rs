//! Capture only: what becomes of a watched stream's pictures between its decoder and the screen, for `perf stream`
//! (`harness/stream.rs`). Pictures decoded (stored for the views), pictures handed to a view (presented in place or
//! drawn by a redraw), and the first draw of each one by the renderer, with when it was decoded.
//!
//! A picture drawn on the GPU is seen as drawn when the renderer first takes it for a frame: a shared D3D11 picture
//! when the renderer signals that it is done with it, a CPU NV12 picture on its second read (the first is the
//! validity check of `paint_nv12` / `present_nv12`). A BGRA picture is drawn when a view draws its image.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

static DECODED: AtomicU64 = AtomicU64::new(0);
static TAKEN: AtomicU64 = AtomicU64::new(0);
static RECORDING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Record {
    stored: HashMap<u64, Instant>,
    seen: HashSet<u64>,
    drawn: Vec<Drawn>,
}

static RECORD: Mutex<Option<Record>> = Mutex::new(None);

/// One picture's first draw: its sequence number, when it was decoded and when it was drawn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Drawn {
    pub seq: u64,
    pub stored: Option<Instant>,
    pub drawn: Instant,
}

/// A stream picture `seq` was decoded and stored for the views.
pub(super) fn stored(seq: u64) {
    DECODED.fetch_add(1, Ordering::Relaxed);
    if !RECORDING.load(Ordering::Acquire) {
        return;
    }
    if let Some(record) = RECORD.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        record.stored.insert(seq, Instant::now());
    }
}

/// A stream picture was handed to a view.
pub(super) fn taken() {
    TAKEN.fetch_add(1, Ordering::Relaxed);
}

/// Stream picture `seq` is drawn for the first time (later draws of it are not counted).
pub(super) fn drawn(seq: u64) {
    if seq == 0 || !RECORDING.load(Ordering::Acquire) {
        return;
    }
    let now = Instant::now();
    if let Some(record) = RECORD.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        && record.seen.insert(seq)
    {
        let stored = record.stored.get(&seq).copied();
        record.drawn.push(Drawn {
            seq,
            stored,
            drawn: now,
        });
    }
}

/// Pictures decoded and handed to a view so far.
pub(crate) fn counts() -> (u64, u64) {
    (
        DECODED.load(Ordering::Relaxed),
        TAKEN.load(Ordering::Relaxed),
    )
}

/// Starts recording first draws.
pub(crate) fn begin() {
    *RECORD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Record::default());
    RECORDING.store(true, Ordering::Release);
}

/// Stops recording; the first draws since [`begin`], in order.
pub(crate) fn end() -> Vec<Drawn> {
    RECORDING.store(false, Ordering::Release);
    RECORD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .map(|record| record.drawn)
        .unwrap_or_default()
}

/// `source` reporting its first draw as stream picture `seq`.
pub(super) fn wrap(source: gpui::Nv12Source, seq: u64) -> gpui::Nv12Source {
    match source {
        gpui::Nv12Source::Cpu(bytes) => gpui::Nv12Source::Cpu(Arc::new(ProbedBytes {
            bytes,
            seq,
            reads: AtomicU32::new(0),
        })),
        #[cfg(windows)]
        gpui::Nv12Source::SharedD3d11(shared) => {
            gpui::Nv12Source::SharedD3d11(Arc::new(ProbedShared { shared, seq }))
        }
    }
}

struct ProbedBytes {
    bytes: Arc<dyn AsRef<[u8]> + Send + Sync>,
    seq: u64,
    reads: AtomicU32,
}

impl AsRef<[u8]> for ProbedBytes {
    fn as_ref(&self) -> &[u8] {
        if self.reads.fetch_add(1, Ordering::Relaxed) == 1 {
            drawn(self.seq);
        }
        (*self.bytes).as_ref()
    }
}

#[cfg(windows)]
struct ProbedShared {
    shared: Arc<dyn gpui::SharedD3d11Nv12>,
    seq: u64,
}

#[cfg(windows)]
impl gpui::SharedD3d11Nv12 for ProbedShared {
    fn device_id(&self) -> u64 {
        self.shared.device_id()
    }

    fn adapter_luid(&self) -> u64 {
        self.shared.adapter_luid()
    }

    fn pool_id(&self) -> u64 {
        self.shared.pool_id()
    }

    fn slot_index(&self) -> u32 {
        self.shared.slot_index()
    }

    fn texture_nt_handle(&self) -> usize {
        self.shared.texture_nt_handle()
    }

    fn ready_fence_nt_handle(&self) -> usize {
        self.shared.ready_fence_nt_handle()
    }

    fn release_fence_nt_handle(&self) -> usize {
        self.shared.release_fence_nt_handle()
    }

    fn ready_value(&self) -> u64 {
        self.shared.ready_value()
    }

    fn next_release_value(&self) -> u64 {
        self.shared.next_release_value()
    }

    fn mark_released(&self, release_value: u64) {
        drawn(self.seq);
        self.shared.mark_released(release_value);
    }

    fn report_device_error(&self) {
        self.shared.report_device_error();
    }

    fn to_cpu_nv12(&self) -> Option<Arc<[u8]>> {
        let bytes = self.shared.to_cpu_nv12();
        if bytes.is_some() {
            drawn(self.seq);
        }
        bytes
    }
}
