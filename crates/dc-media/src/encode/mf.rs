//! Media Foundation hardware H.264 encoder: the first asynchronous hardware transform that takes NV12 and gives H.264.
//! Adapted from Serein's `crates/discord-voice/src/video_encode_windows.rs` (MIT OR Apache-2.0).
#![allow(unsafe_code)]

use super::{Config, Output, Profile};
use crate::mfrt::Runtime;
use crate::throttle::Waiter as HighResWaiter;
use crate::{Error, Result, VideoCodec, av1_obu, h264, hevc};
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::LUID,
        Graphics::{
            Direct3D11::ID3D11Texture2D,
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
        },
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::{GUID, IUnknown, Interface},
};

/// How long one picture waits for the transform to ask for input, in frame intervals: one, so a busy GPU (a
/// foreground game after Alt-Tab) costs the picture it could not take instead of blocking the encode thread for 200 ms
/// per picture as the earlier fixed wait did. Our own rule, not an official value.
const INPUT_WAIT_INTERVALS: u32 = 1;
const OUTPUT_WAIT: Duration = Duration::from_millis(25);
const WAIT_POLL: Duration = Duration::from_millis(1);

fn codec_subtype(codec: VideoCodec) -> Result<GUID> {
    match codec {
        VideoCodec::H264 => Ok(MFVideoFormat_H264),
        VideoCodec::Hevc => Ok(MFVideoFormat_HEVC),
        VideoCodec::Av1 => Ok(MFVideoFormat_AV1),
        _ => Err(Error::Unsupported(
            "hardware encoder does not support this video codec",
        )),
    }
}

/// Probes whether Windows has at least one hardware encoder MFT registered for `codec` (cached per codec).
pub(super) fn probe_hardware_encoder(codec: VideoCodec) -> bool {
    let slot = match codec {
        VideoCodec::H264 => {
            static H264: OnceLock<bool> = OnceLock::new();
            &H264
        }
        VideoCodec::Hevc => {
            static HEVC: OnceLock<bool> = OnceLock::new();
            &HEVC
        }
        VideoCodec::Av1 => {
            static AV1: OnceLock<bool> = OnceLock::new();
            &AV1
        }
        _ => return false,
    };
    *slot.get_or_init(|| {
        let Ok(subtype) = codec_subtype(codec) else {
            return false;
        };
        let Ok(_runtime) = Runtime::open() else {
            return false;
        };
        // SAFETY: enumerates registered MFT metadata without activating any MFT DLLs.
        let found = unsafe { mft_enum_all(subtype) }
            .map(|list| !list.is_empty())
            .unwrap_or(false);
        tracing::debug!(codec = codec.label(), found, "probed MF hardware video encoder");
        found
    })
}

fn unavailable(what: &str, error: impl std::fmt::Display) -> Error {
    Error::unavailable(format!("hardware video encoder: {what}: {error}"))
}

fn failed(what: &str, error: impl std::fmt::Display) -> Error {
    Error::failed(format!("hardware video encoder: {what}: {error}"))
}

const SAMPLE_POOL_LIMIT: usize = 4;

struct PooledSample {
    sample: IMFSample,
    buffer: IMFMediaBuffer,
    capacity: u32,
}

impl PooledSample {
    unsafe fn new(capacity: u32) -> Result<Self> {
        // SAFETY: `MFCreateMemoryBuffer` and `MFCreateSample` initialize valid COM objects on this thread.
        unsafe {
            let buffer = MFCreateMemoryBuffer(capacity).map_err(|e| failed("buffer", e))?;
            let sample = MFCreateSample().map_err(|e| failed("sample", e))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| failed("add buffer", e))?;
            Ok(Self {
                sample,
                buffer,
                capacity,
            })
        }
    }

    unsafe fn is_reusable(&self, min_capacity: u32) -> bool {
        if self.capacity < min_capacity {
            return false;
        }
        // An idle pooled pair has 1 ref on `sample` (ours) and 2 refs on `buffer` (ours + `sample`).
        // SAFETY: checking COM refcounts via IUnknown AddRef+Release restores counts identically.
        unsafe { com_refcount(&self.sample) == 1 && com_refcount(&self.buffer) == 2 }
    }
}

unsafe fn com_refcount<T: Interface>(object: &T) -> u32 {
    let raw = object.as_raw();
    // SAFETY: every COM interface inherits `IUnknown` at offset 0 of its vtable; AddRef then Release is a net no-op.
    unsafe {
        let vtable = object.assume_vtable::<IUnknown>();
        let _ = (vtable.AddRef)(raw);
        (vtable.Release)(raw)
    }
}

// Field order: transform interfaces and pooled MF samples release before `_activate` (`ShutdownObject`) and
// `_runtime` (`MFShutdown`).
pub(super) struct Encoder {
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    codec: ICodecAPI,
    input_pool: Vec<PooledSample>,
    output_pool: Vec<PooledSample>,
    _activate: Activated,
    _runtime: Runtime,
    /// The last input sample time, in 100 ns units: times must rise strictly for the transform.
    last_time: Option<i64>,
    duration: i64,
    input_wait: Duration,
    need_input: usize,
    have_output: usize,
    provides_samples: bool,
    uses_d3d11: bool,
    clips_preset: bool,
    max_bytes: usize,
    max_buffer_bytes: usize,
    size: usize,
    pending_outputs: VecDeque<Output>,
    force_next_keyframe: bool,
    sequence_header: Vec<u8>,
    video_codec: VideoCodec,
    output_subtype: GUID,
    waiter: HighResWaiter,
}

struct Activated(IMFActivate);

impl Drop for Activated {
    fn drop(&mut self) {
        // SAFETY: the activation and its object stay on the Media Foundation thread.
        unsafe {
            let _ = self.0.ShutdownObject();
        }
    }
}

/// Preferred DXGI adapter identity used to order hardware encoder MFTs before calling `ActivateObject`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AdapterPreference {
    pub luid: Option<u64>,
    pub vendor_id: Option<u32>,
}

impl AdapterPreference {
    fn resolve(self) -> Self {
        match (self.luid, self.vendor_id) {
            (Some(luid), None) => Self {
                luid: Some(luid),
                vendor_id: vendor_id_for_luid(luid),
            },
            (None, None) => default_adapter_preference(),
            other => Self {
                luid: other.0,
                vendor_id: other.1,
            },
        }
    }
}

#[inline]
fn pack_luid(luid: LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | (luid.LowPart as u64)
}

fn default_adapter_preference() -> AdapterPreference {
    // SAFETY: read-only DXGI factory and primary adapter descriptor query.
    unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .ok()
            .and_then(|factory| factory.EnumAdapters1(0).ok())
            .and_then(|adapter| adapter.GetDesc1().ok())
            .map(|desc| AdapterPreference {
                luid: Some(pack_luid(desc.AdapterLuid)),
                vendor_id: Some(desc.VendorId),
            })
            .unwrap_or_default()
    }
}

fn vendor_id_for_luid(luid: u64) -> Option<u32> {
    // SAFETY: read-only DXGI adapter enumeration with stack-local descriptors.
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        for index in 0u32.. {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            if let Ok(desc) = adapter.GetDesc1()
                && pack_luid(desc.AdapterLuid) == luid
            {
                return Some(desc.VendorId);
            }
        }
        None
    }
}

const PCI_VENDOR_NVIDIA: u32 = 0x10DE;
const PCI_VENDOR_AMD: u32 = 0x1002;
const PCI_VENDOR_INTEL: u32 = 0x8086;

/// Parses a PCI vendor ID from `MFT_ENUM_HARDWARE_VENDOR_ID_Attribute` (e.g. `"VEN_10DE"`) or plain hex.
fn parse_vendor_id(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if let Some(pos) = upper.find("VEN_") {
        let rest = &upper[pos + 4..];
        let hex: String = rest
            .chars()
            .take(4)
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if hex.len() == 4 {
            return u32::from_str_radix(&hex, 16).ok();
        }
    }
    let stripped = upper.strip_prefix("0X").unwrap_or(&upper);
    if (1..=8).contains(&stripped.len()) && stripped.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(stripped, 16).ok();
    }
    None
}

fn friendly_name_matches_vendor(name: &str, vendor_id: u32) -> bool {
    let lower = name.to_ascii_lowercase();
    match vendor_id {
        PCI_VENDOR_NVIDIA => lower.contains("nvidia") || lower.contains("nvenc"),
        PCI_VENDOR_AMD => {
            lower.contains("amd") || lower.contains("radeon") || lower.contains("amf")
        }
        PCI_VENDOR_INTEL => {
            lower.contains("intel") || lower.contains("quick sync") || lower.contains("qsv")
        }
        _ => false,
    }
}

fn encoder_rank(
    luid_match: bool,
    vendor_attr: Option<&str>,
    name: Option<&str>,
    preferred_vendor: Option<u32>,
) -> u8 {
    let vendor_match = preferred_vendor
        .is_some_and(|want| vendor_attr.and_then(parse_vendor_id) == Some(want));
    let name_match = preferred_vendor
        .is_some_and(|want| name.is_some_and(|n| friendly_name_matches_vendor(n, want)));
    match (luid_match, vendor_match, name_match) {
        (true, true, _) | (true, false, true) => 0,
        (true, false, false) => 1,
        (false, true, _) => 2,
        (false, false, true) => 3,
        (false, false, false) => 4,
    }
}

