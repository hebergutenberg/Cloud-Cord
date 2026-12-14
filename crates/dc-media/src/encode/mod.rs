//! H.264 encoding shared by the camera and the screen share: the platform's hardware encoder first, openh264 when there
//! is none or when it fails mid-stream. Adapted from Serein's `crates/discord-voice/src/video_encode.rs`,
//! `camera.rs` (`CameraEncoder`) and `screen.rs` (`ScreenEncoder`, `encoder`, `encode_yuv`), MIT OR Apache-2.0.
//!
//! One difference from Serein: the camera does not send an IDR per picture. It keeps a two-second group of pictures and
//! a keyframe on request, like the screen, so 600 kb/s buys a usable picture and a viewer's keyframe request (PLI) has
//! something to ask for.

use crate::convert::{Chroma, i420_to_nv12, nv12_to_i420};
use crate::{Error, Result, VideoCodec};
use openh264::{
    OpenH264API,
    encoder::{
        BitRate, ColorPrimaries, Complexity, Encoder as SoftwareEncoder, EncoderConfig, FrameRate,
        FrameType, IntraFramePeriod, MatrixCoefficients, Profile as SoftwareProfile,
        RateControlMode, TransferCharacteristics, UsageType, VuiConfig,
    },
    formats::YUVSlices,
};

#[cfg(target_os = "linux")]
mod gst;
#[cfg(target_os = "linux")]
use gst as hw;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
use mf as hw;

