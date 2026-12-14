//! Linux capture: the ScreenCast portal's picker chooses the screen or window, and GStreamer's `pipewiresrc` reads the
//! approved PipeWire stream and converts it to tightly packed BGRA for the share's encoder. The capture side of
//! Serein's `screen/linux.rs` and `screen/gstreamer.rs` (`crates/discord-voice`, MIT OR Apache-2.0) in its copy-based
//! (software) mode, without its encoders: this crate encodes the frames itself.

use super::SourceId;
use super::portal::{self, Portal};
use crate::{Error, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use gstreamer_video::{self as video, VideoFrameExt as _};
use std::os::fd::AsRawFd as _;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

/// The largest picture a stream may hand over: 8K BGRA.
const MAX_SOURCE_BYTES: usize = 7680 * 4320 * 4;
/// `pipewiresrc` repeats the last picture of a still source each second (`keepalive-time`), so a source silent for
/// longer than this has stopped.
const STALE: Duration = Duration::from_secs(5);
const UNAVAILABLE: &str =
    "Screen capture needs GStreamer with its PipeWire plugin (gst-plugin-pipewire)";

/// A captured picture: tightly packed BGRA, alpha ignored.
pub(crate) struct Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    /// When the stream handed the picture over: its RTP timestamp.
    pub at: Instant,
    /// Linux PipeWire capture delivers SDR BGRA frames.
    pub hdr: bool,
}

/// What the worker may try when a source stops delivering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stale {
    /// Check that the stream is still there.
    Repaint,
    /// The same, later.
    Reset,
}

/// The step due after `since_fresh` without a new frame when `taken` steps have already been taken.
pub(crate) fn stale_step(since_fresh: Duration, taken: u32) -> Option<Stale> {
    if since_fresh < STALE.saturating_mul(taken.saturating_add(1)) {
        return None;
    }
    Some(if taken == 0 {
        Stale::Repaint
    } else {
        Stale::Reset
    })
}

/// Ids at or above this name a source the desktop's picker already chose ([`pick`]); below it, a picker card.
const PICKED: u64 = 1 << 40;

/// The latest pick: its id and its portal session. Kept until another pick or [`forget_pick`], so the preview, the
/// stream and a restart of it (a quality change) all read the same choice without asking again. A running capture
/// holds the session too, so forgetting it ends the session only once nothing reads it.
static PICK: Mutex<Option<(SourceId, Arc<Mutex<Portal>>)>> = Mutex::new(None);

/// Shows the desktop's picker for a window, or for a screen, and keeps what was chosen; returns its id. Blocks until
/// the user answers; `cancel` closes a picker still open.
pub(crate) fn pick(window: bool, cancel: &AtomicBool) -> Result<SourceId> {
    static NEXT: AtomicU64 = AtomicU64::new(PICKED);
    let types = if window {
        portal::WINDOW
    } else {
        portal::MONITOR
    };
    // The cursor is drawn into the picture when the portal can; a share without it is not offered.
    let portal = zbus::block_on(Portal::open(types, true, cancel)).map_err(portal_error)?;
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = if window {
        SourceId::Window(number)
    } else {
        SourceId::Display(number)
    };
    *PICK.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, Arc::new(Mutex::new(portal))));
    Ok(id)
}

/// Lets go of the latest pick; its session ends once no capture reads it.
pub(crate) fn forget_pick() {
    PICK.lock().unwrap_or_else(|e| e.into_inner()).take();
}

pub(crate) fn is_picked(source: SourceId) -> bool {
    picked(source).is_some()
}

fn picked(source: SourceId) -> Option<Arc<Mutex<Portal>>> {
    PICK.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(id, _)| *id == source)
        .map(|(_, portal)| portal.clone())
}

fn portal_error(error: &'static str) -> Error {
    if error == portal::CANCELLED {
        Error::failed(error)
    } else {
        Error::unavailable(error)
    }
}

pub(crate) struct Capture {
    pipeline: gst::Pipeline,
    failed: Arc<AtomicBool>,
    portal: Arc<Mutex<Portal>>,
    /// The PipeWire connection `pipewiresrc` reads; closed after the pipeline stops.
    _remote: zbus::zvariant::OwnedFd,
}

