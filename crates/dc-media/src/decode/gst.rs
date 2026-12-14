//! H.264, HEVC, VP8 and VP9 video files on Linux, through GStreamer. H.264 goes to FFmpeg's decoder (`avdec_h264`,
//! gst-libav), which decodes on several threads: about twice openh264's pace on a 1080p60 clip, which is what a seek
//! waits for between the keyframe and its target. (VA-API was slower there: each picture must come back from the GPU
//! to be drawn.) The other codecs go to `decodebin`, which picks the highest-ranked decoder: VA-API or NVDEC when its
//! plugin is installed, FFmpeg's or libvpx's otherwise. Access units go in through an appsrc stamped with their times;
//! NV12 pictures come out of an appsink with the same times, in presentation order. After Serein's
//! `platform/src/video/live_gst.rs` (MIT OR Apache-2.0).

use super::{Backend, VideoCodec, VodConfig};
use crate::{Error, Layout, Picture, Result, picture::pack_plane};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use gstreamer_video::{self as video, VideoFrameExt as _};
use std::time::Duration;

/// How long the end of a file may take to drain.
const DRAIN_WAIT: Duration = Duration::from_secs(2);
/// The largest picture taken: 8K.
const MAX_PIXELS: u64 = 7680 * 4320;

pub(super) struct GstDecoder {
    pipeline: gst::Pipeline,
    source: app::AppSrc,
    sink: app::AppSink,
    codec: VideoCodec,
}

impl Drop for GstDecoder {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn caps(config: &VodConfig) -> Option<gst::Caps> {
    let mut caps = match config.codec {
        VideoCodec::H264 => gst::Caps::builder("video/x-h264")
            .field("stream-format", "byte-stream")
            .field("alignment", "au"),
        VideoCodec::Hevc => gst::Caps::builder("video/x-h265")
            .field("stream-format", "byte-stream")
            .field("alignment", "au"),
        VideoCodec::Vp8 => gst::Caps::builder("video/x-vp8"),
        VideoCodec::Vp9 => gst::Caps::builder("video/x-vp9"),
        VideoCodec::Av1 => return None,
    };
    if let (Some(width), Some(height)) = (config.width, config.height) {
        caps = caps
            .field("width", width as i32)
            .field("height", height as i32);
    }
    Some(caps.build())
}

impl GstDecoder {
    pub(super) fn open_with_hardware(config: &VodConfig, _prefer_hardware: bool) -> Result<Self> {
        Self::open(config)
    }

    pub(super) fn open(config: &VodConfig) -> Result<Self> {
        if config.codec == VideoCodec::Av1 {
            return Err(Error::Unsupported("this codec through GStreamer"));
        }
        gst::init().map_err(|_| Error::unavailable("GStreamer is unavailable"))?;
        if config.codec == VideoCodec::H264 && gst::ElementFactory::find("avdec_h264").is_none() {
            return Err(Error::unavailable("H.264: no avdec_h264 (gst-libav)"));
        }
        let caps = caps(config).ok_or(Error::Unsupported("this codec through GStreamer"))?;
        let unavailable =
            |what: &str| Error::unavailable(format!("{}: {what}", config.codec.label()));
        let source = app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .build();
        // The caller feeds at its own pace; a full queue blocks it briefly rather than dropping a reference picture.
        source.set_property("max-buffers", 8u64);
        source.set_property("block", true);
        let decode = match config.codec {
            VideoCodec::H264 => gst::ElementFactory::make("avdec_h264")
                .build()
                .map_err(|_| unavailable("no avdec_h264"))?,
            _ => gst::ElementFactory::make("decodebin")
                .build()
                .map_err(|_| unavailable("no decodebin"))?,
        };
        let convert = gst::ElementFactory::make("videoconvert")
            .build()
            .map_err(|_| unavailable("no videoconvert"))?;
        let sink = app::AppSink::builder()
            .caps(
                &gst::Caps::builder("video/x-raw")
                    .field("format", "NV12")
                    .build(),
            )
            .sync(false)
            .max_buffers(16)
            .build();
        sink.set_property("enable-last-sample", false);
        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many([source.upcast_ref(), &decode, &convert, sink.upcast_ref()])
            .map_err(|_| unavailable("pipeline"))?;
        source
            .link(&decode)
            .map_err(|_| unavailable("the decoder refused it"))?;
        convert
            .link(&sink)
            .map_err(|_| unavailable("no NV12 conversion"))?;
        if config.codec == VideoCodec::H264 {
            decode
                .link(&convert)
                .map_err(|_| unavailable("no conversion from the decoder"))?;
        } else {
            // decodebin adds its output pad once it knows the stream.
            let target = convert.downgrade();
            decode.connect_pad_added(move |_, pad| {
                if let Some(convert) = target.upgrade()
                    && let Some(sink) = convert.static_pad("sink")
                    && !sink.is_linked()
                {
                    let _ = pad.link(&sink);
                }
            });
        }
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| unavailable("did not start"))?;
        let decoder = Self {
            pipeline,
            source,
            sink,
            codec: config.codec,
        };
        decoder.check_bus()?;
        Ok(decoder)
    }