fn rank_indices(
    candidates: &[(bool, Option<&str>, Option<&str>)],
    preferred_vendor: Option<u32>,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_key(|&i| {
        let (luid_match, vendor_attr, name) = candidates[i];
        encoder_rank(luid_match, vendor_attr, name, preferred_vendor)
    });
    order
}

/// Options for opening [`Encoder`].
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct OpenOptions {
    pub gop_override: Option<u32>,
    pub preferred: AdapterPreference,
    /// Raw `IMFDXGIDeviceManager` pointer for zero-copy D3D11 input (`None` for CPU memory input).
    pub d3d11_manager: Option<usize>,
    /// Standalone archival Clips preset (`MF_LOW_LATENCY=0`, `PeakConstrainedVBR`, 2x peak bitrate, 2 s VBV buffer,
    /// quality-vs-speed 75, 0 B-frames). Live Go Live WebRTC streams leave this `false`.
    pub clips_preset: bool,
    /// Explicit BT.709 colorimetry override (`None` = auto: BT.709 when `uses_d3d11 && height >= 720`, else BT.601).
    pub bt709: Option<bool>,
}

/// Snapshot of `ICodecAPI` rate-control properties read back after negotiating media types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CodecApiReadback {
    low_latency: Option<bool>,
    quality_vs_speed: Option<u32>,
    rate_control_mode: Option<u32>,
    mean_bitrate: Option<u32>,
    max_bitrate: Option<u32>,
    buffer_size_bytes: Option<u32>,
    b_pictures: Option<u32>,
}

/// 2-second VBV buffer size in bytes for `CODECAPI_AVEncCommonBufferSize` (`target_bps / 8 * 2 = target_bps / 4`).
#[inline]
const fn clips_vbv_buffer_bytes(target_bps: u32) -> u32 {
    target_bps / 4
}

/// 0.5-second VBV buffer size in bytes for live Go Live / camera CBR (`target_bps / 16`), clamped so
/// startup bitrates scale cleanly as BWE ramps up while bounding IDR bursts.
#[inline]
const fn live_vbv_buffer_bytes(target_bps: u32) -> u32 {
    let bytes = target_bps / 16;
    if bytes < 32_000 {
        32_000
    } else if bytes > 1_500_000 {
        1_500_000
    } else {
        bytes
    }
}

/// Peak bitrate (`2x target`) for Clips `PeakConstrainedVBR`.
#[inline]
const fn clips_max_bitrate(target_bps: u32) -> u32 {
    target_bps.saturating_mul(2)
}

unsafe fn apply_codec_api(
    codec: &ICodecAPI,
    config: Config,
    gop_override: Option<u32>,
    clips_preset: bool,
) -> (bool, bool) {
    // SAFETY: codec property setters on the owning Media Foundation thread.
    unsafe {
        let low_latency = !clips_preset;
        let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(low_latency));
        // 0 is fastest, 100 slowest/highest GPU load: standalone Clips uses 75 for offline quality,
        // while live screen shares and cameras use balanced 50 so busy GPUs stay comfortably inside
        // the 16.6 ms 60 fps frame budget without stalling/reopening the MFT.
        let qvs = if clips_preset { 75_u32 } else { 50_u32 };
        let quality_ok = codec
            .SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(qvs))
            .is_ok();
        let used_vbr = if clips_preset {
            let vbr_ok = codec
                .SetValue(
                    &CODECAPI_AVEncCommonRateControlMode,
                    &VARIANT::from(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32),
                )
                .is_ok();
            if !vbr_ok {
                let _ = codec.SetValue(
                    &CODECAPI_AVEncCommonRateControlMode,
                    &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
                );
            }
            vbr_ok
        } else {
            let _ = codec.SetValue(
                &CODECAPI_AVEncCommonRateControlMode,
                &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
            );
            false
        };
        let _ = codec.SetValue(
            &CODECAPI_AVEncCommonMeanBitRate,
            &VARIANT::from(config.bitrate),
        );
        let max_bps = if clips_preset {
            clips_max_bitrate(config.bitrate)
        } else {
            max_bitrate_headroom(config.bitrate)
        };
        let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(max_bps));
        let vbv_bytes = if clips_preset {
            clips_vbv_buffer_bytes(config.bitrate)
        } else {
            live_vbv_buffer_bytes(config.bitrate)
        };
        let _ = codec.SetValue(&CODECAPI_AVEncCommonBufferSize, &VARIANT::from(vbv_bytes));
        let _ = codec.SetValue(
            &CODECAPI_AVEncMPVDefaultBPictureCount,
            &VARIANT::from(0_u32),
        );
        let gop = match gop_override {
            Some(0) => None,
            Some(frames) => Some(frames.max(1)),
            None => Some(config.gop()),
        };
        if let Some(frames) = gop {
            let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(frames));
        }
        (quality_ok, used_vbr)
    }
}

unsafe fn read_codec_u32(codec: &ICodecAPI, key: &GUID) -> Option<u32> {
    // SAFETY: read-only `ICodecAPI::GetValue` on the owning thread.
    let val = unsafe { codec.GetValue(key) }.ok()?;
    u32::try_from(&val)
        .ok()
        .or_else(|| i32::try_from(&val).ok().and_then(|v| u32::try_from(v).ok()))
}

unsafe fn read_codec_bool(codec: &ICodecAPI, key: &GUID) -> Option<bool> {
    // SAFETY: read-only `ICodecAPI::GetValue` on the owning thread.
    let val = unsafe { codec.GetValue(key) }.ok()?;
    bool::try_from(&val)
        .ok()
        .or_else(|| u32::try_from(&val).ok().map(|v| v != 0))
}

unsafe fn readback_codec_api(codec: &ICodecAPI) -> CodecApiReadback {
    // SAFETY: read-only `ICodecAPI::GetValue` probes on a live encoder transform.
    unsafe {
        CodecApiReadback {
            low_latency: read_codec_bool(codec, &CODECAPI_AVLowLatencyMode),
            quality_vs_speed: read_codec_u32(codec, &CODECAPI_AVEncCommonQualityVsSpeed),
            rate_control_mode: read_codec_u32(codec, &CODECAPI_AVEncCommonRateControlMode),
            mean_bitrate: read_codec_u32(codec, &CODECAPI_AVEncCommonMeanBitRate),
            max_bitrate: read_codec_u32(codec, &CODECAPI_AVEncCommonMaxBitRate),
            buffer_size_bytes: read_codec_u32(codec, &CODECAPI_AVEncCommonBufferSize),
            b_pictures: read_codec_u32(codec, &CODECAPI_AVEncMPVDefaultBPictureCount),
        }
    }
}

struct OpenGuard<'a> {
    transform: &'a IMFTransform,
    d3d11_bound: bool,
    armed: bool,
}

