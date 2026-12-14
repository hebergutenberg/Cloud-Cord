//! User-started camera capture. Nothing opens a device until [`Camera::start`], and dropping the [`Camera`] stops the
//! capture and joins its thread.
//!
//! Adapted from Serein's `crates/discord-voice/src/camera.rs` (MIT OR Apache-2.0). The default capture target matches
//! the official client's `eQ.videoCapture` / `eQ.videoBudget` (`design/snapshot/modules/731854.js`): 1280x720 at 30 fps
//! with 150 kb/s to 2.5 Mb/s. Each frame carries the raw picture for the local preview and, when the encoder produced
//! one, an access unit.
//!
//! The chosen Video Background ([`crate::background`]) is applied to the picture first, so the preview and the
//! encoder see the same processed frame.

use crate::convert::{PixelOrder, Raw, to_yuv420};
use crate::encode::{Backend, Config, Content, Encoder, Profile};
use crate::{EncodedFrame, Error, Picture, Result, rtp_ticks};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
    mpsc,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod format;
mod frame;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

pub use format::{Mode, PixelFormat, Target};

/// Default capture and encode dimensions (`eQ.videoCapture` / `eQ.videoBudget` of module 731854).
pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 720;
/// Default capture and encode rate (`eQ.videoCapture.framerate` of module 731854); a device that cannot do 30 fps gets
/// the nearest rate it supports.
pub const FPS: u32 = 30;
/// Initial encoder rate; the call sender steers it between [`MIN_BITRATE`] and [`MAX_BITRATE`].
pub const BITRATE: u32 = 600_000;
/// The lowest rate the encoder is steered to (`videoBitrateFloor` of module 731854).
pub const MIN_BITRATE: u32 = 150_000;
/// The highest rate (`videoBitrate.max` of module 731854, 2.5 Mb/s at 1280x720).
pub const MAX_BITRATE: u32 = (2_500_000u64 * (WIDTH * HEIGHT) as u64 / (1280 * 720)) as u32;
/// The largest access unit the camera pipeline accepts.
pub const MAX_ENCODED_BYTES: usize = 512 * 1024;

/// The error of a start when there is no camera to open (none listed, or the chosen one is gone). The app shows the
/// official "we can't detect any camera" text for it and the error's own words for every other failure.
pub const NOT_FOUND: &str = "No camera was detected";

/// How long [`Camera::start`] waits for the device to open before giving up.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// A capture device. `id` goes back into [`Camera::start`]; it is `mf:<symbolic link>` or `dshow:<moniker>` on Windows
/// and `v4l2:/dev/videoN` on Linux.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: String,
    pub name: String,
}

/// One captured picture. `encoded` is `None` when the encoder held or dropped it; the preview still shows `preview`.
pub struct CameraFrame {
    /// RGBA at the capture target's dimensions (1280x720 by default).
    pub preview: Picture,
    pub encoded: Option<EncodedFrame>,
}

