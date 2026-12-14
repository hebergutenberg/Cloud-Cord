//! Windows Media Foundation multi-codec VOD decoder (AV1, VP9, VP8, HEVC).
//!
//! Discovers registered Media Foundation decoder transforms via `MFTEnumEx` (e.g. `AV1VideoExtension`,
//! `VP9VideoExtensionDecoder`, `HEVCVideoExtension`) and enables D3D11 DXVA hardware acceleration through an
//! `IMFDXGIDeviceManager` whenever the transform advertises `MF_SA_D3D11_AWARE`. Decoded D3D11 textures are read
//! back via a reusable staging texture (`CopySubresourceRegion` + `Map`), supporting both 8-bit `NV12` and 10-bit
//! `P010` surfaces; CPU-memory outputs (`IMF2DBuffer` or contiguous `NV12`/`P010`/`I420`) are handled as fallback.
#![allow(unsafe_code)]

use super::d3d11::{D3d11Readback, MAX_OUTPUT_BYTES};
use super::{MAX_PICTURE_PIXELS, VideoCodec, VodConfig};
use crate::mfrt::Runtime;
use crate::picture::pack_plane;
use crate::{Backend, Error, Layout, Picture, Result};
use std::sync::OnceLock;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::{GUID, Interface},
};

const TICKS_PER_PICTURE: i64 = 333_333;

