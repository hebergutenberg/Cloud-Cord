//! The hardware H.264 encoder on Linux, through GStreamer: VA-API for AMD and Intel graphics (`vah264enc`, the low
//! power `vah264lpenc`, the older `vaapih264enc`), NVENC for NVIDIA (`nvh264enc`, then `nvautogpuh264enc`, which
//! picks the NVIDIA GPU itself on a machine with several), and Vulkan Video
//! (`vulkanh264enc`, any driver with H.264 encode) when none of those is installed, the first that opens. Tight NV12
//! pictures go in through an appsrc stamped with their capture times; Annex B access units come out of an appsink
//! with the times of the pictures they encode. The element choices and settings follow Serein's `screen/gstreamer.rs`
//! (`crates/discord-voice`, MIT OR Apache-2.0); the session handling follows the Media Foundation encoder beside this.
//!
//! `GRAVECORD_H264_ENCODER` names one element to use instead (`x264enc` tests the path without a GPU).

use super::{Config, Output, Profile};
use crate::{Error, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use std::time::Duration;

/// How long an encode waits for its picture to come out: one frame of latency at 30 fps, as the encoders are told not
/// to look ahead.
const OUTPUT_WAIT: Duration = Duration::from_millis(30);

/// The encoders tried, in order.
const ELEMENTS: [&str; 6] = [
    "vah264enc",
    "vah264lpenc",
    "vaapih264enc",
    "nvh264enc",
    "nvautogpuh264enc",
    "vulkanh264enc",
];

pub(super) struct Encoder {
    pipeline: gst::Pipeline,
    source: app::AppSrc,
    sink: app::AppSink,
    encoder: gst::Element,
    element: &'static str,
    size: usize,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// The element's properties for `config`: constant rate, a keyframe every `gop` pictures, no B-frames and no
/// lookahead, which add a frame or more of latency a call cannot afford.
fn configure(element: &str, encoder: &gst::Element, config: Config, gop: u32) {
    let kbps = (config.bitrate / 1000).max(1);
    let set = |name: &str, value: gst::glib::Value| {
        if encoder.find_property(name).is_some() {
            encoder.set_property_from_value(name, &value);
        }
    };
    let choose = |name: &str, nick: &str| {
        if encoder.find_property(name).is_some() {
            encoder.set_property_from_str(name, nick);
        }
    };
    set("bitrate", kbps.to_value());
    match element {
        "vah264enc" | "vah264lpenc" => {
            set("key-int-max", gop.to_value());
            set("b-frames", 0u32.to_value());
            choose("rate-control", "cbr");
        }
        "vaapih264enc" => {
            set("keyframe-period", gop.to_value());
            set("max-bframes", 0u32.to_value());
            choose("rate-control", "cbr");
        }
        "nvh264enc" | "nvautogpuh264enc" => {
            set("gop-size", (gop as i32).to_value());
            set("bframes", 0u32.to_value());
            set("rc-lookahead", 0u32.to_value());
            set("zerolatency", true.to_value());
            choose("rc-mode", "cbr");
            // NVENC's lowest-latency tuning at its medium preset, the low-latency mode Media Foundation asks for.
            choose("tune", "ultra-low-latency");
            choose("preset", "p4");
        }
        "vulkanh264enc" => {
            set("idr-period", gop.to_value());
            set("b-frames", 0u32.to_value());
            choose("rate-control", "cbr");
        }
        "x264enc" => {
            set("key-int-max", gop.to_value());
            set("bframes", 0u32.to_value());
            choose("tune", "zerolatency");
            choose("speed-preset", "ultrafast");
        }
        _ => {}
    }
}

/// Whether the Vulkan encoder survives a few pictures, tried once per run in a `gst-launch-1.0` process of its own: on
/// a driver whose H.264 encode fails (RADV in Mesa 27's development builds), GStreamer's Vulkan encoder frees memory
/// twice as it gives up, which would end this process.
fn vulkan_encodes() -> bool {
    static WORKS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WORKS.get_or_init(|| {
        let spawned = std::process::Command::new("gst-launch-1.0")
            .args([
                "-q",
                "videotestsrc",
                "num-buffers=5",
                "!",
                "video/x-raw,format=NV12,width=256,height=256,framerate=30/1",
                "!",
                "vulkanupload",
                "!",
                "vulkanh264enc",
                "!",
                "fakesink",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = spawned else {
            return false;
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let works = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        tracing::info!(works, "Vulkan Video H.264 encode probed");
        works
    })
}

impl Encoder {
    pub(super) fn new_with_gop(config: Config, gop_override: Option<u32>) -> Result<Self> {
        if config.codec != crate::VideoCodec::H264 {
            return Err(Error::Unsupported("hardware H.265/AV1 GStreamer encoder"));
        }
        gst::init().map_err(|_| Error::unavailable("GStreamer is unavailable"))?;
        let gop = gop_override.unwrap_or_else(|| config.gop()).max(1);
        let chosen = std::env::var("GRAVECORD_H264_ENCODER").ok();
        let candidates: Vec<&'static str> = match chosen.as_deref() {
            Some(name) if !name.is_empty() => vec![Box::leak(name.to_owned().into_boxed_str())],
            _ => ELEMENTS.to_vec(),
        };
        let mut last = Error::unavailable("no hardware H.264 encoder in GStreamer");
        for element in candidates {
            if gst::ElementFactory::find(element).is_none()
                || (element == "vulkanh264enc" && chosen.is_none() && !vulkan_encodes())
            {
                continue;
            }
            match Self::open(element, config, gop) {
                Ok(encoder) => {
                    tracing::info!(element, "GStreamer H.264 encoder opened");
                    return Ok(encoder);
                }
                Err(error) => {
                    tracing::debug!(element, %error, "GStreamer H.264 encoder did not open");
                    last = error;
                }
            }
        }
        Err(last)
    }

    fn open(element: &'static str, config: Config, gop: u32) -> Result<Self> {
        let unavailable = |what: &str| Error::unavailable(format!("{element}: {what}"));
        let caps = gst::Caps::builder("video/x-raw")
            .field("format", "NV12")
            .field("width", config.width as i32)
            .field("height", config.height as i32)
            .field("framerate", gst::Fraction::new(config.fps as i32, 1))
            .build();
        let source = app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .is_live(true)
            .do_timestamp(false)
            .build();
        // A picture the encoder has not taken is dropped, not queued: the caller paces by what comes out.
        source.set_property("max-buffers", 2u64);
        source.set_property_from_str("leaky-type", "downstream");
        let encoder = gst::ElementFactory::make(element)
            .build()
            .map_err(|_| unavailable("missing"))?;
        configure(element, &encoder, config, gop);
        // Baseline for the camera, Main for the screen; constrained-baseline also takes the Main pictures' place
        // where an encoder offers nothing else, as viewers decode both.
        let profile = match config.profile {
            Profile::Baseline => "constrained-baseline",
            Profile::Main => "main",
            Profile::High => "high",
        };
        let profiles =
            gst::List::new([profile, "constrained-baseline", "baseline", "main", "high"]);
        let filter = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-h264")
                    .field("profile", profiles)
                    .build(),
            )
            .build()
            .map_err(|_| unavailable("no capsfilter"))?;
        let parse = gst::ElementFactory::make("h264parse")
            .property("config-interval", -1i32)
            .build()
            .map_err(|_| unavailable("no h264parse"))?;
        let sink = app::AppSink::builder()
            .caps(
                &gst::Caps::builder("video/x-h264")
                    .field("stream-format", "byte-stream")
                    .field("alignment", "au")
                    .build(),
            )
            .sync(false)
            .max_buffers(8)
            .build();
        sink.set_property("enable-last-sample", false);
        // The Vulkan encoder takes pictures in GPU memory only.
        let upload = if element == "vulkanh264enc" {
            Some(
                gst::ElementFactory::make("vulkanupload")
                    .build()
                    .map_err(|_| unavailable("no vulkanupload"))?,
            )
        } else {
            None
        };
        let mut chain: Vec<&gst::Element> = vec![source.upcast_ref()];
        chain.extend(upload.as_ref());
        chain.extend([&encoder, &filter, &parse, sink.upcast_ref()]);
        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many(chain.iter().copied())
            .map_err(|_| unavailable("pipeline"))?;
        gst::Element::link_many(chain.iter().copied())
            .map_err(|_| unavailable("does not take NV12 at this size or profile"))?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| unavailable("did not start"))?;
        let encoder_ok = Self {
            pipeline,
            source,
            sink,
            encoder,
            element,
            size: config.width as usize * config.height as usize * 3 / 2,
        };
        encoder_ok.check_bus()?;
        Ok(encoder_ok)
    }

    /// An error on the pipeline's bus (a GPU session that failed) ends this encoder.
    fn check_bus(&self) -> Result<()> {
        let Some(bus) = self.pipeline.bus() else {
            return Ok(());
        };
        while let Some(message) = bus.pop() {
            if let gst::MessageView::Error(error) = message.view() {
                return Err(Error::failed(format!(
                    "{}: {}",
                    self.element,
                    error.error()
                )));
            }
        }
        Ok(())
    }

    pub(super) fn set_bitrate(&mut self, bitrate: u32) -> Result<()> {
        // GStreamer's NVENC elements do not flag the rate as changeable while playing, but take a new one on the next
        // picture (they reconfigure the session when `bitrate` changes, gstnvh264encoder.cpp `bitrate_updated`).
        let mutable = self.element.starts_with("nv")
            || self
                .encoder
                .find_property("bitrate")
                .is_some_and(|property| property.flags().contains(gst::PARAM_FLAG_MUTABLE_PLAYING));
        if !mutable {
            return Err(Error::unavailable(
                "the encoder's rate is fixed while it runs",
            ));
        }
        let kbps = (bitrate / 1000).max(1);
        // The VA and NVENC elements take kbit/s as a u32; x264enc as a u32 too.
        self.encoder.set_property("bitrate", kbps);
        Ok(())
    }

    /// Encodes one tight NV12 picture captured `at` after the stream's origin, and returns an access unit when one is
    /// ready (this picture's, or an earlier one's).
    pub(super) fn encode(
        &mut self,
        nv12: &[u8],
        force_keyframe: bool,
        at: Duration,
    ) -> Result<Option<Output>> {
        if nv12.len() != self.size {
            return Err(Error::invalid("hardware encoder input has the wrong size"));
        }
        self.check_bus()?;
        let mut buffer = gst::Buffer::from_slice(nv12.to_vec());
        {
            let buffer = buffer
                .get_mut()
                .ok_or(Error::failed("buffer not writable"))?;
            buffer.set_pts(gst::ClockTime::from_nseconds(at.as_nanos() as u64));
        }
        if force_keyframe {
            // appsrc queues a serialized event with its pictures, so the next one is the keyframe.
            let event = gstreamer_video::DownstreamForceKeyUnitEvent::builder()
                .all_headers(true)
                .build();
            let _ = self.source.send_event(event);
        }
        self.source
            .push_buffer(buffer)
            .map_err(|_| Error::failed(format!("{}: refused a picture", self.element)))?;
        self.pull(OUTPUT_WAIT)
    }

    pub(super) fn take_pending_output(&mut self) -> Result<Option<Output>> {
        self.check_bus()?;
        self.pull(Duration::ZERO)
    }

    fn pull(&self, wait: Duration) -> Result<Option<Output>> {
        let Some(sample) = self
            .sink
            .try_pull_sample(gst::ClockTime::from_nseconds(wait.as_nanos() as u64))
        else {
            return Ok(None);
        };
        let buffer = sample
            .buffer()
            .ok_or(Error::failed("encoded sample without a buffer"))?;
        let map = buffer
            .map_readable()
            .map_err(|_| Error::failed("encoded buffer not readable"))?;
        Ok(Some(Output {
            data: map.as_slice().to_vec(),
            keyframe: !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT),
            // Encoders may shift their times (x264enc by 1000 hours, to keep decode times positive) and move the
            // segment with them; the running time is the picture's own.
            at: Duration::from_nanos(
                buffer
                    .pts()
                    .and_then(|pts| {
                        sample
                            .segment()?
                            .downcast_ref::<gst::ClockTime>()?
                            .to_running_time(pts)
                    })
                    .map_or(0, gst::ClockTime::nseconds),
            ),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::Content;

    /// Through x264enc, the GStreamer path any machine with the Ugly plugins has: the first picture is a keyframe that
    /// carries its parameter sets, a requested one is a keyframe too, and every output keeps its picture's time.
    #[test]
    fn pictures_come_out_as_annex_b_keyframes_on_request_with_their_times() {
        if gst::init().is_err() || gst::ElementFactory::find("x264enc").is_none() {
            return;
        }
        let config = Config {
            codec: crate::VideoCodec::H264,
            width: 320,
            height: 240,
            fps: 30,
            bitrate: 500_000,
            max_bytes: 1 << 20,
            profile: Profile::Main,
            content: Content::Screen,
        };
        let mut encoder = Encoder::open("x264enc", config, 60).expect("x264enc opens");
        let mut outputs = Vec::new();
        for index in 0..20u32 {
            let shade = (index * 10) as u8;
            let picture = vec![shade; 320 * 240 * 3 / 2];
            let at = Duration::from_millis(u64::from(index) * 33);
            outputs.extend(encoder.encode(&picture, index == 12, at).unwrap());
        }
        for _ in 0..20 {
            outputs.extend(encoder.pull(Duration::from_millis(50)).unwrap());
        }
        assert!(outputs.len() >= 15, "{} outputs", outputs.len());
        let first = &outputs[0];
        assert!(first.keyframe);
        let nal_types: Vec<u8> = first
            .data
            .windows(4)
            .filter(|w| w[..3] == [0, 0, 1])
            .map(|w| w[3] & 0x1f)
            .collect();
        assert!(
            nal_types.contains(&7) && nal_types.contains(&5),
            "{nal_types:?}"
        );
        let keyframes: Vec<_> = outputs
            .iter()
            .filter(|out| out.keyframe)
            .map(|out| out.at)
            .collect();
        assert!(
            keyframes.contains(&Duration::from_millis(12 * 33)),
            "{keyframes:?}"
        );
        assert!(outputs.windows(2).all(|pair| pair[0].at < pair[1].at));
    }
}