impl Drop for OpenGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // SAFETY: tear down a partially initialized MFT before releasing `_activate` / `_runtime`.
        unsafe {
            if self.d3d11_bound {
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

impl Encoder {
    /// Opens the first hardware encoder that accepts this configuration, preferring the primary adapter's LUID and
    /// PCI vendor before activating fallback MFTs from other GPUs.
    #[cfg(test)]
    pub(super) fn new_with_gop(config: Config, gop_override: Option<u32>) -> Result<Self> {
        Self::new_with_options(
            config,
            OpenOptions {
                gop_override,
                ..OpenOptions::default()
            },
        )
    }

    /// Opens the first hardware encoder matching `options`. When `options.d3d11_manager` is `Some`, attempts
    /// zero-copy D3D11 surface binding on candidates belonging to the preferred adapter first, then falls back cleanly
    /// to CPU-memory Media Foundation encoding without cross-adapter manager binding.
    pub(super) fn new_with_options(config: Config, options: OpenOptions) -> Result<Self> {
        let subtype = codec_subtype(config.codec)?;
        let codec_label = config.codec.label();
        let _runtime = Runtime::open()?;
        let preferred = options.preferred.resolve();
        let mut last = Error::unavailable(format!("no hardware {codec_label} encoder"));

        if let Some(manager_raw) = options.d3d11_manager.filter(|&ptr| ptr != 0) {
            // SAFETY: enumerates metadata only; never calls `ActivateObject` on non-matching GPUs for D3D11 binding.
            let d3d_candidates = unsafe { d3d11_encoder_candidates(preferred, subtype) };
            for (index, activate) in d3d_candidates.into_iter().enumerate() {
                let name = unsafe { friendly_name(&activate) };
                match Self::open(
                    config,
                    activate,
                    options.gop_override,
                    Some(manager_raw),
                    options.clips_preset,
                    options.bt709,
                ) {
                    Ok(encoder) => {
                        tracing::debug!(
                            index,
                            codec = codec_label,
                            name = name.as_deref().unwrap_or("unknown"),
                            bitrate = config.bitrate,
                            width = config.width,
                            height = config.height,
                            fps = config.fps,
                            d3d11 = true,
                            "hardware video encoder opened"
                        );
                        return Ok(encoder);
                    }
                    Err(error) => {
                        tracing::debug!(
                            index,
                            codec = codec_label,
                            name = name.as_deref().unwrap_or("unknown"),
                            "hardware {codec_label} encoder {index} refused D3D11 mode: {error}"
                        );
                        last = error;
                    }
                }
            }
        }

        // Try LUID-filtered candidates first before enumerating other GPUs so non-matching MFTs are not touched when
        // the capture/primary adapter succeeds.
        if let Some(luid) = preferred.luid {
            // SAFETY: MFTEnum2 filters registered MFT metadata by `MFT_ENUM_ADAPTER_LUID`.
            let luid_only = unsafe {
                rank_activates(mft_enum_for_luid(luid, subtype), true, preferred.vendor_id)
            };
            for (index, activate) in luid_only.into_iter().enumerate() {
                let name = unsafe { friendly_name(&activate) };
                match Self::open(
                    config,
                    activate,
                    options.gop_override,
                    None,
                    options.clips_preset,
                    options.bt709,
                ) {
                    Ok(encoder) => {
                        tracing::debug!(
                            index,
                            codec = codec_label,
                            name = name.as_deref().unwrap_or("unknown"),
                            bitrate = config.bitrate,
                            width = config.width,
                            height = config.height,
                            fps = config.fps,
                            d3d11 = false,
                            "hardware video encoder opened"
                        );
                        return Ok(encoder);
                    }
                    Err(error) => {
                        tracing::debug!(
                            index,
                            codec = codec_label,
                            name = name.as_deref().unwrap_or("unknown"),
                            "hardware {codec_label} encoder {index} refused the configuration: {error}"
                        );
                        last = error;
                    }
                }
            }
        }

        // SAFETY: fallback enumeration across all adapters, ordered by preferred LUID/vendor without activating first.
        let candidates = unsafe { hardware_encoders(preferred, subtype)? };
        for (index, activate) in candidates.into_iter().enumerate() {
            let name = unsafe { friendly_name(&activate) };
            match Self::open(
                config,
                activate,
                options.gop_override,
                None,
                options.clips_preset,
                options.bt709,
            ) {
                Ok(encoder) => {
                    tracing::debug!(
                        index,
                        codec = codec_label,
                        name = name.as_deref().unwrap_or("unknown"),
                        bitrate = config.bitrate,
                        width = config.width,
                        height = config.height,
                        fps = config.fps,
                        d3d11 = false,
                        "hardware video encoder opened"
                    );
                    return Ok(encoder);
                }
                Err(error) => {
                    tracing::debug!(
                        index,
                        codec = codec_label,
                        name = name.as_deref().unwrap_or("unknown"),
                        "hardware {codec_label} encoder {index} refused the configuration: {error}"
                    );
                    last = error;
                }
            }
        }
        Err(last)
    }

    /// Whether this encoder is bound to an `IMFDXGIDeviceManager` and accepts D3D11 NV12 surfaces directly.
    pub(super) fn uses_d3d11(&self) -> bool {
        self.uses_d3d11
    }

    #[cfg(test)]
    pub(super) fn input_pool_stats(&self) -> (usize, usize) {
        (self.input_pool.len(), self.input_pool.capacity())
    }

    #[cfg(test)]
    fn codec_api_readback(&self) -> CodecApiReadback {
        // SAFETY: called on the owning thread in unit/HW tests.
        unsafe { readback_codec_api(&self.codec) }
    }

    fn open(
        config: Config,
        activate: IMFActivate,
        gop_override: Option<u32>,
        d3d11_manager: Option<usize>,
        clips_preset: bool,
        bt709_override: Option<bool>,
    ) -> Result<Self> {
        let runtime = Runtime::open()?;
        // SAFETY: Media Foundation owns returned COM objects; `guard` detaches any bound D3D11 manager and shuts down
        // the transform on early error before `_activate` and `_runtime` drop.
        unsafe {
            let activate = Activated(activate);
            let transform: IMFTransform = activate
                .0
                .ActivateObject()
                .map_err(|e| unavailable("activate", e))?;
            let mut guard = OpenGuard {
                transform: &transform,
                d3d11_bound: false,
                armed: true,
            };
            let attributes = transform
                .GetAttributes()
                .map_err(|e| unavailable("attributes", e))?;
            if attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 0 {
                return Err(Error::unavailable(
                    "hardware H.264 encoder is not asynchronous",
                ));
            }
            attributes
                .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                .map_err(|e| unavailable("unlock", e))?;
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, u32::from(!clips_preset));
            let mut uses_d3d11 = false;
            if let Some(manager_raw) = d3d11_manager {
                if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                    return Err(Error::unavailable(
                        "hardware H.264 encoder is not D3D11-aware",
                    ));
                }
                transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager_raw)
                    .map_err(|e| unavailable("set D3D11 manager", e))?;
                guard.d3d11_bound = true;
                uses_d3d11 = true;
            }
            let bt709 = bt709_override
                .unwrap_or_else(|| uses_d3d11 && crate::picture::is_hd_bt709(config.height));
            let codec: ICodecAPI = transform.cast().map_err(|e| unavailable("codec api", e))?;
            let (quality_ok, used_vbr) =
                apply_codec_api(&codec, config, gop_override, clips_preset);
            tracing::debug!(
                accepted = quality_ok,
                clips_preset,
                used_vbr,
                bt709,
                "hardware H.264 encoder codec API configured (pre-negotiation)"
            );

            let subtype = codec_subtype(config.codec)?;
            // An encoder that refuses `High` falls back to `Main`; HEVC and AV1 fall back to omitting the explicit
            // profile attribute so vendor MFTs that ignore/reject `MF_MT_MPEG2_PROFILE` still negotiate cleanly.
            let output_type = |profile: Option<u32>, colour: bool| -> Result<IMFMediaType> {
                let output = video_type(config, subtype, colour, bt709)?;
                output
                    .SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate)
                    .map_err(|e| unavailable("bitrate", e))?;
                if let Some(profile) = profile {
                    let _ = output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile);
                }
                Ok(output)
            };
            let profiles: &[Option<u32>] = match config.codec {
                VideoCodec::H264 => match config.profile {
                    Profile::Baseline => &[Some(eAVEncH264VProfile_Base.0 as u32)],
                    Profile::Main => &[Some(eAVEncH264VProfile_Main.0 as u32)],
                    Profile::High => &[
                        Some(eAVEncH264VProfile_High.0 as u32),
                        Some(eAVEncH264VProfile_Main.0 as u32),
                    ],
                },
                VideoCodec::Hevc => &[Some(eAVEncH265VProfile_Main_420_8.0 as u32), None],
                VideoCodec::Av1 => &[Some(eAVEncAV1VProfile_Main_420_8.0 as u32), None],
                _ => &[None],
            };
            let mut out_res: Option<windows::core::Error> = None;
            let mut negotiated_profile = profiles[0];
            let mut out_ok = false;
            'outer: for &profile in profiles {
                for colour in [true, false] {
                    match transform.SetOutputType(0, &output_type(profile, colour)?, 0) {
                        Ok(()) => {
                            negotiated_profile = profile;
                            out_ok = true;
                            break 'outer;
                        }
                        Err(err) => out_res = Some(err),
                    }
                }
            }
            if !out_ok {
                return Err(unavailable(
                    "output type",
                    out_res.unwrap_or_else(|| {
                        windows::core::Error::from_hresult(windows::core::HRESULT(
                            0x8000_4005_u32 as i32,
                        ))
                    }),
                ));
            }

            let try_input = |colour: bool, with_stride: bool| -> Result<()> {
                let input = video_type(config, MFVideoFormat_NV12, colour, bt709)?;
                if with_stride {
                    input
                        .SetUINT32(&MF_MT_DEFAULT_STRIDE, config.width)
                        .map_err(|e| unavailable("stride", e))?;
                }
                transform
                    .SetInputType(0, &input, 0)
                    .map_err(|e| unavailable("input type", e))
            };
            let attempts: &[(bool, bool)] = if uses_d3d11 {
                &[(true, true), (true, false), (false, true), (false, false)]
            } else {
                &[(true, true), (false, true)]
            };
            let mut input_res = Err(Error::unavailable("hardware H.264 encoder: input type"));
            for &(colour, with_stride) in attempts {
                input_res = try_input(colour, with_stride);
                if input_res.is_ok() {
                    break;
                }
            }
            input_res?;

            // Re-apply and read back `ICodecAPI` rate-control properties AFTER media-type negotiation because hardware
            // MFTs (e.g. `nvEncMFTH264`) can reset or ignore pre-negotiation settings on both live and Clips sessions.
            let (post_q, post_vbr) =
                apply_codec_api(&codec, config, gop_override, clips_preset);
            let rb = readback_codec_api(&codec);
            tracing::debug!(
                codec = config.codec.label(),
                clips_preset,
                content = ?config.content,
                negotiated_profile = ?negotiated_profile,
                bt709,
                post_q,
                post_vbr,
                low_latency = ?rb.low_latency,
                quality_vs_speed = ?rb.quality_vs_speed,
                rate_control_mode = ?rb.rate_control_mode,
                mean_bitrate = ?rb.mean_bitrate,
                max_bitrate = ?rb.max_bitrate,
                buffer_size_bytes = ?rb.buffer_size_bytes,
                b_pictures = ?rb.b_pictures,
                "hardware video encoder codec API readback (post-negotiation)"
            );
            let sequence_header = transform
                .GetOutputCurrentType(0)
                .ok()
                .map(|ty| read_sequence_header(&ty))
                .unwrap_or_default();

            let info = transform
                .GetOutputStreamInfo(0)
                .map_err(|e| unavailable("stream info", e))?;
            // cbSize is the minimum output-buffer capacity, not the encoded length: allow a raw-picture-sized buffer
            // and enforce the transport's cap on the encoded sample afterwards.
            let max_buffer_bytes = (config.width as usize)
                .checked_mul(config.height as usize)
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or_else(|| Error::unavailable("picture too large"))?
                .max(config.max_bytes);
            let provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
                != 0;
            if !provides_samples {
                output_buffer_size(&info, max_buffer_bytes)?;
            }
            let events = transform
                .cast()
                .map_err(|e| unavailable("event generator", e))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| unavailable("begin streaming", e))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| unavailable("start of stream", e))?;
            guard.armed = false;
            drop(guard);
            Ok(Self {
                transform,
                events,
                codec,
                _activate: activate,
                _runtime: runtime,
                last_time: None,
                duration: 10_000_000 / i64::from(config.fps),
                input_wait: Duration::from_nanos(
                    1_000_000_000 / u64::from(config.fps) * u64::from(INPUT_WAIT_INTERVALS),
                ),
                max_bytes: config.max_bytes,
                max_buffer_bytes,
                need_input: 0,
                have_output: 0,
                provides_samples,
                uses_d3d11,
                clips_preset,
                size: config.width as usize * config.height as usize * 3 / 2,
                input_pool: if uses_d3d11 {
                    Vec::new()
                } else {
                    Vec::with_capacity(SAMPLE_POOL_LIMIT)
                },
                output_pool: Vec::with_capacity(SAMPLE_POOL_LIMIT),
                pending_outputs: VecDeque::new(),
                force_next_keyframe: false,
                sequence_header,
                video_codec: config.codec,
                output_subtype: subtype,
                waiter: HighResWaiter::new(),
            })
        }
    }

    pub(super) fn set_bitrate(&mut self, bitrate: u32) -> Result<()> {
        // SAFETY: dynamic codec control stays on the encoder's owning thread.
        unsafe {
            let max_bps = if self.clips_preset {
                clips_max_bitrate(bitrate)
            } else {
                max_bitrate_headroom(bitrate)
            };
            let _ = self
                .codec
                .SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(max_bps));
            let vbv_bytes = if self.clips_preset {
                clips_vbv_buffer_bytes(bitrate)
            } else {
                live_vbv_buffer_bytes(bitrate)
            };
            let _ = self
                .codec
                .SetValue(&CODECAPI_AVEncCommonBufferSize, &VARIANT::from(vbv_bytes));
            self.codec
                .SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate))
                .map_err(|e| failed("set bitrate", e))
        }
    }

    fn prepare_input(&mut self, force_keyframe: bool) -> Result<Option<bool>> {
        let want_keyframe = force_keyframe || self.force_next_keyframe;
        if !self.wait_until(Instant::now() + self.input_wait, |encoder| {
            encoder.need_input != 0
        })? {
            self.force_next_keyframe = want_keyframe;
            return Ok(None);
        }
        self.need_input -= 1;
        self.force_next_keyframe = false;
        if want_keyframe {
            // SAFETY: codec control is called on the owning thread before this input sample.
            unsafe {
                self.codec
                    // Microsoft specifies ULONG (VT_UI4), not VARIANT_BOOL. A rejected command otherwise silently
                    // sends the stream to software.
                    .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &force_keyframe_value())
                    .map_err(|e| failed("force keyframe", e))?;
            }
        }
        Ok(Some(want_keyframe))
    }

    /// Encodes one tight NV12 picture captured `at` after the stream's origin, polling events without stalling
    /// indefinitely when CBR skips or delays output. The sample carries the capture time, so rate control spends bits
    /// by real elapsed time when capture misses frames, and each output can be paired back with its input.
    pub(super) fn encode(
        &mut self,
        nv12: &[u8],
        force_keyframe: bool,
        at: Duration,
    ) -> Result<Option<Output>> {
        if self.uses_d3d11 {
            return Err(Error::invalid(
                "hardware encoder is bound to D3D11 surfaces and cannot take CPU NV12",
            ));
        }
        if nv12.len() != self.size {
            return Err(Error::invalid("hardware encoder input has the wrong size"));
        }
        let Some(want_keyframe) = self.prepare_input(force_keyframe)? else {
            return Ok(self.pending_outputs.pop_front());
        };
        // SAFETY: the allocation is at least the validated NV12 size; Lock is balanced by Unlock.
        unsafe {
            let length = u32::try_from(nv12.len()).map_err(|e| failed("size", e))?;
            let slot = Self::acquire_sample(&mut self.input_pool, length)?;
            let mut data = std::ptr::null_mut();
            let mut capacity = 0;
            slot.buffer
                .Lock(&mut data, Some(&mut capacity), None)
                .map_err(|e| failed("lock", e))?;
            if data.is_null() || capacity < length {
                let _ = slot.buffer.Unlock();
                Self::recycle_sample(&mut self.input_pool, slot);
                return Err(Error::failed(
                    "hardware H.264 encoder: input buffer too small",
                ));
            }
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), data, nv12.len());
            let unlock = slot.buffer.Unlock().map_err(|e| failed("unlock", e));
            if let Err(err) = unlock {
                Self::recycle_sample(&mut self.input_pool, slot);
                return Err(err);
            }
            let ts = sample_time(self.last_time, at);
            let prep = slot
                .buffer
                .SetCurrentLength(length)
                .map_err(|e| failed("length", e))
                .and_then(|()| {
                    slot.sample
                        .SetSampleTime(ts)
                        .map_err(|e| failed("sample time", e))
                })
                .and_then(|()| {
                    slot.sample
                        .SetSampleDuration(self.duration)
                        .map_err(|e| failed("sample duration", e))
                });
            if let Err(err) = prep {
                Self::recycle_sample(&mut self.input_pool, slot);
                return Err(err);
            }
            self.last_time = Some(ts);
            let processed = self.transform.ProcessInput(0, &slot.sample, 0);
            Self::recycle_sample(&mut self.input_pool, slot);
            match processed {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    self.force_next_keyframe = want_keyframe;
                    self.drain_outputs()?;
                    return Ok(self.pending_outputs.pop_front());
                }
                Err(error) => return Err(failed("process input", error)),
            }
        }
        let _ = self.wait_until(Instant::now() + OUTPUT_WAIT, |encoder| {
            !encoder.pending_outputs.is_empty()
        })?;
        Ok(self.pending_outputs.pop_front())
    }

    /// Encodes one GPU-resident `DXGI_FORMAT_NV12` `ID3D11Texture2D` on the bound `IMFDXGIDeviceManager` without
    /// allocating or touching `input_pool`.
    pub(super) fn encode_d3d11_at(
        &mut self,
        texture: &ID3D11Texture2D,
        force_keyframe: bool,
        at: Duration,
    ) -> Result<Option<Output>> {
        if !self.uses_d3d11 {
            return Err(Error::invalid(
                "hardware encoder is not bound to a D3D11 device manager",
            ));
        }
        let Some(want_keyframe) = self.prepare_input(force_keyframe)? else {
            return Ok(self.pending_outputs.pop_front());
        };
        // SAFETY: `texture` belongs to the shared multithread-protected `ID3D11Device` bound via
        // `MFT_MESSAGE_SET_D3D_MANAGER`. `MFCreateDXGISurfaceBuffer` AddRefs `texture` until the MFT releases the
        // submitted sample; local `sample` and `buffer` drop immediately after `ProcessInput`.
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)
                .map_err(|e| failed("dxgi surface buffer", e))?;
            let contiguous_len = buffer
                .cast::<IMF2DBuffer>()
                .and_then(|buf2d| buf2d.GetContiguousLength())
                .map_err(|e| failed("contiguous length", e))?;
            buffer
                .SetCurrentLength(contiguous_len)
                .map_err(|e| failed("length", e))?;
            let sample = MFCreateSample().map_err(|e| failed("sample", e))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| failed("add buffer", e))?;
            let ts = sample_time(self.last_time, at);
            sample
                .SetSampleTime(ts)
                .map_err(|e| failed("sample time", e))?;
            sample
                .SetSampleDuration(self.duration)
                .map_err(|e| failed("sample duration", e))?;
            self.last_time = Some(ts);
            let processed = self.transform.ProcessInput(0, &sample, 0);
            drop(sample);
            drop(buffer);
            match processed {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    self.force_next_keyframe = want_keyframe;
                    self.drain_outputs()?;
                    return Ok(self.pending_outputs.pop_front());
                }
                Err(error) => return Err(failed("process input", error)),
            }
        }
        let _ = self.wait_until(Instant::now() + OUTPUT_WAIT, |encoder| {
            !encoder.pending_outputs.is_empty()
        })?;
        Ok(self.pending_outputs.pop_front())
    }

    pub(super) fn take_pending_output(&mut self) -> Result<Option<Output>> {
        self.poll_events()?;
        self.drain_outputs()?;
        Ok(self.pending_outputs.pop_front())
    }

    unsafe fn acquire_sample(
        pool: &mut Vec<PooledSample>,
        min_capacity: u32,
    ) -> Result<PooledSample> {
        if let Some(index) = pool
            .iter()
            .position(|entry| unsafe { entry.is_reusable(min_capacity) })
        {
            let slot = pool.swap_remove(index);
            // SAFETY: clear attributes left by previous MFT submissions while keeping the backing buffer intact.
            unsafe {
                let _ = slot.sample.DeleteAllItems();
            }
            return Ok(slot);
        }
        // Drop any undersized idle slot before creating a larger one so old small allocations don't linger.
        pool.retain(|entry| !(entry.capacity < min_capacity && unsafe { entry.is_reusable(0) }));
        unsafe { PooledSample::new(min_capacity) }
    }

    fn recycle_sample(pool: &mut Vec<PooledSample>, slot: PooledSample) {
        if pool.len() < SAMPLE_POOL_LIMIT {
            pool.push(slot);
        }
    }

    fn poll_events(&mut self) -> Result<()> {
        loop {
            // SAFETY: `MF_EVENT_FLAG_NO_WAIT` drains already-queued async MFT events without blocking.
            match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => unsafe {
                    if event
                        .GetStatus()
                        .map_err(|e| failed("event status", e))?
                        .is_err()
                    {
                        return Err(Error::failed("hardware H.264 encoder reported an error"));
                    }
                    match event.GetType().map_err(|e| failed("event type", e))? as i32 {
                        kind if kind == METransformNeedInput.0 => self.need_input += 1,
                        kind if kind == METransformHaveOutput.0 => self.have_output += 1,
                        kind if kind == MEError.0 => {
                            return Err(Error::failed("hardware H.264 encoder failed"));
                        }
                        _ => {}
                    }
                },
                Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(error) => return Err(failed("events", error)),
            }
        }
    }

    fn drain_outputs(&mut self) -> Result<()> {
        let mut stream_changes = 0;
        while self.have_output > 0 {
            self.have_output -= 1;
            match self.take_output_once()? {
                OutputStep::Ready(output) => self.pending_outputs.push_back(output),
                OutputStep::Oversized => {
                    tracing::warn!(
                        "hardware H.264 picture exceeded {} byte limit; dropping and requesting keyframe",
                        self.max_bytes
                    );
                    self.force_next_keyframe = true;
                }
                OutputStep::StreamChange => {
                    stream_changes += 1;
                    if stream_changes > 4 {
                        return Err(Error::failed(
                            "hardware H.264 encoder looped on output stream changes",
                        ));
                    }
                    self.renegotiate_output()?;
                    self.have_output += 1;
                }
                OutputStep::NeedMoreInput => break,
            }
        }
        Ok(())
    }

    fn wait_until(&mut self, deadline: Instant, ready: impl Fn(&Self) -> bool) -> Result<bool> {
        loop {
            self.poll_events()?;
            self.drain_outputs()?;
            if ready(self) {
                return Ok(true);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            self.waiter.sleep(WAIT_POLL.min(remaining));
        }
    }

    fn renegotiate_output(&mut self) -> Result<()> {
        // SAFETY: transform stays on the encoder's owning thread while re-selecting H.264 output type.
        unsafe {
            let mut index = 0;
            let mut last_error = None;
            loop {
                let candidate = match self.transform.GetOutputAvailableType(0, index) {
                    Ok(media_type) => media_type,
                    Err(error) => {
                        return Err(
                            last_error.unwrap_or_else(|| failed("renegotiate output type", error))
                        );
                    }
                };
                index += 1;
                if candidate.GetGUID(&MF_MT_SUBTYPE) != Ok(self.output_subtype) {
                    continue;
                }
                match self.transform.SetOutputType(0, &candidate, 0) {
                    Ok(()) => {
                        if let Ok(current) = self.transform.GetOutputCurrentType(0) {
                            let header = read_sequence_header(&current);
                            if !header.is_empty() {
                                self.sequence_header = header;
                            }
                        }
                        break;
                    }
                    Err(error) => last_error = Some(failed("set renegotiated output type", error)),
                }
            }
            let info = self
                .transform
                .GetOutputStreamInfo(0)
                .map_err(|e| failed("stream info", e))?;
            self.provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
                != 0;
            if !self.provides_samples {
                output_buffer_size(&info, self.max_buffer_bytes)?;
            }
            Ok(())
        }
    }

    fn take_output_once(&mut self) -> Result<OutputStep> {
        // SAFETY: the output struct is fully initialized. When `!provides_samples`, pooled output samples are
        // cleared and reused once the MFT releases any extra COM references.
        unsafe {
            let mut slot = if self.provides_samples {
                None
            } else {
                let info = self
                    .transform
                    .GetOutputStreamInfo(0)
                    .map_err(|e| failed("stream info", e))?;
                let size = output_buffer_size(&info, self.max_buffer_bytes)?;
                let slot = Self::acquire_sample(&mut self.output_pool, size)?;
                slot.buffer
                    .SetCurrentLength(0)
                    .map_err(|e| failed("reset output buffer", e))?;
                Some(slot)
            };
            let own = slot.as_ref().map(|entry| entry.sample.clone());
            let mut output = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(own),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            };
            let mut status = 0;
            let result =
                self.transform
                    .ProcessOutput(0, std::slice::from_mut(&mut output), &mut status);
            let sample = std::mem::ManuallyDrop::into_inner(output.pSample);
            drop(std::mem::ManuallyDrop::into_inner(output.pEvents));
            let step = match result {
                Ok(()) => {
                    let sample = sample
                        .or_else(|| slot.as_ref().map(|entry| entry.sample.clone()))
                        .ok_or_else(|| Error::failed("hardware H.264 encoder gave no sample"))?;
                    match sample_bytes(&sample, self.max_bytes)? {
                        SampleRead::Bytes(data) if data.is_empty() => Ok(OutputStep::NeedMoreInput),
                        SampleRead::Bytes(data) => {
                            let keyframe = is_keyframe_for_codec(self.video_codec, &data);
                            if keyframe && self.sequence_header.is_empty() {
                                let extracted = extract_sequence_header_for_codec(self.video_codec, &data);
                                if !extracted.is_empty() {
                                    self.sequence_header = extracted;
                                }
                            }
                            // The transform copies the input's time onto its output; without one, the newest input.
                            let at = sample
                                .GetSampleTime()
                                .ok()
                                .or(self.last_time)
                                .map_or(Duration::ZERO, from_sample_time);
                            let data = prepend_sequence_header_if_needed(
                                self.video_codec,
                                data,
                                keyframe,
                                &self.sequence_header,
                                self.max_bytes,
                            );
                            Ok(OutputStep::Ready(Output { data, keyframe, at }))
                        }
                        SampleRead::Oversized => Ok(OutputStep::Oversized),
                    }
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    Ok(OutputStep::NeedMoreInput)
                }
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    Ok(OutputStep::StreamChange)
                }
                Err(error) => Err(failed("process output", error)),
            };
            if let Some(slot) = slot.take() {
                Self::recycle_sample(&mut self.output_pool, slot);
            }
            step
        }
    }
}