fn codec_subtype(codec: VideoCodec) -> Option<GUID> {
    match codec {
        VideoCodec::H264 => Some(MFVideoFormat_H264),
        VideoCodec::Hevc => Some(MFVideoFormat_HEVC),
        VideoCodec::Vp8 => Some(MFVideoFormat_VP80),
        VideoCodec::Vp9 => Some(MFVideoFormat_VP90),
        VideoCodec::Av1 => Some(MFVideoFormat_AV1),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelKind {
    Nv12,
    P010,
    I420,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HdrTransfer {
    Pq,
    Hlg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HdrSpec {
    transfer: HdrTransfer,
    bt2020_matrix: bool,
    bt2020_primaries: bool,
    full_range: bool,
}

#[derive(Clone, Copy)]
struct OutputFormat {
    width: u32,
    height: u32,
    stride: u32,
    crop: (u32, u32, u32, u32),
    kind: PixelKind,
    hdr: Option<HdrSpec>,
}

fn read_hdr_spec(media_type: &IMFMediaType) -> Option<HdrSpec> {
    // SAFETY: `media_type` is a valid initialized `IMFMediaType` COM object on this MF thread.
    unsafe {
        let tf = media_type.GetUINT32(&MF_MT_TRANSFER_FUNCTION).ok()?;
        let transfer = if tf == MFVideoTransFunc_2084.0 as u32 {
            HdrTransfer::Pq
        } else if tf == MFVideoTransFunc_HLG.0 as u32 {
            HdrTransfer::Hlg
        } else {
            return None;
        };
        let primaries = media_type.GetUINT32(&MF_MT_VIDEO_PRIMARIES).ok();
        let matrix = media_type.GetUINT32(&MF_MT_YUV_MATRIX).ok();
        let range = media_type.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok();
        // Default PQ/HLG streams without explicit matrix/primaries tags to ITU-R BT.2020 per BT.2100.
        let bt2020_primaries = primaries.is_none_or(|p| {
            p == MFVideoPrimaries_Unknown.0 as u32 || p == MFVideoPrimaries_BT2020.0 as u32
        });
        let bt2020_matrix = matrix.is_none_or(|m| {
            m == MFVideoTransferMatrix_Unknown.0 as u32
                || m == MFVideoTransferMatrix_BT2020_10.0 as u32
                || m == MFVideoTransferMatrix_BT2020_12.0 as u32
        });
        let full_range = range == Some(MFNominalRange_0_255.0 as u32);
        Some(HdrSpec {
            transfer,
            bt2020_matrix,
            bt2020_primaries,
            full_range,
        })
    }
}

struct Activated(IMFActivate);

impl Drop for Activated {
    fn drop(&mut self) {
        // SAFETY: activation object lives on this Media Foundation thread.
        unsafe {
            let _ = self.0.ShutdownObject();
        }
    }
}

// Field order: COM objects release before `d3d11`, `_activate` and `_runtime`.
pub(super) struct MfCodecDecoder {
    transform: IMFTransform,
    d3d11: Option<D3d11Readback>,
    _activate: Activated,
    _runtime: Runtime,
    codec: VideoCodec,
    backend: Backend,
    backend_name: &'static str,
    output: Option<OutputFormat>,
    provides_samples: bool,
    gpu_output: bool,
    last_pts: i64,
}

/// Probes whether Windows has at least one synchronous Media Foundation decoder MFT registered for `codec`.
pub(super) fn probe_decoder(codec: VideoCodec) -> bool {
    let slot = match codec {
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
        let Some(subtype) = codec_subtype(codec) else {
            return false;
        };
        let Ok(_runtime) = Runtime::open() else {
            return false;
        };
        // SAFETY: enumerates registered MFT metadata without activating MFT DLLs.
        let found = unsafe { enum_decoders(subtype) }
            .map(|list| !list.is_empty())
            .unwrap_or(false);
        tracing::debug!(codec = codec.label(), found, "probed MF video decoder");
        found
    })
}

impl MfCodecDecoder {
    pub(super) fn open(config: &VodConfig) -> Result<Self> {
        Self::open_with_hardware(config, true)
    }

    pub(super) fn open_with_hardware(config: &VodConfig, prefer_d3d11: bool) -> Result<Self> {
        Self::open_with_options(config, prefer_d3d11, false, None, true)
    }

    /// Probes CPU-only Media Foundation candidates without touching the shared D3D11 device.
    pub(super) fn open_cpu_only(config: &VodConfig) -> Result<Self> {
        Self::open_with_options(config, false, false, None, false)
    }

    /// Opens a live low-latency decoder (HEVC / AV1) with `MF_LOW_LATENCY = 1` and `CODECAPI_AVLowLatencyMode = true`.
    pub(super) fn open_live(
        config: &VodConfig,
        prefer_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
    ) -> Result<Self> {
        Self::open_inner(config, prefer_d3d11, gpu_output, adapter_luid, true, true)
    }

    pub(super) fn open_with_options(
        config: &VodConfig,
        prefer_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
        allow_d3d11_fallback: bool,
    ) -> Result<Self> {
        Self::open_inner(
            config,
            prefer_d3d11,
            gpu_output,
            adapter_luid,
            allow_d3d11_fallback,
            false,
        )
    }

    fn open_inner(
        config: &VodConfig,
        prefer_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
        allow_d3d11_fallback: bool,
        low_latency: bool,
    ) -> Result<Self> {
        let subtype = codec_subtype(config.codec)
            .ok_or(Error::Unsupported("unsupported Media Foundation codec"))?;
        let runtime = Runtime::open()?;
        // SAFETY: enumeration on this thread; every returned `IMFActivate` is owned by the Vec.
        let candidates = unsafe { enum_decoders(subtype)? };
        if candidates.is_empty() {
            return Err(Error::unavailable(format!(
                "no Windows Media Foundation decoder installed for {}",
                config.codec.label()
            )));
        }
        let mut last_err = Error::unavailable("no Media Foundation decoder accepted the stream");
        if prefer_d3d11 {
            for activate in candidates {
                let friendly = unsafe { friendly_name(&activate) };
                // Try D3D11 hardware decode first; if DXVA rejects this codec/profile (e.g. VP8 on GPUs without
                // hardware VP8 decode), retry the same MFT in CPU mode.
                let attempt = Self::open_candidate(
                    config,
                    subtype,
                    activate.clone(),
                    true,
                    gpu_output,
                    adapter_luid,
                    low_latency,
                )
                .or_else(|_| {
                    Self::open_candidate(config, subtype, activate, false, false, None, low_latency)
                });
                match attempt {
                    Ok(decoder) => {
                        tracing::debug!(
                            codec = config.codec.label(),
                            mft = friendly.as_deref().unwrap_or("unknown"),
                            backend = decoder.backend_name,
                            adapter_luid = ?decoder.d3d11.as_ref().map(D3d11Readback::adapter_luid),
                            gpu_output = decoder.gpu_output,
                            low_latency,
                            "Media Foundation decoder opened"
                        );
                        drop(runtime);
                        return Ok(decoder);
                    }
                    Err(error) => {
                        tracing::debug!(
                            codec = config.codec.label(),
                            mft = friendly.as_deref().unwrap_or("unknown"),
                            "Media Foundation decoder candidate failed: {error}"
                        );
                        last_err = error;
                    }
                }
            }
            return Err(last_err);
        }

        // CPU-preferred path (thumbnails or slot-capped streams): try every candidate without touching the shared
        // D3D11 device first, then optionally fall back to D3D11 only if no candidate accepts CPU mode.
        let passes: &[bool] = if allow_d3d11_fallback {
            &[false, true]
        } else {
            &[false]
        };
        let mut first_pass = Some(candidates);
        for &use_d3d11 in passes {
            let pass_candidates = match first_pass.take() {
                Some(initial) => initial,
                // Re-enumerate fresh `IMFActivate` objects after `ShutdownObject()` ran on pass 1 drops.
                // SAFETY: enumeration on this thread; every returned `IMFActivate` is owned by the Vec.
                None => unsafe { enum_decoders(subtype)? },
            };
            for activate in pass_candidates {
                let friendly = unsafe { friendly_name(&activate) };
                let candidate_gpu = use_d3d11 && gpu_output;
                let candidate_luid = use_d3d11.then_some(adapter_luid).flatten();
                match Self::open_candidate(
                    config,
                    subtype,
                    activate,
                    use_d3d11,
                    candidate_gpu,
                    candidate_luid,
                    low_latency,
                ) {
                    Ok(decoder) => {
                        tracing::debug!(
                            codec = config.codec.label(),
                            mft = friendly.as_deref().unwrap_or("unknown"),
                            backend = decoder.backend_name,
                            adapter_luid = ?decoder.d3d11.as_ref().map(D3d11Readback::adapter_luid),
                            gpu_output = decoder.gpu_output,
                            low_latency,
                            "Media Foundation decoder opened"
                        );
                        drop(runtime);
                        return Ok(decoder);
                    }
                    Err(error) => {
                        tracing::debug!(
                            codec = config.codec.label(),
                            mft = friendly.as_deref().unwrap_or("unknown"),
                            use_d3d11,
                            "Media Foundation decoder candidate failed: {error}"
                        );
                        last_err = error;
                    }
                }
            }
        }
        Err(last_err)
    }

    fn open_candidate(
        config: &VodConfig,
        subtype: GUID,
        activate: IMFActivate,
        use_d3d11: bool,
        gpu_output: bool,
        adapter_luid: Option<u64>,
        low_latency: bool,
    ) -> Result<Self> {
        let runtime = Runtime::open()?;
        // SAFETY: standard COM/MF calls on this thread; objects are dropped in declaration order.
        unsafe {
            let activate = Activated(activate);
            // Declared before `transform` so early `?` returns drop `transform` before the shared D3D11 handle.
            let mut d3d11 = None;
            let transform: IMFTransform = activate
                .0
                .ActivateObject()
                .map_err(|e| Error::unavailable(format!("MF activate: {e}")))?;

            // Skip asynchronous MFTs (Microsoft's AV1/VP9/HEVC extensions are synchronous D3D11-aware MFTs).
            if let Ok(attrs) = transform.GetAttributes() {
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    return Err(Error::unavailable("asynchronous MF decoder MFT skipped"));
                }
                if low_latency {
                    let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
                }
            }
            if low_latency && let Ok(codec_api) = transform.cast::<ICodecAPI>() {
                let _ = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            }

            // Enable hardware D3D11 DXVA decoding whenever requested and the MFT supports `MF_SA_D3D11_AWARE`.
            let mut backend = Backend::Software;
            let mut backend_name = "MF (CPU)";
            if use_d3d11
                && let Ok(attrs) = transform.GetAttributes()
                && attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0
                && let Ok(mut readback) = D3d11Readback::open_for_adapter(adapter_luid)
            {
                match transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, readback.manager_raw())
                {
                    Ok(()) => {
                        d3d11 = Some(readback);
                        backend = Backend::Hardware;
                        backend_name = "MF/D3D11";
                    }
                    Err(error) => readback.check_error(error.code()),
                }
            }

            // Set input media type; retry without `MF_MT_USER_DATA` if the MFT rejects extra data.
            let set_input = |with_extra: bool| -> Result<()> {
                let input = MFCreateMediaType()
                    .map_err(|e| Error::unavailable(format!("MF input media type: {e}")))?;
                input
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(|e| Error::unavailable(format!("MF major type: {e}")))?;
                input
                    .SetGUID(&MF_MT_SUBTYPE, &subtype)
                    .map_err(|e| Error::unavailable(format!("MF subtype: {e}")))?;
                let _ =
                    input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32);
                if let (Some(w), Some(h)) = (config.width, config.height)
                    && w > 0
                    && h > 0
                {
                    let _ = input.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(w) << 32) | u64::from(h));
                }
                if with_extra && !config.extra_data.is_empty() {
                    let _ = input.SetBlob(&MF_MT_USER_DATA, &config.extra_data);
                }
                transform
                    .SetInputType(0, &input, 0)
                    .map_err(|e| Error::unavailable(format!("MF SetInputType: {e}")))
            };
            if set_input(true).is_err() {
                set_input(false)?;
            }

            let gpu_output = d3d11.is_some() && gpu_output;
            let mut decoder = Self {
                transform,
                d3d11,
                _activate: activate,
                _runtime: runtime,
                codec: config.codec,
                backend,
                backend_name,
                output: None,
                provides_samples: false,
                gpu_output,
                last_pts: 0,
            };
            decoder.negotiate_output()?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| Error::unavailable(format!("MF begin streaming: {e}")))?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| Error::unavailable(format!("MF start of stream: {e}")))?;
            Ok(decoder)
        }
    }

    pub(super) fn backend(&self) -> Backend {
        self.backend
    }

    pub(super) fn backend_name(&self) -> &'static str {
        self.backend_name
    }

    pub(super) fn uses_d3d11(&self) -> bool {
        self.d3d11.is_some()
    }

    pub(super) fn output_dimensions(&self) -> Option<(u32, u32)> {
        self.output.map(|o| (o.crop.2, o.crop.3))
    }

    /// Feeds one live access unit and returns the newest decoded picture (if ready).
    ///
    /// For AV1, ensures any trailing unsized OBU (from RTP/DAVE) carries an explicit LEB128 size field before
    /// submitting to Windows Media Foundation.
    pub(super) fn decode_live(
        &mut self,
        access_unit: &[u8],
        is_keyframe: bool,
    ) -> Result<Option<Picture>> {
        let next_pts = self.last_pts.saturating_add(TICKS_PER_PICTURE);
        let payload = if self.codec == VideoCodec::Av1 {
            crate::av1_obu::ensure_sized_obus(access_unit)
        } else {
            std::borrow::Cow::Borrowed(access_unit)
        };
        let frames = self.decode_vod(&payload, next_pts, is_keyframe)?;
        Ok(frames.into_iter().last().map(|(_, pic)| pic))
    }

    pub(super) fn decode_vod(
        &mut self,
        packet: &[u8],
        pts_100ns: i64,
        is_keyframe: bool,
    ) -> Result<Vec<(i64, Picture)>> {
        let sample = Self::make_sample(packet, pts_100ns, TICKS_PER_PICTURE, is_keyframe)?;
        self.last_pts = pts_100ns;
        let mut out = Vec::new();
        // SAFETY: `sample` is valid for the duration of `ProcessInput`.
        unsafe {
            match self.transform.ProcessInput(0, &sample, 0) {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    out.extend(self.drain_all()?);
                    if let Err(e) = self.transform.ProcessInput(0, &sample, 0) {
                        if let Some(d3d11) = self.d3d11.as_mut() {
                            d3d11.check_error(e.code());
                        }
                        return Err(Error::failed(format!(
                            "MF {} ProcessInput: {e}",
                            self.codec.label()
                        )));
                    }
                }
                Err(error) => {
                    if let Some(d3d11) = self.d3d11.as_mut() {
                        d3d11.check_error(error.code());
                    }
                    return Err(Error::failed(format!(
                        "MF {} ProcessInput: {error}",
                        self.codec.label()
                    )));
                }
            }
        }
        out.extend(self.drain_all()?);
        Ok(out)
    }

    pub(super) fn drain_eos(&mut self) -> Result<Vec<(i64, Picture)>> {
        // SAFETY: standard MF EOS drain sequence on this thread.
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        self.drain_all()
    }

    pub(super) fn flush(&mut self) -> Result<()> {
        // SAFETY: standard MF flush sequence on this thread.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                .map_err(|e| Error::failed(format!("MF flush: {e}")))?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| Error::failed(format!("MF start of stream: {e}")))?;
        }
        Ok(())
    }

    fn make_sample(
        packet: &[u8],
        pts_100ns: i64,
        duration_100ns: i64,
        is_keyframe: bool,
    ) -> Result<IMFSample> {
        // SAFETY: validated buffer copy balanced by Unlock.
        unsafe {
            let length = u32::try_from(packet.len())
                .map_err(|e| Error::failed(format!("MF sample size: {e}")))?;
            let buffer = MFCreateMemoryBuffer(length)
                .map_err(|e| Error::failed(format!("MF memory buffer: {e}")))?;
            let mut data = std::ptr::null_mut();
            let mut capacity = 0;
            buffer
                .Lock(&mut data, Some(&mut capacity), None)
                .map_err(|e| Error::failed(format!("MF lock input: {e}")))?;
            if data.is_null() || (capacity as usize) < packet.len() {
                let _ = buffer.Unlock();
                return Err(Error::failed("MF input buffer too small"));
            }
            std::ptr::copy_nonoverlapping(packet.as_ptr(), data, packet.len());
            buffer
                .Unlock()
                .map_err(|e| Error::failed(format!("MF unlock input: {e}")))?;
            buffer
                .SetCurrentLength(length)
                .map_err(|e| Error::failed(format!("MF SetCurrentLength: {e}")))?;
            let sample =
                MFCreateSample().map_err(|e| Error::failed(format!("MFCreateSample: {e}")))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| Error::failed(format!("MF AddBuffer: {e}")))?;
            sample
                .SetSampleTime(pts_100ns)
                .map_err(|e| Error::failed(format!("MF SetSampleTime: {e}")))?;
            sample
                .SetSampleDuration(duration_100ns)
                .map_err(|e| Error::failed(format!("MF SetSampleDuration: {e}")))?;
            if is_keyframe {
                let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
            }
            Ok(sample)
        }
    }

    fn negotiate_output(&mut self) -> Result<()> {
        // SAFETY: enumerating output media types on a live transform.
        unsafe {
            let mut nv12: Option<IMFMediaType> = None;
            let mut p010: Option<(IMFMediaType, bool)> = None;
            let mut i420: Option<IMFMediaType> = None;
            let mut index = 0u32;
            while let Ok(candidate) = self.transform.GetOutputAvailableType(0, index) {
                index += 1;
                let Ok(sub) = candidate.GetGUID(&MF_MT_SUBTYPE) else {
                    continue;
                };
                if sub == MFVideoFormat_NV12 && nv12.is_none() {
                    nv12 = Some(candidate);
                } else if sub == MFVideoFormat_P010 && p010.is_none() {
                    let is_hdr = read_hdr_spec(&candidate).is_some();
                    p010 = Some((candidate, is_hdr));
                } else if (sub == MFVideoFormat_I420 || sub == MFVideoFormat_IYUV) && i420.is_none()
                {
                    i420 = Some(candidate);
                }
            }
            // Prefer 10-bit P010 when Media Foundation advertises PQ/HLG HDR transfer so we preserve full shadow
            // precision for BT.2100 -> BT.709 tone-mapping; keep zero-copy NV12 first for all SDR video.
            let chosen = match (p010, nv12, i420) {
                (Some((cand, true)), _, _) => Some((cand, PixelKind::P010)),
                (_, Some(cand), _) => Some((cand, PixelKind::Nv12)),
                (Some((cand, false)), None, _) => Some((cand, PixelKind::P010)),
                (None, None, Some(cand)) => Some((cand, PixelKind::I420)),
                (None, None, None) => None,
            };
            let (selected, kind) = chosen.ok_or_else(|| {
                Error::unavailable(format!(
                    "MF {} decoder has no NV12/P010/I420 output",
                    self.codec.label()
                ))
            })?;
            self.transform
                .SetOutputType(0, &selected, 0)
                .map_err(|e| Error::unavailable(format!("MF SetOutputType: {e}")))?;
            let info = self
                .transform
                .GetOutputStreamInfo(0)
                .map_err(|e| Error::unavailable(format!("MF GetOutputStreamInfo: {e}")))?;
            self.provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
                != 0;
            let current = self
                .transform
                .GetOutputCurrentType(0)
                .map_err(|e| Error::unavailable(format!("MF GetOutputCurrentType: {e}")))?;
            let size = current.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let (width, height) = ((size >> 32) as u32, size as u32);
            if width == 0 || height == 0 {
                self.output = None;
                return Ok(());
            }
            let min_row_bytes = if kind == PixelKind::P010 {
                width.saturating_mul(2)
            } else {
                width
            };
            let stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .ok()
                .map(|raw| (raw as i32).unsigned_abs())
                .filter(|&s| s >= min_row_bytes)
                .unwrap_or(min_row_bytes);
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
            if crop.2 as usize * crop.3 as usize > MAX_PICTURE_PIXELS {
                return Err(Error::failed("MF output picture exceeds pixel limit"));
            }
            let hdr = read_hdr_spec(&current);
            if let Some(spec) = hdr {
                tracing::debug!(
                    codec = self.codec.label(),
                    ?spec,
                    width = crop.2,
                    height = crop.3,
                    "MF HDR video output detected; tone-mapping P010 to BT.709 NV12"
                );
            }
            self.output = Some(OutputFormat {
                width,
                height,
                stride,
                crop,
                kind,
                hdr,
            });
            Ok(())
        }
    }

    fn drain_all(&mut self) -> Result<Vec<(i64, Picture)>> {
        let mut out = Vec::new();
        loop {
            // SAFETY: initialized `MFT_OUTPUT_DATA_BUFFER` with proper COM ownership handoff.
            let sample = unsafe {
                let own = if self.provides_samples {
                    None
                } else {
                    let info = self
                        .transform
                        .GetOutputStreamInfo(0)
                        .map_err(|e| Error::failed(format!("MF GetOutputStreamInfo: {e}")))?;
                    if info.cbSize == 0 || info.cbSize as usize > MAX_OUTPUT_BYTES {
                        return Err(Error::failed("MF unusable output buffer size"));
                    }
                    let buffer = MFCreateMemoryBuffer(info.cbSize)
                        .map_err(|e| Error::failed(format!("MF output buffer: {e}")))?;
                    let sample = MFCreateSample()
                        .map_err(|e| Error::failed(format!("MF output sample: {e}")))?;
                    sample
                        .AddBuffer(&buffer)
                        .map_err(|e| Error::failed(format!("MF AddBuffer: {e}")))?;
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
                        return Ok(out);
                    }
                    Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        self.negotiate_output()?;
                        continue;
                    }
                    Err(error) => {
                        if let Some(d3d11) = self.d3d11.as_mut() {
                            d3d11.check_error(error.code());
                        }
                        return Err(Error::failed(format!(
                            "MF {} ProcessOutput: {error}",
                            self.codec.label()
                        )));
                    }
                }
            };
            let Some(sample) = sample else {
                return Ok(out);
            };
            let format = self
                .output
                .ok_or_else(|| Error::failed("MF output picture before format"))?;
            // SAFETY: valid owned `IMFSample`.
            let pts_100ns = unsafe { sample.GetSampleTime() }.unwrap_or(self.last_pts);
            let picture = self.read_sample(&sample, format)?;
            out.push((pts_100ns, picture));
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
                    kind: format.kind,
                    hdr: format.hdr,
                };
                decode_surface(bytes, surface_fmt)
            };
            // Only 8-bit NV12 exports zero-copy shared textures; P010 (10-bit) and I420 go through
            // `read_sample_texture` -> `decode_surface` (e.g. `crop_p010_to_nv12` -> CPU `Layout::Nv12`).
            let maybe = if self.gpu_output && format.kind == PixelKind::Nv12 {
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
        // SAFETY: reads a CPU MF buffer (`IMF2DBuffer` or contiguous `IMFMediaBuffer`), balancing every lock.
        unsafe {
            if let Ok(buf) = sample.GetBufferByIndex(0)
                && let Ok(buf2d) = buf.cast::<IMF2DBuffer>()
            {
                let mut ptr = std::ptr::null_mut();
                let mut pitch = 0i32;
                if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok() {
                    let result = if ptr.is_null() || pitch <= 0 {
                        Err(Error::failed("MF 2D buffer lock returned invalid pitch"))
                    } else {
                        let stride = pitch as u32;
                        let height = format.height as usize;
                        let total_rows = height.saturating_add(height.div_ceil(2));
                        let total_bytes = (stride as usize).saturating_mul(total_rows);
                        if total_bytes > MAX_OUTPUT_BYTES {
                            Err(Error::failed("MF 2D buffer too large"))
                        } else {
                            let slice = std::slice::from_raw_parts(ptr, total_bytes);
                            decode_surface(slice, OutputFormat { stride, ..format })
                        }
                    };
                    let _ = buf2d.Unlock2D();
                    if result.is_ok() {
                        return result;
                    }
                }
            }
            if sample
                .GetTotalLength()
                .map_err(|e| Error::failed(format!("MF sample length: {e}")))?
                as usize
                > MAX_OUTPUT_BYTES
            {
                return Err(Error::failed("MF output buffer too large"));
            }
            let buffer = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| Error::failed(format!("MF contiguous buffer: {e}")))?;
            let mut data = std::ptr::null_mut();
            let mut capacity = 0;
            let mut length = 0;
            buffer
                .Lock(&mut data, Some(&mut capacity), Some(&mut length))
                .map_err(|e| Error::failed(format!("MF lock output: {e}")))?;
            let result = if data.is_null()
                || length == 0
                || length > capacity
                || length as usize > MAX_OUTPUT_BYTES
            {
                Err(Error::failed("MF output buffer is invalid"))
            } else {
                decode_surface(std::slice::from_raw_parts(data, length as usize), format)
            };
            buffer
                .Unlock()
                .map_err(|e| Error::failed(format!("MF unlock output: {e}")))?;
            result
        }
    }
}

