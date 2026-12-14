//! Media Foundation H.264 decoder transform (`CLSID_MSH264DecoderMFT`), giving NV12 cropped straight out of the
//! output surface. Adapted from Serein's `crates/platform/src/video/live_windows.rs` (MIT OR Apache-2.0).
//!
//! Live call and screen-share decoding defaults to CPU (`Decoder::new()`): on a 2560x1440 Go Live stream, GPU
//! read-back via `ConvertToContiguousBuffer` cost 42 ms a picture (worst 65 ms,
//! `bench::bench_go_live_1440p60_picture_path`, RTX 3090) vs 7 ms a picture on CPU. Callers presenting directly via
//! shared D3D11 NV12 textures can opt into `Decoder::new_live_gpu(adapter_luid)` to keep decoded pictures on the GPU
//! (falling back per-frame to staging readback on odd crops or 8-slot pool exhaustion, and to CPU MF on pre-first-
//! frame or repeated D3D11VA failures).
//!
//! VOD playback (`Decoder::new_vod()`) omits low-latency mode so Main/High B-frame DPB reordering works, and opts
//! into the shared reference-counted D3D11VA device (`decode/d3d11.rs`) with automatic fallback to CPU Media
//! Foundation if D3D11VA fails at open or before producing the first valid output frame.
#![allow(unsafe_code)]

use super::d3d11::{D3d11Readback, MAX_OUTPUT_BYTES};
use crate::mfrt::Runtime;
use crate::picture::pack_plane;
use crate::{Error, Layout, Picture, Result};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::Interface,
};

/// 100 ns units per picture at a nominal 30 fps; only monotonicity matters to the decoder.
const TICKS_PER_PICTURE: i64 = 333_333;
/// Cap on access units buffered before the first D3D11VA output frame so a delayed pre-first-frame failure can replay
/// from the opening keyframe on CPU MF without holding unbounded memory.
const MAX_FALLBACK_REPLAY_FRAMES: usize = 32;
const MAX_FALLBACK_REPLAY_BYTES: usize = 16 * 1024 * 1024;
/// Consecutive live D3D11VA errors before a live GPU decoder permanently downgrades to CPU MF.
const MAX_LIVE_D3D11_ERRORS: u32 = 3;

fn unavailable(what: &str, error: impl std::fmt::Display) -> Error {
    Error::unavailable(format!("Media Foundation H.264 decoder: {what}: {error}"))
}

fn failed(what: &str, error: impl std::fmt::Display) -> Error {
    Error::failed(format!("Media Foundation H.264 decoder: {what}: {error}"))
}

#[derive(Default)]
struct FallbackReplay {
    samples: Vec<(i64, Vec<u8>)>,
    bytes: usize,
    overflowed: bool,
}

impl FallbackReplay {
    fn push(&mut self, pts_100ns: i64, access_unit: &[u8]) {
        if self.overflowed {
            return;
        }
        let next_bytes = self.bytes.saturating_add(access_unit.len());
        if self.samples.len() >= MAX_FALLBACK_REPLAY_FRAMES
            || next_bytes > MAX_FALLBACK_REPLAY_BYTES
        {
            self.samples.clear();
            self.samples.shrink_to_fit();
            self.bytes = 0;
            self.overflowed = true;
            return;
        }
        self.bytes = next_bytes;
        self.samples.push((pts_100ns, access_unit.to_vec()));
    }
}

// Field order: `transform` releases before `d3d11`, and both release before `_runtime` shuts down.
pub(super) struct Decoder {
    transform: IMFTransform,
    d3d11: Option<D3d11Readback>,
    _runtime: Runtime,
    waiter: crate::throttle::Waiter,
    pictures: i64,
    /// Pictures released so far; while it keeps up with `pictures` the transform runs without delay.
    released: i64,
    output: Option<OutputFormat>,
    provides_samples: bool,
    produced_frame: bool,
    gpu_output: bool,
    consecutive_d3d11_errors: u32,
    replay: Option<FallbackReplay>,
    #[cfg(test)]
    inject_d3d11_error: bool,
}

/// How long a decode waits, in 1 ms steps, for a picture the transform's decoding threads are still finishing, while
/// the transform has released one picture per access unit so far. A transform that holds pictures back stops this.
const SETTLE_STEPS: u32 = 8;

#[derive(Clone, Copy)]
struct OutputFormat {
    width: u32,
    height: u32,
    stride: u32,
    crop: (u32, u32, u32, u32),
}

impl Decoder {
    /// Live call / screen-share decoder: low-latency mode, strictly on CPU.
    pub(super) fn new() -> Result<Self> {
        Self::with_mode(true, false, false, None)
    }

    /// Opt-in live call / screen-share decoder using shared D3D11VA zero-copy NV12 output on `adapter_luid` (or the
    /// default adapter when `None`), falling back cleanly to CPU Media Foundation if D3D11VA cannot open.
    #[cfg(test)]
    pub(super) fn new_live_gpu(adapter_luid: Option<u64>) -> Result<Self> {
        Self::new_live_with_d3d11(true, adapter_luid)
    }

    /// Live call / screen-share decoder with explicit slot-controlled D3D11VA admission; when `use_d3d11` is `false`,
    /// opens CPU Media Foundation directly without touching the shared D3D11 device.
    pub(super) fn new_live_with_d3d11(use_d3d11: bool, adapter_luid: Option<u64>) -> Result<Self> {
        if use_d3d11 {
            match Self::with_mode(true, true, true, adapter_luid) {
                Ok(decoder) => Ok(decoder),
                Err(error) => {
                    tracing::debug!(
                        adapter_luid = ?adapter_luid,
                        "Media Foundation H.264 live D3D11VA unavailable, falling back to CPU: {error}"
                    );
                    Self::with_mode(true, false, false, None)
                }
            }
        } else {
            Self::with_mode(true, false, false, None)
        }
    }