enum OutputStep {
    Ready(Output),
    Oversized,
    NeedMoreInput,
    StreamChange,
}

enum SampleRead {
    Bytes(Vec<u8>),
    Oversized,
}

/// The 100 ns sample time for a picture captured `at`, strictly after the previous one.
fn sample_time(last: Option<i64>, at: Duration) -> i64 {
    let time = i64::try_from(at.as_nanos() / 100).unwrap_or(i64::MAX);
    match last {
        Some(last) if time <= last => last.saturating_add(1),
        _ => time,
    }
}

fn from_sample_time(time: i64) -> Duration {
    Duration::from_nanos(u64::try_from(time).unwrap_or(0).saturating_mul(100))
}

fn max_bitrate_headroom(bitrate: u32) -> u32 {
    bitrate.saturating_add(bitrate / 4)
}

unsafe fn mft_string_attr(activate: &IMFActivate, key: &GUID) -> Option<String> {
    // SAFETY: `GetStringLength` and `GetString` read a UTF-16 string attribute into a right-sized buffer.
    unsafe {
        let len = activate.GetStringLength(key).ok()? as usize;
        if len == 0 || len > 512 {
            return None;
        }
        let mut wide = vec![0u16; len + 1];
        let mut written = 0u32;
        activate.GetString(key, &mut wide, Some(&mut written)).ok()?;
        let end = (written as usize).min(wide.len());
        let text = String::from_utf16_lossy(&wide[..end])
            .trim_end_matches('\0')
            .to_owned();
        (!text.is_empty()).then_some(text)
    }
}

