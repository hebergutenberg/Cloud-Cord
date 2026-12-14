//! H.264 decoding of Annex B access units: the Windows Media Foundation decoder (`CLSID_MSH264DecoderMFT`, on its
//! multi-threaded CPU path for live calls and shared D3D11VA for VOD: see `mf.rs`) first, openh264 when that is
//! missing or fails to start.
//!
//! No threads live in here and nothing is shared: one [`Decoder`] per remote source, driven by whichever thread the
//! caller picks. The hardware path keeps COM state on the thread that made it, so a `Decoder` is not `Send`; make it on
//! the thread that will call [`Decoder::decode`].
//!
//! Adapted from Serein's `crates/discord-voice/src/video_receive.rs` (`Backend`, `decode_timed`) and
//! `crates/platform/src/video/live_windows.rs` (MIT OR Apache-2.0).

use crate::{Error, Layout, Picture, Result, av1_obu, h264, hevc, picture::pack_plane};
use openh264::{
    OpenH264API,
    decoder::{DecodeOptions, DecoderConfig, Flush},
    formats::YUVSource,
};
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::marker::PhantomData;

mod av1;
#[cfg(windows)]
mod d3d11;
#[cfg(windows)]
pub use d3d11::SharedNv12Handle;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
mod mf_codec;
#[cfg(windows)]
mod slots;
#[cfg(windows)]
use mf_codec::MfCodecDecoder as CodecDecoder;
#[cfg(target_os = "linux")]
mod gst;
#[cfg(target_os = "linux")]
use gst::GstDecoder as CodecDecoder;

/// Video codecs handled by [`VodDecoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    H264,
    Hevc,
    Vp8,
    Vp9,
    Av1,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Vp8 => "VP8",
            Self::Vp9 => "VP9",
            Self::Av1 => "AV1",
        }
    }
}

/// Stream parameters passed when opening a [`VodDecoder`].
#[derive(Clone, Debug)]
pub struct VodConfig {
    pub codec: VideoCodec,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub extra_data: Vec<u8>,
}

impl VodConfig {
    pub fn new(codec: VideoCodec) -> Self {
        Self {
            codec,
            width: None,
            height: None,
            extra_data: Vec::new(),
        }
    }
}

/// Pictures larger than this many pixels are refused: a corrupt stream must not make the decoder allocate gigabytes.
pub const MAX_PICTURE_PIXELS: usize = 7680 * 4320;
/// Maximum DPB / B-frame reorder depth handled in VOD mode.
pub const VOD_MAX_REORDER: usize = 16;

pub use crate::encode::Backend;

/// Why an access unit produced nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The decoder has no reference picture. Nothing was fed; ask the sender for a keyframe and offer one.
    #[error("waiting for a keyframe")]
    NeedKeyframe,
    /// Empty or oversized input. The decoder's state is unchanged.
    #[error("invalid access unit")]
    Invalid,
    /// The decoder rejected the data. It now needs a keyframe.
    #[error("the decoder rejected the access unit")]
    Failed,
}

enum Inner {
    #[cfg(windows)]
    Hardware(mf::Decoder),
    Software(openh264::decoder::Decoder),
}

#[derive(Debug)]
struct OrderedPicture {
    pts_100ns: i64,
    seq: u64,
    picture: Picture,
}

impl Eq for OrderedPicture {}

impl PartialEq for OrderedPicture {
    fn eq(&self, other: &Self) -> bool {
        self.pts_100ns == other.pts_100ns && self.seq == other.seq
    }
}

impl Ord for OrderedPicture {
    fn cmp(&self, other: &Self) -> Ordering {
        self.pts_100ns
            .cmp(&other.pts_100ns)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

impl PartialOrd for OrderedPicture {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Default)]
struct VodReorder {
    max_reorder: usize,
    pending_pts: BinaryHeap<Reverse<i64>>,
    ready: BinaryHeap<Reverse<OrderedPicture>>,
    seq: u64,
}

impl VodReorder {
    fn new(max_reorder: usize) -> Self {
        Self {
            max_reorder: max_reorder.min(VOD_MAX_REORDER),
            ..Self::default()
        }
    }

    fn clear(&mut self) {
        self.pending_pts.clear();
        self.ready.clear();
    }

    fn push_ready(&mut self, pts_100ns: i64, picture: Picture) {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        self.ready.push(Reverse(OrderedPicture {
            pts_100ns,
            seq,
            picture,
        }));
    }

    fn drain_excess(&mut self, out: &mut Vec<(i64, Picture)>) {
        while self.ready.len() > self.max_reorder {
            if let Some(Reverse(entry)) = self.ready.pop() {
                out.push((entry.pts_100ns, entry.picture));
            }
        }
    }

    fn drain_all(&mut self, out: &mut Vec<(i64, Picture)>) {
        while let Some(Reverse(entry)) = self.ready.pop() {
            out.push((entry.pts_100ns, entry.picture));
        }
        self.pending_pts.clear();
    }
}

/// Consecutive live D3D11VA decode failures (across keyframe rebuilds) before downgrading to CPU MF.
#[cfg(windows)]
const MAX_LIVE_D3D11_FAILURES: u32 = 3;

// Field order: `inner` MUST drop before `hw_slot` so D3D11VA transforms and surfaces release before the slot returns.
pub struct Decoder {
    inner: Option<Inner>,
    backend: Backend,
    vod: bool,
    /// Whether VOD MF H.264 rebuilds should request D3D11VA; cleared only on permanent D3D11VA failure/fallback,
    /// NOT on `HwSlotTable` eviction (so later re-promotion works at a keyframe once a slot frees).
    #[cfg(windows)]
    vod_prefer_d3d11: bool,
    #[cfg(windows)]
    vod_gpu_output: bool,
    #[cfg(windows)]
    vod_adapter_luid: Option<u64>,
    /// Whether live MF H.264 rebuilds should request zero-copy D3D11VA; cleared after pre-first-frame or repeated
    /// D3D11VA failures downgrade the stream to CPU MF, NOT on `HwSlotTable` eviction.
    #[cfg(windows)]
    live_prefer_d3d11: bool,
    #[cfg(windows)]
    live_adapter_luid: Option<u64>,
    #[cfg(windows)]
    live_d3d11_failures: u32,
    #[cfg(windows)]
    hw_slot: Option<slots::SlotGuard>,
    reorder: VodReorder,
    needs_keyframe: bool,
    /// The backend raised an error and is rebuilt at the next keyframe.
    dirty: bool,
    /// Windows COM state of the hardware path belongs to one thread.
    _thread: PhantomData<*const ()>,
}

impl Decoder {
    /// Hardware when the machine has the Media Foundation decoder, openh264 otherwise.
    ///
    /// Stays strictly on the CPU Media Foundation path on Windows; callers presenting zero-copy NV12 textures can opt
    /// into [`Decoder::new_live_gpu`].
    pub fn new() -> Result<Self> {
        Self::hardware().or_else(|error| {
            tracing::debug!("hardware H.264 decoder unavailable: {error}");
            Self::software()
        })
    }

    /// Opt-in live H.264 decoder using shared D3D11VA zero-copy NV12 output on `adapter_luid` (or the default adapter
    /// when `None`), falling back to CPU Media Foundation and then openh264 when unavailable.
    pub fn new_live_gpu(adapter_luid: Option<u64>) -> Result<Self> {
        #[cfg(windows)]
        {
            Self::new_live_gpu_in(adapter_luid, slots::global())
        }
        #[cfg(not(windows))]
        {
            let _ = adapter_luid;
            Self::new()
        }
    }

    #[cfg(windows)]
    fn new_live_gpu_in(
        adapter_luid: Option<u64>,
        table: &std::sync::Arc<slots::HwSlotTable>,
    ) -> Result<Self> {
        let resolved_luid = d3d11::resolve_adapter_luid(adapter_luid);
        let mut slot = table.register(resolved_luid, 0);
        let allow_hw = slot.try_acquire_hw();
        match mf::Decoder::new_live_with_d3d11(allow_hw, adapter_luid) {
            Ok(decoder) => {
                let uses_hw = decoder.uses_d3d11();
                tracing::debug!(
                    requested_luid = ?adapter_luid,
                    resolved_luid,
                    actual_luid = ?decoder.adapter_luid(),
                    allow_hw,
                    uses_hw,
                    "live H.264 decoder opened"
                );
                let live_prefer_d3d11 = if allow_hw && !uses_hw {
                    slot.disable_hw();
                    false
                } else {
                    // When `!allow_hw` (slot cap reached), preserve `live_prefer_d3d11 = true` so this stream can
                    // promote on a later keyframe once a slot frees.
                    true
                };
                let mut wrapped = Self::with(Inner::Hardware(decoder), Backend::Hardware, false);
                wrapped.live_prefer_d3d11 = live_prefer_d3d11;
                wrapped.live_adapter_luid = adapter_luid;
                wrapped.hw_slot = Some(slot);
                Ok(wrapped)
            }
            Err(error) => {
                drop(slot);
                tracing::debug!("hardware live H.264 decoder unavailable: {error}");
                Self::software()
            }
        }
    }

    /// Whether this decoder holds a hardware decode slot that a higher-priority stream is waiting to claim at the
    /// next keyframe boundary.
    pub fn eviction_pending(&self) -> bool {
        #[cfg(windows)]
        {
            self.hw_slot
                .as_ref()
                .is_some_and(slots::SlotGuard::eviction_pending)
        }
        #[cfg(not(windows))]
        false
    }

    /// Whether this decoder is currently backed by a Windows D3D11VA device.
    pub fn uses_d3d11(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(
                self.inner.as_ref(),
                Some(Inner::Hardware(decoder)) if decoder.uses_d3d11()
            )
        }
        #[cfg(not(windows))]
        false
    }

    /// VOD decoder configured without low-latency flushing so Main/High MP4 B-frames reorder cleanly.
    pub fn new_vod() -> Result<Self> {
        Self::new_vod_with_options(true, false, None, 0)
    }

    fn new_vod_with_options(
        prefer_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
        initial_pixels: u64,
    ) -> Result<Self> {
        Self::hardware_vod_with_options(prefer_d3d11, gpu_output, adapter_luid, initial_pixels)
            .or_else(|error| {
                tracing::debug!("hardware H.264 VOD decoder unavailable: {error}");
                Self::software_vod()
            })
    }

    /// openh264 only, whatever the machine offers.
    pub fn software() -> Result<Self> {
        Ok(Self::with(Inner::software()?, Backend::Software, false))
    }

    /// openh264 only in VOD mode (`Flush::NoFlush` + PTS reorder buffer).
    pub fn software_vod() -> Result<Self> {
        Ok(Self::with(Inner::software_vod()?, Backend::Software, true))
    }