/// Which encoder produced the pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The platform's hardware H.264 encoder (a GPU's fixed-function block): Media Foundation on Windows, VA-API or
    /// NVENC through GStreamer on Linux.
    Hardware,
    /// openh264 on the CPU.
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Profile {
    Baseline,
    Main,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Content {
    Camera,
    Screen,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Config {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    /// The largest access unit the caller's transport accepts.
    pub max_bytes: usize,
    pub profile: Profile,
    pub content: Content,
}

/// Probes whether this machine has a hardware video encoder registered for `codec`.
pub(crate) fn probe_hardware_encode(codec: VideoCodec) -> bool {
    #[cfg(windows)]
    {
        if std::env::var_os("CLOUDCORD_HW_ENCODE").is_some() {
            mf::probe_hardware_encoder(codec)
        } else {
            let _ = codec;
            false
        }
    }
    #[cfg(not(windows))]
    {
        let _ = codec;
        false
    }
}

impl Config {
    fn validate(&self) -> Result<()> {
        if self.width < 2
            || self.height < 2
            || !self.width.is_multiple_of(2)
            || !self.height.is_multiple_of(2)
            || self.fps == 0
            || self.bitrate == 0
        {
            return Err(Error::invalid(
                "encoder size must be even and rates nonzero",
            ));
        }
        Ok(())
    }

    /// Pictures from one keyframe to the next when nothing asks for one. A camera keeps two seconds, our own rule.
    ///
    /// A screen share makes keyframes only when asked for, as the official engine does by default (`keyframeInterval=0`
    /// in module 31595; only the server's `keyframe_interval` turns periodic ones on, and the sender then asks for
    /// them). The encoder APIs have no portable "never", so the interval is [`SCREEN_GOP`] pictures. The two-second
    /// group it replaces cost the stream its bandwidth: on the hardware encoder a periodic keyframe of a still screen
    /// is 24 to 37 average pictures, four times a requested one (`bench::bench_screen_keyframe_sizes_by_rate`,
    /// `bench_screen_requested_keyframe_payback`), and every one of them read as congestion to the delay-based
    /// estimate (dc-voice's `video::lossy::a_screen_share_without_periodic_keyframes_keeps_its_estimate_near_the_link`:
    /// on a 1.2 Mb/s link with 1% loss the target sat on its 500 kb/s floor). It also lowered the picture: the 4-second mean is 2 to 3 dB higher without
    /// it at 1440p 60, as each periodic keyframe comes out about 11 dB below the pictures before it
    /// (`quality::quality_of_a_long_group_of_pictures`). What it still did, the clip buffer's cut points, the stream
    /// asks for while clipping is on.
    fn gop(&self) -> u32 {
        #[cfg(test)]
        if TWO_SECOND_GOP.with(std::cell::Cell::get) {
            return self.fps * 2;
        }
        match self.content {
            Content::Camera => self.fps * 2,
            Content::Screen => SCREEN_GOP,
        }
    }
}

/// The group of pictures of a screen share: 65 535 pictures, 18 minutes at 60 fps.
const SCREEN_GOP: u32 = u16::MAX as u32;

#[cfg(test)]
thread_local! {
    /// Encoders opened on this thread make a keyframe every two seconds, as screen shares did before (the quality
    /// comparison).
    pub(crate) static TWO_SECOND_GOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The hardware encoder has stalled when it took this many pictures in a row and gave nothing back for
/// [`HARDWARE_STALL_TIME`]. A stall is not a failure: a foreground game after Alt-Tab can starve the GPU's encoder for
/// a while, and a fresh session recovers it, where openh264 at the same size would cost the CPU and the picture. Both
/// limits are our own rules, not official values.
const HARDWARE_STALL: u32 = 90;
const HARDWARE_STALL_TIME: std::time::Duration = std::time::Duration::from_secs(3);

/// A stalled encoder is reopened once; another stall this soon after the reopen hands the stream to openh264. Our own
/// rule: opening a session costs about a second, so a starved encoder must not be reopened over and over.
const REOPEN_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

/// After a hardware failure openh264 carries the stream, and the hardware encoder is tried again after this long,
/// doubling after each further failure up to [`HARDWARE_RETRY_MAX`]. Our own rule, not an official value.
const HARDWARE_RETRY: std::time::Duration = std::time::Duration::from_secs(10);
const HARDWARE_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(320);

pub(crate) struct Output {
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// The capture time of the input picture this output encodes, as given to [`Encoder::encode_at`].
    pub at: std::time::Duration,
}

pub(crate) struct Encoder {
    config: Config,
    /// The rate the caller asked for.
    target: u32,
    /// The rate the running encoder was given: the target, or for hardware the target paced to the input rate.
    bitrate: u32,
    /// Capture times of the recent inputs, for the input frame rate.
    inputs: std::collections::VecDeque<std::time::Duration>,
    #[cfg(any(windows, target_os = "linux"))]
    hardware: Option<hw::Encoder>,
    software: Option<SoftwareEncoder>,
    empty_run: u32,
    /// When the running encoder last gave a picture back (or opened).
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    last_output: std::time::Instant,
    /// When a stalled hardware encoder was last reopened.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    reopened_at: Option<std::time::Instant>,
    /// The target the paced hardware rate was last worked out from.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    applied_target: u32,
    /// openh264 carries the stream because the hardware encoder failed; it is tried again at `retry_at`.
    fell_back: bool,
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    retry_at: Option<std::time::Instant>,
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    retry_interval: std::time::Duration,
    /// The time base of [`Encoder::encode`], for callers that do not give a capture time.
    origin: std::time::Instant,
    /// The hardware encoder refused a live rate change once: from then on it is reopened only for large moves.
    live_refused: bool,
    /// An oversized picture was dropped; the next accepted picture forces a keyframe.
    oversized_keyframe: bool,
    /// Optional GOP length override (`Some(0)` = encoder default, `Some(n)` = n frames).
    gop_override: Option<u32>,
    /// Standalone archival Clips encoder preset (never enabled for live Go Live WebRTC streams).
    clips_preset: bool,
    #[cfg(windows)]
    preferred_luid: Option<u64>,
    #[cfg(windows)]
    preferred_vendor: Option<u32>,
    /// Raw `IMFDXGIDeviceManager` pointer while zero-copy D3D11 input is enabled for this session.
    #[cfg(windows)]
    d3d11_manager: Option<usize>,
}

/// A live rate change smaller than this share of the current rate (one twentieth) waits for a larger one. libwebrtc
/// hands every change to the encoder (`VideoStreamEncoder::SetEncoderRates` skips only equal ones); this is our own
/// rule, to keep a hardware encoder from being reconfigured on every small step of the estimator or of the input rate.
/// A lower target is always taken: at a pacing factor of 1 an encoder above the target only builds queue.
const LIVE_RATE_STEP: u32 = 20;

/// Whether a live change of the encoder's rate from `current` to `want` is worth making. `target_dropped`: the caller
/// lowered its target since the rate was last set, which is always followed down.
pub(crate) fn live_rate_change(current: u32, want: u32, target_dropped: bool) -> bool {
    (target_dropped && want < current)
        || u64::from(want.abs_diff(current)) * u64::from(LIVE_RATE_STEP) >= u64::from(current)
}

impl Encoder {
    /// Hardware when the machine offers it, openh264 otherwise.
    pub(crate) fn new(config: Config) -> Result<Self> {
        Self::new_with_gop(config, None)
    }

    /// [`Self::new`] with an explicit GOP interval in frames (`Some(0)` keeps encoder default).
    pub(crate) fn new_with_gop(config: Config, gop_override: Option<u32>) -> Result<Self> {
        #[cfg(windows)]
        {
            Self::new_with_d3d11(config, gop_override, None, None, None)
        }
        #[cfg(not(windows))]
        {
            config.validate()?;
            #[cfg(target_os = "linux")]
            {
                match hw::Encoder::new_with_gop(config, gop_override) {
                    Ok(hardware) => {
                        return Ok(Self {
                            config,
                            target: config.bitrate,
                            bitrate: config.bitrate,
                            inputs: std::collections::VecDeque::new(),
                            hardware: Some(hardware),
                            software: None,
                            empty_run: 0,
                            last_output: std::time::Instant::now(),
                            reopened_at: None,
                            applied_target: config.bitrate,
                            fell_back: false,
                            retry_at: None,
                            retry_interval: HARDWARE_RETRY,
                            origin: std::time::Instant::now(),
                            live_refused: false,
                            oversized_keyframe: false,
                            gop_override,
                            clips_preset: false,
                        });
                    }
                    Err(error) => tracing::debug!("hardware H.264 encoder unavailable: {error}"),
                }
            }
            Self::software_with_gop(config, gop_override)
        }
    }

    /// Opens a Windows hardware encoder preferring `(preferred_luid, preferred_vendor)` and optionally binding
    /// `d3d11_manager` (`IMFDXGIDeviceManager` raw pointer) for zero-copy D3D11 NV12 surface input.
    ///
    /// Falls back cleanly to CPU-memory Media Foundation encoding and then openh264 when D3D11 or hardware encoding is
    /// unavailable; callers must inspect [`Self::uses_d3d11`] before feeding D3D11 textures.
    #[cfg(windows)]
    pub(crate) fn new_with_d3d11(
        config: Config,
        gop_override: Option<u32>,
        preferred_luid: Option<u64>,
        preferred_vendor: Option<u32>,
        d3d11_manager: Option<usize>,
    ) -> Result<Self> {
        Self::new_with_d3d11_preset(
            config,
            gop_override,
            preferred_luid,
            preferred_vendor,
            d3d11_manager,
            false,
        )
    }

    /// Like [`Self::new_with_d3d11`], with an explicit `clips_preset` flag for standalone archival Clips recording
    /// (`false` keeps live Go Live WebRTC low-latency CBR untouched).
    #[cfg(windows)]
    pub(crate) fn new_with_d3d11_preset(
        config: Config,
        gop_override: Option<u32>,
        preferred_luid: Option<u64>,
        preferred_vendor: Option<u32>,
        d3d11_manager: Option<usize>,
        clips_preset: bool,
    ) -> Result<Self> {
        config.validate()?;
        let options = mf::OpenOptions {
            gop_override,
            preferred: mf::AdapterPreference {
                luid: preferred_luid,
                vendor_id: preferred_vendor,
            },
            d3d11_manager,
            clips_preset,
            bt709: None,
        };
        let hw_result = if std::env::var_os("CLOUDCORD_HW_ENCODE").is_some() {
            mf::Encoder::new_with_options(config, options)
        } else {
            Err(Error::invalid("hardware encoder disabled by default"))
        };
        match hw_result {
            Ok(hardware) => {
                let active_manager = hardware.uses_d3d11().then_some(d3d11_manager).flatten();
                return Ok(Self {
                    config,
                    target: config.bitrate,
                    bitrate: config.bitrate,
                    inputs: std::collections::VecDeque::new(),
                    hardware: Some(hardware),
                    software: None,
                    empty_run: 0,
                    last_output: std::time::Instant::now(),
                    reopened_at: None,
                    applied_target: config.bitrate,
                    fell_back: false,
                    retry_at: None,
                    retry_interval: HARDWARE_RETRY,
                    origin: std::time::Instant::now(),
                    live_refused: false,
                    oversized_keyframe: false,
                    gop_override,
                    clips_preset,
                    preferred_luid,
                    preferred_vendor,
                    d3d11_manager: active_manager,
                });
            }
            Err(error) => {
                tracing::debug!(
                    codec = config.codec.label(),
                    "hardware encoder unavailable: {error}"
                );
                if config.codec != VideoCodec::H264 {
                    return Err(error);
                }
            }
        }
        let mut sw = Self::software_with_gop(config, gop_override)?;
        sw.clips_preset = clips_preset;
        sw.preferred_luid = preferred_luid;
        sw.preferred_vendor = preferred_vendor;
        Ok(sw)
    }

    /// openh264 only, whatever the machine offers.
    pub(crate) fn software(config: Config) -> Result<Self> {
        Self::software_with_gop(config, None)
    }

    fn software_with_gop(config: Config, gop_override: Option<u32>) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            target: config.bitrate,
            bitrate: config.bitrate,
            inputs: std::collections::VecDeque::new(),
            #[cfg(any(windows, target_os = "linux"))]
            hardware: None,
            software: Some(software_encoder(config, config.bitrate, gop_override)?),
            empty_run: 0,
            last_output: std::time::Instant::now(),
            reopened_at: None,
            applied_target: config.bitrate,
            fell_back: false,
            retry_at: None,
            retry_interval: HARDWARE_RETRY,
            origin: std::time::Instant::now(),
            live_refused: false,
            oversized_keyframe: false,
            gop_override,
            clips_preset: false,
            #[cfg(windows)]
            preferred_luid: None,
            #[cfg(windows)]
            preferred_vendor: None,
            #[cfg(windows)]
            d3d11_manager: None,
        })
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn open_hw(&self, config: Config) -> Result<hw::Encoder> {
        #[cfg(windows)]
        {
            mf::Encoder::new_with_options(
                config,
                mf::OpenOptions {
                    gop_override: self.gop_override,
                    preferred: mf::AdapterPreference {
                        luid: self.preferred_luid,
                        vendor_id: self.preferred_vendor,
                    },
                    d3d11_manager: self.d3d11_manager,
                    clips_preset: self.clips_preset,
                    bt709: None,
                },
            )
        }
        #[cfg(target_os = "linux")]
        {
            hw::Encoder::new_with_gop(config, self.gop_override)
        }
    }

    /// Whether the active hardware encoder accepts GPU-resident D3D11 NV12 surfaces directly.
    #[cfg(windows)]
    pub(crate) fn uses_d3d11(&self) -> bool {
        self.hardware.as_ref().is_some_and(mf::Encoder::uses_d3d11)
    }

    #[cfg(all(windows, test))]
    pub(crate) fn d3d11_input_pool_stats(&self) -> Option<(usize, usize)> {
        self.hardware.as_ref().map(mf::Encoder::input_pool_stats)
    }

    /// Permanently disables D3D11 surface mode for this encoder session and reopens in CPU hardware mode (or openh264
    /// if unavailable) whenever the current transform is still D3D11-bound.
    #[cfg(windows)]
    pub(crate) fn disable_d3d11(&mut self) -> Result<()> {
        self.d3d11_manager = None;
        if !self.uses_d3d11() {
            return Ok(());
        }
        self.hardware = None;
        self.empty_run = 0;
        let cfg = self.current_config();
        match self.open_hw(cfg) {
            Ok(hardware) => {
                self.hardware = Some(hardware);
                self.software = None;
                self.last_output = std::time::Instant::now();
                self.oversized_keyframe = true;
                Ok(())
            }
            Err(_) => {
                self.fall_back()?;
                self.oversized_keyframe = true;
                Ok(())
            }
        }
    }

    pub(crate) fn backend(&self) -> Backend {
        #[cfg(any(windows, target_os = "linux"))]
        if self.hardware.is_some() {
            return Backend::Hardware;
        }
        Backend::Software
    }

    pub(crate) fn codec(&self) -> VideoCodec {
        self.config.codec
    }

    /// Whether openh264 carries the stream because the hardware encoder failed; false again once hardware reopens.
    pub(crate) fn fell_back(&self) -> bool {
        self.fell_back
    }

    /// The 4:2:0 layout the active encoder takes without a shuffle.
    pub(crate) fn chroma(&self) -> Chroma {
        match self.backend() {
            Backend::Hardware => Chroma::Interleaved,
            Backend::Software => Chroma::Planar,
        }
    }

    /// Moves the target rate. `Ok(true)` when the encoder had to restart, so the next picture is a keyframe.
    pub(crate) fn set_bitrate(&mut self, bitrate: u32) -> Result<bool> {
        self.target = bitrate;
        self.update_rate()
    }

    /// The frame rate pictures have been arriving at over the last [`INPUT_RATE_WINDOW`]; the configured rate until
    /// a second of them has been seen.
    fn input_fps(&self) -> f64 {
        input_fps(&self.inputs, self.config.fps)
    }

    fn record_input(&mut self, at: std::time::Duration) {
        self.inputs.push_back(at);
        while self
            .inputs
            .front()
            .is_some_and(|first| at.saturating_sub(*first) > INPUT_RATE_WINDOW)
        {
            self.inputs.pop_front();
        }
    }

    /// Gives the running encoder the rate it should have now. Both encoders spend their rate per picture at the
    /// configured frame rate whatever the timestamps say (`hardware_rate_follows_sample_time_when_capture_slows`), so
    /// they are given the target scaled to the input rate; openh264 follows it only in large steps, since each change
    /// restarts it. A hardware encoder that refused a live change is kept at the target.
    fn update_rate(&mut self) -> Result<bool> {
        #[cfg(any(windows, target_os = "linux"))]
        let paced = !self.clips_preset && !(self.hardware.is_some() && self.live_refused);
        #[cfg(not(any(windows, target_os = "linux")))]
        let paced = !self.clips_preset;
        let bitrate = if paced {
            paced_rate(self.target, self.config.fps, self.input_fps())
        } else {
            self.target
        };
        if bitrate == self.bitrate {
            return Ok(false);
        }
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(hardware) = self.hardware.as_mut() {
            if self.live_refused {
                // Each reopen costs a session and a keyframe: follow only the large moves, as for openh264.
                if !crate::screen::software_rate_change(self.bitrate, bitrate) {
                    return Ok(false);
                }
            } else {
                if !live_rate_change(self.bitrate, bitrate, self.target < self.applied_target) {
                    return Ok(false);
                }
                if hardware.set_bitrate(bitrate).is_ok() {
                    self.bitrate = bitrate;
                    self.applied_target = self.target;
                    return Ok(false);
                }
                tracing::debug!(
                    bitrate,
                    target = self.target,
                    "hardware H.264 encoder refused live bitrate change; reopening at target"
                );
                self.live_refused = true;
            }
            // Reopen a native encoder that refuses a live change, at the caller's target (a paced rate it refused may
            // be beyond what it opens at; pacing is off from now on); release the scarce session first.
            self.hardware = None;
            let config = self.current_config();
            match self.open_hw(config) {
                Ok(hardware) => {
                    #[cfg(windows)]
                    if !hardware.uses_d3d11() {
                        self.d3d11_manager = None;
                    }
                    self.hardware = Some(hardware);
                }
                Err(_) => {
                    #[cfg(windows)]
                    {
                        self.d3d11_manager = None;
                    }
                    self.fall_back()?;
                }
            }
            return Ok(true);
        }
        // openh264 has no safe live rate setter and a restart costs an IDR: follow only large moves.
        if !crate::screen::software_rate_change(self.bitrate, bitrate) {
            return Ok(false);
        }
        self.software = Some(software_encoder(self.config, bitrate, self.gop_override)?);
        self.bitrate = bitrate;
        Ok(true)
    }

    /// [`Self::encode_at`] stamped with the time since this encoder opened, for callers without a capture time.
    pub(crate) fn encode(
        &mut self,
        yuv: &[u8],
        chroma: Chroma,
        force_keyframe: bool,
    ) -> Result<Option<Output>> {
        let at = self.origin.elapsed();
        self.encode_at(yuv, chroma, force_keyframe, at)
    }

    /// Encodes one picture of `config.width` x `config.height`, `yuv` laid out as `chroma` says, captured `at` (any
    /// rising time base; each output carries the `at` of its own input back). `None` when the encoder held or dropped
    /// it to keep the rate. A stalled hardware encoder is reopened; a failed one hands the stream to openh264, which
    /// answers with a keyframe, and is tried again every [`HARDWARE_RETRY`].
    pub(crate) fn encode_at(
        &mut self,
        yuv: &[u8],
        chroma: Chroma,
        force_keyframe: bool,
        at: std::time::Duration,
    ) -> Result<Option<Output>> {
        let (width, height) = (self.config.width as usize, self.config.height as usize);
        if yuv.len() != width * height * 3 / 2 {
            return Err(Error::invalid(
                "encoder input does not match the configured size",
            ));
        }
        #[cfg(any(windows, target_os = "linux"))]
        self.retry_hardware(std::time::Instant::now());
        self.record_input(at);
        if self.update_rate()? {
            self.oversized_keyframe = true;
        }
        let force_keyframe = force_keyframe || std::mem::take(&mut self.oversized_keyframe);
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(hardware) = self.hardware.as_mut() {
            let nv12 = match chroma {
                Chroma::Interleaved => std::borrow::Cow::Borrowed(yuv),
                Chroma::Planar => std::borrow::Cow::Owned(i420_to_nv12(yuv, width, height)?),
            };
            match hardware.encode(&nv12, force_keyframe, at) {
                Ok(Some(output)) if output.data.len() <= self.config.max_bytes => {
                    self.empty_run = 0;
                    self.last_output = std::time::Instant::now();
                    return Ok(Some(output));
                }
                Ok(Some(_)) => {
                    tracing::warn!(
                        "hardware H.264 picture exceeded max_bytes; dropping and requesting keyframe"
                    );
                    self.oversized_keyframe = true;
                    return Ok(None);
                }
                Ok(None) => {
                    self.empty_run += 1;
                    let now = std::time::Instant::now();
                    match stall_step(
                        self.empty_run,
                        now.saturating_duration_since(self.last_output),
                        self.reopened_at.map(|at| now.saturating_duration_since(at)),
                    ) {
                        None => {
                            // `mf::Encoder::prepare_input` already persisted `force_next_keyframe` if
                            // `ProcessInput` did not accept the frame, or submitted `ForceKeyFrame=1`
                            // into the async GPU pipeline; do not re-force a second back-to-back IDR.
                            return Ok(None);
                        }
                        Some(StallStep::Reopen) => {
                            tracing::warn!("hardware H.264 encoder stalled; reopening it");
                            // Release the scarce session before opening its replacement.
                            self.hardware = None;
                            self.empty_run = 0;
                            self.reopened_at = Some(now);
                            let cfg = self.current_config();
                            match self.open_hw(cfg) {
                                Ok(hardware) => {
                                    #[cfg(windows)]
                                    if !hardware.uses_d3d11() {
                                        self.d3d11_manager = None;
                                    }
                                    self.hardware = Some(hardware);
                                    self.last_output = std::time::Instant::now();
                                    // The new session starts a new reference chain.
                                    self.oversized_keyframe = true;
                                    return Ok(None);
                                }
                                Err(error) => tracing::warn!(
                                    "hardware H.264 encoder did not reopen ({error}); using openh264"
                                ),
                            }
                        }
                        Some(StallStep::FallBack) => tracing::warn!(
                            "hardware H.264 encoder stalled again after a reopen; using openh264"
                        ),
                    }
                }
                Err(error) => {
                    tracing::warn!("hardware H.264 encoder failed ({error}); using openh264")
                }
            }
            self.fall_back()?;
            // The viewer must restart from a keyframe once the software encoder takes over.
            return self.encode_software(yuv, chroma, true, at);
        }
        self.encode_software(yuv, chroma, force_keyframe, at)
    }

    /// Encodes one GPU-resident `DXGI_FORMAT_NV12` surface when [`Self::uses_d3d11`] is `true`.
    ///
    /// On D3D11 failure, stall fallback, or reopen into CPU mode, permanently clears D3D11 mode for this session,
    /// switches this encoder to CPU hardware (or openh264), and returns `Err` so the caller can read back this frame
    /// and continue on [`Self::encode_at`] without losing the stream.
    #[cfg(windows)]
    pub(crate) fn encode_d3d11_at(
        &mut self,
        texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        force_keyframe: bool,
        at: std::time::Duration,
    ) -> Result<Option<Output>> {
        self.record_input(at);
        if self.update_rate()? {
            self.oversized_keyframe = true;
        }
        if !self.uses_d3d11() {
            self.d3d11_manager = None;
            return Err(Error::unavailable(
                "D3D11 hardware H.264 encoder switched to CPU mode",
            ));
        }
        let force_keyframe = force_keyframe || std::mem::take(&mut self.oversized_keyframe);
        let outcome = match self.hardware.as_mut() {
            Some(hardware) => hardware.encode_d3d11_at(texture, force_keyframe, at),
            None => Err(Error::unavailable("no hardware H.264 encoder is running")),
        };
        match outcome {
            Ok(Some(output)) if output.data.len() <= self.config.max_bytes => {
                self.empty_run = 0;
                self.last_output = std::time::Instant::now();
                Ok(Some(output))
            }
            Ok(Some(_)) => {
                tracing::warn!(
                    "hardware H.264 picture exceeded max_bytes; dropping and requesting keyframe"
                );
                self.oversized_keyframe = true;
                Ok(None)
            }
            Ok(None) => {
                self.empty_run += 1;
                let now = std::time::Instant::now();
                match stall_step(
                    self.empty_run,
                    now.saturating_duration_since(self.last_output),
                    self.reopened_at.map(|at| now.saturating_duration_since(at)),
                ) {
                    None => {
                        // `mf::Encoder::prepare_input` already tracks whether `ProcessInput` accepted
                        // the forced keyframe; do not re-force a duplicate IDR while it is in flight.
                        Ok(None)
                    }
                    Some(StallStep::Reopen) => {
                        tracing::warn!("D3D11 hardware H.264 encoder stalled; reopening it");
                        self.hardware = None;
                        self.empty_run = 0;
                        self.reopened_at = Some(now);
                        let cfg = self.current_config();
                        match self.open_hw(cfg) {
                            Ok(hardware) if hardware.uses_d3d11() => {
                                self.hardware = Some(hardware);
                                self.last_output = std::time::Instant::now();
                                self.oversized_keyframe = true;
                                Ok(None)
                            }
                            Ok(hardware) => {
                                self.d3d11_manager = None;
                                self.hardware = Some(hardware);
                                self.last_output = std::time::Instant::now();
                                self.oversized_keyframe = true;
                                Err(Error::unavailable(
                                    "D3D11 hardware H.264 encoder reopened in CPU mode",
                                ))
                            }
                            Err(error) => {
                                tracing::warn!(
                                    "D3D11 hardware H.264 encoder did not reopen ({error}); using openh264"
                                );
                                self.d3d11_manager = None;
                                self.fall_back()?;
                                self.oversized_keyframe = true;
                                Err(error)
                            }
                        }
                    }
                    Some(StallStep::FallBack) => {
                        tracing::warn!(
                            "D3D11 hardware H.264 encoder stalled again after a reopen; using openh264"
                        );
                        self.d3d11_manager = None;
                        self.fall_back()?;
                        self.oversized_keyframe = true;
                        Err(Error::failed("D3D11 hardware H.264 encoder stalled"))
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    "D3D11 hardware H.264 encoder failed ({error}); falling back to CPU path"
                );
                self.disable_d3d11()?;
                Err(error)
            }
        }
    }

    /// Opens the running encoder again (a fresh session starts a new reference chain with a keyframe), or with
    /// `software` hands the stream to openh264. For an encoder that stopped answering keyframe requests.
    pub(crate) fn restart(&mut self, software: bool) -> Result<()> {
        self.oversized_keyframe = true;
        #[cfg(any(windows, target_os = "linux"))]
        if self.hardware.is_some() {
            if software {
                #[cfg(windows)]
                {
                    self.d3d11_manager = None;
                }
                self.fall_back()?;
                self.oversized_keyframe = true;
                return Ok(());
            }
            // Release the scarce session before opening its replacement.
            self.hardware = None;
            self.empty_run = 0;
            self.reopened_at = Some(std::time::Instant::now());
            let cfg = self.current_config();
            match self.open_hw(cfg) {
                Ok(hardware) => {
                    #[cfg(windows)]
                    if !hardware.uses_d3d11() {
                        self.d3d11_manager = None;
                    }
                    self.hardware = Some(hardware);
                    self.last_output = std::time::Instant::now();
                    self.oversized_keyframe = true;
                    return Ok(());
                }
                Err(error) => {
                    tracing::warn!(
                        "hardware H.264 encoder did not reopen ({error}); using openh264"
                    );
                    #[cfg(windows)]
                    {
                        self.d3d11_manager = None;
                    }
                    self.fall_back()?;
                    self.oversized_keyframe = true;
                    return Ok(());
                }
            }
        }
        let _ = software;
        self.bitrate = self.target;
        self.software = Some(software_encoder(
            self.config,
            self.bitrate,
            self.gop_override,
        )?);
        Ok(())
    }

    /// The configuration a reopened encoder starts with: the caller's target, paced again once pictures arrive.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    fn current_config(&mut self) -> Config {
        self.bitrate = self.target;
        self.applied_target = self.target;
        Config {
            bitrate: self.target,
            ..self.config
        }
    }

    /// Hands the stream to openh264 after a hardware failure and schedules the next hardware attempt.
    ///
    /// Non-H.264 codecs (HEVC, AV1) have no software encoder fallback and return `Err` so the caller can switch the
    /// session back to H.264 and signal `SessionUpdate` (Op 14).
    #[cfg(any(windows, target_os = "linux"))]
    fn fall_back(&mut self) -> Result<()> {
        self.hardware = None;
        #[cfg(windows)]
        {
            self.d3d11_manager = None;
        }
        if self.config.codec != VideoCodec::H264 {
            return Err(Error::unavailable(format!(
                "hardware {} encoder failed with no software fallback",
                self.config.codec.label()
            )));
        }
        self.fell_back = true;
        self.empty_run = 0;
        self.oversized_keyframe = false;
        self.retry_at = Some(std::time::Instant::now() + self.retry_interval);
        self.retry_interval = next_retry(self.retry_interval);
        self.bitrate = self.target;
        self.software = Some(software_encoder(
            self.config,
            self.bitrate,
            self.gop_override,
        )?);
        Ok(())
    }

    /// Back to the hardware encoder once its retry is due and it opens; the next picture is then a keyframe.
    #[cfg(any(windows, target_os = "linux"))]
    fn retry_hardware(&mut self, now: std::time::Instant) {
        if !retry_due(self.fell_back, self.retry_at, now) {
            return;
        }
        let cfg = self.current_config();
        match self.open_hw(cfg) {
            Ok(hardware) => {
                #[cfg(windows)]
                if !hardware.uses_d3d11() {
                    self.d3d11_manager = None;
                }
                tracing::debug!("hardware H.264 encoder reopened; leaving openh264");
                self.hardware = Some(hardware);
                self.software = None;
                self.fell_back = false;
                self.retry_at = None;
                self.empty_run = 0;
                self.last_output = std::time::Instant::now();
                self.oversized_keyframe = true;
            }
            Err(error) => {
                tracing::debug!("hardware H.264 encoder still unavailable: {error}");
                self.retry_at = Some(now + self.retry_interval);
                self.retry_interval = next_retry(self.retry_interval);
            }
        }
    }

    /// Drains any encoded pictures still queued in the hardware backend without feeding new input.
    pub(crate) fn take_pending_output(&mut self) -> Result<Option<Output>> {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(hardware) = self.hardware.as_mut() {
            match hardware.take_pending_output() {
                Ok(Some(output)) => {
                    self.empty_run = 0;
                    self.last_output = std::time::Instant::now();
                    return Ok(Some(output));
                }
                Ok(None) => return Ok(None),
                Err(error) => {
                    tracing::warn!("hardware H.264 encoder failed ({error}); using openh264");
                    self.fall_back()?;
                    self.oversized_keyframe = true;
                }
            }
        }
        Ok(None)
    }

    fn encode_software(
        &mut self,
        yuv: &[u8],
        chroma: Chroma,
        force_keyframe: bool,
        at: std::time::Duration,
    ) -> Result<Option<Output>> {
        let (width, height) = (self.config.width as usize, self.config.height as usize);
        let i420 = match chroma {
            Chroma::Planar => std::borrow::Cow::Borrowed(yuv),
            Chroma::Interleaved => std::borrow::Cow::Owned(nv12_to_i420(yuv, width, height)?),
        };
        let (y, rest) = i420.split_at(width * height);
        let (u, v) = rest.split_at(width * height / 4);
        let source = YUVSlices::new((y, u, v), (width, height), (width, width / 2, width / 2));
        let encoder = self
            .software
            .as_mut()
            .ok_or_else(|| Error::unavailable("no H.264 encoder is running"))?;
        if force_keyframe {
            encoder.force_intra_frame();
        }
        let encoded = encoder
            .encode_at(
                &source,
                openh264::Timestamp::from_millis(u64::try_from(at.as_millis()).unwrap_or(u64::MAX)),
            )
            .map_err(|e| Error::failed(format!("H.264 encoding failed: {e}")))?;
        let keyframe = matches!(encoded.frame_type(), FrameType::IDR | FrameType::I);
        if matches!(encoded.frame_type(), FrameType::Skip | FrameType::Invalid) {
            return Ok(None);
        }
        let mut length = 0usize;
        for layer in 0..encoded.num_layers() {
            let layer = encoded
                .layer(layer)
                .ok_or_else(|| Error::failed("encoder returned an invalid layer"))?;
            for nal in 0..layer.nal_count() {
                length += layer
                    .nal_unit(nal)
                    .ok_or_else(|| Error::failed("encoder returned an invalid NAL unit"))?
                    .len();
            }
        }
        if length > self.config.max_bytes {
            tracing::warn!(
                "encoded picture of {length} bytes exceeds the {} byte limit; dropping and forcing keyframe",
                self.config.max_bytes
            );
            self.oversized_keyframe = true;
            return Ok(None);
        }
        let mut data = Vec::with_capacity(length);
        encoded.write_vec(&mut data);
        Ok((!data.is_empty()).then_some(Output { data, keyframe, at }))
    }
}

/// How far back the input frame rate is measured. Our own rule: libwebrtc's `VideoStreamEncoder` hands the encoder
/// a measured input frame rate averaged over a few seconds, but its source is not in this checkout to quote.
const INPUT_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

/// The newest pictures also give a rate of their own, and the higher of the two is used: when motion resumes after a
/// still screen (pictures every 500 ms) the window would still read a slow input for seconds and over-budget every
/// picture. Our own rule.
const FAST_ATTACK_PICTURES: usize = 4;

/// The lowest frame rate a share offers (`FRAME_RATES`): a slower input is not given a bigger share of the rate per
/// picture than a 5 fps share would get.
const SLOWEST_INPUT_FPS: f64 = 5.;

/// Pictures per second over `inputs` (capture times, oldest first); `configured` until they span a second. The rate
/// of the newest [`FAST_ATTACK_PICTURES`] wins when it is higher.
fn input_fps(inputs: &std::collections::VecDeque<std::time::Duration>, configured: u32) -> f64 {
    let rate = |count: usize, first: std::time::Duration, last: std::time::Duration| {
        let span = last.saturating_sub(first).as_secs_f64();
        (span > 0.).then(|| (count - 1) as f64 / span)
    };
    let windowed = match (inputs.front(), inputs.back()) {
        (Some(first), Some(last))
            if last.saturating_sub(*first) >= std::time::Duration::from_secs(1) =>
        {
            rate(inputs.len(), *first, *last)
        }
        _ => None,
    };
    let Some(windowed) = windowed else {
        return f64::from(configured);
    };
    let fast = (inputs.len() >= FAST_ATTACK_PICTURES)
        .then(|| {
            rate(
                FAST_ATTACK_PICTURES,
                inputs[inputs.len() - FAST_ATTACK_PICTURES],
                *inputs.back()?,
            )
        })
        .flatten();
    fast.map_or(windowed, |fast| fast.max(windowed))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StallStep {
    Reopen,
    FallBack,
}

/// What a hardware encoder that gave nothing back for `empty_run` pictures and `since_output` needs, given how long
/// ago it was last reopened.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn stall_step(
    empty_run: u32,
    since_output: std::time::Duration,
    since_reopen: Option<std::time::Duration>,
) -> Option<StallStep> {
    if empty_run < HARDWARE_STALL || since_output < HARDWARE_STALL_TIME {
        return None;
    }
    Some(match since_reopen {
        Some(since) if since < REOPEN_GRACE => StallStep::FallBack,
        _ => StallStep::Reopen,
    })
}

/// The wait before the hardware retry after the next one.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn next_retry(interval: std::time::Duration) -> std::time::Duration {
    interval.saturating_mul(2).min(HARDWARE_RETRY_MAX)
}