    pub(super) fn backend(&self) -> Backend {
        // Which decoder decodebin chose shows only once the stream's caps are known; a hardware one is named so.
        let hardware = self
            .pipeline
            .iterate_recurse()
            .into_iter()
            .flatten()
            .any(|element| {
                element.factory().is_some_and(|factory| {
                    let name = factory.name();
                    name.starts_with("va") || name.starts_with("nv") || name.starts_with("vaapi")
                })
            });
        if hardware {
            Backend::Hardware
        } else {
            Backend::Software
        }
    }

    pub(super) fn backend_name(&self) -> &'static str {
        match self.codec {
            VideoCodec::H264 => "GStreamer H.264 (FFmpeg)",
            VideoCodec::Hevc => "GStreamer HEVC",
            VideoCodec::Vp8 => "GStreamer VP8",
            VideoCodec::Vp9 => "GStreamer VP9",
            VideoCodec::Av1 => "GStreamer",
        }
    }

    fn check_bus(&self) -> Result<()> {
        let Some(bus) = self.pipeline.bus() else {
            return Ok(());
        };
        while let Some(message) = bus.pop() {
            if let gst::MessageView::Error(error) = message.view() {
                return Err(Error::failed(format!(
                    "{}: {}",
                    self.codec.label(),
                    error.error()
                )));
            }
        }
        Ok(())
    }

    pub(super) fn decode_vod(
        &mut self,
        packet: &[u8],
        pts_100ns: i64,
        is_keyframe: bool,
    ) -> Result<Vec<(i64, Picture)>> {
        self.check_bus()?;
        let mut buffer = gst::Buffer::from_slice(packet.to_vec());
        {
            let buffer = buffer
                .get_mut()
                .ok_or(Error::failed("buffer not writable"))?;
            buffer.set_pts(gst::ClockTime::from_nseconds(
                (pts_100ns.max(0) as u64).saturating_mul(100),
            ));
            if !is_keyframe {
                buffer.set_flags(gst::BufferFlags::DELTA_UNIT);
            }
        }
        self.source
            .push_buffer(buffer)
            .map_err(|_| Error::failed(format!("{}: refused a picture", self.codec.label())))?;
        // The pictures decoded so far, without waiting for this one: a decoder on several threads gives a picture a few
        // inputs after it went in, so waiting on each would hold the caller to one thread's pace. Those held back come
        // out on later inputs, or when the stream is drained.
        let mut out = Vec::new();
        while let Some(picture) = self.pull(Duration::ZERO)? {
            out.push(picture);
        }
        Ok(out)
    }

    pub(super) fn drain_eos(&mut self) -> Result<Vec<(i64, Picture)>> {
        let _ = self.source.end_of_stream();
        let mut out = Vec::new();
        while let Some(picture) = self.pull(DRAIN_WAIT)? {
            out.push(picture);
        }
        Ok(out)
    }

    /// A seek: pictures in flight are dropped and the decoder waits for the next keyframe.
    pub(super) fn flush(&mut self) -> Result<()> {
        let flushed = self.pipeline.send_event(gst::event::FlushStart::new())
            && self.pipeline.send_event(gst::event::FlushStop::new(true));
        if !flushed {
            return Err(Error::failed("the decoder did not flush"));
        }
        Ok(())
    }

    fn pull(&self, wait: Duration) -> Result<Option<(i64, Picture)>> {
        let Some(sample) = self
            .sink
            .try_pull_sample(gst::ClockTime::from_nseconds(wait.as_nanos() as u64))
        else {
            self.check_bus()?;
            return Ok(None);
        };
        let info = video::VideoInfo::from_caps(
            sample
                .caps()
                .ok_or(Error::failed("a decoded picture without caps"))?,
        )
        .map_err(|_| Error::failed("decoded picture caps"))?;
        let buffer = sample
            .buffer()
            .ok_or(Error::failed("a decoded picture without a buffer"))?;
        let pts = buffer
            .pts()
            .and_then(|pts| {
                sample
                    .segment()?
                    .downcast_ref::<gst::ClockTime>()?
                    .to_running_time(pts)
            })
            .map_or(0, |time| (time.nseconds() / 100) as i64);
        let picture =
            nv12(buffer, &info).ok_or(Error::failed("a decoded picture out of bounds"))?;
        Ok(Some((pts, picture)))
    }
}

/// The NV12 frame's planes, rows packed tight.
fn nv12(buffer: &gst::BufferRef, info: &video::VideoInfo) -> Option<Picture> {
    let (width, height) = (info.width(), info.height());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    let frame = video::VideoFrameRef::from_buffer_ref_readable(buffer, info).ok()?;
    let strides = frame.plane_stride();
    let mut data = Vec::with_capacity(Layout::Nv12.len(width, height)?);
    pack_plane(
        &mut data,
        frame.plane_data(0).ok()?,
        usize::try_from(strides[0]).ok()?,
        width as usize,
        height as usize,
    )?;
    pack_plane(
        &mut data,
        frame.plane_data(1).ok()?,
        usize::try_from(strides[1]).ok()?,
        width.div_ceil(2) as usize * 2,
        height.div_ceil(2) as usize,
    )?;
    Picture::nv12(width, height, data)
}