impl Capture {
    pub(crate) fn hdr_capable(&self) -> bool {
        false
    }
    /// Shows the desktop's picker for `source` (a window for [`SourceId::Window`], a screen for
    /// [`SourceId::Display`]) and starts reading what was chosen. `want` is asked before each picture is copied, so a
    /// picture the consumer would drop costs no copy; `deliver` runs on GStreamer's streaming thread. `cancel` closes
    /// a picker that is still open.
    pub(crate) fn start(
        source: SourceId,
        cursor: bool,
        fps: u32,
        cancel: &AtomicBool,
        want: impl Fn() -> bool + Send + Sync + 'static,
        deliver: impl FnMut(Frame) + Send + 'static,
        on_closed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        gst::init().map_err(|_| Error::unavailable(UNAVAILABLE))?;
        let types = match source {
            SourceId::Window(_) => portal::WINDOW,
            SourceId::Display(_) => portal::MONITOR,
        };
        let portal = match source {
            SourceId::Window(number) | SourceId::Display(number) if number >= PICKED => {
                picked(source).ok_or(Error::unavailable("The chosen window or screen is gone"))?
            }
            _ => Arc::new(Mutex::new(
                zbus::block_on(Portal::open(types, cursor, cancel)).map_err(portal_error)?,
            )),
        };
        // Each pipeline reads through a PipeWire connection of its own, within the same approved session.
        let (remote, node_id, pipewire_serial) = {
            let portal = portal.lock().unwrap_or_else(|e| e.into_inner());
            let remote = zbus::block_on(portal.open_remote(cancel)).map_err(portal_error)?;
            (remote, portal.node_id, portal.pipewire_serial)
        };

        let pipewire = gst::ElementFactory::make("pipewiresrc")
            .build()
            .map_err(|_| Error::unavailable(UNAVAILABLE))?;
        pipewire.set_property("fd", remote.as_raw_fd());
        match pipewire_serial.filter(|_| pipewire.find_property("target-object").is_some()) {
            Some(serial) => pipewire.set_property("target-object", serial.to_string()),
            None => pipewire.set_property("path", node_id.to_string()),
        }
        pipewire.set_property("do-timestamp", true);
        // A still desktop delivers nothing; one repeat a second keeps the stale check quiet.
        pipewire.set_property("keepalive-time", 1000i32);
        pipewire.set_property("min-buffers", 2i32);
        pipewire.set_property("max-buffers", 4i32);

        // Some portals send no pixel aspect; listing 1/1 first stops pipewiresrc fixating 1/2147483647. The rate is
        // cut before the conversion, so a 144 Hz screen costs a 60 fps share no more than 60 conversions.
        let description = format!(
            "capsfilter caps=\"video/x-raw(ANY),width=[1,7680],height=[1,4320],pixel-aspect-ratio={{1/1,[1/2147483647,2147483647/1]}}\" ! \
             queue max-size-buffers=1 max-size-bytes={MAX_SOURCE_BYTES} max-size-time=0 leaky=downstream ! \
             videorate drop-only=true max-rate={fps} ! videoconvert ! video/x-raw,format=BGRx ! \
             appsink name=frames sync=false async=false max-buffers=1 drop=true enable-last-sample=false wait-on-eos=false",
            fps = fps.max(1)
        );
        let bin = gst::parse::bin_from_description(&description, true)
            .map_err(|_| Error::unavailable(UNAVAILABLE))?;
        let pipeline = gst::Pipeline::new();
        // pipewiresrc's clock does not advance on some portals, which would hold every live picture after the first.
        pipeline.use_clock(Some(&gst::SystemClock::obtain()));
        pipeline
            .add_many([&pipewire, bin.upcast_ref()])
            .map_err(|_| Error::unavailable(UNAVAILABLE))?;
        pipewire
            .link(&bin)
            .map_err(|_| Error::unavailable(UNAVAILABLE))?;

        let failed = Arc::new(AtomicBool::new(false));
        let on_closed = Arc::new(on_closed);
        let bus = pipeline.bus().ok_or(Error::unavailable(UNAVAILABLE))?;
        bus.set_sync_handler({
            let failed = failed.clone();
            let on_closed = on_closed.clone();
            move |_, message| {
                if matches!(
                    message.view(),
                    gst::MessageView::Error(_) | gst::MessageView::Eos(_)
                ) && !failed.swap(true, Ordering::AcqRel)
                {
                    on_closed();
                }
                gst::BusSyncReply::Drop
            }
        });

        let sink = bin
            .by_name("frames")
            .and_then(|sink| sink.downcast::<app::AppSink>().ok())
            .ok_or(Error::unavailable(UNAVAILABLE))?;
        let deliver = Mutex::new(deliver);
        sink.set_callbacks(
            app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let at = Instant::now();
                    if !want() {
                        return Ok(gst::FlowSuccess::Ok);
                    }
                    if let Some(frame) = copy(&sample, at) {
                        (deliver.lock().unwrap_or_else(|e| e.into_inner()))(frame);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| Error::unavailable(UNAVAILABLE))?;
        Ok(Self {
            pipeline,
            failed,
            portal,
            _remote: remote,
        })
    }

    pub(crate) fn pump_events(&self) {}

    /// Whether the stream still runs: the desktop did not end the session and the pipeline did not fail.
    pub(crate) fn is_source_alive(&self) -> bool {
        !self.failed.load(Ordering::Acquire)
            && !self
                .portal
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_closed()
    }

    /// A stream that stopped delivering has nothing to repaint: it is alive as long as its session is.
    pub(crate) fn refresh(&self, step: Stale) -> bool {
        let _ = step;
        self.is_source_alive()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Joins the streaming threads before the remote and the portal session go.
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// The sample's picture, rows packed tight.
fn copy(sample: &gst::Sample, at: Instant) -> Option<Frame> {
    let info = video::VideoInfo::from_caps(sample.caps()?).ok()?;
    if info.format() != video::VideoFormat::Bgrx {
        return None;
    }
    let buffer = sample.buffer()?;
    let frame = video::VideoFrameRef::from_buffer_ref_readable(buffer, &info).ok()?;
    let (width, height) = (info.width(), info.height());
    let row = width as usize * 4;
    let stride = usize::try_from(frame.plane_stride()[0]).ok()?;
    let plane = frame.plane_data(0).ok()?;
    if width == 0 || height == 0 || stride < row || row * height as usize > MAX_SOURCE_BYTES {
        return None;
    }
    let mut data = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        data.extend_from_slice(plane.get(y * stride..y * stride + row)?);
    }
    Some(Frame {
        width,
        height,
        data,
        at,
        hdr: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_source_is_stale_only_well_after_its_keepalive() {
        assert_eq!(stale_step(Duration::from_secs(2), 0), None);
        assert_eq!(stale_step(STALE, 0), Some(Stale::Repaint));
        assert_eq!(stale_step(STALE, 1), None);
        assert_eq!(stale_step(STALE * 2, 1), Some(Stale::Reset));
    }
}