    /// VOD decoder: omits `CODECAPI_AVLowLatencyMode` so B-frame DPB reordering works, trying shared D3D11VA first
    /// and falling back to CPU Media Foundation on open failure.
    #[cfg(test)]
    pub(super) fn new_vod() -> Result<Self> {
        Self::new_vod_with_hardware(true)
    }

    /// VOD decoder with explicit D3D11VA preference (CPU staging readback); when `use_d3d11` is true, falls back
    /// cleanly to CPU MF on open failure.
    #[cfg(test)]
    pub(super) fn new_vod_with_hardware(use_d3d11: bool) -> Result<Self> {
        Self::new_vod_with_options(use_d3d11, false, None)
    }

    /// VOD decoder with explicit D3D11VA preference, optional zero-copy shared NV12 export (`gpu_output`), and target
    /// DXGI adapter LUID.
    pub(super) fn new_vod_with_options(
        use_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
    ) -> Result<Self> {
        if use_d3d11 {
            match Self::with_mode(false, true, gpu_output, adapter_luid) {
                Ok(decoder) => Ok(decoder),
                Err(error) => {
                    tracing::debug!(
                        adapter_luid = ?adapter_luid,
                        "Media Foundation H.264 VOD D3D11VA unavailable, falling back to CPU: {error}"
                    );
                    Self::with_mode(false, false, false, None)
                }
            }
        } else {
            Self::with_mode(false, false, false, None)
        }
    }

    pub(super) fn uses_d3d11(&self) -> bool {
        self.d3d11.is_some()
    }

    pub(super) fn output_dimensions(&self) -> Option<(u32, u32)> {
        // Ignore the MFT's pre-SPS placeholder `MF_MT_FRAME_SIZE` (e.g. 720x480 / 1920x1088) until a frame has
        // actually been decoded after stream-change negotiation.
        self.produced_frame
            .then_some(self.output)
            .flatten()
            .map(|o| (o.crop.2, o.crop.3))
    }

    pub(super) fn adapter_luid(&self) -> Option<u64> {
        self.d3d11.as_ref().map(D3d11Readback::adapter_luid)
    }

    #[cfg(test)]
    pub(super) fn d3d11_device_id(&self) -> Option<u64> {
        self.d3d11.as_ref().map(D3d11Readback::device_id)
    }

    #[cfg(test)]
    pub(super) fn inject_d3d11_error_for_test(&mut self) {
        self.inject_d3d11_error = true;
    }

    fn can_fallback_to_cpu(&self) -> bool {
        self.d3d11.is_some() && !self.produced_frame
    }