impl Drop for MfCodecDecoder {
    fn drop(&mut self) {
        // SAFETY: stop streaming, detach any DXVA device manager so internal D3D11 surfaces release immediately,
        // and shut down the transform before releasing COM references.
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

unsafe fn enum_decoders(subtype: GUID) -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let flags = MFT_ENUM_FLAG_SYNCMFT
        | MFT_ENUM_FLAG_HARDWARE
        | MFT_ENUM_FLAG_LOCALMFT
        | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: `MFTEnumEx` writes a `CoTaskMem`-allocated array of `count` `IMFActivate` pointers.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            flags,
            Some(&input),
            None,
            &mut ptr,
            &mut count,
        )
        .map_err(|e| Error::unavailable(format!("MFTEnumEx: {e}")))?;
        let mut out = Vec::with_capacity(count as usize);
        if !ptr.is_null() {
            let slice = std::slice::from_raw_parts_mut(ptr, count as usize);
            for slot in slice {
                if let Some(activate) = slot.take() {
                    out.push(activate);
                }
            }
            CoTaskMemFree(Some(ptr.cast()));
        }
        Ok(out)
    }
}

unsafe fn friendly_name(activate: &IMFActivate) -> Option<String> {
    // SAFETY: reads `MFT_FRIENDLY_NAME_Attribute` wide string into a right-sized buffer.
    unsafe {
        let len = activate
            .GetStringLength(&MFT_FRIENDLY_NAME_Attribute)
            .ok()? as usize;
        let mut buf = vec![0u16; len + 1];
        let mut written = 0;
        activate
            .GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, Some(&mut written))
            .ok()?;
        Some(String::from_utf16_lossy(&buf[..written as usize]))
    }
}

