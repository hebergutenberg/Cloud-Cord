//! Per-adapter hardware video decoder slot arbitration.
//!
//! Consumer GPUs limit concurrent hardware decode sessions (NVDEC / DXVA surface pools). Live call streams and VOD
//! players on the same DXGI adapter share one strict-cap [`HwSlotTable`] (`DEFAULT_HW_DECODE_SLOTS = 4`, configurable
//! via `GRAVECORD_HW_DECODE_SLOTS`; `"0"` disables tracked hardware admission).
//!
//! Higher-resolution streams rank first (`pixels DESC`), incumbents win ties to prevent thrashing (`holds_hw DESC`),
//! and older streams break remaining ties (`stream_id ASC`). Eviction and promotion happen strictly at keyframe
//! boundaries via [`SlotGuard::reconcile_at_keyframe`] so no stream drops or stalls mid-GOP, and active hardware
//! holders never exceed the configured cap.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock,
    atomic::{AtomicU64, Ordering as AtomicOrdering},
};

/// Default concurrent tracked D3D11VA decoders permitted per DXGI adapter LUID.
pub(super) const DEFAULT_HW_DECODE_SLOTS: usize = 4;
const MAX_HW_DECODE_SLOTS: usize = 64;

fn parse_slot_cap(raw: Option<&OsStr>) -> usize {
    let Some(raw) = raw.and_then(OsStr::to_str) else {
        return DEFAULT_HW_DECODE_SLOTS;
    };
    match raw.trim().parse::<usize>() {
        Ok(0) => 0,
        Ok(n) => n.min(MAX_HW_DECODE_SLOTS),
        Err(_) => DEFAULT_HW_DECODE_SLOTS,
    }
}

pub(super) fn configured_slot_cap() -> usize {
    static CAP: OnceLock<usize> = OnceLock::new();
    *CAP.get_or_init(|| parse_slot_cap(std::env::var_os("GRAVECORD_HW_DECODE_SLOTS").as_deref()))
}

pub(super) fn global() -> &'static Arc<HwSlotTable> {
    static TABLE: OnceLock<Arc<HwSlotTable>> = OnceLock::new();
    TABLE.get_or_init(|| HwSlotTable::with_cap(configured_slot_cap()))
}

#[derive(Clone, Copy, Debug)]
struct SlotEntry {
    stream_id: u64,
    pixels: u64,
    holds_hw: bool,
    want_hw: bool,
}

/// Action evaluated at a keyframe boundary for one registered stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotAction {
    Keep,
    EvictToCpu,
    PromoteToHw,
}

fn rank_cmp(a: &SlotEntry, b: &SlotEntry) -> Ordering {
    b.pixels
        .cmp(&a.pixels)
        .then_with(|| b.holds_hw.cmp(&a.holds_hw))
        .then_with(|| a.stream_id.cmp(&b.stream_id))
}

/// Computes `(rank_among_want_hw, active_hw_count)` for `stream_id` within `entries`.
fn rank_in(entries: &[SlotEntry], stream_id: u64) -> (Option<usize>, usize) {
    let active_hw = entries.iter().filter(|e| e.holds_hw).count();
    let Some(target) = entries.iter().find(|e| e.stream_id == stream_id && e.want_hw) else {
        return (None, active_hw);
    };
    let higher = entries
        .iter()
        .filter(|e| e.want_hw && e.stream_id != stream_id && rank_cmp(e, target) == Ordering::Less)
        .count();
    (Some(higher), active_hw)
}

/// Process-wide (or test-scoped) per-LUID hardware decode slot table.
pub(super) struct HwSlotTable {
    cap: usize,
    next_id: AtomicU64,
    by_luid: Mutex<HashMap<u64, Vec<SlotEntry>>>,
}

