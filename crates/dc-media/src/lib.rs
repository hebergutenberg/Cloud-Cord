//! What the camera and Go Live work needs from the machine: camera and screen capture, system-audio capture, and H.264
//! encoding and decoding. No network and no Discord code lives here; the caller owns every thread that touches a
//! network and decides when a device is opened.
//!
//! Windows only for now. Elsewhere the same names exist and return [`Error::Unsupported`], so the workspace builds on
//! every target. Adapted from Serein (`vendor/serein`, MIT OR Apache-2.0); every adapted part names its source file.

// Per-pixel loops over tight 4-byte pixels read better with `chunks_exact(4)` than with `as_chunks`.
#![allow(clippy::chunks_exact_to_as_chunks)]
// The platform-neutral halves of the Windows capture and encode paths (source lists, pixel conversions, rate steps)
// have no caller where those paths are not built.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

pub mod av1_obu;
pub mod background;
pub mod camera;
pub mod decode;
pub mod gpu;
pub mod h264;
pub mod hevc;
pub mod screen;
#[cfg(feature = "sim")]
pub mod sim;
pub mod synthetic;
pub mod throttle;

mod band_pool;
#[cfg(all(test, windows))]
mod bench;
mod convert;
mod encode;
#[cfg(windows)]
mod mfrt;
mod picture;
#[cfg(all(test, windows))]
mod quality;

pub use convert::fit_size;
#[cfg(windows)]
pub use decode::SharedNv12Handle;
pub use decode::VideoCodec;
pub use encode::Backend;
pub use picture::{Colour, Layout, Picture, PictureData, shrink_packed, shrink_packed_into};

/// Encode and decode availability for a single live video codec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodecSupport {
    pub encode: bool,
    pub decode: bool,
}

/// Live video codec capabilities supported by this machine (H.264, H.265/HEVC, AV1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoCapabilities {
    pub h264: CodecSupport,
    pub hevc: CodecSupport,
    pub av1: CodecSupport,
}

/// Probes hardware and software codec support for Go Live / call video streaming.
///
/// Underlying hardware probes are cached for the process lifetime; software H.264 reflects [`openh264_enabled`].
pub fn video_capabilities() -> VideoCapabilities {
    let dec = decode::probe_decode_capabilities();
    VideoCapabilities {
        h264: CodecSupport {
            encode: encode::probe_hardware_encode(VideoCodec::H264) || openh264_enabled(),
            decode: dec.h264,
        },
        hevc: CodecSupport {
            encode: encode::probe_hardware_encode(VideoCodec::Hevc),
            decode: dec.hevc,
        },
        av1: CodecSupport {
            encode: encode::probe_hardware_encode(VideoCodec::Av1),
            decode: dec.av1,
        },
    }
}

/// One encoded video access unit (Annex B for H.264/HEVC, raw OBU temporal unit for AV1), as the encoders hand it over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedFrame {
    pub data: Vec<u8>,
    /// An IDR / IRAP / KEY_FRAME picture: a viewer can start decoding here.
    pub keyframe: bool,
    /// 90 kHz ticks since the capture started, wrapping like an RTP timestamp.
    pub timestamp: u32,
    /// Which video codec produced `data`.
    pub codec: VideoCodec,
}

/// Why a device or codec could not be used.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// This platform has no implementation yet.
    #[error("{0} is not available on this platform")]
    Unsupported(&'static str),
    /// The caller passed settings or an id that cannot work.
    #[error("invalid argument: {0}")]
    Invalid(String),
    /// The device or source is gone, busy, or blocked by the system.
    #[error("{0}")]
    Unavailable(String),
    /// The operation started and failed.
    #[error("{0}")]
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<&'static str> for Error {
    fn from(message: &'static str) -> Self {
        Self::Unavailable(message.into())
    }
}

impl Error {
    pub(crate) fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable(message.into())
    }

    pub(crate) fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

/// 90 kHz RTP ticks for a duration, wrapping at 32 bits.
pub fn rtp_ticks(elapsed: std::time::Duration) -> u32 {
    (elapsed.as_micros() * 90 / 1000) as u32
}

static OPENH264_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(test)]
thread_local! {
    static OPENH264_TEST_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether software OpenH264 H.264 encode/decode fallback is allowed (`voice_and_video_openh264`, default `true`).
pub fn openh264_enabled() -> bool {
    #[cfg(test)]
    if let Some(enabled) = OPENH264_TEST_OVERRIDE.with(std::cell::Cell::get) {
        return enabled;
    }
    OPENH264_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Enables or disables software OpenH264 H.264 encode/decode fallback.
pub fn set_openh264_enabled(enabled: bool) {
    OPENH264_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn with_openh264_override<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            OPENH264_TEST_OVERRIDE.with(|cell| cell.set(self.0));
        }
    }
    let previous = OPENH264_TEST_OVERRIDE.with(|cell| cell.replace(Some(enabled)));
    let _reset = Reset(previous);
    run()
}

/// Releases pooled row-band conversion staging, worker output, scratch, and axis-cache buffers without spawning
/// worker threads if the pool has not been used yet.
pub fn trim_scratch() {
    band_pool::trim();
    convert::clear_axis_cache();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rtp_ticks_are_90_khz_and_wrap() {
        assert_eq!(rtp_ticks(Duration::from_secs(1)), 90_000);
        assert_eq!(rtp_ticks(Duration::from_millis(40)), 3_600);
        // 2^32 ticks is 47_721.858... seconds: one second past it lands on a small value again.
        let wrap = Duration::from_micros(((1u128 << 32) * 1_000_000 / 90_000) as u64);
        assert!(rtp_ticks(wrap + Duration::from_secs(1)) < 100_000);
    }
}