fn decode_surface(bytes: &[u8], format: OutputFormat) -> Result<Picture> {
    match format.kind {
        PixelKind::Nv12 => crop_nv12(bytes, format),
        PixelKind::P010 => crop_p010_to_nv12(bytes, format),
        PixelKind::I420 => crop_i420(bytes, format),
    }
}

fn crop_nv12(bytes: &[u8], format: OutputFormat) -> Result<Picture> {
    let invalid = || Error::failed("MF NV12 output does not match its format");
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
    let (x0, y0) = (x0 & !1, y0 & !1);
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

/// Converts a 10-bit `P010` surface (little-endian `u16` samples left-aligned in the top 10 bits) into 8-bit `NV12`.
/// When `format.hdr` indicates PQ (HDR10 / ST 2084) or HLG (BT.2100), applies EOTF, BT.2020 -> BT.709 gamut
/// conversion, and soft highlight roll-off (matching `screen::capture::HdrTonemapper`) so HDR videos do not wash out.
fn crop_p010_to_nv12(bytes: &[u8], format: OutputFormat) -> Result<Picture> {
    let invalid = || Error::failed("MF P010 output does not match its format");
    let (stride, height) = (format.stride as usize, format.height as usize);
    let (x0, y0, width, out_height) = (
        (format.crop.0 as usize) & !1,
        (format.crop.1 as usize) & !1,
        format.crop.2 as usize,
        format.crop.3 as usize,
    );
    let luma_len = stride.checked_mul(height).ok_or_else(invalid)?;
    let chroma_len = stride.checked_mul(height.div_ceil(2)).ok_or_else(invalid)?;
    if width == 0
        || out_height == 0
        || (x0 + width) * 2 > stride
        || y0 + out_height > height
        || bytes.len() < luma_len.saturating_add(chroma_len)
    {
        return Err(invalid());
    }
    let (luma, chroma) = bytes.split_at(luma_len);
    let len = Layout::Nv12
        .len(format.crop.2, format.crop.3)
        .ok_or_else(invalid)?;
    if let Some(hdr) = format.hdr {
        let data = tonemap_p010_to_nv12(luma, chroma, stride, x0, y0, width, out_height, len, hdr);
        return Picture::nv12(format.crop.2, format.crop.3, data).ok_or_else(invalid);
    }
    let mut data = Vec::with_capacity(len);
    for row in 0..out_height {
        let line = &luma[(y0 + row) * stride + x0 * 2..][..width * 2];
        for pair in line.as_chunks::<2>().0 {
            let v = u16::from_le_bytes(*pair);
            data.push(((v.saturating_add(128)) >> 8).min(255) as u8);
        }
    }
    let chroma_row_bytes = width.div_ceil(2) * 4;
    let chroma_rows = out_height.div_ceil(2);
    for row in 0..chroma_rows {
        let line = &chroma[(y0 / 2 + row) * stride + x0 * 2..][..chroma_row_bytes];
        for pair in line.as_chunks::<2>().0 {
            let v = u16::from_le_bytes(*pair);
            data.push(((v.saturating_add(128)) >> 8).min(255) as u8);
        }
    }
    Picture::nv12(format.crop.2, format.crop.3, data).ok_or_else(invalid)
}

const LUT_SIZE: usize = 4096;
/// ITU-R BT.2408 diffuse SDR white reference in nits.
const SDR_WHITE_NITS: f32 = 203.0;

fn pq_eotf_lut() -> &'static [f32; LUT_SIZE] {
    static LUT: std::sync::OnceLock<Box<[f32; LUT_SIZE]>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        const M1: f64 = 2610.0 / 16384.0;
        const M2: f64 = 2523.0 / 32.0;
        const C1: f64 = 3424.0 / 4096.0;
        const C2: f64 = 2413.0 / 128.0;
        const C3: f64 = 2392.0 / 128.0;
        let scale = 10_000.0 / f64::from(SDR_WHITE_NITS);
        let mut table = Box::new([0.0f32; LUT_SIZE]);
        for (i, slot) in table.iter_mut().enumerate() {
            let e = i as f64 / (LUT_SIZE - 1) as f64;
            let ep = e.powf(1.0 / M2);
            let num = (ep - C1).max(0.0);
            let den = (C2 - C3 * ep).max(1e-12);
            *slot = ((num / den).powf(1.0 / M1) * scale) as f32;
        }
        table
    })
}