    /// The Media Foundation decoder only; an error where it cannot start.
    pub fn hardware() -> Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self::with(
                Inner::Hardware(mf::Decoder::new()?),
                Backend::Hardware,
                false,
            ))
        }
        #[cfg(not(windows))]
        Err(Error::Unsupported("the hardware H.264 decoder"))
    }

    /// The Media Foundation decoder in VOD mode (full DPB B-frame reordering).
    pub fn hardware_vod() -> Result<Self> {
        Self::hardware_vod_with_options(true, false, None, 0)
    }

    fn hardware_vod_with_options(
        prefer_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
        initial_pixels: u64,
    ) -> Result<Self> {
        #[cfg(windows)]
        {
            Self::hardware_vod_with_options_in(
                prefer_d3d11,
                gpu_output,
                adapter_luid,
                initial_pixels,
                slots::global(),
            )
        }
        #[cfg(not(windows))]
        {
            let _ = (prefer_d3d11, gpu_output, adapter_luid, initial_pixels);
            Err(Error::Unsupported("the hardware H.264 VOD decoder"))
        }
    }

    #[cfg(windows)]
    fn hardware_vod_with_options_in(
        prefer_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
        initial_pixels: u64,
        table: &std::sync::Arc<slots::HwSlotTable>,
    ) -> Result<Self> {
        if !prefer_d3d11 {
            let decoder = mf::Decoder::new_vod_with_options(false, false, None)?;
            return Ok(Self::with(
                Inner::Hardware(decoder),
                Backend::Hardware,
                true,
            ));
        }
        let resolved_luid = d3d11::resolve_adapter_luid(adapter_luid);
        let mut slot = table.register(resolved_luid, initial_pixels);
        let allow_hw = slot.try_acquire_hw();
        let decoder = mf::Decoder::new_vod_with_options(allow_hw, gpu_output, adapter_luid)?;
        let uses_hw = decoder.uses_d3d11();
        tracing::debug!(
            requested_luid = ?adapter_luid,
            resolved_luid,
            actual_luid = ?decoder.adapter_luid(),
            initial_pixels,
            allow_hw,
            uses_hw,
            gpu_output,
            "VOD H.264 decoder opened"
        );
        let vod_prefer_d3d11 = if allow_hw && !uses_hw {
            slot.disable_hw();
            false
        } else {
            true
        };
        let mut wrapped = Self::with(Inner::Hardware(decoder), Backend::Hardware, true);
        wrapped.vod_prefer_d3d11 = vod_prefer_d3d11;
        wrapped.vod_gpu_output = gpu_output;
        wrapped.vod_adapter_luid = adapter_luid;
        wrapped.hw_slot = Some(slot);
        Ok(wrapped)
    }

    fn with(inner: Inner, backend: Backend, vod: bool) -> Self {
        #[cfg(windows)]
        let vod_prefer_d3d11 = match &inner {
            Inner::Hardware(decoder) if vod => decoder.uses_d3d11(),
            _ => false,
        };
        Self {
            inner: Some(inner),
            backend,
            vod,
            #[cfg(windows)]
            vod_prefer_d3d11,
            #[cfg(windows)]
            vod_gpu_output: false,
            #[cfg(windows)]
            vod_adapter_luid: None,
            #[cfg(windows)]
            live_prefer_d3d11: false,
            #[cfg(windows)]
            live_adapter_luid: None,
            #[cfg(windows)]
            live_d3d11_failures: 0,
            #[cfg(windows)]
            hw_slot: None,
            reorder: VodReorder::new(if vod { VOD_MAX_REORDER } else { 0 }),
            needs_keyframe: true,
            dirty: false,
            _thread: PhantomData,
        }
    }

    pub fn backend_label(&self) -> &'static str {
        match self.backend {
            Backend::Software => "openh264",
            #[cfg(windows)]
            Backend::Hardware => match self.inner.as_ref() {
                Some(Inner::Hardware(decoder)) if decoder.uses_d3d11() => "MF H.264/D3D11",
                _ => "MF H.264",
            },
            #[cfg(not(windows))]
            Backend::Hardware => "MF H.264",
        }
    }

    /// Sets the VOD PTS reorder window (`0..=VOD_MAX_REORDER`); callers with container `ctts` info can set `0` for
    /// monotonic I/P tracks to eliminate startup/seek lag while preserving up to 16 frames for B-frame tracks.
    pub fn set_vod_reorder(&mut self, max_reorder: usize) {
        self.reorder.max_reorder = max_reorder.min(VOD_MAX_REORDER);
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// True before the first keyframe and after any error: [`Decoder::decode`] refuses delta frames until one arrives.
    pub fn needs_keyframe(&self) -> bool {
        self.needs_keyframe
    }

    /// Feeds one access unit. `Ok(None)` when the decoder is still buffering. NV12 from the hardware path and I420 from
    /// openh264, tightly packed; colour is BT.601 limited range either way.
    pub fn decode(
        &mut self,
        access_unit: &[u8],
    ) -> std::result::Result<Option<Picture>, DecodeError> {
        if access_unit.is_empty() || access_unit.len() > h264::MAX_ACCESS_UNIT {
            return Err(DecodeError::Invalid);
        }
        let keyframe = h264::is_keyframe(access_unit);
        if self.needs_keyframe && !keyframe {
            return Err(DecodeError::NeedKeyframe);
        }
        #[cfg(windows)]
        if keyframe {
            if let Some(sps) = h264::nals(access_unit).find(|nal| nal[0] & 31 == h264::NAL_SPS)
                && let Some((w, h)) = h264::sps_dimensions(sps)
                && let Some(slot) = self.hw_slot.as_mut()
            {
                slot.update_pixels(w, h);
            }
            if !self.dirty
                && self.live_prefer_d3d11
                && self.backend == Backend::Hardware
                && let Some(action) = self
                    .hw_slot
                    .as_mut()
                    .map(slots::SlotGuard::reconcile_at_keyframe)
            {
                match action {
                    slots::SlotAction::Keep => {}
                    slots::SlotAction::EvictToCpu => {
                        // Drop the D3D11VA transform and surfaces BEFORE releasing the slot.
                        self.inner = None;
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.release_hw();
                        }
                        self.inner = Some(match mf::Decoder::new() {
                            Ok(cpu) => Inner::Hardware(cpu),
                            Err(error) => {
                                tracing::debug!(
                                    "live CPU MF open on slot eviction failed, falling back to openh264: {error}"
                                );
                                if let Some(slot) = self.hw_slot.as_mut() {
                                    slot.disable_hw();
                                }
                                self.live_prefer_d3d11 = false;
                                self.backend = Backend::Software;
                                Inner::software().map_err(|_| DecodeError::Failed)?
                            }
                        });
                    }
                    slots::SlotAction::PromoteToHw => {
                        self.inner = None;
                        self.inner = Some(
                            match mf::Decoder::new_live_with_d3d11(true, self.live_adapter_luid) {
                                Ok(decoder) => {
                                    if !decoder.uses_d3d11() {
                                        if let Some(slot) = self.hw_slot.as_mut() {
                                            slot.disable_hw();
                                        }
                                        self.live_prefer_d3d11 = false;
                                    }
                                    Inner::Hardware(decoder)
                                }
                                Err(error) => {
                                    tracing::debug!(
                                        "live hardware promotion failed, falling back to openh264: {error}"
                                    );
                                    if let Some(slot) = self.hw_slot.as_mut() {
                                        slot.disable_hw();
                                    }
                                    self.live_prefer_d3d11 = false;
                                    self.backend = Backend::Software;
                                    Inner::software().map_err(|_| DecodeError::Failed)?
                                }
                            },
                        );
                    }
                }
            }
        }
        if self.dirty {
            // A fresh decoder starts clean; the keyframe carries what it needs.
            match self.rebuild() {
                Ok(()) => self.dirty = false,
                Err(_) => return Err(DecodeError::Failed),
            }
        }
        let picture = match self
            .inner
            .as_mut()
            .ok_or(DecodeError::Failed)?
            .decode(access_unit)
        {
            Ok(picture) => {
                #[cfg(windows)]
                {
                    let (dims, uses_hw) = match self.inner.as_ref() {
                        Some(Inner::Hardware(mf_dec)) => {
                            (mf_dec.output_dimensions(), mf_dec.uses_d3d11())
                        }
                        _ => (None, false),
                    };
                    if let Some(slot) = self.hw_slot.as_mut() {
                        if let Some((w, h)) = dims {
                            slot.update_pixels(w, h);
                        }
                        if slot.holds_hw() && !uses_hw {
                            // Internal pre-first-frame CPU fallback inside `mf::Decoder`.
                            slot.disable_hw();
                            self.live_prefer_d3d11 = false;
                        }
                    } else if self.live_prefer_d3d11 && !uses_hw {
                        self.live_prefer_d3d11 = false;
                    }
                    if self.live_prefer_d3d11 && uses_hw && picture.is_some() {
                        self.live_d3d11_failures = 0;
                    }
                }
                picture
            }
            Err(error) => {
                tracing::debug!("H.264 decode failed: {error}");
                #[cfg(windows)]
                if self.live_prefer_d3d11 {
                    let holds_hw = self.hw_slot.as_ref().is_none_or(slots::SlotGuard::holds_hw);
                    if holds_hw && !self.uses_d3d11() {
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.disable_hw();
                        }
                        self.live_prefer_d3d11 = false;
                    } else if self.uses_d3d11() {
                        self.live_d3d11_failures = self.live_d3d11_failures.saturating_add(1);
                        if self.live_d3d11_failures >= MAX_LIVE_D3D11_FAILURES {
                            tracing::warn!(
                                failures = self.live_d3d11_failures,
                                "live H.264 D3D11VA failed repeatedly; downgrading to CPU MF"
                            );
                            if let Some(slot) = self.hw_slot.as_mut() {
                                slot.disable_hw();
                            }
                            self.live_prefer_d3d11 = false;
                        }
                    }
                }
                self.needs_keyframe = true;
                self.dirty = true;
                return Err(DecodeError::Failed);
            }
        };
        if keyframe {
            self.needs_keyframe = false;
        }
        Ok(picture)
    }

    /// Feeds one VOD access unit with its container presentation timestamp (`100 ns` units) and returns reordered
    /// display frames ready at this point.
    pub fn decode_vod(
        &mut self,
        access_unit: &[u8],
        pts_100ns: i64,
    ) -> std::result::Result<Vec<(i64, Picture)>, DecodeError> {
        if !self.vod || access_unit.is_empty() || access_unit.len() > h264::MAX_VOD_ACCESS_UNIT {
            return Err(DecodeError::Invalid);
        }
        let keyframe = h264::is_keyframe(access_unit);
        if self.needs_keyframe && !keyframe {
            return Err(DecodeError::NeedKeyframe);
        }
        #[cfg(windows)]
        if keyframe {
            if let Some(sps) = h264::nals(access_unit).find(|nal| nal[0] & 31 == h264::NAL_SPS)
                && let Some((w, h)) = h264::sps_dimensions(sps)
                && let Some(slot) = self.hw_slot.as_mut()
            {
                slot.update_pixels(w, h);
            }
            if !self.dirty
                && self.vod_prefer_d3d11
                && self.backend == Backend::Hardware
                && let Some(action) = self
                    .hw_slot
                    .as_mut()
                    .map(slots::SlotGuard::reconcile_at_keyframe)
            {
                match action {
                    slots::SlotAction::Keep => {}
                    slots::SlotAction::EvictToCpu => {
                        // Drain trailing B-frames of the outgoing GOP before dropping the HW transform.
                        if let Some(Inner::Hardware(decoder)) = self.inner.as_mut()
                            && let Ok(frames) = decoder.drain_eos()
                        {
                            for (pts, pic) in frames {
                                self.reorder.push_ready(pts, pic);
                            }
                        }
                        self.inner = None;
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.release_hw();
                        }
                        match mf::Decoder::new_vod_with_options(false, false, None) {
                            Ok(cpu) => self.inner = Some(Inner::Hardware(cpu)),
                            Err(error) => {
                                tracing::debug!("MF VOD CPU open on slot eviction failed: {error}");
                                self.needs_keyframe = true;
                                self.dirty = true;
                                return Err(DecodeError::Failed);
                            }
                        }
                    }
                    slots::SlotAction::PromoteToHw => {
                        if let Some(Inner::Hardware(decoder)) = self.inner.as_mut()
                            && let Ok(frames) = decoder.drain_eos()
                        {
                            for (pts, pic) in frames {
                                self.reorder.push_ready(pts, pic);
                            }
                        }
                        self.inner = None;
                        match mf::Decoder::new_vod_with_options(
                            true,
                            self.vod_gpu_output,
                            self.vod_adapter_luid,
                        ) {
                            Ok(hw) => {
                                if !hw.uses_d3d11() {
                                    if let Some(slot) = self.hw_slot.as_mut() {
                                        slot.disable_hw();
                                    }
                                    self.vod_prefer_d3d11 = false;
                                }
                                self.inner = Some(Inner::Hardware(hw));
                            }
                            Err(error) => {
                                tracing::debug!("MF VOD HW promotion failed: {error}");
                                if let Some(slot) = self.hw_slot.as_mut() {
                                    slot.disable_hw();
                                }
                                self.vod_prefer_d3d11 = false;
                                self.needs_keyframe = true;
                                self.dirty = true;
                                return Err(DecodeError::Failed);
                            }
                        }
                    }
                }
            }
        }
        if self.dirty {
            match self.rebuild() {
                Ok(()) => self.dirty = false,
                Err(_) => return Err(DecodeError::Failed),
            }
        }
        let inner = self.inner.as_mut().ok_or(DecodeError::Failed)?;
        match inner {
            #[cfg(windows)]
            Inner::Hardware(decoder) => {
                let result = decoder.decode_vod(access_unit, pts_100ns);
                let dims = decoder.output_dimensions();
                let uses_hw = decoder.uses_d3d11();
                if let Some(slot) = self.hw_slot.as_mut() {
                    if let Some((w, h)) = dims {
                        slot.update_pixels(w, h);
                    }
                    if slot.holds_hw() && !uses_hw {
                        slot.disable_hw();
                        self.vod_prefer_d3d11 = false;
                    }
                } else if self.vod_prefer_d3d11 && !uses_hw {
                    self.vod_prefer_d3d11 = false;
                }
                match result {
                    Ok(frames) => {
                        for (pts, pic) in frames {
                            self.reorder.push_ready(pts, pic);
                        }
                    }
                    Err(error) => {
                        tracing::debug!("MF VOD decode failed: {error}");
                        self.needs_keyframe = true;
                        self.dirty = true;
                        self.reorder.clear();
                        return Err(DecodeError::Failed);
                    }
                }
            }
            Inner::Software(decoder) => {
                let has_slice = h264::nals(access_unit).any(|nal| matches!(nal[0] & 31, 1..=5));
                let options = DecodeOptions::new().flush_after_decode(Flush::NoFlush);
                match decoder.decode_with_options(access_unit, options) {
                    Ok(opt) => {
                        if has_slice {
                            self.reorder.pending_pts.push(Reverse(pts_100ns));
                            // Cap runaway pending timestamps on malformed streams without matching output.
                            while self.reorder.pending_pts.len() > 64 {
                                self.reorder.pending_pts.pop();
                            }
                        }
                        if let Some(yuv) = opt {
                            let pic = yuv_to_picture(yuv).map_err(|_| DecodeError::Failed)?;
                            let assigned = self
                                .reorder
                                .pending_pts
                                .pop()
                                .map_or(pts_100ns, |Reverse(p)| p);
                            self.reorder.push_ready(assigned, pic);
                        }
                    }
                    Err(error) => {
                        tracing::debug!("openh264 VOD decode failed: {error}");
                        self.needs_keyframe = true;
                        self.dirty = true;
                        self.reorder.clear();
                        return Err(DecodeError::Failed);
                    }
                }
            }
        }
        if keyframe {
            self.needs_keyframe = false;
        }
        let mut out = Vec::new();
        self.reorder.drain_excess(&mut out);
        Ok(out)
    }

    /// Drains all remaining delayed/reordered VOD frames at EOS in ascending presentation timestamp order.
    pub fn finish_vod(&mut self) -> std::result::Result<Vec<(i64, Picture)>, DecodeError> {
        if !self.vod {
            return Err(DecodeError::Invalid);
        }
        if let Some(inner) = self.inner.as_mut() {
            match inner {
                #[cfg(windows)]
                Inner::Hardware(decoder) => {
                    let result = decoder.drain_eos();
                    let uses_hw = decoder.uses_d3d11();
                    if let Some(slot) = self.hw_slot.as_mut() {
                        if slot.holds_hw() && !uses_hw {
                            slot.disable_hw();
                            self.vod_prefer_d3d11 = false;
                        }
                    } else if self.vod_prefer_d3d11 && !uses_hw {
                        self.vod_prefer_d3d11 = false;
                    }
                    match result {
                        Ok(frames) => {
                            for (pts, pic) in frames {
                                self.reorder.push_ready(pts, pic);
                            }
                        }
                        Err(error) => {
                            tracing::debug!("MF VOD EOS drain failed: {error}");
                            self.dirty = true;
                            self.needs_keyframe = true;
                            self.reorder.clear();
                            return Err(DecodeError::Failed);
                        }
                    }
                }
                Inner::Software(decoder) => match decoder.flush_remaining() {
                    Ok(frames) => {
                        for yuv in frames {
                            let pic = yuv_to_picture(yuv).map_err(|_| DecodeError::Failed)?;
                            let assigned = self.reorder.pending_pts.pop().map_or(0, |Reverse(p)| p);
                            self.reorder.push_ready(assigned, pic);
                        }
                    }
                    Err(error) => {
                        tracing::debug!("openh264 VOD flush failed: {error}");
                        self.dirty = true;
                        self.needs_keyframe = true;
                        self.reorder.clear();
                        return Err(DecodeError::Failed);
                    }
                },
            }
        }
        let mut out = Vec::new();
        self.reorder.drain_all(&mut out);
        Ok(out)
    }

    /// Flushes DPB state on seek so decoding can resume cleanly from the next keyframe.
    pub fn flush_vod(&mut self) -> Result<()> {
        if !self.vod {
            return Err(Error::invalid("flush_vod called on live decoder"));
        }
        self.reorder.clear();
        self.needs_keyframe = true;
        if self.dirty {
            return self.rebuild();
        }
        if let Some(inner) = self.inner.as_mut() {
            match inner {
                #[cfg(windows)]
                Inner::Hardware(decoder) => {
                    if let Err(error) = decoder.flush() {
                        tracing::debug!("MF VOD flush failed, rebuilding decoder: {error}");
                        return self.rebuild();
                    }
                }
                Inner::Software(decoder) => {
                    let _ = decoder.flush_remaining();
                }
            }
        }
        Ok(())
    }

    fn rebuild(&mut self) -> Result<()> {
        self.inner = None;
        #[cfg(windows)]
        if let Some(slot) = self.hw_slot.as_mut()
            && slot.holds_hw()
        {
            slot.release_hw();
        }
        self.reorder.clear();
        self.inner = Some(match self.backend {
            Backend::Software if self.vod => Inner::software_vod()?,
            Backend::Software => Inner::software()?,
            #[cfg(windows)]
            Backend::Hardware if self.vod => {
                let allow_hw = if self.vod_prefer_d3d11 {
                    self.hw_slot
                        .as_mut()
                        .is_none_or(slots::SlotGuard::try_acquire_hw)
                } else {
                    false
                };
                let decoder = mf::Decoder::new_vod_with_options(
                    allow_hw,
                    self.vod_gpu_output,
                    self.vod_adapter_luid,
                )?;
                if allow_hw && !decoder.uses_d3d11() {
                    if let Some(slot) = self.hw_slot.as_mut() {
                        slot.disable_hw();
                    }
                    self.vod_prefer_d3d11 = false;
                }
                Inner::Hardware(decoder)
            }
            #[cfg(windows)]
            Backend::Hardware if self.live_prefer_d3d11 => {
                let allow_hw = self
                    .hw_slot
                    .as_mut()
                    .is_none_or(slots::SlotGuard::try_acquire_hw);
                match mf::Decoder::new_live_with_d3d11(allow_hw, self.live_adapter_luid) {
                    Ok(decoder) => {
                        if allow_hw && !decoder.uses_d3d11() {
                            if let Some(slot) = self.hw_slot.as_mut() {
                                slot.disable_hw();
                            }
                            self.live_prefer_d3d11 = false;
                        }
                        Inner::Hardware(decoder)
                    }
                    Err(error) => {
                        tracing::debug!(
                            "live hardware H.264 rebuild failed, falling back to openh264: {error}"
                        );
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.disable_hw();
                        }
                        self.live_prefer_d3d11 = false;
                        self.backend = Backend::Software;
                        Inner::software()?
                    }
                }
            }
            #[cfg(windows)]
            Backend::Hardware => match mf::Decoder::new() {
                Ok(decoder) => Inner::Hardware(decoder),
                Err(error) => {
                    tracing::debug!(
                        "CPU MF H.264 rebuild failed, falling back to openh264: {error}"
                    );
                    self.backend = Backend::Software;
                    Inner::software()?
                }
            },
            #[cfg(not(windows))]
            Backend::Hardware => return Err(Error::Unsupported("the hardware H.264 decoder")),
        });
        Ok(())
    }
}