unsafe fn friendly_name(activate: &IMFActivate) -> Option<String> {
    // SAFETY: delegates to `mft_string_attr` on a live activation object.
    unsafe { mft_string_attr(activate, &MFT_FRIENDLY_NAME_Attribute) }
}

unsafe fn activate_key(activate: &IMFActivate) -> (Option<GUID>, Option<String>, Option<String>) {
    // SAFETY: metadata attribute reads do not activate the underlying MFT DLL.
    unsafe {
        (
            activate.GetGUID(&MFT_TRANSFORM_CLSID_Attribute).ok(),
            mft_string_attr(activate, &MFT_ENUM_HARDWARE_URL_Attribute),
            friendly_name(activate),
        )
    }
}

fn force_keyframe_value() -> VARIANT {
    VARIANT::from(1_u32)
}

fn output_buffer_size(info: &MFT_OUTPUT_STREAM_INFO, limit: usize) -> Result<u32> {
    if info.cbSize == 0 || info.cbSize as usize > limit {
        return Err(Error::failed(
            "hardware H.264 encoder output buffer size is unusable",
        ));
    }
    Ok(info.cbSize)
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: stop immediately; unsent video is disposable, pooled MF samples release before MFT shutdown,
        // and `IMFShutdown::Shutdown` tears down asynchronous worker queues and driver pools cleanly.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
        self.pending_outputs = VecDeque::new();
        self.input_pool = Vec::new();
        self.output_pool = Vec::new();
        self.sequence_header = Vec::new();
        if self.uses_d3d11 {
            // SAFETY: detach `IMFDXGIDeviceManager` before shutting down the MFT so no device reference lingers past
            // `_activate` / `_runtime` teardown.
            unsafe {
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
        }
        if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
            // SAFETY: `shutdown` belongs to `self.transform` on the owning Media Foundation thread.
            unsafe {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

unsafe fn collect_activates(
    entries: *mut Option<IMFActivate>,
    count: u32,
) -> Vec<IMFActivate> {
    if entries.is_null() {
        return Vec::new();
    }
    // SAFETY: `entries` is a `CoTaskMem`-allocated array of `count` optional `IMFActivate` pointers.
    unsafe {
        let entries_slice = std::slice::from_raw_parts_mut(entries, count as usize);
        let found: Vec<IMFActivate> = entries_slice.iter_mut().filter_map(Option::take).collect();
        CoTaskMemFree(Some(entries.cast()));
        found
    }
}

unsafe fn mft_enum_for_luid(luid: u64, subtype: GUID) -> Vec<IMFActivate> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    // SAFETY: MFTEnum2 filters registered MFT metadata by `MFT_ENUM_ADAPTER_LUID` without activating objects.
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        if MFCreateAttributes(&mut attrs, 1).is_err() {
            return Vec::new();
        }
        let Some(attrs) = attrs else {
            return Vec::new();
        };
        if attrs.SetUINT64(&MFT_ENUM_ADAPTER_LUID, luid).is_err() {
            return Vec::new();
        }
        let mut entries = std::ptr::null_mut();
        let mut count = 0;
        if MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &attrs,
            &mut entries,
            &mut count,
        )
        .is_err()
        {
            return Vec::new();
        }
        collect_activates(entries, count)
    }
}