fn hlg_inv_oetf_lut() -> &'static [f32; LUT_SIZE] {
    static LUT: std::sync::OnceLock<Box<[f32; LUT_SIZE]>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        const A: f64 = 0.17883277;
        const B: f64 = 0.28466892;
        const C: f64 = 0.55991073;
        let mut table = Box::new([0.0f32; LUT_SIZE]);
        for (i, slot) in table.iter_mut().enumerate() {
            let e = i as f64 / (LUT_SIZE - 1) as f64;
            let s = if e <= 0.5 {
                (e * e) / 3.0
            } else {
                (((e - C) / A).exp() + B) / 12.0
            };
            *slot = s as f32;
        }
        table
    })
}

fn bt709_oetf_lut() -> &'static [f32; LUT_SIZE] {
    static LUT: std::sync::OnceLock<Box<[f32; LUT_SIZE]>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = Box::new([0.0f32; LUT_SIZE]);
        for (i, slot) in table.iter_mut().enumerate() {
            let v = i as f64 / (LUT_SIZE - 1) as f64;
            let g = if v <= 0.018053968510807 {
                v * 4.5
            } else {
                1.09929682680944 * v.powf(0.45) - 0.09929682680944
            };
            *slot = g.clamp(0.0, 1.0) as f32;
        }
        table
    })
}