impl Inner {
    fn software() -> Result<Self> {
        if !crate::openh264_enabled() {
            return Err(Error::unavailable("openh264 decoder is disabled"));
        }
        openh264::decoder::Decoder::new()
            .map(Self::Software)
            .map_err(|e| Error::unavailable(format!("openh264 decoder could not start: {e}")))
    }

    fn software_vod() -> Result<Self> {
        if !crate::openh264_enabled() {
            return Err(Error::unavailable("openh264 VOD decoder is disabled"));
        }
        let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
        openh264::decoder::Decoder::with_api_config(OpenH264API::from_source(), config)
            .map(Self::Software)
            .map_err(|e| Error::unavailable(format!("openh264 VOD decoder could not start: {e}")))
    }

    fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Picture>> {
        match self {
            #[cfg(windows)]
            Self::Hardware(decoder) => decoder.decode(access_unit),
            Self::Software(decoder) => {
                let decoded = match decoder.decode(access_unit) {
                    Ok(Some(yuv)) => yuv,
                    Ok(None) => return Ok(None),
                    Err(e) => return Err(Error::failed(format!("openh264: {e}"))),
                };
                Ok(Some(yuv_to_picture(decoded)?))
            }
        }
    }
}

fn yuv_to_picture(decoded: openh264::decoder::DecodedYUV<'_>) -> Result<Picture> {
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 || width.saturating_mul(height) > MAX_PICTURE_PIXELS {
        return Err(Error::failed("decoded picture has an unsupported size"));
    }
    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    let (luma_stride, cb_stride, cr_stride) = decoded.strides();
    let (width32, height32) = (width as u32, height as u32);
    let mut data = Vec::with_capacity(
        Layout::I420
            .len(width32, height32)
            .ok_or_else(|| Error::failed("picture size overflows"))?,
    );
    pack_plane(&mut data, decoded.y(), luma_stride, width, height)
        .and_then(|()| {
            pack_plane(
                &mut data,
                decoded.u(),
                cb_stride,
                chroma_width,
                chroma_height,
            )
        })
        .and_then(|()| {
            pack_plane(
                &mut data,
                decoded.v(),
                cr_stride,
                chroma_width,
                chroma_height,
            )
        })
        .ok_or_else(|| Error::failed("decoded planes are shorter than their strides say"))?;
    Ok(Picture::from_bytes(width32, height32, Layout::I420, data))
}

enum VodInner {
    H264(Decoder),
    /// The platform's decoder for the codecs openh264 and rav1d do not take: Media Foundation on Windows, GStreamer
    /// on Linux.
    #[cfg(any(windows, target_os = "linux"))]
    MfCodec(CodecDecoder),
    Av1Software(av1::Av1SoftwareDecoder),
}

/// Multi-codec VOD decoder for chat attachments, embeds, GIFV clips, and thumbnails.
///
/// Prefers hardware/platform Media Foundation decoding where available and falls back to software decoding
/// (`openh264` for H.264, `rav1d` for AV1). For AV1, if the hardware path fails before producing its first frame,
/// the decoder transparently falls back to `rav1d` and retries the packet.
// Field order: `inner` MUST drop before `hw_slot` so D3D11VA transforms and surfaces release before the slot returns.
pub struct VodDecoder {
    inner: VodInner,
    config: VodConfig,
    backend: Backend,
    backend_name: &'static str,
    prefer_hardware: bool,
    #[cfg(windows)]
    gpu_output: bool,
    #[cfg(windows)]
    adapter_luid: Option<u64>,
    #[cfg(windows)]
    hw_slot: Option<slots::SlotGuard>,
    reorder: VodReorder,
    produced_frame: bool,
    _thread: PhantomData<*const ()>,
}

impl VodDecoder {
    /// Opens the best available decoder for `config` (hardware/MF first with CPU staging readback, software fallback
    /// for H.264 and AV1).
    pub fn new(config: VodConfig) -> Result<Self> {
        Self::with_options(config, true, false, None)
    }

    /// Opens a VOD decoder configured for zero-copy shared D3D11 NV12 presentation targeting `adapter_luid` (or the
    /// default adapter when `None`). Falls back cleanly to CPU NV12 / staging readback (including 10-bit `P010` ->
    /// CPU `NV12`) and software decoding when unavailable.
    pub fn new_gpu(config: VodConfig, adapter_luid: Option<u64>) -> Result<Self> {
        Self::with_options(config, true, true, adapter_luid)
    }