    fn with_mode(
        low_latency: bool,
        use_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
    ) -> Result<Self> {
        let runtime = Runtime::open()?;
        // Declared before `transform` so early `?` returns drop `transform` before the shared D3D11 handle.
        let mut d3d11 = None;
        // SAFETY: plain COM and Media Foundation calls on the thread that started the runtime; every out-pointer refers
        // to an initialized local.
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| unavailable("create", e))?;
            if low_latency && let Ok(attributes) = transform.GetAttributes() {
                let _ = attributes.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
            }
            if use_d3d11 {
                let aware = transform
                    .GetAttributes()
                    .ok()
                    .and_then(|attrs| attrs.GetUINT32(&MF_SA_D3D11_AWARE).ok())
                    .unwrap_or(0)
                    != 0;
                if !aware {
                    return Err(unavailable("D3D11", "transform is not D3D11-aware"));
                }
                let mut readback = D3d11Readback::open_for_adapter(adapter_luid)?;
                if let Err(error) =
                    transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, readback.manager_raw())
                {
                    readback.check_error(error.code());
                    return Err(unavailable("set D3D11 manager", error));
                }
                d3d11 = Some(readback);
            }
            let input = MFCreateMediaType().map_err(|e| unavailable("media type", e))?;
            input
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| unavailable("major type", e))?;
            input
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| unavailable("subtype", e))?;
            transform
                .SetInputType(0, &input, 0)
                .map_err(|e| unavailable("input type", e))?;
            let mut decoder = Self {
                transform,
                d3d11,
                _runtime: runtime,
                waiter: crate::throttle::Waiter::new(),
                pictures: 0,
                released: 0,
                output: None,
                provides_samples: false,
                produced_frame: false,
                gpu_output: use_d3d11 && gpu_output,
                consecutive_d3d11_errors: 0,
                replay: use_d3d11.then(FallbackReplay::default),
                #[cfg(test)]
                inject_d3d11_error: false,
            };
            decoder.negotiate_output()?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| unavailable("begin streaming", e))?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| unavailable("start of stream", e))?;
            Ok(decoder)
        }
    }

    fn make_sample(access_unit: &[u8], pts_100ns: i64, duration_100ns: i64) -> Result<IMFSample> {
        // SAFETY: the buffer length is validated before the copy; Lock is balanced by Unlock.
        unsafe {
            let length = u32::try_from(access_unit.len()).map_err(|e| failed("size", e))?;
            let buffer = MFCreateMemoryBuffer(length).map_err(|e| failed("buffer", e))?;
            let mut data = std::ptr::null_mut();
            let mut capacity = 0;
            buffer
                .Lock(&mut data, Some(&mut capacity), None)
                .map_err(|e| failed("lock", e))?;
            if data.is_null() || (capacity as usize) < access_unit.len() {
                let _ = buffer.Unlock();
                return Err(Error::failed(
                    "Media Foundation H.264 decoder: buffer too small",
                ));
            }
            std::ptr::copy_nonoverlapping(access_unit.as_ptr(), data, access_unit.len());
            buffer.Unlock().map_err(|e| failed("unlock", e))?;
            buffer
                .SetCurrentLength(length)
                .map_err(|e| failed("length", e))?;
            let sample = MFCreateSample().map_err(|e| failed("sample", e))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| failed("add buffer", e))?;
            sample
                .SetSampleTime(pts_100ns)
                .map_err(|e| failed("sample time", e))?;
            sample
                .SetSampleDuration(duration_100ns)
                .map_err(|e| failed("sample duration", e))?;
            Ok(sample)
        }
    }

    /// Queues one Annex B access unit and returns the newest picture the decoder released, if any.
    pub(super) fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Picture>> {
        let pts_100ns = self.pictures * TICKS_PER_PICTURE;
        match self.decode_once(access_unit) {
            Ok(Some(picture)) => {
                self.produced_frame = true;
                self.consecutive_d3d11_errors = 0;
                self.replay = None;
                Ok(Some(picture))
            }
            Ok(None) => {
                if let Some(replay) = self.replay.as_mut() {
                    replay.push(pts_100ns, access_unit);
                }
                Ok(None)
            }
            Err(error) if self.can_fallback_to_cpu() => {
                tracing::debug!(
                    "Media Foundation H.264 live D3D11VA failed before first frame, falling back to CPU: {error}"
                );
                self.fallback_to_cpu_live(access_unit)
            }
            Err(error) => {
                if self.d3d11.is_some() {
                    self.consecutive_d3d11_errors = self.consecutive_d3d11_errors.saturating_add(1);
                    if self.consecutive_d3d11_errors >= MAX_LIVE_D3D11_ERRORS {
                        tracing::warn!(
                            errors = self.consecutive_d3d11_errors,
                            "Media Foundation H.264 live D3D11VA hit repeated errors, downgrading to CPU: {error}"
                        );
                        if let Ok(cpu) = Self::with_mode(true, false, false, None) {
                            *self = cpu;
                        }
                    }
                }
                Err(error)
            }
        }
    }

    fn decode_once(&mut self, access_unit: &[u8]) -> Result<Option<Picture>> {
        #[cfg(test)]
        if self.inject_d3d11_error && self.d3d11.is_some() {
            self.inject_d3d11_error = false;
            return Err(Error::failed(
                "Media Foundation H.264 decoder: injected live D3D11VA failure",
            ));
        }
        let sample = Self::make_sample(
            access_unit,
            self.pictures * TICKS_PER_PICTURE,
            TICKS_PER_PICTURE,
        )?;
        self.pictures += 1;
        // SAFETY: valid IMFSample owned for the duration of ProcessInput.
        unsafe {
            let mut newest = None;
            match self.transform.ProcessInput(0, &sample, 0) {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    newest = self.drain()?;
                    if let Err(e) = self.transform.ProcessInput(0, &sample, 0) {
                        if let Some(d3d11) = self.d3d11.as_mut() {
                            d3d11.check_error(e.code());
                        }
                        return Err(failed("process input", e));
                    }
                }
                Err(error) => {
                    if let Some(d3d11) = self.d3d11.as_mut() {
                        d3d11.check_error(error.code());
                    }
                    return Err(failed("process input", error));
                }
            }
            let mut picture = self.drain()?.or(newest);
            // The transform decodes on threads of its own: now and then (about one call in 130 here) the picture of
            // this access unit is not ready yet when its output is asked for, and would only come out with the next
            // one, a picture late (never, for the last picture of a still desktop).
            let in_step = self.released + 1 >= self.pictures;
            let mut steps = 0;
            while picture.is_none() && in_step && steps < SETTLE_STEPS {
                self.waiter.sleep(std::time::Duration::from_millis(1));
                picture = self.drain()?;
                steps += 1;
            }
            if picture.is_some() {
                self.released = self.pictures;
            }
            Ok(picture)
        }
    }

    fn fallback_to_cpu_live(&mut self, current_au: &[u8]) -> Result<Option<Picture>> {
        let replay = self.replay.take().unwrap_or_default();
        let cpu = Self::with_mode(true, false, false, None)?;
        *self = cpu;
        if replay.overflowed {
            return Err(Error::failed(
                "Media Foundation H.264 decoder: live D3D11VA fallback replay budget exceeded",
            ));
        }
        let mut newest = None;
        for (_, au) in &replay.samples {
            if let Some(pic) = self.decode_once(au)? {
                newest = Some(pic);
            }
        }
        if let Some(pic) = self.decode_once(current_au)? {
            newest = Some(pic);
        }
        if newest.is_some() {
            self.produced_frame = true;
        }
        Ok(newest)
    }

    /// Queues one VOD Annex B access unit stamped with its true presentation time (`100 ns` units) and returns all
    /// output pictures emitted so far along with their decoder-reordered timestamps. If D3D11VA fails before
    /// producing the first valid output frame, switches transparently to CPU Media Foundation and replays queued
    /// access units from the opening keyframe.
    pub(super) fn decode_vod(
        &mut self,
        access_unit: &[u8],
        pts_100ns: i64,
    ) -> Result<Vec<(i64, Picture)>> {
        match self.decode_vod_once(access_unit, pts_100ns) {
            Ok(frames) => {
                if !frames.is_empty() {
                    self.produced_frame = true;
                    self.replay = None;
                } else if let Some(replay) = self.replay.as_mut() {
                    replay.push(pts_100ns, access_unit);
                }
                Ok(frames)
            }
            Err(error) if self.can_fallback_to_cpu() => {
                tracing::debug!(
                    "Media Foundation H.264 VOD D3D11VA failed before first frame, falling back to CPU: {error}"
                );
                self.fallback_to_cpu_decode(access_unit, pts_100ns)
            }
            Err(error) => Err(error),
        }
    }

    fn decode_vod_once(
        &mut self,
        access_unit: &[u8],
        pts_100ns: i64,
    ) -> Result<Vec<(i64, Picture)>> {
        #[cfg(test)]
        if self.inject_d3d11_error && self.d3d11.is_some() {
            self.inject_d3d11_error = false;
            return Err(Error::failed(
                "Media Foundation H.264 decoder: injected D3D11VA failure",
            ));
        }
        let sample = Self::make_sample(access_unit, pts_100ns, TICKS_PER_PICTURE)?;
        self.pictures += 1;
        let mut out = Vec::new();
        // SAFETY: valid IMFSample owned for the duration of ProcessInput.
        unsafe {
            match self.transform.ProcessInput(0, &sample, 0) {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    out.extend(self.drain_all()?);
                    if let Err(e) = self.transform.ProcessInput(0, &sample, 0) {
                        if let Some(d3d11) = self.d3d11.as_mut() {
                            d3d11.check_error(e.code());
                        }
                        return Err(failed("process input", e));
                    }
                }
                Err(error) => {
                    if let Some(d3d11) = self.d3d11.as_mut() {
                        d3d11.check_error(error.code());
                    }
                    return Err(failed("process input", error));
                }
            }
        }
        out.extend(self.drain_all()?);
        Ok(out)
    }

    fn fallback_to_cpu_decode(
        &mut self,
        current_au: &[u8],
        current_pts: i64,
    ) -> Result<Vec<(i64, Picture)>> {
        let replay = self.replay.take().unwrap_or_default();
        let cpu = Self::with_mode(false, false, false, None)?;
        // Assigning replaces and immediately drops the old D3D11 transform + handle (trimming if last).
        *self = cpu;
        if replay.overflowed {
            return Err(Error::failed(
                "Media Foundation H.264 decoder: D3D11VA fallback replay budget exceeded",
            ));
        }
        let mut out = Vec::new();
        for (pts, au) in &replay.samples {
            out.extend(self.decode_vod_once(au, *pts)?);
        }
        out.extend(self.decode_vod_once(current_au, current_pts)?);
        if !out.is_empty() {
            self.produced_frame = true;
        }
        Ok(out)
    }

    fn fallback_to_cpu_drain_eos(&mut self) -> Result<Vec<(i64, Picture)>> {
        let replay = self.replay.take().unwrap_or_default();
        let cpu = Self::with_mode(false, false, false, None)?;
        *self = cpu;
        if replay.overflowed {
            return Err(Error::failed(
                "Media Foundation H.264 decoder: D3D11VA fallback replay budget exceeded",
            ));
        }
        let mut out = Vec::new();
        for (pts, au) in &replay.samples {
            out.extend(self.decode_vod_once(au, *pts)?);
        }
        out.extend(self.drain_eos_once()?);
        if !out.is_empty() {
            self.produced_frame = true;
        }
        Ok(out)
    }

    /// Signals end-of-stream and drains all buffered B/P-frame pictures remaining inside the transform.
    pub(super) fn drain_eos(&mut self) -> Result<Vec<(i64, Picture)>> {
        match self.drain_eos_once() {
            Ok(frames) => {
                if !frames.is_empty() {
                    self.produced_frame = true;
                    self.replay = None;
                    return Ok(frames);
                }
                if self.can_fallback_to_cpu() && self.pictures > 0 {
                    tracing::debug!(
                        "Media Foundation H.264 VOD D3D11VA produced no frames by EOS, retrying on CPU"
                    );
                    return self.fallback_to_cpu_drain_eos();
                }
                Ok(frames)
            }
            Err(error) if self.can_fallback_to_cpu() => {
                tracing::debug!(
                    "Media Foundation H.264 VOD D3D11VA EOS drain failed before first frame, falling back to CPU: {error}"
                );
                self.fallback_to_cpu_drain_eos()
            }
            Err(error) => Err(error),
        }
    }

    fn drain_eos_once(&mut self) -> Result<Vec<(i64, Picture)>> {
        #[cfg(test)]
        if self.inject_d3d11_error && self.d3d11.is_some() {
            self.inject_d3d11_error = false;
            return Err(Error::failed(
                "Media Foundation H.264 decoder: injected D3D11VA EOS failure",
            ));
        }
        // SAFETY: valid COM transform state transitions on this thread.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                .map_err(|e| failed("end of stream", e))?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                .map_err(|e| failed("drain", e))?;
        }
        self.drain_all()
    }

    /// Drops buffered pictures in the transform on seek and restarts streaming from the next keyframe.
    pub(super) fn flush(&mut self) -> Result<()> {
        // SAFETY: valid COM transform messages on this thread.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                .map_err(|e| failed("flush", e))?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| failed("start of stream", e))?;
        }
        self.pictures = 0;
        self.released = 0;
        if self.replay.is_some() {
            self.replay = Some(FallbackReplay::default());
        }
        Ok(())
    }

    fn negotiate_output(&mut self) -> Result<()> {
        // SAFETY: media type enumeration on a live transform with validated indices.
        unsafe {
            let mut index = 0;
            loop {
                let candidate = self
                    .transform
                    .GetOutputAvailableType(0, index)
                    .map_err(|e| unavailable("no NV12 output", e))?;
                index += 1;
                if candidate
                    .GetGUID(&MF_MT_SUBTYPE)
                    .map_err(|e| unavailable("output subtype", e))?
                    != MFVideoFormat_NV12
                {
                    continue;
                }
                self.transform
                    .SetOutputType(0, &candidate, 0)
                    .map_err(|e| unavailable("output type", e))?;
                break;
            }
            let info = self
                .transform
                .GetOutputStreamInfo(0)
                .map_err(|e| unavailable("stream info", e))?;
            self.provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
                != 0;
            let current = self
                .transform
                .GetOutputCurrentType(0)
                .map_err(|e| unavailable("current output type", e))?;
            let size = current.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let (width, height) = ((size >> 32) as u32, size as u32);
            if width == 0 || height == 0 {
                // Before the first SPS the decoder has no size yet; it announces one with a stream change.
                self.output = None;
                return Ok(());
            }
            let stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .ok()
                .map(|raw| (raw as i32).unsigned_abs())
                .filter(|stride| *stride >= width)
                .unwrap_or(width);
            let mut crop = (0, 0, width, height);
            let mut bytes = [0_u8; std::mem::size_of::<MFVideoArea>()];
            let mut written = 0;
            if current
                .GetBlob(
                    &MF_MT_MINIMUM_DISPLAY_APERTURE,
                    &mut bytes,
                    Some(&mut written),
                )
                .is_ok()
                && written as usize == bytes.len()
            {
                // MFVideoArea contains only integer fields; the byte copy may be unaligned.
                let area = std::ptr::read_unaligned(bytes.as_ptr().cast::<MFVideoArea>());
                let (x, y) = (
                    area.OffsetX.value.max(0) as u32,
                    area.OffsetY.value.max(0) as u32,
                );
                let (w, h) = (area.Area.cx.max(0) as u32, area.Area.cy.max(0) as u32);
                if w > 0 && h > 0 && x + w <= width && y + h <= height {
                    crop = (x, y, w, h);
                }
            }
            let total_rows = (height as usize).saturating_add((height as usize).div_ceil(2));
            let output_bytes = (stride as usize).checked_mul(total_rows);
            if (crop.2 as usize).saturating_mul(crop.3 as usize) > super::MAX_PICTURE_PIXELS
                || output_bytes.is_none_or(|b| b > MAX_OUTPUT_BYTES)
            {
                return Err(Error::failed(
                    "Media Foundation H.264 decoder: picture too large",
                ));
            }
            self.output = Some(OutputFormat {
                width,
                height,
                stride,
                crop,
            });
            Ok(())
        }
    }

    /// Pulls every available picture and returns the newest; a format change renegotiates NV12 and continues.
    fn drain(&mut self) -> Result<Option<Picture>> {
        let mut newest = None;
        self.drain_samples(|_, picture| newest = Some(picture))?;
        Ok(newest)
    }

    /// Pulls every available picture together with its sample timestamp (`100 ns` units).
    fn drain_all(&mut self) -> Result<Vec<(i64, Picture)>> {
        let mut out = Vec::new();
        self.drain_samples(|pts_100ns, picture| out.push((pts_100ns, picture)))?;
        Ok(out)
    }

    fn drain_samples(&mut self, mut on_sample: impl FnMut(i64, Picture)) -> Result<()> {
        loop {
            // SAFETY: the output buffer struct is fully initialized; samples we allocate are released with the struct,
            // samples the transform provides are taken over below.
            let sample = unsafe {
                let own = if self.provides_samples {
                    None
                } else {
                    let info = self
                        .transform
                        .GetOutputStreamInfo(0)
                        .map_err(|e| failed("stream info", e))?;
                    if info.cbSize == 0 || info.cbSize as usize > MAX_OUTPUT_BYTES {
                        return Err(Error::failed(
                            "Media Foundation H.264 decoder: unusable output size",
                        ));
                    }
                    let buffer =
                        MFCreateMemoryBuffer(info.cbSize).map_err(|e| failed("buffer", e))?;
                    let sample = MFCreateSample().map_err(|e| failed("sample", e))?;
                    sample
                        .AddBuffer(&buffer)
                        .map_err(|e| failed("add buffer", e))?;
                    Some(sample)
                };
                let mut output = MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(own.clone()),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                };
                let mut status = 0;
                let result =
                    self.transform
                        .ProcessOutput(0, std::slice::from_mut(&mut output), &mut status);
                let provided = std::mem::ManuallyDrop::into_inner(output.pSample);
                drop(std::mem::ManuallyDrop::into_inner(output.pEvents));
                match result {
                    Ok(()) => provided.or(own),
                    Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                        return Ok(());
                    }
                    Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        self.negotiate_output()?;
                        continue;
                    }
                    Err(error) => {
                        if let Some(d3d11) = self.d3d11.as_mut() {
                            d3d11.check_error(error.code());
                        }
                        return Err(failed("process output", error));
                    }
                }
            };
            let Some(sample) = sample else {
                return Ok(());
            };
            let format = self.output.ok_or_else(|| {
                Error::failed("Media Foundation H.264 decoder: picture before its format")
            })?;
            // SAFETY: valid IMFSample owned locally; failure defaults cleanly to monotonic fallback.
            let pts_100ns = unsafe { sample.GetSampleTime() }.unwrap_or(self.released);
            let picture = self.read_sample(&sample, format)?;
            on_sample(pts_100ns, picture);
        }
    }

    fn read_sample(&mut self, sample: &IMFSample, format: OutputFormat) -> Result<Picture> {
        if let Some(readback) = self.d3d11.as_mut() {
            let read_cpu = |bytes: &[u8], tex_width, tex_height, row_pitch| {
                let surface_fmt = OutputFormat {
                    width: tex_width,
                    height: tex_height,
                    stride: row_pitch,
                    crop: (
                        format.crop.0,
                        format.crop.1,
                        format.crop.2.min(tex_width.saturating_sub(format.crop.0)),
                        format.crop.3.min(tex_height.saturating_sub(format.crop.1)),
                    ),
                };
                crop_nv12(bytes, surface_fmt)
            };
            let maybe = if self.gpu_output {
                readback.export_or_read_sample_nv12(
                    sample,
                    format.crop,
                    MAX_OUTPUT_BYTES,
                    read_cpu,
                )?
            } else {
                readback.read_sample_texture(sample, MAX_OUTPUT_BYTES, read_cpu)?
            };
            if let Some(picture) = maybe {
                return Ok(picture);
            }
        }
        read_picture(sample, format)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.replay = None;
        // SAFETY: stop immediately; pending pictures are disposable, detaching the D3D11 manager releases
        // internal DXVA surface pools, and `IMFShutdown::Shutdown` releases MFT worker state before COM drop.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if self.d3d11.is_some() {
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

/// Locks the sample's buffer and crops the picture straight out of it, so the decoder's output is copied once.
fn read_picture(sample: &IMFSample, format: OutputFormat) -> Result<Picture> {
    // SAFETY: the native length is checked first; Lock's pointer is borrowed only until Unlock and the slice length is
    // validated against the reported capacity.
    unsafe {
        if sample.GetTotalLength().map_err(|e| failed("length", e))? as usize > MAX_OUTPUT_BYTES {
            return Err(Error::failed(
                "Media Foundation H.264 decoder: output too large",
            ));
        }
        let buffer = sample
            .ConvertToContiguousBuffer()
            .map_err(|e| failed("contiguous", e))?;
        let mut data = std::ptr::null_mut();
        let mut capacity = 0;
        let mut length = 0;
        buffer
            .Lock(&mut data, Some(&mut capacity), Some(&mut length))
            .map_err(|e| failed("lock", e))?;
        let result = if length > capacity
            || length as usize > MAX_OUTPUT_BYTES
            || length == 0
            || data.is_null()
        {
            Err(Error::failed(
                "Media Foundation H.264 decoder: output buffer is invalid",
            ))
        } else {
            crop_nv12(std::slice::from_raw_parts(data, length as usize), format)
        };
        buffer.Unlock().map_err(|e| failed("unlock", e))?;
        result
    }
}
/// Crops one strided NV12 picture to its display aperture as tightly packed NV12. An odd origin cannot start between
/// chroma pairs, so that rare case converts the enclosing even aperture to RGBA and trims it.
fn crop_nv12(bytes: &[u8], format: OutputFormat) -> Result<Picture> {
    let invalid =
        || Error::failed("Media Foundation H.264 decoder: output does not match its format");
    let (stride, height) = (format.stride as usize, format.height as usize);
    let (x0, y0, width, out_height) = (
        format.crop.0 as usize,
        format.crop.1 as usize,
        format.crop.2 as usize,
        format.crop.3 as usize,
    );
    let luma_len = stride.checked_mul(height).ok_or_else(invalid)?;
    let chroma_len = stride.checked_mul(height.div_ceil(2)).ok_or_else(invalid)?;
    if width == 0
        || out_height == 0
        || x0 + width > format.width as usize
        || y0 + out_height > height
        || bytes.len() < luma_len.saturating_add(chroma_len)
    {
        return Err(invalid());
    }
    let (odd_x, odd_y) = (x0 % 2, y0 % 2);
    if odd_x + odd_y > 0 {
        let aligned = crop_nv12(
            bytes,
            OutputFormat {
                crop: (
                    format.crop.0 - odd_x as u32,
                    format.crop.1 - odd_y as u32,
                    format.crop.2 + odd_x as u32,
                    format.crop.3 + odd_y as u32,
                ),
                ..format
            },
        )?;
        let aligned_width = aligned.width as usize;
        let rgba = aligned.to_rgba().ok_or_else(invalid)?;
        let mut data = Vec::with_capacity(width * out_height * 4);
        for row in rgba.chunks_exact(aligned_width * 4).skip(odd_y) {
            data.extend_from_slice(&row[odd_x * 4..]);
        }
        return Picture::rgba(format.crop.2, format.crop.3, data).ok_or_else(invalid);
    }
    let (luma, chroma) = bytes.split_at(luma_len);
    let len = Layout::Nv12
        .len(format.crop.2, format.crop.3)
        .ok_or_else(invalid)?;
    let mut data = Vec::with_capacity(len);
    pack_plane(
        &mut data,
        &luma[y0 * stride + x0..],
        stride,
        width,
        out_height,
    )
    .and_then(|()| {
        pack_plane(
            &mut data,
            &chroma[(y0 / 2) * stride + x0..],
            stride,
            width.div_ceil(2) * 2,
            out_height.div_ceil(2),
        )
    })
    .ok_or_else(invalid)?;
    Picture::nv12(format.crop.2, format.crop.3, data).ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lone keyframe comes out of the call that fed it, every time: the loopback test once found nothing there
    /// (one run in four, then one in 25), because the transform's own decoding threads had not finished the picture
    /// when its output was asked for.
    #[test]
    fn a_keyframe_comes_out_of_the_call_that_fed_it() {
        let mut generator = crate::synthetic::Generator::new(640, 480, 15, 900_000).unwrap();
        let keyframe = generator.next(false).unwrap().unwrap();
        assert!(keyframe.keyframe);
        let mut missing = 0;
        for _ in 0..200 {
            let mut decoder = Decoder::new().unwrap();
            if decoder.decode(&keyframe.data).unwrap().is_none() {
                missing += 1;
            }
        }
        assert_eq!(missing, 0, "decodes of 200 that gave no picture");
    }

    #[test]
    fn nv12_crops_to_the_aperture_and_bounds() {
        let format = OutputFormat {
            width: 4,
            height: 2,
            stride: 4,
            crop: (0, 0, 2, 2),
        };
        let mut bytes = vec![235u8; 8];
        bytes.extend([128u8, 128, 7, 7]);
        let frame = crop_nv12(&bytes, format).unwrap();
        assert_eq!((frame.width, frame.height), (2, 2));
        assert_eq!(frame.cpu_bytes().unwrap(), &[235, 235, 235, 235, 128, 128]);
        let rgba = frame.to_rgba().unwrap();
        assert!(rgba.chunks_exact(4).all(|px| px == [255, 255, 255, 255]));
        assert!(crop_nv12(&bytes[..6], format).is_err());
        let shifted = OutputFormat {
            crop: (2, 0, 2, 2),
            ..format
        };
        assert_eq!(
            &crop_nv12(&bytes, shifted).unwrap().cpu_bytes().unwrap()[4..],
            &[7, 7]
        );
        // An odd origin keeps chroma aligned through the RGBA path.
        let odd = OutputFormat {
            crop: (1, 0, 2, 2),
            ..format
        };
        let picture = crop_nv12(&bytes, odd).unwrap();
        assert_eq!(
            (picture.layout, picture.width, picture.height),
            (Layout::Rgba, 2, 2)
        );
        let aligned = crop_nv12(
            &bytes,
            OutputFormat {
                crop: (0, 0, 3, 2),
                ..format
            },
        )
        .unwrap()
        .to_rgba()
        .unwrap();
        let picture_bytes = picture.cpu_bytes().unwrap();
        assert_eq!(&picture_bytes[..8], &aligned[4..12]);
        assert_eq!(&picture_bytes[8..], &aligned[16..24]);
    }

    #[test]
    fn vod_hardware_decodes_drains_eos_and_flushes_on_seek() {
        let mut generator = crate::synthetic::Generator::new(128, 96, 30, 900_000).unwrap();
        let mut encoded = Vec::new();
        for i in 0..8 {
            if let Some(frame) = generator.next(i % 4 == 0).unwrap() {
                encoded.push((i as i64 * TICKS_PER_PICTURE, frame));
            }
        }
        assert!(encoded.len() >= 4);

        let mut decoder = Decoder::new_vod().unwrap();
        let mut out = Vec::new();
        for (pts, frame) in &encoded {
            out.extend(decoder.decode_vod(&frame.data, *pts).unwrap());
        }
        out.extend(decoder.drain_eos().unwrap());
        assert_eq!(out.len(), encoded.len());
        for (idx, (pts, picture)) in out.iter().enumerate() {
            assert_eq!(*pts, encoded[idx].0);
            assert_eq!((picture.width, picture.height), (128, 96));
        }

        // Seek flush restarts cleanly from a keyframe without reopening the transform.
        decoder.flush().unwrap();
        let mut seek_out = decoder.decode_vod(&encoded[0].1.data, 999_999).unwrap();
        seek_out.extend(decoder.drain_eos().unwrap());
        assert_eq!(seek_out.len(), 1);
        assert_eq!(seek_out[0].0, 999_999);
    }

    #[test]
    fn live_decoder_stays_strictly_on_cpu_without_d3d11() {
        let live = Decoder::new().unwrap();
        assert!(!live.uses_d3d11());
        let vod_cpu = Decoder::new_vod_with_hardware(false).unwrap();
        assert!(!vod_cpu.uses_d3d11());
    }

    #[test]
    fn vod_d3d11_instances_share_single_device() {
        let first = Decoder::new_vod().unwrap();
        let second = Decoder::new_vod().unwrap();
        if first.uses_d3d11() {
            assert!(second.uses_d3d11());
            assert_eq!(first.d3d11_device_id(), second.d3d11_device_id());
        }
    }

    #[test]
    fn vod_d3d11_falls_back_to_cpu_before_first_frame_and_replays() {
        let mut generator = crate::synthetic::Generator::new(128, 96, 30, 900_000).unwrap();
        let mut encoded = Vec::new();
        for i in 0..8 {
            if let Some(frame) = generator.next(i % 4 == 0).unwrap() {
                encoded.push((i as i64 * TICKS_PER_PICTURE, frame));
            }
        }
        assert!(encoded.len() >= 4);

        // 1. Failure on the very first access unit replays cleanly on CPU MF.
        let mut first_au = Decoder::new_vod().unwrap();
        if !first_au.uses_d3d11() {
            return;
        }
        first_au.inject_d3d11_error_for_test();
        let mut out = Vec::new();
        for (pts, frame) in &encoded {
            out.extend(first_au.decode_vod(&frame.data, *pts).unwrap());
        }
        out.extend(first_au.drain_eos().unwrap());
        assert!(!first_au.uses_d3d11());
        assert_eq!(out.len(), encoded.len());
        for (idx, (pts, picture)) in out.iter().enumerate() {
            assert_eq!(*pts, encoded[idx].0);
            assert_eq!((picture.width, picture.height), (128, 96));
        }

        // 2. Failure during EOS drain after buffering initial AU(s) replays from the keyframe on CPU MF.
        let mut eos_fail = Decoder::new_vod().unwrap();
        assert!(eos_fail.uses_d3d11());
        let mut out = Vec::new();
        let mut buffered_only = 0usize;
        for (pts, frame) in &encoded {
            let chunk = eos_fail.decode_vod(&frame.data, *pts).unwrap();
            buffered_only += 1;
            if chunk.is_empty() {
                break;
            }
            out.extend(chunk);
        }
        if out.is_empty() {
            eos_fail.inject_d3d11_error_for_test();
            out.extend(eos_fail.drain_eos().unwrap());
            assert!(!eos_fail.uses_d3d11());
            assert_eq!(out.len(), buffered_only);
            assert_eq!(out[0].0, encoded[0].0);
        }
    }

    #[test]
    fn live_gpu_decoder_decodes_synthetic_stream_with_cpu_parity() {
        let mut generator = crate::synthetic::Generator::new(640, 480, 30, 900_000).unwrap();
        let keyframe = generator.next(true).unwrap().unwrap();
        assert!(keyframe.keyframe);
        let delta = generator.next(false).unwrap().unwrap();

        let mut cpu = Decoder::new().unwrap();
        let cpu_key = cpu.decode(&keyframe.data).unwrap().expect("cpu keyframe");
        let cpu_delta = cpu.decode(&delta.data).unwrap().expect("cpu delta");

        let mut gpu = Decoder::new_live_gpu(None).unwrap();
        let uses_d3d11 = gpu.uses_d3d11();
        let gpu_key = gpu
            .decode(&keyframe.data)
            .unwrap()
            .expect("live gpu keyframe");
        let gpu_delta = gpu.decode(&delta.data).unwrap().expect("live gpu delta");
        assert_eq!(
            (gpu_key.width, gpu_key.height, gpu_key.layout),
            (640, 480, Layout::Nv12)
        );
        assert_eq!(
            (gpu_delta.width, gpu_delta.height, gpu_delta.layout),
            (640, 480, Layout::Nv12)
        );
        assert!(gpu_key.is_valid() && gpu_delta.is_valid());
        assert_eq!(
            gpu_key.materialize().unwrap().as_ref(),
            cpu_key.cpu_bytes().unwrap(),
            "live GPU keyframe matches CPU MF NV12"
        );
        assert_eq!(
            gpu_delta.materialize().unwrap().as_ref(),
            cpu_delta.cpu_bytes().unwrap(),
            "live GPU delta matches CPU MF NV12"
        );
        eprintln!(
            "PASS [H.264 live_gpu]: uses_d3d11={uses_d3d11}, key_is_gpu={}, delta_is_gpu={}",
            gpu_key.is_gpu(),
            gpu_delta.is_gpu()
        );
    }

    #[test]
    fn live_gpu_decoder_falls_back_to_cpu_before_first_frame_and_replays() {
        let mut generator = crate::synthetic::Generator::new(128, 96, 30, 900_000).unwrap();
        let keyframe = generator.next(true).unwrap().unwrap();
        let mut decoder = Decoder::new_live_gpu(None).unwrap();
        if !decoder.uses_d3d11() {
            return;
        }
        decoder.inject_d3d11_error_for_test();
        let pic = decoder
            .decode(&keyframe.data)
            .unwrap()
            .expect("replayed on CPU MF");
        assert!(!decoder.uses_d3d11());
        assert!(!pic.is_gpu());
        assert_eq!((pic.width, pic.height), (128, 96));
    }

    #[test]
    fn live_gpu_decoder_downgrades_after_repeated_post_first_frame_errors() {
        let mut generator = crate::synthetic::Generator::new(128, 96, 30, 900_000).unwrap();
        let keyframe = generator.next(true).unwrap().unwrap();
        let mut decoder = Decoder::new_live_gpu(None).unwrap();
        if !decoder.uses_d3d11() {
            return;
        }
        assert!(decoder.decode(&keyframe.data).unwrap().is_some());
        assert!(decoder.uses_d3d11());

        for attempt in 1..MAX_LIVE_D3D11_ERRORS {
            decoder.inject_d3d11_error_for_test();
            assert!(decoder.decode(&keyframe.data).is_err());
            assert!(
                decoder.uses_d3d11(),
                "should still stay on D3D11 after {attempt} error(s)"
            );
        }
        decoder.inject_d3d11_error_for_test();
        assert!(decoder.decode(&keyframe.data).is_err());
        assert!(
            !decoder.uses_d3d11(),
            "should downgrade to CPU MF on error #{MAX_LIVE_D3D11_ERRORS}"
        );
        let recovered = decoder
            .decode(&keyframe.data)
            .unwrap()
            .expect("decodes cleanly on CPU MF after downgrade");
        assert!(!recovered.is_gpu());
        assert_eq!((recovered.width, recovered.height), (128, 96));
    }

    #[test]
    fn max_output_bytes_is_64_mib() {
        assert_eq!(MAX_OUTPUT_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn d3d11_decoders_detach_manager_and_shutdown_cleanly_on_drop() {
        let mut generator = crate::synthetic::Generator::new(320, 180, 30, 500_000).unwrap();
        let keyframe = generator.next(true).unwrap().unwrap();
        let delta = generator.next(false).unwrap().unwrap();

        let mut vod = Decoder::new_vod().unwrap();
        let _ = vod.decode_vod(&keyframe.data, 0).unwrap();
        let _ = vod.decode_vod(&delta.data, TICKS_PER_PICTURE).unwrap();
        drop(vod);

        let mut live = Decoder::new_live_gpu(None).unwrap();
        let first = live.decode(&keyframe.data).unwrap().expect("live keyframe");
        let second = live.decode(&delta.data).unwrap().expect("live delta");
        drop(live);
        // Any UI-held picture frame remains safe to inspect and drop after decoder teardown.
        assert_eq!((first.width, first.height), (320, 180));
        assert_eq!((second.width, second.height), (320, 180));
        drop(first);
        drop(second);

        // Reopening right after clean drop succeeds without dangling D3D11/MF state.
        let mut reopened = Decoder::new_live_gpu(None).unwrap();
        assert!(reopened.decode(&keyframe.data).unwrap().is_some());
        drop(reopened);
    }
}