#[inline]
fn lookup(lut: &[f32; LUT_SIZE], x: f32) -> f32 {
    let idx = (x.clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32 + 0.5) as usize;
    lut[idx.min(LUT_SIZE - 1)]
}

#[inline]
fn tonemap_hdr_pixel(
    y10: u16,
    cb: f32,
    cr: f32,
    hdr: HdrSpec,
    eotf: &[f32; LUT_SIZE],
    oetf: &[f32; LUT_SIZE],
) -> (f32, f32, f32) {
    let y = if hdr.full_range {
        f32::from(y10) / 1023.0
    } else {
        ((f32::from(y10) - 64.0) / 876.0).clamp(0.0, 1.0)
    };
    let (rp, gp, bp) = if hdr.bt2020_matrix {
        (
            y + 1.4746 * cr,
            y - 0.164_553_13 * cb - 0.571_353_13 * cr,
            y + 1.8814 * cb,
        )
    } else {
        (
            y + 1.5748 * cr,
            y - 0.187_324_27 * cb - 0.468_124_27 * cr,
            y + 1.8556 * cb,
        )
    };
    let (mut r, mut g, mut b) = (lookup(eotf, rp), lookup(eotf, gp), lookup(eotf, bp));
    if hdr.transfer == HdrTransfer::Hlg {
        // Nominal 1000-nit BT.2100 HLG OOTF (gamma = 1.2) scaled to 203-nit BT.2408 diffuse white.
        let ys = (0.2627 * r + 0.6780 * g + 0.0593 * b).max(0.0);
        let gain = if ys > 0.0 {
            ys.powf(0.2) * (1000.0 / SDR_WHITE_NITS)
        } else {
            0.0
        };
        r *= gain;
        g *= gain;
        b *= gain;
    }
    if hdr.bt2020_primaries {
        // ITU-R BT.2087 D65 linear BT.2020 -> BT.709 matrix.
        let r709 = (1.660_491 * r - 0.587_641_1 * g - 0.072_849_9 * b).max(0.0);
        let g709 = (-0.124_550_5 * r + 1.132_899_9 * g - 0.008_349_4 * b).max(0.0);
        let b709 = (-0.018_150_8 * r - 0.100_578_9 * g + 1.118_729_7 * b).max(0.0);
        r = r709;
        g = g709;
        b = b709;
    }
    // Soft highlight roll-off matching `screen::capture::HdrTonemapper` (`KNEE = 0.85`).
    const KNEE: f32 = 0.85;
    let peak = r.max(g).max(b);
    if peak > KNEE {
        let excess = peak - KNEE;
        let head = 1.0 - KNEE;
        let scale = (KNEE + head * (excess / (head + excess))) / peak;
        r *= scale;
        g *= scale;
        b *= scale;
    }
    (lookup(oetf, r), lookup(oetf, g), lookup(oetf, b))
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal P010 plane slice geometry stays explicit without a single-use wrapper"
)]
fn tonemap_p010_to_nv12(
    luma: &[u8],
    chroma: &[u8],
    stride: usize,
    x0: usize,
    y0: usize,
    width: usize,
    out_height: usize,
    out_len: usize,
    hdr: HdrSpec,
) -> Vec<u8> {
    let eotf = match hdr.transfer {
        HdrTransfer::Pq => pq_eotf_lut(),
        HdrTransfer::Hlg => hlg_inv_oetf_lut(),
    };
    let oetf = bt709_oetf_lut();
    let y_plane_len = width * out_height;
    let uv_stride = width.div_ceil(2) * 2;
    let mut data = vec![0u8; out_len];
    let (y_out, uv_out) = data.split_at_mut(y_plane_len);
    let chroma_rows = out_height.div_ceil(2);
    let chroma_cols = width.div_ceil(2);
    for cr_row in 0..chroma_rows {
        let src_y0 = y0 + cr_row * 2;
        let src_y1 = src_y0 + 1;
        let has_second_row = cr_row * 2 + 1 < out_height;
        let uv_src = &chroma[(y0 / 2 + cr_row) * stride + x0 * 2..];
        let y_src0 = &luma[src_y0 * stride + x0 * 2..];
        let y_src1 = if has_second_row {
            &luma[src_y1 * stride + x0 * 2..]
        } else {
            y_src0
        };
        let dst_y_row0 = cr_row * 2 * width;
        let dst_y_row1 = dst_y_row0 + width;
        let dst_uv_row = cr_row * uv_stride;
        for cr_col in 0..chroma_cols {
            let u10 = u16::from_le_bytes([uv_src[cr_col * 4], uv_src[cr_col * 4 + 1]]) >> 6;
            let v10 = u16::from_le_bytes([uv_src[cr_col * 4 + 2], uv_src[cr_col * 4 + 3]]) >> 6;
            let (cb, cr) = if hdr.full_range {
                (
                    (f32::from(u10) - 512.0) / 1023.0,
                    (f32::from(v10) - 512.0) / 1023.0,
                )
            } else {
                (
                    ((f32::from(u10) - 512.0) / 896.0).clamp(-0.5, 0.5),
                    ((f32::from(v10) - 512.0) / 896.0).clamp(-0.5, 0.5),
                )
            };
            let px0 = cr_col * 2;
            let has_second_col = px0 + 1 < width;
            let mut sum_u = 0.0f32;
            let mut sum_v = 0.0f32;
            let mut count = 0.0f32;
            let mut eval = |src: &[u8], col: usize, dst_idx: usize| {
                let y10 = u16::from_le_bytes([src[col * 2], src[col * 2 + 1]]) >> 6;
                let (r, g, b) = tonemap_hdr_pixel(y10, cb, cr, hdr, eotf, oetf);
                // Pack using BT.601 limited-range coefficients to match `dc_media::Colour::default()`
                // (used by `Picture::to_rgba` and non-H.264 VOD NV12 rendering).
                let l = 16.0 + 219.0 * (0.299 * r + 0.587 * g + 0.114 * b);
                y_out[dst_idx] = l.round().clamp(16.0, 235.0) as u8;
                sum_u += -0.168_735_9 * r - 0.331_264_1 * g + 0.5 * b;
                sum_v += 0.5 * r - 0.418_687_6 * g - 0.081_312_4 * b;
                count += 1.0;
            };
            eval(y_src0, px0, dst_y_row0 + px0);
            if has_second_col {
                eval(y_src0, px0 + 1, dst_y_row0 + px0 + 1);
            }
            if has_second_row {
                eval(y_src1, px0, dst_y_row1 + px0);
                if has_second_col {
                    eval(y_src1, px0 + 1, dst_y_row1 + px0 + 1);
                }
            }
            let u8_val = (128.0 + 224.0 * (sum_u / count)).round().clamp(16.0, 240.0) as u8;
            let v8_val = (128.0 + 224.0 * (sum_v / count)).round().clamp(16.0, 240.0) as u8;
            uv_out[dst_uv_row + cr_col * 2] = u8_val;
            uv_out[dst_uv_row + cr_col * 2 + 1] = v8_val;
        }
    }
    data
}