impl HwSlotTable {
    pub(super) fn with_cap(cap: usize) -> Arc<Self> {
        Arc::new(Self {
            cap: cap.min(MAX_HW_DECODE_SLOTS),
            next_id: AtomicU64::new(1),
            by_luid: Mutex::new(HashMap::new()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Vec<SlotEntry>>> {
        self.by_luid
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Registers a stream candidate on `adapter_luid` with `initial_pixels` (`0` until dimensions are known).
    pub(super) fn register(self: &Arc<Self>, adapter_luid: u64, initial_pixels: u64) -> SlotGuard {
        let stream_id = self.next_id.fetch_add(1, AtomicOrdering::Relaxed);
        let mut by_luid = self.lock();
        by_luid.entry(adapter_luid).or_default().push(SlotEntry {
            stream_id,
            pixels: initial_pixels,
            holds_hw: false,
            want_hw: true,
        });
        drop(by_luid);
        SlotGuard {
            table: Arc::clone(self),
            adapter_luid,
            stream_id,
            holds_hw: false,
            want_hw: true,
        }
    }

    #[cfg(test)]
    fn active_hw(&self, adapter_luid: u64) -> usize {
        self.lock()
            .get(&adapter_luid)
            .map_or(0, |entries| entries.iter().filter(|e| e.holds_hw).count())
    }

    #[cfg(test)]
    fn bucket_count(&self) -> usize {
        self.lock().len()
    }
}

/// RAII handle binding one decoder instance to its entry in an [`HwSlotTable`].
pub(super) struct SlotGuard {
    table: Arc<HwSlotTable>,
    adapter_luid: u64,
    stream_id: u64,
    holds_hw: bool,
    want_hw: bool,
}

impl SlotGuard {
    #[inline]
    pub(super) fn holds_hw(&self) -> bool {
        self.holds_hw
    }

    #[inline]
    #[cfg(test)]
    pub(super) fn want_hw(&self) -> bool {
        self.want_hw
    }

    /// Attempts to claim a hardware decode slot strictly within `cap`.
    pub(super) fn try_acquire_hw(&mut self) -> bool {
        if self.holds_hw {
            return true;
        }
        if !self.want_hw || self.table.cap == 0 {
            return false;
        }
        let mut by_luid = self.table.lock();
        let Some(entries) = by_luid.get_mut(&self.adapter_luid) else {
            return false;
        };
        let (rank, active_hw) = rank_in(entries, self.stream_id);
        let Some(rank) = rank else {
            return false;
        };
        if rank < self.table.cap
            && active_hw < self.table.cap
            && let Some(entry) = entries.iter_mut().find(|e| e.stream_id == self.stream_id)
        {
            entry.holds_hw = true;
            self.holds_hw = true;
            return true;
        }
        false
    }

    /// Updates this stream's pixel area (`width * height`) without tearing down mid-GOP.
    pub(super) fn update_pixels(&mut self, width: u32, height: u32) {
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        let mut by_luid = self.table.lock();
        if let Some(entries) = by_luid.get_mut(&self.adapter_luid)
            && let Some(entry) = entries.iter_mut().find(|e| e.stream_id == self.stream_id)
        {
            entry.pixels = pixels;
        }
    }

    /// Releases the hardware decode slot while keeping `want_hw` so the stream can re-promote later.
    ///
    /// Call only **after** dropping the D3D11VA `IMFTransform` and `D3d11Readback` so DXVA surfaces are freed before
    /// another stream acquires the slot.
    pub(super) fn release_hw(&mut self) {
        if !self.holds_hw {
            return;
        }
        let mut by_luid = self.table.lock();
        if let Some(entries) = by_luid.get_mut(&self.adapter_luid)
            && let Some(entry) = entries.iter_mut().find(|e| e.stream_id == self.stream_id)
        {
            entry.holds_hw = false;
        }
        self.holds_hw = false;
    }

    /// Permanently opts this stream out of hardware decode admission so it cannot hold or block a slot.
    pub(super) fn disable_hw(&mut self) {
        if !self.want_hw && !self.holds_hw {
            return;
        }
        let mut by_luid = self.table.lock();
        if let Some(entries) = by_luid.get_mut(&self.adapter_luid)
            && let Some(entry) = entries.iter_mut().find(|e| e.stream_id == self.stream_id)
        {
            entry.want_hw = false;
            entry.holds_hw = false;
        }
        self.want_hw = false;
        self.holds_hw = false;
    }

    /// Returns `true` when this stream currently holds a hardware slot but now ranks outside the top `cap`.
    pub(super) fn eviction_pending(&self) -> bool {
        if !self.holds_hw {
            return false;
        }
        if self.table.cap == 0 || !self.want_hw {
            return true;
        }
        let by_luid = self.table.lock();
        let Some(entries) = by_luid.get(&self.adapter_luid) else {
            return false;
        };
        let (rank, _) = rank_in(entries, self.stream_id);
        rank.is_none_or(|r| r >= self.table.cap)
    }

    /// Evaluates whether this stream should keep its current backend, evict to CPU, or promote to hardware at a
    /// keyframe boundary.
    ///
    /// - On [`SlotAction::EvictToCpu`], the caller must drop its hardware MFT first, then call [`Self::release_hw`].
    /// - On [`SlotAction::PromoteToHw`], the slot is atomically reserved (`holds_hw == true`) under the table lock;
    ///   if opening the hardware MFT fails, the caller must call [`Self::release_hw`] or [`Self::disable_hw`].
    pub(super) fn reconcile_at_keyframe(&mut self) -> SlotAction {
        let mut by_luid = self.table.lock();
        let Some(entries) = by_luid.get_mut(&self.adapter_luid) else {
            return SlotAction::Keep;
        };
        let (rank, active_hw) = rank_in(entries, self.stream_id);
        if self.holds_hw {
            if self.table.cap == 0 || !self.want_hw || rank.is_none_or(|r| r >= self.table.cap) {
                SlotAction::EvictToCpu
            } else {
                SlotAction::Keep
            }
        } else if self.want_hw
            && self.table.cap > 0
            && rank.is_some_and(|r| r < self.table.cap)
            && active_hw < self.table.cap
        {
            if let Some(entry) = entries.iter_mut().find(|e| e.stream_id == self.stream_id) {
                entry.holds_hw = true;
                self.holds_hw = true;
                return SlotAction::PromoteToHw;
            }
            SlotAction::Keep
        } else {
            SlotAction::Keep
        }
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut by_luid = self.table.lock();
        if let Some(entries) = by_luid.get_mut(&self.adapter_luid) {
            entries.retain(|e| e.stream_id != self.stream_id);
            if entries.is_empty() {
                by_luid.remove(&self.adapter_luid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LUID_A: u64 = 0x0000_0000_0001_2345;
    const LUID_B: u64 = 0x0000_0000_0006_7890;
    const P720: u64 = 1280 * 720;
    const P1080: u64 = 1920 * 1080;
    const P1440: u64 = 2560 * 1440;

    #[test]
    fn parse_slot_cap_handles_defaults_zero_invalid_and_clamp() {
        assert_eq!(parse_slot_cap(None), DEFAULT_HW_DECODE_SLOTS);
        assert_eq!(parse_slot_cap(Some(OsStr::new(""))), DEFAULT_HW_DECODE_SLOTS);
        assert_eq!(
            parse_slot_cap(Some(OsStr::new("nope"))),
            DEFAULT_HW_DECODE_SLOTS
        );
        assert_eq!(
            parse_slot_cap(Some(OsStr::new("-1"))),
            DEFAULT_HW_DECODE_SLOTS
        );
        assert_eq!(parse_slot_cap(Some(OsStr::new("0"))), 0);
        assert_eq!(parse_slot_cap(Some(OsStr::new(" 0 "))), 0);
        assert_eq!(parse_slot_cap(Some(OsStr::new("6"))), 6);
        assert_eq!(parse_slot_cap(Some(OsStr::new("999"))), MAX_HW_DECODE_SLOTS);
    }

    #[test]
    fn cap_four_strict_admission_and_raii_drop_release() {
        let table = HwSlotTable::with_cap(DEFAULT_HW_DECODE_SLOTS);
        let mut s1 = table.register(LUID_A, P720);
        let mut s2 = table.register(LUID_A, P720);
        let mut s3 = table.register(LUID_A, P720);
        let mut s4 = table.register(LUID_A, P720);
        let mut s5 = table.register(LUID_A, P720);

        assert!(s1.try_acquire_hw());
        assert!(s2.try_acquire_hw());
        assert!(s3.try_acquire_hw());
        assert!(s4.try_acquire_hw());
        assert!(!s5.try_acquire_hw());
        assert_eq!(table.active_hw(LUID_A), 4);
        assert_eq!(s5.reconcile_at_keyframe(), SlotAction::Keep);

        // Idempotent on an existing holder.
        assert!(s1.try_acquire_hw());
        assert_eq!(table.active_hw(LUID_A), 4);

        // Dropping an active holder immediately frees its slot for promotion.
        drop(s2);
        assert_eq!(table.active_hw(LUID_A), 3);
        assert_eq!(s5.reconcile_at_keyframe(), SlotAction::PromoteToHw);
        assert!(s5.holds_hw());
        assert_eq!(table.active_hw(LUID_A), 4);

        drop(s1);
        drop(s3);
        drop(s4);
        drop(s5);
        assert_eq!(table.bucket_count(), 0);
    }

    #[test]
    fn tie_breaking_orders_by_pixels_desc_holds_hw_desc_stream_id_asc() {
        let table = HwSlotTable::with_cap(2);
        let mut old_waiter = table.register(LUID_A, P720);
        let mut incumbent_a = table.register(LUID_A, P1080);
        let mut incumbent_b = table.register(LUID_A, P1080);
        assert!(incumbent_a.try_acquire_hw());
        assert!(incumbent_b.try_acquire_hw());

        // Equal resolution: incumbents keep slots via `holds_hw DESC` hysteresis even though `old_waiter` has lower id.
        old_waiter.update_pixels(1920, 1080);
        assert!(!incumbent_a.eviction_pending());
        assert!(!incumbent_b.eviction_pending());
        assert_eq!(incumbent_a.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(incumbent_b.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(old_waiter.reconcile_at_keyframe(), SlotAction::Keep);

        // Among two equal-resolution waiters, oldest `stream_id ASC` wins when a slot frees.
        let mut newer_waiter = table.register(LUID_A, P1080);
        drop(incumbent_a);
        assert_eq!(newer_waiter.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(old_waiter.reconcile_at_keyframe(), SlotAction::PromoteToHw);
        assert!(old_waiter.holds_hw());
        assert!(!newer_waiter.holds_hw());
    }

    #[test]
    fn larger_stream_evicts_newest_incumbent_with_strict_cap_handoff() {
        let table = HwSlotTable::with_cap(4);
        let mut s1 = table.register(LUID_A, P720);
        let mut s2 = table.register(LUID_A, P720);
        let mut s3 = table.register(LUID_A, P720);
        let mut s4 = table.register(LUID_A, P720);
        assert!(s1.try_acquire_hw());
        assert!(s2.try_acquire_hw());
        assert!(s3.try_acquire_hw());
        assert!(s4.try_acquire_hw());

        // 1440p joins while all 4 slots are held: starts on CPU so active count never exceeds 4.
        let mut big = table.register(LUID_A, P1440);
        assert!(!big.try_acquire_hw());
        assert_eq!(big.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(table.active_hw(LUID_A), 4);

        // Only the newest equal-resolution incumbent (s4) is marked for eviction.
        assert!(!s1.eviction_pending());
        assert!(!s2.eviction_pending());
        assert!(!s3.eviction_pending());
        assert!(s4.eviction_pending());
        assert_eq!(s1.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(s4.reconcile_at_keyframe(), SlotAction::EvictToCpu);
        // Active stays 4 until caller drops HW MFT and calls `release_hw()`.
        assert_eq!(table.active_hw(LUID_A), 4);
        assert_eq!(big.reconcile_at_keyframe(), SlotAction::Keep);

        s4.release_hw();
        assert!(!s4.holds_hw());
        assert!(s4.want_hw());
        assert_eq!(table.active_hw(LUID_A), 3);

        // Now `big` promotes atomically on its next keyframe; `s4` waits.
        assert_eq!(s4.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(big.reconcile_at_keyframe(), SlotAction::PromoteToHw);
        assert!(big.holds_hw());
        assert_eq!(table.active_hw(LUID_A), 4);

        // Once `big` leaves, `s4` (still `want_hw == true`) re-promotes automatically.
        drop(big);
        assert_eq!(s4.reconcile_at_keyframe(), SlotAction::PromoteToHw);
        assert!(s4.holds_hw());
    }

    #[test]
    fn disable_hw_excludes_failed_stream_from_blocking_waiters() {
        let table = HwSlotTable::with_cap(1);
        let mut big_broken = table.register(LUID_A, P1440);
        let mut small = table.register(LUID_A, P720);
        assert!(!small.try_acquire_hw());
        assert!(big_broken.try_acquire_hw());
        big_broken.disable_hw();
        assert!(!big_broken.holds_hw());
        assert!(!big_broken.want_hw());
        assert!(!big_broken.try_acquire_hw());
        assert_eq!(big_broken.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(small.reconcile_at_keyframe(), SlotAction::PromoteToHw);
        assert!(small.holds_hw());
    }

    #[test]
    fn multi_luid_buckets_are_isolated() {
        let table = HwSlotTable::with_cap(2);
        let mut a1 = table.register(LUID_A, P1080);
        let mut a2 = table.register(LUID_A, P1080);
        let mut a3 = table.register(LUID_A, P1080);
        let mut b1 = table.register(LUID_B, P720);
        let mut b2 = table.register(LUID_B, P720);
        let mut b3 = table.register(LUID_B, P720);

        assert!(a1.try_acquire_hw());
        assert!(a2.try_acquire_hw());
        assert!(!a3.try_acquire_hw());
        assert!(b1.try_acquire_hw());
        assert!(b2.try_acquire_hw());
        assert!(!b3.try_acquire_hw());
        assert_eq!(table.active_hw(LUID_A), 2);
        assert_eq!(table.active_hw(LUID_B), 2);
        assert_eq!(table.bucket_count(), 2);

        drop((a1, a2, a3));
        assert_eq!(table.bucket_count(), 1);
        assert_eq!(table.active_hw(LUID_B), 2);
    }

    #[test]
    fn zero_cap_disables_all_tracked_hw_admission() {
        let table = HwSlotTable::with_cap(0);
        let mut s = table.register(LUID_A, P1440);
        assert!(!s.try_acquire_hw());
        assert!(!s.holds_hw());
        assert_eq!(s.reconcile_at_keyframe(), SlotAction::Keep);
        assert_eq!(table.active_hw(LUID_A), 0);
    }
}