    /// Opens a CPU-preferred decoder for one-shot tasks like single-frame thumbnails so idle chats avoid spinning up
    /// and immediately tearing down the shared D3D11 video device. Falls back to hardware Media Foundation MFTs only
    /// when a codec has no CPU decoder candidate on the system.
    pub fn new_cpu(config: VodConfig) -> Result<Self> {
        Self::with_options(config, false, false, None)
    }

    fn with_options(
        config: VodConfig,
        prefer_hardware: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
    ) -> Result<Self> {
        #[cfg(not(windows))]
        let _ = (gpu_output, adapter_luid);
        let initial_pixels = config
            .width
            .zip(config.height)
            .map_or(0, |(w, h)| u64::from(w).saturating_mul(u64::from(h)));
        match config.codec {
            VideoCodec::H264 => {
                // Linux: FFmpeg's decoder through GStreamer when gst-libav is there, openh264 otherwise.
                #[cfg(target_os = "linux")]
                match CodecDecoder::open_with_hardware(&config, prefer_hardware) {
                    Ok(dec) => {
                        let backend = dec.backend();
                        let name = dec.backend_name();
                        return Ok(Self::wrap(
                            VodInner::MfCodec(dec),
                            config,
                            backend,
                            name,
                            prefer_hardware,
                        ));
                    }
                    Err(error) => tracing::debug!("H.264 through GStreamer unavailable: {error}"),
                }
                // Microsoft's H.264 Media Foundation MFT rejects dimensions smaller than 48x48;
                // open openh264 directly for tiny clips/thumbnails.
                let below_mf_min =
                    config.width.is_some_and(|w| w < 48) || config.height.is_some_and(|h| h < 48);
                let dec = if below_mf_min {
                    Decoder::software_vod()?
                } else {
                    Decoder::new_vod_with_options(
                        prefer_hardware,
                        gpu_output,
                        adapter_luid,
                        initial_pixels,
                    )?
                };
                let backend = dec.backend();
                let backend_name = dec.backend_label();
                #[cfg_attr(not(windows), allow(unused_mut))]
                let mut wrapped = Self::wrap(
                    VodInner::H264(dec),
                    config,
                    backend,
                    backend_name,
                    prefer_hardware,
                );
                #[cfg(windows)]
                {
                    wrapped.gpu_output = gpu_output;
                    wrapped.adapter_luid = adapter_luid;
                }
                Ok(wrapped)
            }
            VideoCodec::Av1 => {
                if !prefer_hardware {
                    match av1::Av1SoftwareDecoder::new() {
                        Ok(dec) => {
                            return Ok(Self::wrap(
                                VodInner::Av1Software(dec),
                                config,
                                Backend::Software,
                                "rav1d",
                                false,
                            ));
                        }
                        Err(error) => {
                            tracing::debug!("rav1d AV1 decoder unavailable: {error}");
                        }
                    }
                }
                #[cfg(windows)]
                {
                    if prefer_hardware {
                        let mut slot = slots::global()
                            .register(d3d11::resolve_adapter_luid(adapter_luid), initial_pixels);
                        if slot.try_acquire_hw() {
                            match CodecDecoder::open_with_options(
                                &config,
                                true,
                                gpu_output,
                                adapter_luid,
                                true,
                            ) {
                                Ok(dec) => {
                                    if !dec.uses_d3d11() {
                                        slot.disable_hw();
                                    }
                                    let backend = dec.backend();
                                    let name = dec.backend_name();
                                    let mut wrapped = Self::wrap(
                                        VodInner::MfCodec(dec),
                                        config,
                                        backend,
                                        name,
                                        true,
                                    );
                                    wrapped.gpu_output = gpu_output;
                                    wrapped.adapter_luid = adapter_luid;
                                    wrapped.hw_slot = Some(slot);
                                    return Ok(wrapped);
                                }
                                Err(error) => {
                                    slot.disable_hw();
                                    tracing::debug!(
                                        "hardware AV1 decoder unavailable, using rav1d: {error}"
                                    );
                                }
                            }
                        } else {
                            // Slot table full: start on CPU MF or rav1d while keeping `hw_slot` (`want_hw = true`) so
                            // this stream can promote back to hardware at a keyframe once a slot frees.
                            if let Ok(dec) = CodecDecoder::open_cpu_only(&config) {
                                let backend = dec.backend();
                                let name = dec.backend_name();
                                let mut wrapped =
                                    Self::wrap(VodInner::MfCodec(dec), config, backend, name, true);
                                wrapped.gpu_output = gpu_output;
                                wrapped.adapter_luid = adapter_luid;
                                wrapped.hw_slot = Some(slot);
                                return Ok(wrapped);
                            }
                            if let Ok(sw) = av1::Av1SoftwareDecoder::new() {
                                let mut wrapped = Self::wrap(
                                    VodInner::Av1Software(sw),
                                    config,
                                    Backend::Software,
                                    "rav1d",
                                    true,
                                );
                                wrapped.gpu_output = gpu_output;
                                wrapped.adapter_luid = adapter_luid;
                                wrapped.hw_slot = Some(slot);
                                return Ok(wrapped);
                            }
                        }
                    } else if let Ok(dec) = CodecDecoder::open_with_hardware(&config, false) {
                        let backend = dec.backend();
                        let name = dec.backend_name();
                        return Ok(Self::wrap(
                            VodInner::MfCodec(dec),
                            config,
                            backend,
                            name,
                            false,
                        ));
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    match CodecDecoder::open_with_hardware(&config, prefer_hardware) {
                        Ok(dec) => {
                            let backend = dec.backend();
                            let name = dec.backend_name();
                            return Ok(Self::wrap(
                                VodInner::MfCodec(dec),
                                config,
                                backend,
                                name,
                                prefer_hardware,
                            ));
                        }
                        Err(error) => {
                            tracing::debug!(
                                "hardware AV1 decoder unavailable, using rav1d: {error}"
                            );
                        }
                    }
                }
                Self::software(VideoCodec::Av1)
            }
            VideoCodec::Vp8 | VideoCodec::Vp9 | VideoCodec::Hevc => {
                #[cfg(windows)]
                {
                    if prefer_hardware {
                        let mut slot = slots::global()
                            .register(d3d11::resolve_adapter_luid(adapter_luid), initial_pixels);
                        if slot.try_acquire_hw() {
                            let dec = CodecDecoder::open_with_options(
                                &config,
                                true,
                                gpu_output,
                                adapter_luid,
                                true,
                            )?;
                            if !dec.uses_d3d11() {
                                slot.disable_hw();
                            }
                            let backend = dec.backend();
                            let name = dec.backend_name();
                            let mut wrapped =
                                Self::wrap(VodInner::MfCodec(dec), config, backend, name, true);
                            wrapped.gpu_output = gpu_output;
                            wrapped.adapter_luid = adapter_luid;
                            wrapped.hw_slot = Some(slot);
                            Ok(wrapped)
                        } else if let Ok(dec) = CodecDecoder::open_cpu_only(&config) {
                            let backend = dec.backend();
                            let name = dec.backend_name();
                            let mut wrapped =
                                Self::wrap(VodInner::MfCodec(dec), config, backend, name, true);
                            wrapped.gpu_output = gpu_output;
                            wrapped.adapter_luid = adapter_luid;
                            wrapped.hw_slot = Some(slot);
                            Ok(wrapped)
                        } else {
                            // No CPU decoder candidate installed (hardware-only codec extension): open hardware
                            // untracked so playback never fails solely due to the slot cap.
                            slot.disable_hw();
                            drop(slot);
                            let dec = CodecDecoder::open_with_options(
                                &config,
                                true,
                                gpu_output,
                                adapter_luid,
                                true,
                            )?;
                            let backend = dec.backend();
                            let name = dec.backend_name();
                            let mut wrapped =
                                Self::wrap(VodInner::MfCodec(dec), config, backend, name, true);
                            wrapped.gpu_output = gpu_output;
                            wrapped.adapter_luid = adapter_luid;
                            Ok(wrapped)
                        }
                    } else {
                        let dec = CodecDecoder::open_with_hardware(&config, false)?;
                        let backend = dec.backend();
                        let name = dec.backend_name();
                        Ok(Self::wrap(
                            VodInner::MfCodec(dec),
                            config,
                            backend,
                            name,
                            false,
                        ))
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    let dec = CodecDecoder::open_with_hardware(&config, prefer_hardware)?;
                    let backend = dec.backend();
                    let name = dec.backend_name();
                    Ok(Self::wrap(
                        VodInner::MfCodec(dec),
                        config,
                        backend,
                        name,
                        prefer_hardware,
                    ))
                }
                #[cfg(not(any(windows, target_os = "linux")))]
                Err(Error::Unsupported("the hardware video decoder"))
            }
        }
    }

    /// Opens the hardware / Media Foundation decoder only; fails when unavailable.
    pub fn hardware(config: VodConfig) -> Result<Self> {
        match config.codec {
            VideoCodec::H264 => {
                let dec = Decoder::hardware_vod()?;
                let backend_name = dec.backend_label();
                Ok(Self::wrap(
                    VodInner::H264(dec),
                    config,
                    Backend::Hardware,
                    backend_name,
                    true,
                ))
            }
            #[cfg(any(windows, target_os = "linux"))]
            VideoCodec::Av1 | VideoCodec::Vp8 | VideoCodec::Vp9 | VideoCodec::Hevc => {
                let dec = CodecDecoder::open(&config)?;
                let backend = dec.backend();
                let name = dec.backend_name();
                Ok(Self::wrap(
                    VodInner::MfCodec(dec),
                    config,
                    backend,
                    name,
                    true,
                ))
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            _ => Err(Error::Unsupported("the hardware video decoder")),
        }
    }

    /// Opens the software decoder directly (`openh264` for H.264, `rav1d` for AV1).
    pub fn software(codec: VideoCodec) -> Result<Self> {
        let config = VodConfig::new(codec);
        match codec {
            VideoCodec::H264 => {
                let dec = Decoder::software_vod()?;
                Ok(Self::wrap(
                    VodInner::H264(dec),
                    config,
                    Backend::Software,
                    "openh264",
                    false,
                ))
            }
            VideoCodec::Av1 => {
                let dec = av1::Av1SoftwareDecoder::new()?;
                Ok(Self::wrap(
                    VodInner::Av1Software(dec),
                    config,
                    Backend::Software,
                    "rav1d",
                    false,
                ))
            }
            VideoCodec::Hevc | VideoCodec::Vp8 | VideoCodec::Vp9 => Err(Error::unavailable(
                format!("no software decoder for {}", codec.label()),
            )),
        }
    }

    fn wrap(
        inner: VodInner,
        config: VodConfig,
        backend: Backend,
        backend_name: &'static str,
        prefer_hardware: bool,
    ) -> Self {
        Self {
            inner,
            config,
            backend,
            backend_name,
            prefer_hardware,
            #[cfg(windows)]
            gpu_output: false,
            #[cfg(windows)]
            adapter_luid: None,
            #[cfg(windows)]
            hw_slot: None,
            reorder: VodReorder::new(0),
            produced_frame: false,
            _thread: PhantomData,
        }
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend_name
    }

    pub fn set_reorder(&mut self, max_reorder: usize) {
        self.reorder.max_reorder = max_reorder.min(VOD_MAX_REORDER);
        if let VodInner::H264(dec) = &mut self.inner {
            dec.set_vod_reorder(max_reorder);
        }
    }

    pub fn decode(
        &mut self,
        packet: &[u8],
        pts_100ns: i64,
        is_keyframe: bool,
    ) -> std::result::Result<Vec<(i64, Picture)>, DecodeError> {
        if packet.is_empty() || packet.len() > h264::MAX_VOD_ACCESS_UNIT {
            return Err(DecodeError::Invalid);
        }
        #[cfg(windows)]
        if is_keyframe && self.prefer_hardware {
            self.reconcile_codec_slot_at_keyframe();
        }
        match &mut self.inner {
            VodInner::H264(dec) => {
                let result = dec.decode_vod(packet, pts_100ns);
                self.backend_name = dec.backend_label();
                match result {
                    Ok(frames) => {
                        if !frames.is_empty() {
                            self.produced_frame = true;
                        }
                        Ok(frames)
                    }
                    Err(error) => {
                        if self.backend == Backend::Hardware && !self.produced_frame {
                            tracing::debug!(
                                "MF H.264 decode failed before first frame, falling back to openh264: {error:?}"
                            );
                            if let Ok(mut sw) = Decoder::software_vod() {
                                sw.set_vod_reorder(self.reorder.max_reorder);
                                self.inner = VodInner::H264(sw);
                                self.backend = Backend::Software;
                                self.backend_name = "openh264";
                                return self.decode(packet, pts_100ns, is_keyframe);
                            }
                        }
                        Err(error)
                    }
                }
            }
            #[cfg(any(windows, target_os = "linux"))]
            VodInner::MfCodec(dec) => match dec.decode_vod(packet, pts_100ns, is_keyframe) {
                Ok(frames) => {
                    #[cfg(windows)]
                    if let Some(slot) = self.hw_slot.as_mut() {
                        if let Some((_, first)) = frames.first() {
                            let (w, h) = dec
                                .output_dimensions()
                                .unwrap_or((first.width, first.height));
                            slot.update_pixels(w, h);
                        }
                        if slot.holds_hw() && !dec.uses_d3d11() {
                            slot.disable_hw();
                        }
                    }
                    if !frames.is_empty() {
                        self.produced_frame = true;
                    }
                    for (pts, pic) in frames {
                        self.reorder.push_ready(pts, pic);
                    }
                    let mut out = Vec::new();
                    self.reorder.drain_excess(&mut out);
                    Ok(out)
                }
                Err(error) => {
                    if self.config.codec == VideoCodec::Av1 && !self.produced_frame {
                        tracing::debug!(
                            "MF AV1 decode failed before first frame, falling back to rav1d: {error}"
                        );
                        if let Ok(sw) = av1::Av1SoftwareDecoder::new() {
                            self.inner = VodInner::Av1Software(sw);
                            #[cfg(windows)]
                            if let Some(slot) = self.hw_slot.as_mut() {
                                slot.disable_hw();
                            }
                            self.backend = Backend::Software;
                            self.backend_name = "rav1d";
                            self.reorder.clear();
                            return self.decode(packet, pts_100ns, is_keyframe);
                        }
                    }
                    #[cfg(windows)]
                    if !self.prefer_hardware && !self.produced_frame && !dec.uses_d3d11() {
                        tracing::debug!(
                            "MF {} CPU decode failed before first frame, retrying with D3D11: {error}",
                            self.config.codec.label()
                        );
                        if let Ok(hw) = CodecDecoder::open_with_options(
                            &self.config,
                            true,
                            self.gpu_output,
                            self.adapter_luid,
                            true,
                        ) && hw.uses_d3d11()
                        {
                            self.backend = hw.backend();
                            self.backend_name = hw.backend_name();
                            self.prefer_hardware = true;
                            self.inner = VodInner::MfCodec(hw);
                            self.reorder.clear();
                            return self.decode(packet, pts_100ns, is_keyframe);
                        }
                    }
                    tracing::debug!("MF {} decode failed: {error}", self.config.codec.label());
                    Err(DecodeError::Failed)
                }
            },
            VodInner::Av1Software(dec) => match dec.decode(packet, pts_100ns) {
                Ok(frames) => {
                    #[cfg(windows)]
                    if let Some(slot) = self.hw_slot.as_mut()
                        && let Some((_, pic)) = frames.first()
                    {
                        slot.update_pixels(pic.width, pic.height);
                    }
                    if !frames.is_empty() {
                        self.produced_frame = true;
                    }
                    for (pts, pic) in frames {
                        self.reorder.push_ready(pts, pic);
                    }
                    let mut out = Vec::new();
                    self.reorder.drain_excess(&mut out);
                    Ok(out)
                }
                Err(error) => {
                    tracing::debug!("rav1d decode failed: {error}");
                    Err(DecodeError::Failed)
                }
            },
        }
    }

    pub fn finish(&mut self) -> std::result::Result<Vec<(i64, Picture)>, DecodeError> {
        match &mut self.inner {
            VodInner::H264(dec) => {
                let result = dec.finish_vod();
                self.backend_name = dec.backend_label();
                if let Ok(frames) = &result
                    && !frames.is_empty()
                {
                    self.produced_frame = true;
                }
                result
            }
            #[cfg(any(windows, target_os = "linux"))]
            VodInner::MfCodec(dec) => {
                if let Ok(frames) = dec.drain_eos() {
                    if !frames.is_empty() {
                        self.produced_frame = true;
                    }
                    for (pts, pic) in frames {
                        self.reorder.push_ready(pts, pic);
                    }
                }
                let mut out = Vec::new();
                self.reorder.drain_all(&mut out);
                Ok(out)
            }
            VodInner::Av1Software(dec) => {
                if let Ok(frames) = dec.drain() {
                    if !frames.is_empty() {
                        self.produced_frame = true;
                    }
                    for (pts, pic) in frames {
                        self.reorder.push_ready(pts, pic);
                    }
                }
                let mut out = Vec::new();
                self.reorder.drain_all(&mut out);
                Ok(out)
            }
        }
    }

    pub fn flush(&mut self) -> Result<()> {
        self.reorder.clear();
        match &mut self.inner {
            VodInner::H264(dec) => {
                let result = dec.flush_vod();
                self.backend_name = dec.backend_label();
                result
            }
            #[cfg(any(windows, target_os = "linux"))]
            VodInner::MfCodec(dec) => {
                if let Err(error) = dec.flush() {
                    tracing::debug!(
                        "MF {} flush failed, reopening: {error}",
                        self.config.codec.label()
                    );
                    #[cfg(windows)]
                    let replacement = {
                        let wants_hw_now = self
                            .hw_slot
                            .as_ref()
                            .map_or(self.prefer_hardware, slots::SlotGuard::holds_hw);
                        let rep = if wants_hw_now {
                            CodecDecoder::open_with_options(
                                &self.config,
                                true,
                                self.gpu_output,
                                self.adapter_luid,
                                true,
                            )?
                        } else if self.hw_slot.is_some() {
                            CodecDecoder::open_cpu_only(&self.config).or_else(|_| {
                                CodecDecoder::open_with_options(
                                    &self.config,
                                    false,
                                    self.gpu_output,
                                    self.adapter_luid,
                                    true,
                                )
                            })?
                        } else {
                            CodecDecoder::open_with_hardware(&self.config, false)?
                        };
                        if let Some(slot) = self.hw_slot.as_mut()
                            && slot.holds_hw()
                            && !rep.uses_d3d11()
                        {
                            slot.disable_hw();
                        }
                        rep
                    };
                    #[cfg(target_os = "linux")]
                    let replacement =
                        CodecDecoder::open_with_hardware(&self.config, self.prefer_hardware)?;
                    self.backend = replacement.backend();
                    self.backend_name = replacement.backend_name();
                    self.inner = VodInner::MfCodec(replacement);
                }
                Ok(())
            }
            VodInner::Av1Software(dec) => {
                dec.flush();
                Ok(())
            }
        }
    }

    #[cfg(windows)]
    fn reconcile_codec_slot_at_keyframe(&mut self) {
        if matches!(self.inner, VodInner::H264(_)) {
            return;
        }
        let Some(action) = self
            .hw_slot
            .as_mut()
            .map(slots::SlotGuard::reconcile_at_keyframe)
        else {
            return;
        };
        match action {
            slots::SlotAction::Keep => {}
            slots::SlotAction::EvictToCpu => {
                // Probe CPU replacement before draining/dropping the HW decoder so hardware-only MFTs keep playing.
                let replacement = match CodecDecoder::open_cpu_only(&self.config) {
                    Ok(cpu) => {
                        let backend = cpu.backend();
                        let name = cpu.backend_name();
                        Some((VodInner::MfCodec(cpu), backend, name))
                    }
                    Err(_) if self.config.codec == VideoCodec::Av1 => {
                        av1::Av1SoftwareDecoder::new()
                            .ok()
                            .map(|sw| (VodInner::Av1Software(sw), Backend::Software, "rav1d"))
                    }
                    Err(_) => None,
                };
                if let Some((next_inner, backend, backend_name)) = replacement {
                    if let VodInner::MfCodec(dec) = &mut self.inner
                        && let Ok(frames) = dec.drain_eos()
                    {
                        if !frames.is_empty() {
                            self.produced_frame = true;
                        }
                        for (pts, pic) in frames {
                            self.reorder.push_ready(pts, pic);
                        }
                    }
                    // Replacing `self.inner` drops the old HW `MfCodecDecoder` before releasing the slot.
                    self.inner = next_inner;
                    self.backend = backend;
                    self.backend_name = backend_name;
                    if let Some(slot) = self.hw_slot.as_mut() {
                        slot.release_hw();
                    }
                }
            }
            slots::SlotAction::PromoteToHw => {
                match CodecDecoder::open_with_options(
                    &self.config,
                    true,
                    self.gpu_output,
                    self.adapter_luid,
                    true,
                ) {
                    Ok(hw) if hw.uses_d3d11() => {
                        let drained = match &mut self.inner {
                            VodInner::MfCodec(dec) => dec.drain_eos().ok(),
                            VodInner::Av1Software(dec) => dec.drain().ok(),
                            VodInner::H264(_) => None,
                        };
                        if let Some(frames) = drained {
                            if !frames.is_empty() {
                                self.produced_frame = true;
                            }
                            for (pts, pic) in frames {
                                self.reorder.push_ready(pts, pic);
                            }
                        }
                        self.backend = hw.backend();
                        self.backend_name = hw.backend_name();
                        self.inner = VodInner::MfCodec(hw);
                    }
                    Ok(_) | Err(_) => {
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.disable_hw();
                        }
                    }
                }
            }
        }
    }
}

/// Live decode support probed for the current machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DecodeCapabilities {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
}

/// Probes live decode support for H.264, H.265/HEVC, and AV1.
pub(crate) fn probe_decode_capabilities() -> DecodeCapabilities {
    #[cfg(windows)]
    let hevc = mf_codec::probe_decoder(VideoCodec::Hevc);
    #[cfg(not(windows))]
    let hevc = false;

    DecodeCapabilities {
        // H.264 has MF H.264 on Windows and openh264 everywhere.
        h264: cfg!(windows) || crate::openh264_enabled(),
        hevc,
        // AV1 has MF AV1/D3D11 when installed plus built-in `rav1d` software decoding everywhere.
        av1: true,
    }
}

enum LiveInner {
    H264(Decoder),
    #[cfg(windows)]
    MfCodec(mf_codec::MfCodecDecoder),
    Av1Software(av1::Av1SoftwareDecoder),
}

/// Multi-codec live video decoder for Go Live streams and voice calls (`H264`, `Hevc`, `Av1`).
///
/// For `H264`, delegates directly to [`Decoder`] so existing live H.264 behavior is unchanged.
/// For `Hevc`, uses Windows Media Foundation (`HEVCVideoExtension`) with shared D3D11VA zero-copy NV12 output when
/// available. For `Av1`, prefers Windows Media Foundation (`AV1VideoExtension`) and falls back transparently to
/// `rav1d` software decoding when unavailable or on pre-first-frame failure.
// Field order: `inner` MUST drop before `hw_slot` so D3D11VA transforms release before the slot returns.
pub struct LiveDecoder {
    inner: Option<LiveInner>,
    codec: VideoCodec,
    backend: Backend,
    backend_name: &'static str,
    #[cfg(windows)]
    prefer_d3d11: bool,
    #[cfg(windows)]
    gpu_output: bool,
    #[cfg(windows)]
    adapter_luid: Option<u64>,
    #[cfg(windows)]
    hw_slot: Option<slots::SlotGuard>,
    produced_frame: bool,
    needs_keyframe: bool,
    dirty: bool,
    _thread: PhantomData<*const ()>,
}

impl LiveDecoder {
    /// Opens a CPU-output live decoder for `codec`.
    pub fn new(codec: VideoCodec) -> Result<Self> {
        Self::open(codec, false, None)
    }