unsafe fn mft_enum_all(subtype: GUID) -> Result<Vec<IMFActivate>> {
    // SAFETY: MFTEnumEx allocates the array of activation objects; we take them all, clear the array and free it.
    unsafe {
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let output = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        let mut entries = std::ptr::null_mut();
        let mut count = 0;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut entries,
            &mut count,
        )
        .map_err(|e| unavailable("enumerate", e))?;
        Ok(collect_activates(entries, count))
    }
}

unsafe fn rank_activates(
    activates: Vec<IMFActivate>,
    luid_match: bool,
    preferred_vendor: Option<u32>,
) -> Vec<IMFActivate> {
    if activates.len() <= 1 {
        return activates;
    }
    // SAFETY: reads only `IMFActivate` metadata strings without activating underlying MFT DLLs.
    unsafe {
        let attrs: Vec<(Option<String>, Option<String>)> = activates
            .iter()
            .map(|a| {
                (
                    mft_string_attr(a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute),
                    friendly_name(a),
                )
            })
            .collect();
        let meta: Vec<(bool, Option<&str>, Option<&str>)> = attrs
            .iter()
            .map(|(v, n)| (luid_match, v.as_deref(), n.as_deref()))
            .collect();
        let order = rank_indices(&meta, preferred_vendor);
        let mut slots: Vec<Option<IMFActivate>> = activates.into_iter().map(Some).collect();
        order.into_iter().filter_map(|i| slots[i].take()).collect()
    }
}

/// Returns only candidates matching `preferred`'s adapter so a D3D11 device manager is never handed to a different
/// GPU's MFT (which would load unrelated vendor DLLs or fail cross-adapter).
unsafe fn d3d11_encoder_candidates(preferred: AdapterPreference, subtype: GUID) -> Vec<IMFActivate> {
    // SAFETY: metadata enumeration only; `ActivateObject` is never invoked here.
    unsafe {
        if let Some(luid) = preferred.luid {
            let by_luid = mft_enum_for_luid(luid, subtype);
            if !by_luid.is_empty() {
                return rank_activates(by_luid, true, preferred.vendor_id);
            }
        }
        let Ok(all) = mft_enum_all(subtype) else {
            return Vec::new();
        };
        if let Some(want_vendor) = preferred.vendor_id {
            let mut matched = Vec::new();
            for activate in all {
                let vendor_attr = mft_string_attr(&activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute);
                let name = friendly_name(&activate);
                let rank = encoder_rank(false, vendor_attr.as_deref(), name.as_deref(), Some(want_vendor));
                if rank < 4 {
                    matched.push((rank, activate));
                }
            }
            matched.sort_by_key(|(rank, _)| *rank);
            return matched.into_iter().map(|(_, a)| a).collect();
        }
        all.into_iter().take(1).collect()
    }
}

/// Enumerates hardware encoder activation objects for `subtype` ordered by `preferred` adapter LUID and PCI vendor ID,
/// keeping non-matching adapters as fallback without activating any MFT DLL up front.
unsafe fn hardware_encoders(preferred: AdapterPreference, subtype: GUID) -> Result<Vec<IMFActivate>> {
    struct Entry {
        activate: IMFActivate,
        luid_match: bool,
        vendor_attr: Option<String>,
        name: Option<String>,
    }

    // SAFETY: only reads `IMFActivate` metadata attributes; `ActivateObject` is never called here.
    unsafe {
        let mut combined: Vec<Entry> = Vec::new();
        let mut seen = Vec::new();
        if let Some(luid) = preferred.luid {
            for activate in mft_enum_for_luid(luid, subtype) {
                let key = activate_key(&activate);
                let vendor_attr = mft_string_attr(&activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute);
                let name = key.2.clone();
                seen.push(key);
                combined.push(Entry {
                    activate,
                    luid_match: true,
                    vendor_attr,
                    name,
                });
            }
        }
        let all = match mft_enum_all(subtype) {
            Ok(all) => all,
            Err(_) if !combined.is_empty() => Vec::new(),
            Err(err) => return Err(err),
        };
        for activate in all {
            let key = activate_key(&activate);
            if seen.contains(&key) {
                continue;
            }
            let vendor_attr = mft_string_attr(&activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute);
            let name = key.2.clone();
            seen.push(key);
            combined.push(Entry {
                activate,
                luid_match: false,
                vendor_attr,
                name,
            });
        }
        if combined.is_empty() {
            return Err(Error::unavailable("no hardware video encoder"));
        }
        let meta: Vec<(bool, Option<&str>, Option<&str>)> = combined
            .iter()
            .map(|e| (e.luid_match, e.vendor_attr.as_deref(), e.name.as_deref()))
            .collect();
        let order = rank_indices(&meta, preferred.vendor_id);
        let mut slots: Vec<Option<IMFActivate>> =
            combined.into_iter().map(|e| Some(e.activate)).collect();
        Ok(order
            .into_iter()
            .filter_map(|i| slots[i].take())
            .collect())
    }
}

fn is_keyframe_for_codec(codec: VideoCodec, data: &[u8]) -> bool {
    match codec {
        VideoCodec::H264 => h264::is_keyframe(data),
        VideoCodec::Hevc => hevc::is_keyframe(data),
        VideoCodec::Av1 => av1_obu::is_keyframe(data),
        _ => false,
    }
}

fn has_sequence_header_for_codec(codec: VideoCodec, data: &[u8]) -> bool {
    match codec {
        VideoCodec::H264 => h264::has_parameter_sets(data),
        VideoCodec::Hevc => hevc::has_parameter_sets(data),
        VideoCodec::Av1 => av1_obu::has_sequence_header(data),
        _ => true,
    }
}

fn extract_sequence_header_for_codec(codec: VideoCodec, data: &[u8]) -> Vec<u8> {
    match codec {
        VideoCodec::H264 => {
            let mut out = Vec::new();
            for nal in h264::nals(data) {
                if matches!(nal[0] & 31, h264::NAL_SPS | h264::NAL_PPS) {
                    out.extend_from_slice(&[0, 0, 0, 1]);
                    out.extend_from_slice(nal);
                }
            }
            out
        }
        VideoCodec::Hevc => hevc::extract_parameter_sets(data),
        VideoCodec::Av1 => av1_obu::extract_sequence_header(data),
        _ => Vec::new(),
    }
}

/// Prepends cached parameter sets / sequence header to keyframes emitted without inline headers.
fn prepend_sequence_header_if_needed(
    codec: VideoCodec,
    data: Vec<u8>,
    keyframe: bool,
    header: &[u8],
    max_bytes: usize,
) -> Vec<u8> {
    if !keyframe
        || header.is_empty()
        || has_sequence_header_for_codec(codec, &data)
        || header.len().saturating_add(data.len()) > max_bytes
    {
        return data;
    }
    let mut out = Vec::with_capacity(header.len() + data.len());
    out.extend_from_slice(header);
    out.extend_from_slice(&data);
    out
}