/// Maximum scale factor [`paced_rate`] applies when `input_fps` falls below `configured`. Uncapped `60 / 5 = 12x`
/// scaling hands hardware encoders 100+ Mb/s on a still 2 fps screen share, inflating requested keyframes into huge
/// bursts that trip delay-based congestion control and risk H.264 level/bitrate refusal.
const MAX_PACED_RATE_FACTOR: f64 = 3.0;
/// Ceiling for paced bitrate inflation unless the caller's own `target` already exceeds it (e.g. custom high-bitrate
/// overrides).
const MAX_PACED_BITRATE: u32 = 25_000_000;

/// The rate to give an encoder that spends `rate / configured` per picture so that pictures arriving at `input_fps`
/// still receive generous per-picture budget without inflating still-screen keyframes into excessive bursts.
fn paced_rate(target: u32, configured: u32, input_fps: f64) -> u32 {
    let configured = f64::from(configured.max(1));
    let input = input_fps.clamp(SLOWEST_INPUT_FPS.min(configured), configured);
    let factor = (configured / input).min(MAX_PACED_RATE_FACTOR);
    let ceiling = f64::from(target.max(MAX_PACED_BITRATE));
    (f64::from(target) * factor)
        .round()
        .min(ceiling)
        .min(f64::from(u32::MAX)) as u32
}