    /// Opens a live decoder with zero-copy shared D3D11 NV12 output targeting `adapter_luid` when supported.
    pub fn new_live_gpu(codec: VideoCodec, adapter_luid: Option<u64>) -> Result<Self> {
        Self::open(codec, true, adapter_luid)
    }

    fn open(codec: VideoCodec, gpu_output: bool, adapter_luid: Option<u64>) -> Result<Self> {
        #[cfg(not(windows))]
        let _ = (gpu_output, adapter_luid);
        match codec {
            VideoCodec::H264 => {
                let dec = if gpu_output {
                    Decoder::new_live_gpu(adapter_luid)?
                } else {
                    Decoder::new()?
                };
                let backend = dec.backend();
                let backend_name = dec.backend_label();
                Ok(Self {
                    inner: Some(LiveInner::H264(dec)),
                    codec,
                    backend,
                    backend_name,
                    #[cfg(windows)]
                    prefer_d3d11: gpu_output,
                    #[cfg(windows)]
                    gpu_output,
                    #[cfg(windows)]
                    adapter_luid,
                    #[cfg(windows)]
                    hw_slot: None,
                    produced_frame: false,
                    needs_keyframe: true,
                    dirty: false,
                    _thread: PhantomData,
                })
            }
            VideoCodec::Hevc => {
                #[cfg(windows)]
                {
                    if !mf_codec::probe_decoder(codec) {
                        return Err(Error::unavailable("no Windows HEVC decoder installed"));
                    }
                    // Some Windows HEVC transforms need MF_MT_FRAME_SIZE before
                    // SetOutputType. Wait for the first keyframe's SPS before
                    // reserving hardware or negotiating the input and output.
                    let slot =
                        slots::global().register(d3d11::resolve_adapter_luid(adapter_luid), 0);
                    Ok(Self {
                        inner: None,
                        codec,
                        backend: Backend::Software,
                        backend_name: "MF HEVC (awaiting keyframe)",
                        prefer_d3d11: true,
                        gpu_output,
                        adapter_luid,
                        hw_slot: Some(slot),
                        produced_frame: false,
                        needs_keyframe: true,
                        dirty: true,
                        _thread: PhantomData,
                    })
                }
                #[cfg(not(windows))]
                Err(Error::Unsupported("live HEVC decoder"))
            }
            VideoCodec::Av1 => {
                #[cfg(windows)]
                {
                    let mut slot = slots::global()
                        .register(d3d11::resolve_adapter_luid(adapter_luid), 0);
                    let allow_hw = slot.try_acquire_hw();
                    if allow_hw {
                        match mf_codec::MfCodecDecoder::open_live(
                            &VodConfig::new(VideoCodec::Av1),
                            true,
                            gpu_output,
                            adapter_luid,
                        ) {
                            Ok(dec) => {
                                let uses_hw = dec.uses_d3d11();
                                if !uses_hw {
                                    slot.disable_hw();
                                }
                                let backend = dec.backend();
                                let backend_name =
                                    if uses_hw { "MF AV1/D3D11" } else { "MF AV1" };
                                return Ok(Self {
                                    inner: Some(LiveInner::MfCodec(dec)),
                                    codec,
                                    backend,
                                    backend_name,
                                    prefer_d3d11: uses_hw,
                                    gpu_output,
                                    adapter_luid,
                                    hw_slot: Some(slot),
                                    produced_frame: false,
                                    needs_keyframe: true,
                                    dirty: false,
                                    _thread: PhantomData,
                                });
                            }
                            Err(error) => {
                                slot.disable_hw();
                                tracing::debug!(
                                    "live hardware AV1 decoder unavailable, using rav1d: {error}"
                                );
                            }
                        }
                    }
                    let sw = av1::Av1SoftwareDecoder::new()?;
                    Ok(Self {
                        inner: Some(LiveInner::Av1Software(sw)),
                        codec,
                        backend: Backend::Software,
                        backend_name: "rav1d",
                        prefer_d3d11: false,
                        gpu_output,
                        adapter_luid,
                        hw_slot: Some(slot),
                        produced_frame: false,
                        needs_keyframe: true,
                        dirty: false,
                        _thread: PhantomData,
                    })
                }
                #[cfg(not(windows))]
                {
                    let sw = av1::Av1SoftwareDecoder::new()?;
                    Ok(Self {
                        inner: Some(LiveInner::Av1Software(sw)),
                        codec,
                        backend: Backend::Software,
                        backend_name: "rav1d",
                        produced_frame: false,
                        needs_keyframe: true,
                        dirty: false,
                        _thread: PhantomData,
                    })
                }
            }
            VideoCodec::Vp8 | VideoCodec::Vp9 => Err(Error::Unsupported("live VP8/VP9 decoder")),
        }
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub fn backend(&self) -> Backend {
        match self.inner.as_ref() {
            Some(LiveInner::H264(dec)) => dec.backend(),
            _ => self.backend,
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match self.inner.as_ref() {
            Some(LiveInner::H264(dec)) => dec.backend_label(),
            _ => self.backend_name,
        }
    }

    pub fn uses_d3d11(&self) -> bool {
        match self.inner.as_ref() {
            Some(LiveInner::H264(dec)) => dec.uses_d3d11(),
            #[cfg(windows)]
            Some(LiveInner::MfCodec(dec)) => dec.uses_d3d11(),
            _ => false,
        }
    }

    pub fn eviction_pending(&self) -> bool {
        match self.inner.as_ref() {
            Some(LiveInner::H264(dec)) => dec.eviction_pending(),
            _ => {
                #[cfg(windows)]
                {
                    self.hw_slot
                        .as_ref()
                        .is_some_and(slots::SlotGuard::eviction_pending)
                }
                #[cfg(not(windows))]
                false
            }
        }
    }

    pub fn needs_keyframe(&self) -> bool {
        match self.inner.as_ref() {
            Some(LiveInner::H264(dec)) => dec.needs_keyframe(),
            _ => self.needs_keyframe,
        }
    }

    pub fn decode(
        &mut self,
        access_unit: &[u8],
    ) -> std::result::Result<Option<Picture>, DecodeError> {
        if let Some(LiveInner::H264(dec)) = self.inner.as_mut() {
            let res = dec.decode(access_unit);
            self.backend = dec.backend();
            self.backend_name = dec.backend_label();
            return res;
        }
        if access_unit.is_empty() || access_unit.len() > h264::MAX_ACCESS_UNIT {
            return Err(DecodeError::Invalid);
        }
        let keyframe = match self.codec {
            VideoCodec::Hevc => hevc::is_keyframe(access_unit),
            VideoCodec::Av1 => av1_obu::is_keyframe(access_unit),
            _ => false,
        };
        if self.needs_keyframe && !keyframe {
            return Err(DecodeError::NeedKeyframe);
        }
        #[cfg(windows)]
        let dimensions = if keyframe {
            let dims = match self.codec {
                VideoCodec::Hevc => h264::nals(access_unit)
                    .find(|nal| hevc::nal_type(nal) == Some(hevc::NAL_SPS))
                    .and_then(hevc::sps_dimensions),
                VideoCodec::Av1 => av1_obu::frame_dimensions(access_unit),
                _ => None,
            };
            if let Some((w, h)) = dims {
                if u64::from(w) * u64::from(h) > MAX_PICTURE_PIXELS as u64 {
                    return Err(DecodeError::Invalid);
                }
                if let Some(slot) = self.hw_slot.as_mut() {
                    slot.update_pixels(w, h);
                }
            }
            dims
        } else {
            None
        };
        #[cfg(not(windows))]
        let dimensions = None;
        if self.dirty {
            if self.codec == VideoCodec::Hevc && dimensions.is_none() {
                return Err(DecodeError::NeedKeyframe);
            }
            if let Err(error) = self.rebuild_non_h264(dimensions) {
                tracing::debug!(
                    "live {} decoder could not open: {error}",
                    self.codec.label()
                );
                return Err(DecodeError::Failed);
            }
            self.dirty = false;
        }
        match self.inner.as_mut() {
            #[cfg(windows)]
            Some(LiveInner::MfCodec(dec)) => match dec.decode_live(access_unit, keyframe) {
                Ok(pic) => {
                    if let Some(slot) = self.hw_slot.as_mut() {
                        if let Some((w, h)) = dec.output_dimensions() {
                            slot.update_pixels(w, h);
                        }
                        if slot.holds_hw() && !dec.uses_d3d11() {
                            slot.disable_hw();
                            self.prefer_d3d11 = false;
                        }
                    }
                    if pic.is_some() {
                        self.produced_frame = true;
                    }
                    if keyframe {
                        self.needs_keyframe = false;
                    }
                    Ok(pic)
                }
                Err(error) => {
                    if self.codec == VideoCodec::Av1 && !self.produced_frame {
                        tracing::debug!(
                            "live MF AV1 decode failed before first frame, falling back to rav1d: {error}"
                        );
                        self.inner = None;
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.disable_hw();
                        }
                        self.prefer_d3d11 = false;
                        if let Ok(sw) = av1::Av1SoftwareDecoder::new() {
                            self.inner = Some(LiveInner::Av1Software(sw));
                            self.backend = Backend::Software;
                            self.backend_name = "rav1d";
                            return self.decode(access_unit);
                        }
                    }
                    tracing::debug!("live MF {} decode failed: {error}", self.codec.label());
                    self.needs_keyframe = true;
                    self.dirty = true;
                    Err(DecodeError::Failed)
                }
            },
            Some(LiveInner::Av1Software(dec)) => match dec.decode(access_unit, 0) {
                Ok(frames) => {
                    let pic = frames.into_iter().last().map(|(_, p)| p);
                    if pic.is_some() {
                        self.produced_frame = true;
                    }
                    if keyframe {
                        self.needs_keyframe = false;
                    }
                    Ok(pic)
                }
                Err(error) => {
                    tracing::debug!("live rav1d AV1 decode failed: {error}");
                    self.needs_keyframe = true;
                    self.dirty = true;
                    Err(DecodeError::Failed)
                }
            },
            _ => Err(DecodeError::Failed),
        }
    }

    fn rebuild_non_h264(&mut self, dimensions: Option<(u32, u32)>) -> Result<()> {
        #[cfg(not(windows))]
        let _ = dimensions;
        self.inner = None;
        #[cfg(windows)]
        if let Some(slot) = self.hw_slot.as_mut()
            && slot.holds_hw()
        {
            slot.release_hw();
        }
        match self.codec {
            #[cfg(windows)]
            VideoCodec::Hevc => {
                let allow_hw = self.prefer_d3d11
                    && self
                        .hw_slot
                        .as_mut()
                        .is_none_or(slots::SlotGuard::try_acquire_hw);
                let mut config = VodConfig::new(VideoCodec::Hevc);
                if let Some((width, height)) = dimensions {
                    config.width = Some(width);
                    config.height = Some(height);
                }
                let dec = mf_codec::MfCodecDecoder::open_live(
                    &config,
                    allow_hw,
                    self.gpu_output && allow_hw,
                    self.adapter_luid,
                )?;
                let uses_hw = dec.uses_d3d11();
                if allow_hw && !uses_hw {
                    if let Some(slot) = self.hw_slot.as_mut() {
                        slot.disable_hw();
                    }
                    self.prefer_d3d11 = false;
                }
                self.backend = dec.backend();
                self.backend_name = if uses_hw { "MF HEVC/D3D11" } else { "MF HEVC" };
                self.inner = Some(LiveInner::MfCodec(dec));
                Ok(())
            }
            VideoCodec::Av1 => {
                #[cfg(windows)]
                if self.prefer_d3d11
                    && self
                        .hw_slot
                        .as_mut()
                        .is_none_or(slots::SlotGuard::try_acquire_hw)
                    && let Ok(dec) = mf_codec::MfCodecDecoder::open_live(
                        &VodConfig::new(VideoCodec::Av1),
                        true,
                        self.gpu_output,
                        self.adapter_luid,
                    )
                {
                    let uses_hw = dec.uses_d3d11();
                    if !uses_hw {
                        if let Some(slot) = self.hw_slot.as_mut() {
                            slot.disable_hw();
                        }
                        self.prefer_d3d11 = false;
                    }
                    self.backend = dec.backend();
                    self.backend_name = if uses_hw { "MF AV1/D3D11" } else { "MF AV1" };
                    self.inner = Some(LiveInner::MfCodec(dec));
                    return Ok(());
                }
                let sw = av1::Av1SoftwareDecoder::new()?;
                self.backend = Backend::Software;
                self.backend_name = "rav1d";
                self.inner = Some(LiveInner::Av1Software(sw));
                Ok(())
            }
            _ => Err(Error::Unsupported("live video decoder rebuild")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{Chroma, PixelOrder, Raw, to_yuv420};
    use crate::encode::{Config, Content, Encoder, Profile};

    /// A test card: black with a pure red square at (16..48, 16..48) of a 128x96 picture, as BGRA.
    pub(crate) fn test_card(width: usize, height: usize) -> Vec<u8> {
        let mut bgra = vec![0u8; width * height * 4];
        for pixel in bgra.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[0, 0, 0, 255]);
        }
        for y in 16..48 {
            for x in 16..48 {
                bgra[(y * width + x) * 4..][..4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        bgra
    }

    pub(crate) fn encoder(width: u32, height: u32) -> Encoder {
        Encoder::software(Config {
            codec: VideoCodec::H264,
            width,
            height,
            fps: 30,
            bitrate: 2_000_000,
            max_bytes: h264::MAX_ACCESS_UNIT,
            profile: Profile::Main,
            content: Content::Screen,
        })
        .unwrap()
    }

    fn yuv(bgra: &[u8], width: usize, height: usize) -> Vec<u8> {
        let mut out = vec![0; width * height * 3 / 2];
        let frame = Raw {
            width,
            height,
            stride: width * 4,
            order: PixelOrder::Bgra,
            data: bgra,
        };
        to_yuv420(frame, width, height, Chroma::Planar, &mut out).unwrap();
        out
    }

    fn rgb_at(rgba: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
        let at = (y * width + x) * 4;
        [rgba[at], rgba[at + 1], rgba[at + 2]]
    }

    /// Software encode, software decode: the size survives, the red square comes back red and the black stays black
    /// within a stated tolerance (lossy coding at 2 Mb/s plus 4:2:0 chroma: 24 levels), and keyframes are honoured.
    #[test]
    fn software_round_trip_keeps_size_and_colours() {
        let (width, height) = (128usize, 96usize);
        let planes = yuv(&test_card(width, height), width, height);
        let mut encoder = encoder(width as u32, height as u32);
        let mut decoder = Decoder::software().unwrap();
        assert!(decoder.needs_keyframe());

        let first = encoder
            .encode(&planes, Chroma::Planar, true)
            .unwrap()
            .unwrap();
        assert!(first.keyframe && h264::is_keyframe(&first.data));
        assert!(h264::has_parameter_sets(&first.data));
        let picture = decoder.decode(&first.data).unwrap().expect("a picture");
        assert!(!decoder.needs_keyframe());
        assert_eq!(
            (picture.width, picture.height),
            (width as u32, height as u32)
        );
        assert_eq!(picture.layout, Layout::I420);
        let rgba = picture.to_rgba().unwrap();
        let inside = rgb_at(&rgba, width, 32, 32);
        assert!(
            inside[0] >= 255 - 24 && inside[1] <= 24 && inside[2] <= 24,
            "red square decoded as {inside:?}"
        );
        for outside in [(4, 4), (100, 80), (70, 30)] {
            let pixel = rgb_at(&rgba, width, outside.0, outside.1);
            assert!(pixel.iter().all(|&c| c <= 24), "black decoded as {pixel:?}");
        }

        // Delta frames follow without a keyframe request; a requested keyframe really is one.
        let mut deltas = 0;
        for _ in 0..4 {
            if let Some(out) = encoder.encode(&planes, Chroma::Planar, false).unwrap() {
                assert!(!out.keyframe);
                decoder.decode(&out.data).unwrap();
                deltas += 1;
            }
        }
        assert!(deltas > 0);
        let forced = encoder
            .encode(&planes, Chroma::Planar, true)
            .unwrap()
            .unwrap();
        assert!(forced.keyframe && h264::has_parameter_sets(&forced.data));
    }

    #[test]
    fn errors_demand_a_keyframe_and_the_next_one_recovers() {
        let (width, height) = (64usize, 64usize);
        let planes = yuv(&test_card(width, height), width, height);
        let mut encoder = encoder(64, 64);
        let mut decoder = Decoder::software().unwrap();

        // A delta frame before any keyframe is refused without being fed.
        let key = encoder
            .encode(&planes, Chroma::Planar, true)
            .unwrap()
            .unwrap();
        let delta = loop {
            if let Some(out) = encoder.encode(&planes, Chroma::Planar, false).unwrap() {
                break out;
            }
        };
        assert_eq!(
            decoder.decode(&delta.data).unwrap_err(),
            DecodeError::NeedKeyframe
        );
        assert_eq!(decoder.decode(&[]).unwrap_err(), DecodeError::Invalid);
        assert!(decoder.needs_keyframe());

        decoder.decode(&key.data).unwrap();
        assert!(!decoder.needs_keyframe());
        assert!(decoder.decode(&delta.data).is_ok());

        // Garbage that claims to be a keyframe fails and puts the decoder back to waiting.
        let garbage = [0, 0, 0, 1, 0x65, 0xde, 0xad, 0xbe, 0xef, 0x13, 0x37];
        if decoder.decode(&garbage).is_err() {
            assert!(decoder.needs_keyframe());
            assert_eq!(
                decoder.decode(&delta.data).unwrap_err(),
                DecodeError::NeedKeyframe
            );
        }
        // A real keyframe always brings it back.
        let key = encoder
            .encode(&planes, Chroma::Planar, true)
            .unwrap()
            .unwrap();
        decoder.decode(&key.data).unwrap();
        assert!(!decoder.needs_keyframe());
    }

    #[test]
    fn vod_reorder_buffer_emits_monotonic_pts_across_b_frame_patterns() {
        let mut reorder = VodReorder::new(VOD_MAX_REORDER);
        let blank = Picture::from_bytes(2, 2, Layout::Rgba, vec![0; 16]);
        let dts_to_pts = [
            0, 1_000_000, 333_333, 666_666, 2_000_000, 1_333_333, 1_666_666,
        ];
        let mut out = Vec::new();
        for &pts in &dts_to_pts {
            reorder.push_ready(pts, blank.clone());
            reorder.drain_excess(&mut out);
        }
        assert!(out.is_empty());
        reorder.drain_all(&mut out);
        let got: Vec<i64> = out.into_iter().map(|(pts, _)| pts).collect();
        assert_eq!(
            got,
            vec![
                0, 333_333, 666_666, 1_000_000, 1_333_333, 1_666_666, 2_000_000
            ]
        );
    }

    #[test]
    fn vod_software_decodes_flushes_and_seeks_cleanly() {
        let (width, height) = (128usize, 96usize);
        let planes = yuv(&test_card(width, height), width, height);
        let mut encoder = encoder(width as u32, height as u32);
        let mut encoded = Vec::new();
        for i in 0..8 {
            if let Some(frame) = encoder.encode(&planes, Chroma::Planar, i % 4 == 0).unwrap() {
                encoded.push((i as i64 * 333_333, frame));
            }
        }
        assert!(encoded.len() >= 4);

        let mut decoder = Decoder::software_vod().unwrap();
        let mut frames = Vec::new();
        for (pts, au) in &encoded {
            frames.extend(decoder.decode_vod(&au.data, *pts).unwrap());
        }
        frames.extend(decoder.finish_vod().unwrap());
        assert_eq!(frames.len(), encoded.len());
        for pair in frames.windows(2) {
            assert!(pair[0].0 < pair[1].0);
        }

        // Flush simulates a seek: delta frames wait for the seek keyframe, then decode resumes.
        decoder.flush_vod().unwrap();
        assert!(decoder.needs_keyframe());
        assert_eq!(
            decoder.decode_vod(&encoded[1].1.data, 0).unwrap_err(),
            DecodeError::NeedKeyframe
        );
        let mut after_seek = decoder.decode_vod(&encoded[0].1.data, 10_000_000).unwrap();
        after_seek.extend(decoder.finish_vod().unwrap());
        assert_eq!(after_seek.len(), 1);
        assert_eq!(after_seek[0].0, 10_000_000);
    }

    #[test]
    fn vod_allows_access_units_larger_than_live_two_mib_cap() {
        let mut live = Decoder::software().unwrap();
        let mut vod = Decoder::software_vod().unwrap();
        let (width, height) = (64usize, 64usize);
        let planes = yuv(&test_card(width, height), width, height);
        let mut encoder = encoder(width as u32, height as u32);
        let key = encoder
            .encode(&planes, Chroma::Planar, true)
            .unwrap()
            .unwrap();
        let mut padded = key.data.clone();
        // SEI filler NAL so total AU size exceeds 2 MiB MAX_ACCESS_UNIT.
        padded.extend_from_slice(&[0, 0, 0, 1, 0x0C]);
        padded.resize(h264::MAX_ACCESS_UNIT + 256, 0xFF);
        assert_eq!(live.decode(&padded).unwrap_err(), DecodeError::Invalid);
        let mut frames = vod.decode_vod(&padded, 0).unwrap();
        frames.extend(vod.finish_vod().unwrap());
        assert_eq!(frames.len(), 1);
    }

    #[test]
    #[ignore = "starts the hardware decoder"]
    fn the_default_decoder_works_whichever_backend_it_picked() {
        let mut decoder = Decoder::new().unwrap();
        assert!(decoder.needs_keyframe());
        let _ = decoder.backend();
        assert_eq!(
            decoder
                .decode(&vec![0; h264::MAX_ACCESS_UNIT + 1])
                .unwrap_err(),
            DecodeError::Invalid
        );
    }

    /// Decoding paused for a while (no access unit fed) and resumed at a keyframe gives the very pictures an
    /// uninterrupted decoder gives from that keyframe on: nothing of what came before the gap leaks into them. Run on
    /// the decoder calls use (`Decoder::new`, Media Foundation where present) and on openh264.
    #[test]
    fn a_decoder_resumed_at_a_keyframe_after_a_gap_matches_one_that_never_paused() {
        let (width, height) = (128usize, 96usize);
        let mut encoder = encoder(width as u32, height as u32);
        // A square moving across a gradient, so every picture predicts from the one before; keyframes at 0 and 24.
        let mut units = Vec::new();
        for index in 0..40usize {
            let mut bgra = test_card(width, height);
            for (at, pixel) in bgra.chunks_exact_mut(4).enumerate() {
                let (x, y) = (at % width, at / width);
                if !(16..48).contains(&y) || !(16..48).contains(&x) {
                    pixel[1] = ((x + y + index * 3) % 200) as u8;
                }
            }
            let shift = index * 2 % (width - 40);
            for y in 60..80 {
                for x in shift..shift + 20 {
                    bgra[(y * width + x) * 4..][..4].copy_from_slice(&[255, 255, 0, 255]);
                }
            }
            let planes = yuv(&bgra, width, height);
            let out = encoder
                .encode(&planes, Chroma::Planar, index == 0 || index == 24)
                .unwrap()
                .expect("one access unit a picture");
            assert_eq!(out.keyframe, index == 0 || index == 24, "picture {index}");
            units.push(out.data);
        }
        for make in [Decoder::new as fn() -> Result<Decoder>, Decoder::software] {
            let (mut whole, mut resumed) = (make().unwrap(), make().unwrap());
            let mut expected = Vec::new();
            let mut got = Vec::new();
            for (index, unit) in units.iter().enumerate() {
                let picture = whole.decode(unit).unwrap();
                if index >= 26 {
                    expected.push(picture.and_then(|p| p.materialize().map(|b| b.to_vec())));
                }
                // The gap: pictures 6 to 23 never reach the second decoder.
                if (6..24).contains(&index) {
                    continue;
                }
                let picture = resumed.decode(unit).unwrap();
                if index >= 26 {
                    got.push(picture.and_then(|p| p.materialize().map(|b| b.to_vec())));
                }
            }
            assert!(
                expected.iter().all(Option::is_some),
                "{:?}",
                whole.backend()
            );
            assert!(
                got == expected,
                "{:?}: pictures after the resume differ",
                whole.backend()
            );
        }
    }

    #[test]
    fn vod_decoder_h264_round_trip_and_pre_first_frame_fallback() {
        for (width, height) in [(64usize, 48usize), (128, 96)] {
            let planes = yuv(&test_card(width, height), width, height);
            let mut enc = encoder(width as u32, height as u32);
            let mut encoded = Vec::new();
            for i in 0..6 {
                if let Some(frame) = enc.encode(&planes, Chroma::Planar, i == 0).unwrap() {
                    encoded.push((i as i64 * 333_333, frame));
                }
            }
            assert!(encoded.len() >= 4);

            let cfg = VodConfig {
                codec: VideoCodec::H264,
                width: Some(width as u32),
                height: Some(height as u32),
                extra_data: Vec::new(),
            };
            let mut vod = VodDecoder::new(cfg.clone()).unwrap();
            let mut frames = Vec::new();
            for (pts, au) in &encoded {
                frames.extend(vod.decode(&au.data, *pts, au.keyframe).unwrap());
            }
            frames.extend(vod.finish().unwrap());
            assert_eq!(frames.len(), encoded.len(), "{width}x{height}");
            assert_eq!(
                (frames[0].1.width, frames[0].1.height),
                (width as u32, height as u32)
            );
            let rgba = frames[0].1.to_rgba().unwrap();
            let inside = rgb_at(&rgba, width, 32, 32);
            assert!(
                inside[0] >= 255 - 24 && inside[1] <= 24 && inside[2] <= 24,
                "{width}x{height} ({}) red square decoded as {inside:?}",
                vod.backend_name()
            );

            // Seek flush resets cleanly and decodes the keyframe again.
            vod.flush().unwrap();
            let mut after = vod
                .decode(&encoded[0].1.data, 5_000_000, encoded[0].1.keyframe)
                .unwrap();
            after.extend(vod.finish().unwrap());
            assert_eq!(after.len(), 1);
            assert_eq!(after[0].0, 5_000_000);

            #[cfg(windows)]
            if width == 128 {
                // Live decoder stays on CPU MF (never D3D11VA).
                let live = Decoder::new().unwrap();
                assert_eq!(live.backend_label(), "MF H.264");

                // Pre-first-frame D3D11VA error transparently switches VodDecoder to CPU MF ("MF H.264")
                // while keeping Backend::Hardware and preserving rebuild preference.
                let mut fb = VodDecoder::new(cfg).unwrap();
                if fb.backend_name() == "MF H.264/D3D11" {
                    if let VodInner::H264(ref mut dec) = fb.inner
                        && let Some(Inner::Hardware(ref mut mf_dec)) = dec.inner
                    {
                        mf_dec.inject_d3d11_error_for_test();
                    }
                    let mut out = Vec::new();
                    for (pts, au) in &encoded {
                        out.extend(fb.decode(&au.data, *pts, au.keyframe).unwrap());
                    }
                    out.extend(fb.finish().unwrap());
                    assert_eq!(fb.backend(), Backend::Hardware);
                    assert_eq!(fb.backend_name(), "MF H.264");
                    assert_eq!(out.len(), encoded.len());
                    if let VodInner::H264(ref mut dec) = fb.inner {
                        assert!(!dec.vod_prefer_d3d11);
                        dec.rebuild().unwrap();
                        assert_eq!(dec.backend_label(), "MF H.264");
                    }
                }
            }
        }
    }

    #[test]
    fn vod_decoder_new_cpu_decodes_h264_without_d3d11_device() {
        let (width, height) = (128usize, 96usize);
        let planes = yuv(&test_card(width, height), width, height);
        let mut enc = encoder(width as u32, height as u32);
        let key = enc
            .encode(&planes, Chroma::Planar, true)
            .unwrap()
            .expect("keyframe");

        let cfg = VodConfig {
            codec: VideoCodec::H264,
            width: Some(width as u32),
            height: Some(height as u32),
            extra_data: Vec::new(),
        };
        let is_cpu_h264 = |name: &str| {
            #[cfg(target_os = "linux")]
            {
                matches!(name, "GStreamer H.264 (FFmpeg)" | "openh264")
            }
            #[cfg(not(target_os = "linux"))]
            {
                matches!(name, "MF H.264" | "openh264")
            }
        };
        let mut vod = VodDecoder::new_cpu(cfg).unwrap();
        assert!(
            is_cpu_h264(vod.backend_name()),
            "unexpected CPU backend: {}",
            vod.backend_name()
        );
        assert!(!vod.prefer_hardware);

        #[cfg(windows)]
        if let VodInner::H264(ref dec) = vod.inner {
            assert!(!dec.vod_prefer_d3d11);
            if let Some(Inner::Hardware(ref mf_dec)) = dec.inner {
                assert!(!mf_dec.uses_d3d11());
                assert!(mf_dec.d3d11_device_id().is_none());
            }
        }

        let mut frames = vod.decode(&key.data, 0, true).unwrap();
        frames.extend(vod.finish().unwrap());
        assert_eq!(frames.len(), 1);
        assert_eq!(
            (frames[0].1.width, frames[0].1.height),
            (width as u32, height as u32)
        );
        let rgba = frames[0].1.to_rgba().unwrap();
        let inside = rgb_at(&rgba, width, 32, 32);
        assert!(
            inside[0] >= 255 - 24 && inside[1] <= 24 && inside[2] <= 24,
            "red square decoded as {inside:?} ({})",
            vod.backend_name()
        );
        assert!(is_cpu_h264(vod.backend_name()));

        // Flush and rebuild stay on CPU without acquiring a D3D11 device.
        vod.flush().unwrap();
        assert!(is_cpu_h264(vod.backend_name()));
        #[cfg(windows)]
        if let VodInner::H264(ref mut dec) = vod.inner {
            dec.rebuild().unwrap();
            assert!(!dec.vod_prefer_d3d11);
            if let Some(Inner::Hardware(ref mf_dec)) = dec.inner {
                assert!(!mf_dec.uses_d3d11());
                assert!(mf_dec.d3d11_device_id().is_none());
            }
        }

        let av1 = VodDecoder::new_cpu(VodConfig::new(VideoCodec::Av1)).unwrap();
        assert_eq!(av1.backend(), Backend::Software);
        assert_eq!(av1.backend_name(), "rav1d");
    }

    #[cfg(windows)]
    #[test]
    fn resolve_adapter_luid_matches_default_d3d11_device() {
        let resolved = d3d11::resolve_adapter_luid(None);
        if let Ok(readback) = d3d11::D3d11Readback::open_for_adapter(None) {
            assert_eq!(resolved, readback.adapter_luid());
            assert_eq!(
                d3d11::resolve_adapter_luid(Some(readback.adapter_luid())),
                readback.adapter_luid()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn vod_decoder_new_gpu_decodes_nv12_and_preserves_colours() {
        let (width, height) = (128usize, 96usize);
        let planes = yuv(&test_card(width, height), width, height);
        let mut enc = encoder(width as u32, height as u32);
        let mut encoded = Vec::new();
        for i in 0..4 {
            if let Some(frame) = enc.encode(&planes, Chroma::Planar, i == 0).unwrap() {
                encoded.push((i as i64 * 333_333, frame));
            }
        }
        let cfg = VodConfig {
            codec: VideoCodec::H264,
            width: Some(width as u32),
            height: Some(height as u32),
            extra_data: Vec::new(),
        };
        let mut vod = VodDecoder::new_gpu(cfg, None).unwrap();
        let mut frames = Vec::new();
        for (pts, au) in &encoded {
            frames.extend(vod.decode(&au.data, *pts, au.keyframe).unwrap());
        }
        frames.extend(vod.finish().unwrap());
        assert_eq!(frames.len(), encoded.len());
        assert_eq!(frames[0].1.layout, Layout::Nv12);
        assert_eq!(
            (frames[0].1.width, frames[0].1.height),
            (width as u32, height as u32)
        );
        let rgba = frames[0].1.to_rgba().unwrap();
        let inside = rgb_at(&rgba, width, 32, 32);
        assert!(
            inside[0] >= 255 - 24 && inside[1] <= 24 && inside[2] <= 24,
            "red square decoded as {inside:?} ({})",
            vod.backend_name()
        );
    }

    #[cfg(windows)]
    #[test]
    fn hw_slot_table_evicts_and_repromotes_live_and_vod_decoders_at_keyframes() {
        let encode_gop = |w: usize, h: usize| -> Vec<Vec<u8>> {
            let planes = yuv(&test_card(w, h), w, h);
            let mut enc = encoder(w as u32, h as u32);
            let mut out = Vec::new();
            for i in 0..3 {
                if let Some(frame) = enc.encode(&planes, Chroma::Planar, i == 0).unwrap() {
                    out.push(frame.data);
                }
            }
            out
        };
        let small_gop = encode_gop(64, 48);
        let big_gop = encode_gop(128, 96);

        // Live GPU decoders sharing a cap=1 table.
        let live_table = slots::HwSlotTable::with_cap(1);
        let mut small_live = Decoder::new_live_gpu_in(None, &live_table).unwrap();
        if small_live.uses_d3d11() {
            let _ = small_live.decode(&small_gop[0]).unwrap();
            let mut big_live = Decoder::new_live_gpu_in(None, &live_table).unwrap();
            assert!(
                !big_live.uses_d3d11(),
                "strict cap=1 keeps 2nd decoder on CPU"
            );
            assert!(
                big_live.live_prefer_d3d11,
                "slot denial must keep live_prefer_d3d11"
            );
            // Feeding 128x96 keyframe updates `big_live`'s pixels from SPS -> `small_live` pending eviction.
            let _ = big_live.decode(&big_gop[0]).unwrap();
            assert!(small_live.eviction_pending());
            // Delta frame never evicts mid-GOP.
            let _ = small_live.decode(&small_gop[1]).unwrap();
            assert!(small_live.uses_d3d11());
            // Next keyframe evicts `small_live` to CPU while keeping `live_prefer_d3d11 = true`.
            let _ = small_live.decode(&small_gop[0]).unwrap();
            assert!(!small_live.uses_d3d11());
            assert!(small_live.live_prefer_d3d11);
            // Next keyframe promotes `big_live` to D3D11VA.
            let _ = big_live.decode(&big_gop[0]).unwrap();
            assert!(big_live.uses_d3d11());
            // Dropping `big_live` releases the slot; `small_live` re-promotes at its next keyframe.
            drop(big_live);
            let _ = small_live.decode(&small_gop[0]).unwrap();
            assert!(small_live.uses_d3d11());
        }

        // VOD H.264 decoders sharing a cap=1 table drain outgoing GOP and preserve `vod_prefer_d3d11`.
        let vod_table = slots::HwSlotTable::with_cap(1);
        let mut small_vod =
            Decoder::hardware_vod_with_options_in(true, true, None, 64 * 48, &vod_table).unwrap();
        if small_vod.uses_d3d11() {
            let mut produced = Vec::new();
            for (i, au) in small_gop.iter().enumerate() {
                produced.extend(small_vod.decode_vod(au, i as i64 * 333_333).unwrap());
            }
            let mut big_vod =
                Decoder::hardware_vod_with_options_in(true, true, None, 128 * 96, &vod_table)
                    .unwrap();
            assert!(!big_vod.uses_d3d11());
            assert!(big_vod.vod_prefer_d3d11);
            assert!(small_vod.eviction_pending());

            // Evict `small_vod` at a second GOP's keyframe without losing frames from the first GOP.
            produced.extend(small_vod.decode_vod(&small_gop[0], 1_000_000).unwrap());
            assert!(!small_vod.uses_d3d11());
            assert!(small_vod.vod_prefer_d3d11);
            produced.extend(small_vod.finish_vod().unwrap());
            assert_eq!(produced.len(), small_gop.len() + 1);
            assert!(small_vod.vod_prefer_d3d11);

            // `big_vod` promotes at its keyframe; after dropping it, `small_vod` re-promotes.
            let _ = big_vod.decode_vod(&big_gop[0], 0).unwrap();
            assert!(big_vod.uses_d3d11());
            drop(big_vod);
            small_vod.flush_vod().unwrap();
            let _ = small_vod.decode_vod(&small_gop[0], 2_000_000).unwrap();
            assert!(small_vod.uses_d3d11());
        }
    }

    #[test]
    fn software_decoders_refuse_to_open_when_openh264_is_disabled() {
        let live = crate::with_openh264_override(false, || Decoder::software().err());
        assert!(matches!(live, Some(Error::Unavailable(_))), "{live:?}");
        let vod = crate::with_openh264_override(false, || Decoder::software_vod().err());
        assert!(matches!(vod, Some(Error::Unavailable(_))), "{vod:?}");
    }
}