unsafe fn read_sequence_header(media_type: &IMFMediaType) -> Vec<u8> {
    // SAFETY: GetBlobSize + GetBlob read `MF_MT_MPEG_SEQUENCE_HEADER` into a right-sized buffer.
    unsafe {
        let Ok(len) = media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else {
            return Vec::new();
        };
        if len == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; len as usize];
        if media_type
            .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut buf, None)
            .is_ok()
        {
            buf
        } else {
            Vec::new()
        }
    }
}

/// Media Foundation YUV color attributes for `bt709` (`true`: full BT.709 1/1/1 limited range for HD GPU NV12
/// `height >= 720`; `false`: BT.601 limited range for `< 720p` and CPU `convert.rs` paths).
fn video_colour_attributes(bt709: bool) -> [(&'static GUID, u32); 4] {
    let matrix = if bt709 {
        MFVideoTransferMatrix_BT709.0 as u32
    } else {
        MFVideoTransferMatrix_BT601.0 as u32
    };
    [
        (&MF_MT_YUV_MATRIX, matrix),
        (&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32),
        (&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32),
        (&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32),
    ]
}

/// A media type of `subtype` at the configured size and rate; `colour` adds what the pictures' colour is.
unsafe fn video_type(
    config: Config,
    subtype: windows::core::GUID,
    colour: bool,
    bt709: bool,
) -> Result<IMFMediaType> {
    // SAFETY: plain attribute setters on a freshly created media type.
    unsafe {
        let media_type = MFCreateMediaType().map_err(|e| unavailable("media type", e))?;
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| unavailable("major type", e))?;
        media_type
            .SetGUID(&MF_MT_SUBTYPE, &subtype)
            .map_err(|e| unavailable("subtype", e))?;
        media_type
            .SetUINT64(
                &MF_MT_FRAME_SIZE,
                (u64::from(config.width) << 32) | u64::from(config.height),
            )
            .map_err(|e| unavailable("frame size", e))?;
        media_type
            .SetUINT64(&MF_MT_FRAME_RATE, u64::from(config.fps) << 32 | 1)
            .map_err(|e| unavailable("frame rate", e))?;
        media_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1_u64 << 32 | 1)
            .map_err(|e| unavailable("aspect", e))?;
        media_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| unavailable("interlace", e))?;
        // Tag matching studio-range BT.709 (for HD GPU NV12 `height >= 720`) or BT.601 (`< 720p` / CPU `convert.rs`).
        // The transfer is BT.709's because `MFVideoTransFunc_sRGB` emits reserved value 0 in the H.264 SPS.
        if colour {
            for (key, value) in video_colour_attributes(bt709) {
                let _ = media_type.SetUINT32(key, value);
            }
        }
        Ok(media_type)
    }
}