/// Whether a stream on openh264 after a hardware failure should try the hardware encoder again at `now`.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn retry_due(
    fell_back: bool,
    retry_at: Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    fell_back && retry_at.is_some_and(|at| now >= at)
}

fn software_encoder(
    config: Config,
    bitrate: u32,
    gop_override: Option<u32>,
) -> Result<SoftwareEncoder> {
    if config.codec != VideoCodec::H264 {
        return Err(Error::unavailable(format!(
            "no software encoder for {}",
            config.codec.label()
        )));
    }
    if !crate::openh264_enabled() {
        return Err(Error::unavailable("openh264 encoder is disabled"));
    }
    // The colour of the pictures (`convert.rs`), written into the SPS as the hardware encoder writes it: BT.601 limited
    // range, BT.709 (sRGB) primaries and transfer, so a viewer that reads the VUI converts back with the same matrix.
    let colour = VuiConfig::new()
        .color_primaries(ColorPrimaries::Bt709)
        .transfer_characteristics(TransferCharacteristics::Bt709)
        .matrix_coefficients(MatrixCoefficients::Smpte170M)
        .full_range(false);
    let gop = gop_override.unwrap_or_else(|| config.gop());
    let settings = EncoderConfig::new()
        .vui(colour)
        .bitrate(BitRate::from_bps(bitrate))
        .max_frame_rate(FrameRate::from_hz(config.fps as f32))
        .rate_control_mode(RateControlMode::Bitrate)
        .intra_frame_period(IntraFramePeriod::from_num_frames(gop))
        .profile(match config.profile {
            Profile::Baseline => SoftwareProfile::Baseline,
            Profile::Main => SoftwareProfile::Main,
            Profile::High => SoftwareProfile::High,
        });
    let settings = match config.content {
        Content::Camera => settings
            .usage_type(UsageType::CameraVideoRealTime)
            .num_threads(1),
        Content::Screen => settings
            .usage_type(UsageType::ScreenContentRealTime)
            .complexity(if cfg!(windows) {
                Complexity::Low
            } else {
                Complexity::Medium
            })
            .num_threads(
                std::thread::available_parallelism()
                    .map_or(2, |count| count.get().clamp(2, 4) as u16),
            ),
    };
    SoftwareEncoder::with_api_config(OpenH264API::from_source(), settings)
        .map_err(|e| Error::unavailable(format!("openh264 could not start: {e}")))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn config(width: u32, height: u32) -> Config {
        Config {
            codec: VideoCodec::H264,
            width,
            height,
            fps: 30,
            bitrate: 2_000_000,
            max_bytes: 2 * 1024 * 1024,
            profile: Profile::Main,
            content: Content::Screen,
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "opens the machine's hardware H.264 encoder"]
    fn the_hardware_encoder_opens_and_produces_keyframes() {
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080)] {
            let started = std::time::Instant::now();
            match hw::Encoder::new_with_gop(config(w, h), None) {
                Ok(mut encoder) => {
                    let nv12 = vec![128u8; (w * h * 3 / 2) as usize];
                    let mut keyframes = 0;
                    let mut units = 0;
                    for i in 0..30 {
                        let at = std::time::Duration::from_millis(33 * i);
                        if let Some(out) = encoder.encode(&nv12, i == 0, at).unwrap() {
                            units += 1;
                            keyframes += usize::from(out.keyframe);
                        }
                    }
                    println!(
                        "{w}x{h}: hardware opened in {:?}, {units} units, {keyframes} keyframes",
                        started.elapsed()
                    );
                    assert!(units > 0 && keyframes > 0);
                }
                Err(error) => println!("{w}x{h}: hardware encoder unavailable: {error}"),
            }
        }
    }

    /// The rate a 60 fps session gives when pictures arrive at 60 or at 15 a second, and when motion resumes at
    /// 60 fps after four seconds of repeats every 500 ms, counted against the pictures' own times, for the hardware
    /// encoder and for openh264. Every output carries the time of a picture that went in, rising strictly. Before
    /// pacing a 15 fps capture got a quarter of the rate from the hardware encoder here.
    #[cfg(windows)]
    #[test]
    #[ignore = "opens the machine's hardware H.264 encoder"]
    fn hardware_rate_follows_sample_time_when_capture_slows() {
        let (w, h) = (1280u32, 720u32);
        let bitrate = 4_000_000;
        let pattern = |i: u64| -> Vec<u8> {
            (0..(w * h * 3 / 2) as usize)
                .map(|p| {
                    let (x, y) = (p as u64 % u64::from(w), p as u64 / u64::from(w));
                    (x / 2 + y / 3 + i * 6 + (x * 13 + y * 7) % 11) as u8
                })
                .collect()
        };
        let runs: [(&str, Vec<u64>); 3] = [
            ("60 fps", (0..120).map(|i| i * 16_667).collect()),
            ("15 fps", (0..120).map(|i| i * 66_667).collect()),
            (
                "still, then 60 fps",
                (0..8)
                    .map(|i| i * 500_000)
                    .chain((0..120).map(|i| 4_000_000 + i * 16_667))
                    .collect(),
            ),
        ];
        for software in [false, true] {
            for (name, times) in &runs {
                let config = Config {
                    fps: 60,
                    bitrate,
                    ..config(w, h)
                };
                let Ok(mut encoder) = (if software {
                    Encoder::software(config)
                } else {
                    Encoder::new(config)
                }) else {
                    println!("encoder unavailable");
                    return;
                };
                let chroma = encoder.chroma();
                let mut outputs: Vec<(std::time::Duration, usize)> = Vec::new();
                for (i, &micros) in times.iter().enumerate() {
                    let mut picture = pattern(i as u64);
                    if chroma == Chroma::Planar {
                        picture = nv12_to_i420(&picture, w as usize, h as usize).unwrap();
                    }
                    let at = std::time::Duration::from_micros(micros);
                    if let Some(out) = encoder.encode_at(&picture, chroma, i == 0, at).unwrap() {
                        outputs.push((out.at, out.data.len()));
                    }
                    while let Some(out) = encoder.take_pending_output().unwrap() {
                        outputs.push((out.at, out.data.len()));
                    }
                }
                let submitted: std::collections::HashSet<u64> = times.iter().copied().collect();
                assert!(
                    outputs.windows(2).all(|pair| pair[1].0 > pair[0].0),
                    "{name}: times rise"
                );
                assert!(
                    outputs
                        .iter()
                        .all(|(at, _)| submitted.contains(&(at.as_micros() as u64))),
                    "{name}: every output carries a submitted time"
                );
                // The rate over the moving part only: the last 120 pictures.
                let moving = &times[times.len() - 120..];
                let (start, end) = (moving[0], *moving.last().unwrap());
                let bytes: usize = outputs
                    .iter()
                    .filter(|(at, _)| at.as_micros() as u64 >= start)
                    .map(|(_, len)| len)
                    .sum();
                let seconds = (end - start) as f64 / 1e6;
                println!(
                    "{:?} {name}: {:.0} kb/s against {} kb/s",
                    encoder.backend(),
                    bytes as f64 * 8. / seconds / 1000.,
                    bitrate / 1000
                );
            }
        }
    }

    #[test]
    fn bad_configs_and_inputs_are_refused() {
        assert!(Encoder::software(config(0, 0)).is_err());
        assert!(Encoder::software(config(3, 2)).is_err());
        assert!(
            Encoder::software(Config {
                fps: 0,
                ..config(64, 64)
            })
            .is_err()
        );
        let mut encoder = Encoder::software(config(64, 64)).unwrap();
        assert_eq!(encoder.backend(), Backend::Software);
        assert_eq!(encoder.chroma(), Chroma::Planar);
        for length in [0, 64 * 64 * 3 / 2 - 1, 64 * 64 * 3 / 2 + 1] {
            assert!(
                encoder
                    .encode(&vec![0; length], Chroma::Planar, true)
                    .is_err()
            );
        }
    }

    #[test]
    fn oversized_pictures_drop_and_force_recovery_keyframe_not_truncation() {
        // Noise does not compress; an oversized encoded unit is dropped instead of truncated or killing the stream,
        // and the next compressible picture forces a recovery keyframe.
        let mut encoder = Encoder::software(Config {
            max_bytes: 64,
            ..config(128, 128)
        })
        .unwrap();
        let noise: Vec<u8> = (0..128 * 128 * 3 / 2)
            .map(|i| ((i * 2654435761usize) >> 7) as u8)
            .collect();
        assert!(
            encoder
                .encode(&noise, Chroma::Planar, true)
                .unwrap()
                .is_none()
        );
        assert!(encoder.oversized_keyframe);

        let mut recovering = Encoder::software(Config {
            max_bytes: 900,
            ..config(128, 128)
        })
        .unwrap();
        let solid = vec![128u8; 128 * 128 * 3 / 2];
        assert!(
            recovering
                .encode(&solid, Chroma::Planar, true)
                .unwrap()
                .is_some()
        );
        assert!(
            recovering
                .encode(&noise, Chroma::Planar, false)
                .unwrap()
                .is_none()
        );
        let recovered = recovering
            .encode(&solid, Chroma::Planar, false)
            .unwrap()
            .expect("compressible frame after oversized drop should emit recovery keyframe");
        assert!(recovered.keyframe);
        assert!(recovered.data.len() <= 900);
    }

    #[test]
    fn the_input_rate_paces_the_hardware_budget() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        // At the configured rate nothing changes; slower input scales up to 3x (and at most 25 Mb/s unless target is
        // higher) so still-screen keyframes stay crisp without inflating to 100+ Mb/s bursts.
        assert_eq!(paced_rate(4_000_000, 60, 60.), 4_000_000);
        assert_eq!(paced_rate(4_000_000, 60, 30.), 8_000_000);
        assert_eq!(paced_rate(4_000_000, 60, 15.), 12_000_000);
        assert_eq!(paced_rate(4_000_000, 60, 0.5), 12_000_000);
        assert_eq!(paced_rate(9_000_000, 60, 2.), 25_000_000);
        assert_eq!(paced_rate(40_000_000, 60, 2.), 40_000_000);
        assert_eq!(paced_rate(4_000_000, 60, 144.), 4_000_000);
        assert_eq!(paced_rate(4_000_000, 5, 1.), 4_000_000);

        let mut inputs = std::collections::VecDeque::new();
        assert_eq!(input_fps(&inputs, 60), 60.);
        inputs.extend((0..10).map(|i| ms(66 * i)));
        // Under a second of history: still the configured rate.
        assert_eq!(input_fps(&inputs, 60), 60.);
        inputs.extend((10..31).map(|i| ms(66 * i)));
        assert!((input_fps(&inputs, 60) - 1000. / 66.).abs() < 0.01);

        let mut encoder = Encoder::software(config(64, 64)).unwrap();
        for i in 0..200 {
            encoder.record_input(ms(16 * i));
        }
        let span = encoder
            .inputs
            .back()
            .unwrap()
            .saturating_sub(*encoder.inputs.front().unwrap());
        assert!(span <= INPUT_RATE_WINDOW);
    }

    #[test]
    fn hardware_is_retried_only_after_a_failure_and_only_when_due() {
        let now = std::time::Instant::now();
        let later = now + HARDWARE_RETRY;
        // A stream that chose openh264 from the start (no hardware) never retries.
        assert!(!retry_due(false, None, later));
        assert!(!retry_due(false, Some(now), later));
        // After a failure, not before the retry time, then every time it is due.
        assert!(!retry_due(true, Some(later), now));
        assert!(retry_due(true, Some(later), later));
        assert!(retry_due(true, Some(now), later));
    }

    #[test]
    fn outputs_carry_the_capture_time_of_their_input() {
        let mut encoder = Encoder::software(config(64, 64)).unwrap();
        let picture = vec![128u8; 64 * 64 * 3 / 2];
        for (index, ms) in [0u64, 40, 200, 233].into_iter().enumerate() {
            let at = std::time::Duration::from_millis(ms);
            let out = encoder
                .encode_at(&picture, Chroma::Planar, index == 0, at)
                .unwrap()
                .expect("openh264 emits every picture");
            assert_eq!(out.at, at);
        }
        assert!(!encoder.fell_back());
    }

    #[test]
    fn rate_changes_restart_the_software_encoder_only_when_large() {
        let mut encoder = Encoder::software(config(64, 64)).unwrap();
        assert!(!encoder.set_bitrate(2_000_000).unwrap());
        assert!(!encoder.set_bitrate(2_100_000).unwrap());
        assert!(encoder.set_bitrate(1_000_000).unwrap());
        assert!(!encoder.set_bitrate(1_000_000).unwrap());
    }

    #[test]
    fn a_restarted_encoder_answers_with_a_keyframe() {
        let mut encoder = Encoder::software(config(64, 64)).unwrap();
        let yuv = vec![128u8; 64 * 64 * 3 / 2];
        let first = encoder
            .encode(&yuv, Chroma::Planar, false)
            .unwrap()
            .unwrap();
        assert!(first.keyframe);
        let delta = encoder.encode(&yuv, Chroma::Planar, false).unwrap();
        assert!(delta.is_none_or(|output| !output.keyframe));
        encoder.restart(true).unwrap();
        assert_eq!(encoder.backend(), Backend::Software);
        let after = encoder
            .encode(&yuv, Chroma::Planar, false)
            .unwrap()
            .unwrap();
        assert!(
            after.keyframe,
            "the first picture after a restart starts a new chain"
        );
    }

    #[test]
    fn live_rate_changes_wait_for_a_twentieth_and_follow_a_lower_target_down() {
        assert!(!live_rate_change(1_000_000, 1_049_999, false));
        assert!(live_rate_change(1_000_000, 1_050_000, false));
        assert!(live_rate_change(600_000, 1_800_000, false));
        // Small pacing moves either way wait; a lower target is taken at once.
        assert!(!live_rate_change(1_000_000, 999_000, false));
        assert!(live_rate_change(1_000_000, 999_000, true));
        assert!(live_rate_change(1_000_000, 940_000, false));
    }

    #[test]
    fn a_jittering_input_rate_does_not_move_the_encoder_rate_every_picture() {
        use std::time::Duration;
        // A game at 45 to 55 fps in a 60 fps share: the paced rate wanders by a few percent.
        let target = 6_000_000;
        let mut inputs = std::collections::VecDeque::new();
        let mut at = Duration::ZERO;
        let mut current = target;
        let mut changes = 0;
        for i in 0..600u64 {
            at += Duration::from_micros(if i % 2 == 0 { 18_200 } else { 22_200 });
            inputs.push_back(at);
            while inputs
                .front()
                .is_some_and(|first| at - *first > INPUT_RATE_WINDOW)
            {
                inputs.pop_front();
            }
            let want = paced_rate(target, 60, input_fps(&inputs, 60));
            if want != current && live_rate_change(current, want, false) {
                current = want;
                changes += 1;
            }
        }
        assert!(changes <= 3, "{changes} rate changes over 600 pictures");
        assert!(current > target);
    }

    #[test]
    fn motion_after_a_still_screen_is_paced_at_its_own_rate_at_once() {
        use std::time::Duration;
        let mut inputs = std::collections::VecDeque::new();
        // Four seconds of repeats every 500 ms, then motion at 60 fps.
        let mut at = Duration::ZERO;
        for _ in 0..8 {
            at += Duration::from_millis(500);
            inputs.push_back(at);
        }
        assert!(input_fps(&inputs, 60) < 3.);
        for _ in 0..FAST_ATTACK_PICTURES {
            at += Duration::from_micros(16_667);
            inputs.push_back(at);
            while inputs
                .front()
                .is_some_and(|first| at - *first > INPUT_RATE_WINDOW)
            {
                inputs.pop_front();
            }
        }
        let fps = input_fps(&inputs, 60);
        assert!(fps > 59., "{fps}");
        assert!(paced_rate(9_000_000, 60, fps).abs_diff(9_000_000) < 9_000);
    }

    #[test]
    fn a_stall_reopens_once_then_falls_back_with_growing_retries() {
        use std::time::Duration;
        let s = Duration::from_secs;
        // Neither a short run of empty pictures nor a long quiet time alone is a stall.
        assert_eq!(stall_step(HARDWARE_STALL - 1, s(10), None), None);
        assert_eq!(stall_step(HARDWARE_STALL, s(2), None), None);
        assert_eq!(
            stall_step(HARDWARE_STALL, s(3), None),
            Some(StallStep::Reopen)
        );
        // Stalling again soon after a reopen gives up on hardware; much later it is reopened again.
        assert_eq!(
            stall_step(HARDWARE_STALL, s(3), Some(s(20))),
            Some(StallStep::FallBack)
        );
        assert_eq!(
            stall_step(HARDWARE_STALL, s(3), Some(s(61))),
            Some(StallStep::Reopen)
        );
        assert_eq!(next_retry(s(10)), s(20));
        assert_eq!(next_retry(s(200)), HARDWARE_RETRY_MAX);
    }

    #[test]
    fn software_encoder_refuses_to_open_when_openh264_is_disabled() {
        let config = Config {
            codec: VideoCodec::H264,
            width: 64,
            height: 64,
            fps: 30,
            bitrate: 200_000,
            max_bytes: 65_536,
            profile: Profile::Baseline,
            content: Content::Screen,
        };
        let err = crate::with_openh264_override(false, || Encoder::software(config).err());
        assert!(matches!(err, Some(Error::Unavailable(_))), "{err:?}");
    }
}