fn crop_i420(bytes: &[u8], format: OutputFormat) -> Result<Picture> {
    let invalid = || Error::failed("MF I420 output does not match its format");
    let (stride, height) = (format.stride as usize, format.height as usize);
    let (x0, y0, width, out_height) = (
        (format.crop.0 as usize) & !1,
        (format.crop.1 as usize) & !1,
        format.crop.2 as usize,
        format.crop.3 as usize,
    );
    let c_stride = stride.div_ceil(2);
    let c_height = height.div_ceil(2);
    let y_len = stride.checked_mul(height).ok_or_else(invalid)?;
    let c_len = c_stride.checked_mul(c_height).ok_or_else(invalid)?;
    if width == 0
        || out_height == 0
        || x0 + width > format.width as usize
        || y0 + out_height > height
        || bytes.len() < y_len.saturating_add(c_len.saturating_mul(2))
    {
        return Err(invalid());
    }
    let (y_plane, rest) = bytes.split_at(y_len);
    let (u_plane, v_plane) = rest.split_at(c_len);
    let len = Layout::I420
        .len(format.crop.2, format.crop.3)
        .ok_or_else(invalid)?;
    let mut data = Vec::with_capacity(len);
    let cw = width.div_ceil(2);
    let ch = out_height.div_ceil(2);
    pack_plane(
        &mut data,
        &y_plane[y0 * stride + x0..],
        stride,
        width,
        out_height,
    )
    .and_then(|()| {
        pack_plane(
            &mut data,
            &u_plane[(y0 / 2) * c_stride + x0 / 2..],
            c_stride,
            cw,
            ch,
        )
    })
    .and_then(|()| {
        pack_plane(
            &mut data,
            &v_plane[(y0 / 2) * c_stride + x0 / 2..],
            c_stride,
            cw,
            ch,
        )
    })
    .ok_or_else(invalid)?;
    Picture::i420(format.crop.2, format.crop.3, data).ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p010_solid(width: u32, height: u32, y10: u16, u10: u16, v10: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        let y_le = (y10 << 6).to_le_bytes();
        let u_le = (u10 << 6).to_le_bytes();
        let v_le = (v10 << 6).to_le_bytes();
        for _ in 0..(width * height) {
            buf.extend_from_slice(&y_le);
        }
        for _ in 0..(width.div_ceil(2) * height.div_ceil(2)) {
            buf.extend_from_slice(&u_le);
            buf.extend_from_slice(&v_le);
        }
        buf
    }

    #[test]
    fn pq_p010_tonemaps_diffuse_white_and_compresses_highlights_monotonically() {
        let hdr = HdrSpec {
            transfer: HdrTransfer::Pq,
            bt2020_matrix: true,
            bt2020_primaries: true,
            full_range: false,
        };
        let eval_y = |y10: u16| -> u8 {
            let buf = p010_solid(2, 2, y10, 512, 512);
            let fmt = OutputFormat {
                width: 2,
                height: 2,
                stride: 4,
                crop: (0, 0, 2, 2),
                kind: PixelKind::P010,
                hdr: Some(hdr),
            };
            crop_p010_to_nv12(&buf, fmt)
                .unwrap()
                .cpu_bytes()
                .unwrap()[0]
        };
        // PQ 203 nits (SDR diffuse white) is E' ~= 0.5807 -> 10-bit studio Y ~= 573.
        // Naive truncation produced murky grey (~143); tone-mapping maps it bright near white.
        let black = eval_y(64);
        let mid = eval_y(445); // ~50 nits
        let white_203 = eval_y(573); // ~203 nits
        let peak_1000 = eval_y(722); // ~1000 nits
        let peak_4000 = eval_y(855); // ~4000 nits
        assert_eq!(black, 16);
        assert!(mid > 100 && mid < white_203, "mid={mid} white={white_203}");
        assert!(white_203 >= 215, "203-nit white washed out: {white_203}");
        assert!(
            peak_1000 >= white_203 && peak_4000 >= peak_1000 && peak_4000 <= 235,
            "non-monotonic highlights: {white_203} -> {peak_1000} -> {peak_4000}"
        );
    }

    #[test]
    fn hlg_p010_tonemaps_75_percent_reference_white_and_keeps_sdr_shift_unchanged() {
        // HLG 75% signal: 64 + 0.75 * 876 = 721.
        let buf = p010_solid(2, 2, 721, 512, 512);
        let hlg_fmt = OutputFormat {
            width: 2,
            height: 2,
            stride: 4,
            crop: (0, 0, 2, 2),
            kind: PixelKind::P010,
            hdr: Some(HdrSpec {
                transfer: HdrTransfer::Hlg,
                bt2020_matrix: true,
                bt2020_primaries: true,
                full_range: false,
            }),
        };
        let y_hlg = crop_p010_to_nv12(&buf, hlg_fmt)
            .unwrap()
            .cpu_bytes()
            .unwrap()[0];
        assert!(
            (210..=235).contains(&y_hlg),
            "HLG reference white y={y_hlg}"
        );

        let sdr_fmt = OutputFormat {
            hdr: None,
            ..hlg_fmt
        };
        let y_sdr = crop_p010_to_nv12(&buf, sdr_fmt)
            .unwrap()
            .cpu_bytes()
            .unwrap()[0];
        assert_eq!(y_sdr, 180);
    }
}