fn sample_bytes(sample: &IMFSample, max_bytes: usize) -> Result<SampleRead> {
    // SAFETY: the length is checked before allocation; Lock's pointer is borrowed until Unlock.
    unsafe {
        if sample.GetTotalLength().map_err(|e| failed("length", e))? as usize > max_bytes {
            return Ok(SampleRead::Oversized);
        }
        let buffer = sample
            .ConvertToContiguousBuffer()
            .map_err(|e| failed("contiguous", e))?;
        let mut data = std::ptr::null_mut();
        let mut capacity = 0;
        let mut length = 0;
        buffer
            .Lock(&mut data, Some(&mut capacity), Some(&mut length))
            .map_err(|e| failed("lock output", e))?;
        let result = if data.is_null() || length > capacity {
            Err(Error::failed("hardware H.264 output buffer is invalid"))
        } else if length as usize > max_bytes {
            Ok(SampleRead::Oversized)
        } else {
            Ok(SampleRead::Bytes(
                std::slice::from_raw_parts(data, length as usize).to_vec(),
            ))
        };
        buffer.Unlock().map_err(|e| failed("unlock output", e))?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic memory only: no transform, GPU or device is touched.
    #[test]
    fn larger_native_buffer_does_not_relax_the_encoded_limit() {
        let _runtime = Runtime::open().unwrap();
        let limit = 128 * 1024;
        // SAFETY: a memory buffer we create, lock and unlock in order.
        unsafe {
            let capacity = 640 * 480 * 3 / 2;
            assert!(capacity > limit);
            let buffer = MFCreateMemoryBuffer(capacity as u32).unwrap();
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None).unwrap();
            std::ptr::write_bytes(data, 0x2a, capacity);
            buffer.Unlock().unwrap();
            buffer.SetCurrentLength(limit as u32).unwrap();
            let sample = MFCreateSample().unwrap();
            sample.AddBuffer(&buffer).unwrap();
            let encoded = match sample_bytes(&sample, limit).unwrap() {
                SampleRead::Bytes(bytes) => bytes,
                SampleRead::Oversized => panic!("expected bytes within limit"),
            };
            assert_eq!(encoded.len(), limit);
            assert!(encoded.iter().all(|&byte| byte == 0x2a));
            buffer.SetCurrentLength(limit as u32 + 1).unwrap();
            assert!(matches!(
                sample_bytes(&sample, limit).unwrap(),
                SampleRead::Oversized
            ));
        }
        let mut info = MFT_OUTPUT_STREAM_INFO {
            dwFlags: 0,
            cbSize: 1280 * 720 * 3 / 2,
            cbAlignment: 0,
        };
        assert_eq!(
            output_buffer_size(&info, 1280 * 720 * 4).unwrap(),
            info.cbSize
        );
        assert!(output_buffer_size(&info, 1024).is_err());
        info.cbSize = 0;
        assert!(output_buffer_size(&info, 1280 * 720 * 4).is_err());
        info.cbSize = u32::MAX;
        assert!(output_buffer_size(&info, 1280 * 720 * 4).is_err());
    }

    #[test]
    fn sample_times_follow_capture_time_and_always_rise() {
        let ms = Duration::from_millis;
        assert_eq!(sample_time(None, ms(5)), 50_000);
        // Missed capture frames show as a gap in sample time, not as one nominal interval.
        assert_eq!(sample_time(Some(50_000), ms(105)), 1_050_000);
        // A tie or an earlier clock reading never repeats or goes back.
        assert_eq!(sample_time(Some(1_050_000), ms(105)), 1_050_001);
        assert_eq!(sample_time(Some(1_050_000), ms(1)), 1_050_001);
        assert_eq!(from_sample_time(1_050_000), ms(105));
        assert_eq!(from_sample_time(-1), Duration::ZERO);
    }

    #[test]
    fn force_keyframe_is_an_unsigned_long() {
        let value = force_keyframe_value();
        assert_eq!(value.vt(), windows::Win32::System::Variant::VT_UI4);
        assert_eq!(u32::try_from(&value).unwrap(), 1);
    }

    #[test]
    fn pooled_sample_reuses_when_idle_and_skips_when_aliased() {
        let _runtime = Runtime::open().unwrap();
        let mut pool = Vec::new();
        // SAFETY: synthetic MF memory objects owned only by this test.
        unsafe {
            let first = Encoder::acquire_sample(&mut pool, 4096).unwrap();
            let raw = first.sample.as_raw();
            assert!(first.is_reusable(4096));
            let alias = first.sample.clone();
            assert!(!first.is_reusable(4096));
            drop(alias);
            assert!(first.is_reusable(4096));
            Encoder::recycle_sample(&mut pool, first);

            let reused = Encoder::acquire_sample(&mut pool, 2048).unwrap();
            assert_eq!(reused.sample.as_raw(), raw);
            let alias = reused.sample.clone();
            Encoder::recycle_sample(&mut pool, reused);

            let second = Encoder::acquire_sample(&mut pool, 4096).unwrap();
            assert_ne!(second.sample.as_raw(), raw);
            drop(alias);
            Encoder::recycle_sample(&mut pool, second);

            let larger = Encoder::acquire_sample(&mut pool, 8192).unwrap();
            assert!(larger.capacity >= 8192);
        }
    }

    #[test]
    fn recycled_samples_clear_attributes_and_waiter_sleeps_promptly() {
        let _runtime = Runtime::open().unwrap();
        let mut pool = Vec::new();
        // SAFETY: synthetic MF memory sample owned only by this test.
        unsafe {
            let first = Encoder::acquire_sample(&mut pool, 4096).unwrap();
            first
                .sample
                .SetUINT32(&MFSampleExtension_CleanPoint, 1)
                .unwrap();
            Encoder::recycle_sample(&mut pool, first);

            let reused = Encoder::acquire_sample(&mut pool, 4096).unwrap();
            assert!(
                reused
                    .sample
                    .GetUINT32(&MFSampleExtension_CleanPoint)
                    .is_err()
            );
        }
        let waiter = HighResWaiter::new();
        let started = Instant::now();
        waiter.sleep(Duration::from_millis(1));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn keyframes_without_sps_pps_receive_sequence_header_and_others_stay_intact() {
        let header = [0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xce];
        let idr_only = vec![0, 0, 0, 1, 0x65, 0x88, 0x84];
        let out = prepend_sequence_header_if_needed(
            VideoCodec::H264,
            idr_only.clone(),
            true,
            &header,
            1024,
        );
        assert!(h264::has_parameter_sets(&out));
        assert!(out.starts_with(&header));
        assert!(out.ends_with(&idr_only));

        // Frame already carrying SPS/PPS is untouched.
        let untouched = prepend_sequence_header_if_needed(
            VideoCodec::H264,
            out.clone(),
            true,
            &header,
            1024,
        );
        assert_eq!(untouched, out);

        // Delta frame or oversized payload stays untouched.
        let delta = vec![0, 0, 0, 1, 0x41, 0x9a];
        assert_eq!(
            prepend_sequence_header_if_needed(VideoCodec::H264, delta.clone(), false, &header, 1024),
            delta
        );
        assert_eq!(
            prepend_sequence_header_if_needed(
                VideoCodec::H264,
                idr_only.clone(),
                true,
                &header,
                16
            ),
            idr_only
        );
    }

    #[test]
    fn hardware_encoder_flushes_and_shuts_down_cleanly_on_drop() {
        let config = Config {
            codec: VideoCodec::H264,
            width: 320,
            height: 180,
            fps: 30,
            bitrate: 500_000,
            max_bytes: h264::MAX_ACCESS_UNIT,
            profile: Profile::Main,
            content: super::super::Content::Screen,
        };
        let Ok(mut encoder) = Encoder::new_with_gop(config, Some(30)) else {
            return;
        };
        let nv12 = vec![128u8; 320 * 180 * 3 / 2];
        let mut produced = false;
        for frame in 0..8u64 {
            if encoder
                .encode(&nv12, frame == 0, Duration::from_millis(frame * 33))
                .expect("hardware encode")
                .is_some()
            {
                produced = true;
                break;
            }
        }
        if !produced {
            let _ = encoder.take_pending_output().expect("pending output");
        }
        drop(encoder);
    }

    #[test]
    fn parse_vendor_id_handles_mf_and_hex_formats() {
        assert_eq!(parse_vendor_id("VEN_10DE"), Some(PCI_VENDOR_NVIDIA));
        assert_eq!(parse_vendor_id("ven_1002&DEV_164E"), Some(PCI_VENDOR_AMD));
        assert_eq!(parse_vendor_id("PCI\\VEN_8086&DEV_46A6"), Some(PCI_VENDOR_INTEL));
        assert_eq!(parse_vendor_id("0x10de"), Some(PCI_VENDOR_NVIDIA));
        assert_eq!(parse_vendor_id("1002"), Some(PCI_VENDOR_AMD));
        assert_eq!(parse_vendor_id(""), None);
        assert_eq!(parse_vendor_id("unknown"), None);
    }

    #[test]
    fn adapter_vendor_and_luid_ranking_orders_matching_encoder_first() {
        let candidates = [
            (false, Some("VEN_1002"), Some("AMDh264Encoder")),
            (false, None, Some("Intel Quick Sync Video H.264 Encoder MFT")),
            (false, Some("VEN_10DE"), Some("NVIDIA H.264 Encoder MFT")),
            (true, None, Some("NVIDIA H.264 Encoder MFT")),
            (true, None, Some("Generic Hardware H.264 MFT")),
        ];
        // Prefer NVIDIA: LUID+name match (3), then LUID-only (4), then vendor attr (2), then fallbacks in original order (0, 1).
        assert_eq!(
            rank_indices(&candidates, Some(PCI_VENDOR_NVIDIA)),
            vec![3, 4, 2, 0, 1]
        );
        // Prefer AMD without LUID match: vendor attr (0) first, keeping fallbacks in original order.
        let no_luid = [
            (false, Some("VEN_10DE"), Some("NVIDIA H.264 Encoder MFT")),
            (false, None, Some("Intel Quick Sync Video H.264 Encoder MFT")),
            (false, Some("VEN_1002"), Some("AMDh264Encoder")),
        ];
        assert_eq!(
            rank_indices(&no_luid, Some(PCI_VENDOR_AMD)),
            vec![2, 0, 1]
        );
        // Friendly-name fallback when vendor attribute is missing.
        let by_name = [
            (false, None, Some("AMDh264Encoder")),
            (false, None, Some("Intel Quick Sync Video H.264 Encoder MFT")),
            (false, None, Some("NVIDIA H.264 Encoder MFT")),
        ];
        assert_eq!(
            rank_indices(&by_name, Some(PCI_VENDOR_INTEL)),
            vec![1, 0, 2]
        );
        // No preference keeps original order for equal LUID flags.
        assert_eq!(rank_indices(&no_luid, None), vec![0, 1, 2]);
    }

    #[test]
    fn hd_bt709_colour_matrix_and_clips_vbv_helpers() {
        assert!(!crate::picture::is_hd_bt709(480));
        assert!(!crate::picture::is_hd_bt709(718));
        assert!(crate::picture::is_hd_bt709(720));
        assert!(crate::picture::is_hd_bt709(1080));
        assert!(crate::picture::is_hd_bt709(1440));

        let hd = video_colour_attributes(true);
        assert_eq!(hd[0].1, MFVideoTransferMatrix_BT709.0 as u32);
        assert_eq!(hd[1].1, MFNominalRange_16_235.0 as u32);
        assert_eq!(hd[2].1, MFVideoPrimaries_BT709.0 as u32);
        assert_eq!(hd[3].1, MFVideoTransFunc_709.0 as u32);

        let sd = video_colour_attributes(false);
        assert_eq!(sd[0].1, MFVideoTransferMatrix_BT601.0 as u32);
        assert_eq!(sd[1].1, MFNominalRange_16_235.0 as u32);

        // 2-second VBV buffer in bytes (`target_bps / 8 * 2 = target_bps / 4`), 2x peak bitrate.
        assert_eq!(clips_vbv_buffer_bytes(11_250_000), 2_812_500);
        assert_eq!(clips_vbv_buffer_bytes(15_000_000), 3_750_000);
        assert_eq!(clips_max_bitrate(11_250_000), 22_500_000);
        assert_eq!(clips_max_bitrate(15_000_000), 30_000_000);
    }

    #[test]
    #[ignore = "opens the machine's hardware H.264 encoder with Clips preset (High, PeakConstrainedVBR, BT.709)"]
    fn clips_preset_high_profile_vbr_bt709_probe() {
        let cfg = Config {
            codec: VideoCodec::H264,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate: 11_250_000,
            max_bytes: h264::MAX_ACCESS_UNIT,
            profile: Profile::High,
            content: super::super::Content::Screen,
        };
        let mut enc = Encoder::new_with_options(
            cfg,
            OpenOptions {
                gop_override: Some(120),
                preferred: AdapterPreference::default(),
                d3d11_manager: None,
                clips_preset: true,
                bt709: Some(true),
            },
        )
        .expect("clips preset hardware encoder");
        let rb = enc.codec_api_readback();
        let mut nv12 = vec![16u8; 1920 * 1080 * 3 / 2];
        nv12[1920 * 1080..].fill(128);
        let mut units = Vec::new();
        for i in 0..12u64 {
            // Paint a moving studio-range BT.709 red bar so the encoder exercises non-trivial motion.
            let row = (i as usize * 32) % 1000;
            nv12[row * 1920..(row + 32) * 1920].fill(63);
            if let Some(out) = enc
                .encode(&nv12, i == 0, Duration::from_micros(i * 16_667))
                .expect("encode clips frame")
            {
                units.push(out);
            }
        }
        for _ in 0..10 {
            if let Some(out) = enc.take_pending_output().expect("drain clips") {
                units.push(out);
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let kf = units
            .iter()
            .find(|u| u.keyframe)
            .expect("clips preset keyframe");
        let sps = h264::nals(&kf.data)
            .find(|nal| nal[0] & 31 == 7)
            .expect("SPS in keyframe");
        let profile_idc = sps[1];
        let signal = h264::video_signal(sps);
        println!(
            "CLIPS_PRESET_PROBE profile_idc={profile_idc} signal={signal:?} readback={rb:?} units={} kf_bytes={}",
            units.len(),
            kf.data.len()
        );
        // Optional `ffprobe` verification when installed on PATH (temp Annex-B stream removed immediately).
        let probe_path = std::env::temp_dir().join(format!(
            "dc-media-clips-probe-{}.h264",
            std::process::id()
        ));
        let mut raw = Vec::new();
        for u in &units {
            raw.extend_from_slice(&u.data);
        }
        if std::fs::write(&probe_path, &raw).is_ok() {
            if let Ok(output) = std::process::Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=codec_name,profile,width,height,color_range,color_space,color_transfer,color_primaries",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&probe_path)
                .output()
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout).replace(['\r', '\n'], " ");
                println!("CLIPS_PRESET_FFPROBE {}", text.trim());
            }
            let _ = std::fs::remove_file(&probe_path);
        }
        assert!(
            profile_idc == 100 || profile_idc == 77,
            "expected High (100) or Main (77) fallback, got {profile_idc}"
        );
        if let Some(sig) = signal {
            assert_eq!(sig.matrix, Some(1), "expected BT.709 matrix (1), got {sig:?}");
            assert_eq!(sig.primaries, Some(1), "expected BT.709 primaries (1), got {sig:?}");
            assert_eq!(sig.transfer, Some(1), "expected BT.709 transfer (1), got {sig:?}");
            assert!(!sig.full_range, "expected limited/studio range, got {sig:?}");
        }
    }
}