/// Where an id points, after checking it is one of ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceRef<'a> {
    MediaFoundation(&'a str),
    DirectShow(&'a str),
    /// A V4L2 device node (`/dev/videoN`).
    V4l2(&'a str),
}

const MAX_ID_BYTES: usize = 4096;

/// Splits a device id into its backend and that backend's own name for the device.
pub(crate) fn parse_device_id(id: &str) -> Result<DeviceRef<'_>> {
    if id.len() > MAX_ID_BYTES || id.contains('\0') {
        return Err(Error::invalid(
            "camera device id is too long or holds a NUL",
        ));
    }
    if let Some(rest) = id.strip_prefix("mf:").filter(|rest| !rest.is_empty()) {
        Ok(DeviceRef::MediaFoundation(rest))
    } else if let Some(rest) = id.strip_prefix("dshow:").filter(|rest| !rest.is_empty()) {
        Ok(DeviceRef::DirectShow(rest))
    } else if let Some(rest) = id.strip_prefix("v4l2:").filter(|rest| !rest.is_empty()) {
        Ok(DeviceRef::V4l2(rest))
    } else {
        Err(Error::invalid(
            "camera device id is not one from camera::devices()",
        ))
    }
}

/// Lists capture devices (Media Foundation first, then DirectShow-only ones such as virtual cameras). Enumeration never
/// opens a capture stream.
pub fn devices() -> Result<Vec<CameraDevice>> {
    #[cfg(windows)]
    {
        windows::devices()
    }
    #[cfg(target_os = "linux")]
    {
        linux::devices()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    Err(Error::Unsupported("camera capture"))
}

struct State {
    stop: AtomicBool,
    keyframe: AtomicBool,
    finished: AtomicBool,
    error: Mutex<Option<String>>,
    backend: AtomicU8,
    /// The rate the sender asks for, or 0 for [`BITRATE`].
    bitrate: AtomicU32,
    max_bitrate: u32,
}

impl State {
    fn new(max_bitrate: u32) -> Self {
        Self {
            stop: AtomicBool::new(false),
            keyframe: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            error: Mutex::new(None),
            backend: AtomicU8::new(0),
            bitrate: AtomicU32::new(0),
            max_bitrate: max_bitrate.max(MIN_BITRATE),
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new(MAX_BITRATE)
    }
}

pub struct Camera {
    state: Arc<State>,
    thread: Option<JoinHandle<()>>,
}

fn max_bitrate_for(target: Target) -> u32 {
    let scaled = 2_500_000u64
        .saturating_mul(target.width as u64)
        .saturating_mul(target.height as u64)
        / (1280 * 720);
    (scaled.clamp(u64::from(MIN_BITRATE), 9_000_000)) as u32
}

impl Camera {
    /// Opens `device_id` (or the default camera) at [`Target::DEFAULT`] (1280x720 at 30 fps) and starts delivering
    /// frames to `on_frame` on the capture thread. Call only after an explicit camera-on gesture. Returns once the
    /// device is open and streaming has been started.
    pub fn start(
        device_id: Option<&str>,
        on_frame: impl FnMut(CameraFrame) + Send + 'static,
    ) -> Result<Self> {
        Self::start_with_target(device_id, Target::DEFAULT, on_frame)
    }

    /// Opens `device_id` (or the default camera) targeting `target` quality and starts delivering frames to `on_frame`
    /// on the capture thread.
    pub fn start_with_target(
        device_id: Option<&str>,
        target: Target,
        on_frame: impl FnMut(CameraFrame) + Send + 'static,
    ) -> Result<Self> {
        if !target.is_valid() {
            return Err(Error::invalid(
                "camera target dimensions must be even, bounded, and non-zero",
            ));
        }
        #[cfg(feature = "sim")]
        if crate::sim::active() {
            return Self::start_simulated(target, on_frame);
        }
        if let Some(id) = device_id {
            parse_device_id(id)?;
        }
        if !cfg!(any(windows, target_os = "linux")) {
            return Err(Error::Unsupported("camera capture"));
        }
        let state = Arc::new(State::new(max_bitrate_for(target)));
        state.keyframe.store(true, Ordering::Release);
        let (opened_send, opened) = mpsc::sync_channel::<Result<()>>(1);
        let worker = state.clone();
        let device = device_id.map(str::to_owned);
        let thread = std::thread::Builder::new()
            .name("dc-media-camera".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(&worker, device.as_deref(), target, on_frame, &opened_send)
                }))
                .unwrap_or_else(|_| Err(Error::failed("camera worker panicked")));
                if let Err(error) = result {
                    if !worker.stop.load(Ordering::Acquire) {
                        *worker.error.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(error.to_string());
                    }
                    // A failure before the device opened is the start's answer.
                    let _ = opened_send.try_send(Err(error));
                }
                worker.finished.store(true, Ordering::Release);
            })
            .map_err(|e| Error::failed(format!("camera worker could not start: {e}")))?;
        let camera = Self {
            state,
            thread: Some(thread),
        };
        match opened.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(camera),
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(Error::unavailable("the camera did not open in time"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::failed("camera worker ended")),
        }
    }

    /// The call simulator's camera (`sim` feature, after `sim::activate`): the moving test picture through the same
    /// pipeline as a device's pictures, at `target.fps`. No device is opened.
    #[cfg(feature = "sim")]
    fn start_simulated(
        target: Target,
        mut on_frame: impl FnMut(CameraFrame) + Send + 'static,
    ) -> Result<Self> {
        let state = Arc::new(State::new(max_bitrate_for(target)));
        state.keyframe.store(true, Ordering::Release);
        let worker = state.clone();
        let (opened_send, opened) = mpsc::sync_channel::<Result<()>>(1);
        let thread = std::thread::Builder::new()
            .name("dc-media-sim-camera".into())
            .spawn(move || {
                // The encoder holds COM state on Windows, so it is made on the thread that uses it.
                let mut pipeline = match Pipeline::new(target) {
                    Ok(pipeline) => {
                        let _ = opened_send.send(Ok(()));
                        pipeline
                    }
                    Err(error) => {
                        let _ = opened_send.send(Err(error));
                        worker.finished.store(true, Ordering::Release);
                        return;
                    }
                };
                let pattern = crate::sim::Pattern::new(
                    target.width as u32,
                    target.height as u32,
                    crate::sim::Content::Motion,
                );
                let period = Duration::from_micros(1_000_000 / u64::from(target.fps));
                let mut next = Instant::now();
                let mut index = 0u32;
                while !worker.stop.load(Ordering::Acquire) {
                    let rgba = crate::sim::camera_rgba(&pattern, index, target.fps);
                    match pipeline.process(rgba, &worker) {
                        Ok(frame) => on_frame(frame),
                        Err(error) => {
                            *worker.error.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(error.to_string());
                            break;
                        }
                    }
                    index = index.wrapping_add(1);
                    next += period;
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else {
                        next = now;
                    }
                }
                worker.finished.store(true, Ordering::Release);
            })
            .map_err(|e| Error::failed(format!("simulated camera could not start: {e}")))?;
        let camera = Self {
            state,
            thread: Some(thread),
        };
        opened
            .recv_timeout(OPEN_TIMEOUT)
            .map_err(|_| Error::failed("simulated camera did not start"))??;
        Ok(camera)
    }

    /// Moves the encoder's target rate, held to [`MIN_BITRATE`] and the target's top rate. Applied before the next
    /// picture.
    pub fn set_bitrate(&self, bitrate: u32) {
        self.state.bitrate.store(
            bitrate.clamp(MIN_BITRATE, self.state.max_bitrate),
            Ordering::Release,
        );
    }

    /// Makes the next picture a keyframe: a viewer asked for one, or joined.
    pub fn force_keyframe(&self) {
        self.state.keyframe.store(true, Ordering::Release);
    }

    /// Which encoder is running now; `None` before the first picture has been encoded.
    pub fn backend(&self) -> Option<Backend> {
        match self.state.backend.load(Ordering::Acquire) {
            1 => Some(Backend::Hardware),
            2 => Some(Backend::Software),
            _ => None,
        }
    }

    /// The capture thread has ended, by error or because it was stopped.
    pub fn finished(&self) -> bool {
        self.state.finished.load(Ordering::Acquire)
    }

    /// Why the capture ended by itself (device unplugged, frames stopped), if it did.
    pub fn error(&self) -> Option<String> {
        self.state
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn camera_config(target: Target) -> Config {
    Config {
        codec: crate::VideoCodec::H264,
        width: target.width as u32,
        height: target.height as u32,
        fps: target.fps,
        bitrate: BITRATE,
        max_bytes: MAX_ENCODED_BYTES,
        profile: Profile::Baseline,
        content: Content::Camera,
    }
}

/// Turns captured RGBA pictures into [`CameraFrame`]s.
struct Pipeline {
    width: usize,
    height: usize,
    encoder: Encoder,
    yuv: Vec<u8>,
    origin: Instant,
    background: crate::background::Processor,
}

impl Pipeline {
    fn new(target: Target) -> Result<Self> {
        Ok(Self {
            width: target.width,
            height: target.height,
            encoder: Encoder::new(camera_config(target))?,
            yuv: vec![0; target.width * target.height * 3 / 2],
            origin: Instant::now(),
            background: crate::background::Processor::new(),
        })
    }

    fn process(&mut self, mut rgba: Vec<u8>, state: &State) -> Result<CameraFrame> {
        let (width, height) = (self.width, self.height);
        if rgba.len() == width * height * 4 {
            self.background.apply(&mut rgba, width, height);
        }
        let preview = Picture::rgba(width as u32, height as u32, rgba).ok_or_else(|| {
            Error::failed(format!("camera did not provide a {width}x{height} picture"))
        })?;
        let chroma = self.encoder.chroma();
        let preview_bytes = preview
            .cpu_bytes()
            .ok_or_else(|| Error::failed("camera preview missing CPU bytes"))?;
        to_yuv420(
            Raw {
                width,
                height,
                stride: width * 4,
                order: PixelOrder::Rgba,
                data: preview_bytes,
            },
            width,
            height,
            chroma,
            &mut self.yuv,
        )?;
        let wanted = state.bitrate.load(Ordering::Acquire);
        if wanted != 0 {
            self.encoder.set_bitrate(wanted)?;
        }
        let force = state.keyframe.swap(false, Ordering::AcqRel);
        let output = self.encoder.encode(&self.yuv, chroma, force)?;
        state.backend.store(
            match self.encoder.backend() {
                Backend::Hardware => 1,
                Backend::Software => 2,
            },
            Ordering::Release,
        );
        let encoded = output.map(|output| EncodedFrame {
            timestamp: rtp_ticks(self.origin.elapsed()),
            keyframe: output.keyframe,
            data: output.data,
            codec: crate::VideoCodec::H264,
        });
        // A requested keyframe that did not come out as one is asked for again.
        if force && !encoded.as_ref().is_some_and(|frame| frame.keyframe) {
            state.keyframe.store(true, Ordering::Release);
        }
        Ok(CameraFrame { preview, encoded })
    }
}

#[cfg(windows)]
fn run(
    state: &State,
    device: Option<&str>,
    target: Target,
    mut on_frame: impl FnMut(CameraFrame),
    opened: &mpsc::SyncSender<Result<()>>,
) -> Result<()> {
    let mut pipeline = Pipeline::new(target)?;
    let device = device.map(parse_device_id).transpose()?;
    windows::run(
        &state.stop,
        device,
        target,
        &mut || {
            let _ = opened.try_send(Ok(()));
        },
        &mut |rgba| {
            if state.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let frame = pipeline.process(rgba, state)?;
            if !state.stop.load(Ordering::Acquire) {
                on_frame(frame);
            }
            Ok(())
        },
    )
}

#[cfg(target_os = "linux")]
fn run(
    state: &State,
    device: Option<&str>,
    target: Target,
    mut on_frame: impl FnMut(CameraFrame),
    opened: &mpsc::SyncSender<Result<()>>,
) -> Result<()> {
    let mut pipeline = Pipeline::new(target)?;
    let path = match device.map(parse_device_id).transpose()? {
        Some(DeviceRef::V4l2(path)) => Some(path),
        Some(_) => return Err(Error::invalid("not a Linux camera id")),
        None => None,
    };
    linux::run(
        &state.stop,
        path,
        target,
        &mut || {
            let _ = opened.try_send(Ok(()));
        },
        &mut |rgba| {
            if state.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let frame = pipeline.process(rgba, state)?;
            if !state.stop.load(Ordering::Acquire) {
                on_frame(frame);
            }
            Ok(())
        },
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
fn run(
    _state: &State,
    _device: Option<&str>,
    _target: Target,
    _on_frame: impl FnMut(CameraFrame),
    _opened: &mpsc::SyncSender<Result<()>>,
) -> Result<()> {
    Err(Error::Unsupported("camera capture"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_ids_name_their_backend_and_reject_junk() {
        assert_eq!(
            parse_device_id("mf:\\\\?\\usb#vid_046d").unwrap(),
            DeviceRef::MediaFoundation("\\\\?\\usb#vid_046d")
        );
        assert_eq!(
            parse_device_id("dshow:@device:sw:{860BB310}\\{A8A0D6C7}").unwrap(),
            DeviceRef::DirectShow("@device:sw:{860BB310}\\{A8A0D6C7}")
        );
        let too_long = format!("mf:{}", "x".repeat(MAX_ID_BYTES));
        for bad in [
            "",
            "mf:",
            "dshow:",
            "usb:1",
            "plain",
            "dshow:bad\0id",
            too_long.as_str(),
        ] {
            assert!(parse_device_id(bad).is_err(), "{bad:?}");
        }
        // Exactly at the limit is accepted.
        let at_limit = format!("dshow:{}", "x".repeat(MAX_ID_BYTES - 6));
        assert!(parse_device_id(&at_limit).is_ok());
    }

    #[test]
    fn start_refuses_bad_ids_before_touching_any_device() {
        for id in ["x".repeat(4097), "dshow:bad\0id".into(), "nope".into()] {
            let error = Camera::start(Some(&id), |_| panic!("no capture")).err();
            assert!(matches!(error, Some(Error::Invalid(_))), "{error:?}");
        }
    }

    #[test]
    fn frames_match_default_720p_target_and_encode_with_keyframes_on_request() {
        // The pipeline without a device: synthetic pictures through the software encoder.
        let state = State::default();
        state.keyframe.store(true, Ordering::Release);
        let target = Target::DEFAULT;
        let mut pipeline = Pipeline {
            width: target.width,
            height: target.height,
            encoder: Encoder::software(camera_config(target)).unwrap(),
            yuv: vec![0; WIDTH * HEIGHT * 3 / 2],
            origin: Instant::now(),
            background: crate::background::Processor::new(),
        };
        let picture = |shade: u8| {
            let mut rgba = vec![shade; WIDTH * HEIGHT * 4];
            for (index, pixel) in rgba.chunks_exact_mut(4).enumerate().take(WIDTH) {
                pixel.copy_from_slice(&[(index % 251) as u8, shade, (index % 97) as u8, 255]);
            }
            rgba
        };
        assert!(pipeline.process(vec![0; 10], &state).is_err());
        let first = pipeline.process(picture(40), &state).unwrap();
        assert_eq!(
            (first.preview.width, first.preview.height),
            (WIDTH as u32, HEIGHT as u32)
        );
        let encoded = first.encoded.expect("first picture is encoded");
        assert!(encoded.keyframe && crate::h264::has_parameter_sets(&encoded.data));
        assert!(encoded.data.len() <= MAX_ENCODED_BYTES);
        assert!(!state.keyframe.load(Ordering::Acquire));
        // Timestamps advance in 90 kHz ticks.
        std::thread::sleep(Duration::from_millis(20));
        let later = loop {
            let frame = pipeline.process(picture(41), &state).unwrap();
            if let Some(frame) = frame.encoded {
                break frame;
            }
        };
        assert!(!later.keyframe);
        assert!(later.timestamp > encoded.timestamp);
        // A request makes the next encoded picture a keyframe again.
        state.keyframe.store(true, Ordering::Release);
        let forced = pipeline
            .process(picture(42), &state)
            .unwrap()
            .encoded
            .unwrap();
        assert!(forced.keyframe);
    }
}
