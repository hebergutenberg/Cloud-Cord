//! Video of the call and Go Live streams: the camera button, the pictures `dc-voice` decodes, and the life of a stream
//! (gateway ops 18 to 22 and the four `STREAM_*` dispatches, then the stream's own voice connection).
//!
//! Pictures are kept as the latest one per (user, source). The sink runs on decoder threads, stores and wakes a task on
//! the UI side, which converts the new picture on a worker and repaints when it is ready: every picture of a 60 fps
//! stream can be shown, as soon as it is decoded.

use super::Root;
use super::video_tiles::{
    Cover, Key, ShownSizes, Slots, Spare, TileBounds, bgra_fitted, mirror_rows, mirrored,
};
use crate::net::Request;
use dc_proto::op::Op;
use dc_voice::{
    RemoteFrame, StreamControls, StreamEvent, StreamSource, VideoSource,
    streams::{self, Dispatch, EndReason, Role, StreamKey, StreamStatus, StreamUpdate, Tracker},
};
use gpui::{Context, RenderImage};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;
use tracing::{debug, info, warn};

/// The body of the Camera Unavailable alert: the official text when no camera was found (`bhqSWl`), otherwise what
/// went wrong, so a camera which is listed but would not open is not reported as missing.
fn camera_failure_text(reason: &str) -> String {
    if reason == dc_media::camera::NOT_FOUND {
        dc_intl::tr("Uh oh, we can't detect any camera.").to_owned()
    } else {
        reason.to_owned()
    }
}

/// How often the picture task looks whether the call is still there when no picture wakes it.
///
/// It used to poll for pictures every 33 ms instead. gpui's timers on Windows run on thread-pool timers at the 15.6 ms
/// system tick, so that poll came every 47 ms: about 21 repaints a second, unevenly spaced, whatever the stream sent.
const IDLE_CHECK: Duration = Duration::from_millis(250);
/// Follow-up delay after leaving a call or stopping the last stream so asynchronously stopping capture, encoder, and
/// decoder threads have exited before a final scratch/DXGI/heap trim runs.
const MEDIA_RECLAIM_FOLLOWUP: Duration = Duration::from_millis(1500);
/// A capture-only stream (the harness's `stream start`) ends by itself after this long.
#[cfg(feature = "capture")]
const HARNESS_STREAM_LIMIT: Duration = Duration::from_secs(10);
/// The lowest settings of the synthetic source: a 320 x 180 pattern at 5 frames a second.
#[cfg(feature = "capture")]
const HARNESS_SOURCE: (u32, u32, u32, u32) = (320, 180, 5, 150_000);

/// `<width>x<height>@<fps>:<seconds>`, each within what a share may be.
#[cfg(feature = "capture")]
fn synthetic_spec(text: &str) -> Option<(u32, u32, u32, u64)> {
    let (size, rest) = text.split_once('@')?;
    let (width, height) = size.split_once('x')?;
    let (fps, seconds) = rest.split_once(':')?;
    let (width, height) = (width.parse::<u32>().ok()?, height.parse::<u32>().ok()?);
    let (fps, seconds) = (fps.parse::<u32>().ok()?, seconds.parse::<u64>().ok()?);
    ((160..=3840).contains(&width)
        && (90..=2160).contains(&height)
        && (1..=60).contains(&fps)
        && (1..=120).contains(&seconds))
    .then_some((width, height, fps, seconds))
}

/// Whether the capture build was told to leave a new picture's frame to the view's notify and to trim under a shown
/// picture, as before each picture woke its window (`CLOUDCORD_PERF_LEGACY=stream-wake`).
fn stream_wake_legacy() -> bool {
    #[cfg(feature = "capture")]
    {
        crate::perf::legacy("stream-wake")
    }
    #[cfg(not(feature = "capture"))]
    false
}

/// A source's latest picture: its sequence number, the picture and the colour its stream declares.
type Latest = (u64, Arc<dc_media::Picture>, dc_media::Colour);

/// The latest picture of every source, written by decoder threads, with a sequence number per picture.
#[derive(Default)]
pub(super) struct Frames {
    latest: Mutex<HashMap<Key, Latest>>,
    /// Pictures each source delivered so far and when the last one came, for the tile health log.
    arrived: Mutex<HashMap<Key, (u64, std::time::Instant)>>,
    dirty: AtomicBool,
    /// Rejects late frames from asynchronously stopping decoder threads after a call ends.
    stopped: AtomicBool,
    seen: AtomicU64,
    /// Wakes the picture task. A wake with nobody waiting is kept for the next wait, so none is lost.
    wake: tokio::sync::Notify,
}

impl Frames {
    fn store(&self, frame: RemoteFrame) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let seq = self.seen.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(feature = "capture")]
        if matches!(frame.source, VideoSource::Stream(_)) {
            super::stream_probe::stored(seq);
        }
        {
            let mut arrived = self.arrived.lock().unwrap_or_else(|e| e.into_inner());
            let entry = arrived
                .entry((frame.user, frame.source))
                .or_insert((0, std::time::Instant::now()));
            entry.0 += 1;
            entry.1 = std::time::Instant::now();
        }
        latest.insert(
            (frame.user, frame.source),
            (seq, Arc::new(frame.picture), frame.colour),
        );
        drop(latest);
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }

    /// Until a picture arrives or `idle` ends, whichever is first.
    async fn arrival(&self, idle: impl std::future::Future<Output = ()>) {
        let mut woken = std::pin::pin!(self.wake.notified());
        let mut idle = std::pin::pin!(idle);
        std::future::poll_fn(|cx| {
            if woken.as_mut().poll(cx).is_ready() || idle.as_mut().poll(cx).is_ready() {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    }

    /// The size of the latest picture of a source.
    fn size_of(&self, key: &Key) -> Option<(u32, u32)> {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|(_, picture, _)| (picture.width, picture.height))
    }

    /// Wakes the picture task as a new picture would.
    fn poke(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }

    /// A picture arrived since the last call.
    fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub(super) fn reset_for_call(&self) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        self.stopped.store(false, Ordering::Release);
        latest.clear();
        let mut arrived = self.arrived.lock().unwrap_or_else(|e| e.into_inner());
        arrived.clear();
        drop(arrived);
        drop(latest);
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }

    pub(super) fn stop_and_clear(&self) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        self.stopped.store(true, Ordering::Release);
        latest.clear();
        latest.shrink_to_fit();
        let mut arrived = self.arrived.lock().unwrap_or_else(|e| e.into_inner());
        arrived.clear();
        arrived.shrink_to_fit();
        drop(arrived);
        drop(latest);
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }

    pub(super) fn clear(&self) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        latest.clear();
        latest.shrink_to_fit();
        let mut arrived = self.arrived.lock().unwrap_or_else(|e| e.into_inner());
        arrived.clear();
        arrived.shrink_to_fit();
        drop(arrived);
        drop(latest);
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }

    /// The pictures `slots` has no image of yet, newest only, except those of sources `paused` holds; each is marked
    /// as converting.
    fn pending(
        &self,
        slots: &mut Slots<Arc<RenderImage>>,
        paused: impl Fn(&Key) -> bool,
        now: std::time::Instant,
    ) -> Vec<(Key, u64, Arc<dc_media::Picture>, dc_media::Colour)> {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(key, (seq, ..))| !paused(key) && slots.wanted(**key, *seq, now))
            .map(|(key, (seq, picture, colour))| (*key, *seq, picture.clone(), *colour))
            .collect()
    }

    /// Pictures each source delivered so far, and when its last one came.
    fn arrivals(&self) -> Vec<(Key, u64, std::time::Instant)> {
        self.arrived
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(key, (count, at))| (*key, *count, *at))
            .collect()
    }

    /// Forgets the pictures of sources `keep` rejects (a camera that went off must not flash its last picture).
    fn retain(&self, keep: impl Fn(&Key) -> bool) {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|key, _| keep(key));
        self.arrived
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|key, _| keep(key));
    }

    /// The picture a tile paints.
    #[cfg(test)]
    fn latest(&self, user: u64, source: VideoSource) -> Option<Arc<dc_media::Picture>> {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(user, source))
            .map(|(_, picture, _)| picture.clone())
    }
}

/// `allowMultiple` of `watchStream`: asked for, or two streams of others are watched already.
fn allows_multiple(forced: bool, others_watched: usize) -> bool {
    forced || others_watched >= 2
}

/// Watchers have an error on their video tile. A failed sender loses that
/// tile, so surface the error after removing it. A stopped share stays quiet.
fn share_error_message(
    role: Role,
    previous: StreamStatus,
    ended: EndReason,
) -> Option<&'static str> {
    if role != Role::Send || ended != EndReason::Failed {
        return None;
    }
    match previous {
        StreamStatus::Starting | StreamStatus::Connecting => Some(dc_intl::t("0jrNET")),
        StreamStatus::Live | StreamStatus::Paused => Some(dc_intl::t("GFr0GR")),
        StreamStatus::Ended(_) => None,
    }
}

/// One stream this client sends or watches.
struct Live {
    generation: u64,
    tracker: Tracker,
    controls: StreamControls,
    /// What a sender captures; kept so that a stream moved to another server captures again.
    source: Option<StreamSource>,
    /// A connection was started: a later join replaces it.
    connected: bool,
    /// The delay before a lost connection is tried again (module 921747 `tK`: 1 to 10 seconds).
    retry: dc_gateway::backoff::Backoff,
    last: StreamUpdate,
    /// What the picker chose, for the panel row and the tile's badge.
    started: Option<Started>,
    /// What a watched stream says it sends at most (`StreamEvent::Quality`).
    remote_quality: Option<(Option<u32>, u32)>,
    /// Module 773262: DAVE MLS stream epoch authenticator (`StreamEvent::Live { privacy_code }`).
    privacy_code: Option<String>,
    /// The watched picture has a stream id (`StreamEvent::Video`, `RTC_CONNECTION_VIDEO`): the tile waits for its
    /// first frame behind the spinner rather than blank.
    video_known: bool,
}

static STREAM_GENERATION: AtomicU64 = AtomicU64::new(0);

/// `tK()` of module 921747: `new Backoff(1e3, 1e4)`, the reconnect delay of an RTC connection.
fn stream_backoff() -> dc_gateway::backoff::Backoff {
    dc_gateway::backoff::Backoff::new(Duration::from_secs(1), Duration::from_secs(10))
}

/// What a stream we send was started with.
#[derive(Clone, Debug)]
pub(super) struct Started {
    pub name: String,
    pub info: dc_media::screen::Source,
    pub quality: (dc_media::screen::Resolution, u32),
    pub icon: Option<Arc<RenderImage>>,
}

/// What the call view needs of a stream: its state and, for ours, what it was started with.
#[derive(Clone, Debug)]
pub(super) struct StreamInfo {
    pub role: Role,
    /// The text of the quality pill (`720P 30FPS`, `SOURCE 60FPS`): what we send, or what the watched stream says.
    pub label: Option<String>,
    pub name: Option<String>,
    pub icon: Option<Arc<RenderImage>>,
    /// Who watches the stream (`getViewerIds`).
    pub viewer_ids: Vec<u64>,
}

struct PendingRestart {
    key: StreamKey,
    source: StreamSource,
    started: Started,
    focus: Option<(u64, super::video_tiles::TileKind)>,
}

#[derive(Default)]
pub(super) struct Video {
    frames: Arc<Frames>,
    /// The gpui image of every source's latest picture.
    pub(super) images: Slots<Arc<RenderImage>>,
    /// Where the views drew each source lately, so a picture is uploaded no larger than they need.
    pub(super) shown: std::cell::RefCell<ShownSizes>,
    /// The main window's device pixels per logical pixel, as of its last frame.
    pub(super) scale: std::cell::Cell<f32>,
    /// Sources a view now draws larger than their image was made for: their latest picture is converted again.
    regrow: std::cell::RefCell<std::collections::HashSet<Key>>,
    pumping: bool,
    streams: HashMap<StreamKey, Live>,
    /// Owners whose streams we started watching in this call, kept across server-side `STREAM_DELETE`
    /// ordering races until `VOICE_STATE_UPDATE` confirms the stream ended.
    watched_owners: std::collections::HashSet<u64>,
    /// Owners whose stream this account stopped watching by hand: a DM call does not watch them again on its own
    /// until they stop streaming.
    unwatched_by_hand: std::collections::HashSet<u64>,
    /// A stream asked to be watched before this account's voice state of the call arrived (Watch Stream from
    /// outside the call): the owner and whether several were asked for. Sent once the state is there.
    pending_watch: Option<(u64, bool)>,
    /// Own stream queued to restart after Change Stream / Stream Quality / Share Stream Audio once `STREAM_DELETE`
    /// completes (or the short fallback timer fires).
    pending_restart: Option<PendingRestart>,
    /// The focused stream we watched, which its owner ended: `ApplicationStreamingStore` keeps it `ENDED` (module
    /// 616356 closes every other ended stream at once), and its tile says "This stream has ended." (module 566331)
    /// until Close Stream.
    pub(super) ended_focus: Option<StreamKey>,
    /// `ended_focus` failed instead of ending (`FAILED`): its tile is module 768088, kept while its owner still
    /// streams.
    pub(super) ended_failed: bool,
    /// Native main window handle (HWND as usize on Windows), cached for occlusion/minimize checks so video only pauses
    /// when minimized, hidden, or substantially covered by an opaque foreground window on the same monitor.
    main_hwnd: usize,
    /// The main window, which a new NV12 picture is presented in without a redraw (`Window::present_nv12`).
    main_window: Option<gpui::AnyWindowHandle>,
    /// Packed DXGI adapter LUID of the main window's GPU renderer, published to live Windows D3D11VA decoders.
    gpu_adapter_luid: Option<u64>,
    /// Video conversion was skipped on the last check because the window was minimized/occluded or preview paused.
    was_paused: bool,
    /// Previous `window.is_window_active()` value so returning focus immediately paints the latest decoded picture.
    last_window_active: bool,
    /// Pictures of each tile from arrival to screen, for the log.
    pub(super) health: std::cell::RefCell<super::video_health::Health>,
    /// What a resting opaque layer hides of the main window: set while the frame is built (`video_cover_frame`, User
    /// Settings), read when it is laid out.
    pub(super) cover: std::rc::Rc<std::cell::Cell<Option<Cover>>>,
    /// The cover of the frame before, which the tiles of this frame are judged by while it is built.
    last_cover: std::cell::Cell<Option<Cover>>,
    /// Where each source's call view tile was laid out in the main window, tagged by frame generation.
    tile_bounds: std::rc::Rc<std::cell::RefCell<TileBounds>>,
    /// The video source shown by the separate RTC debug window in its last frame, if any.
    pub(super) debug_preview: std::cell::Cell<Option<Key>>,
    /// Remote video is not decoded (`Controls::set_video_decode_paused`).
    decode_paused: bool,
    /// Own outgoing Go Live stream local preview readback is paused (`StreamControls::set_local_preview(false)`).
    own_preview_paused: bool,
    /// Each source's conversion buffers between conversions.
    spares: HashMap<Key, Spare>,
    /// The latest NV12 picture of each source the call view draws on the GPU (`Window::paint_nv12`), and the sequence
    /// number it is.
    pub(super) nv12: HashMap<Key, (u64, Arc<gpui::Nv12Frame>)>,
    /// The GPU surface of each source: its textures are reused from picture to picture.
    nv12_surfaces: HashMap<Key, u64>,
    /// When the call view last drew each source's NV12 picture.
    nv12_drawn: std::cell::RefCell<HashMap<Key, std::time::Instant>>,
    /// NV12 pictures presented without a redraw, shown by a redraw, and held back as unseen, since `nv12_tally_at`.
    nv12_tally: [u64; 3],
    nv12_tally_at: Option<std::time::Instant>,
    /// Sources whose new pictures wait on purpose, as of the last conversion pass: their tile is covered or no view
    /// drew them lately. The tile health log counts them as paused, not frozen.
    held: Vec<Key>,
    /// When a redraw was last asked for to learn whether a held source is still drawn somewhere (`PROBE_EVERY`).
    probed: HashMap<Key, std::time::Instant>,
    /// Monotonic token cancelling stale delayed post-call / post-stream memory reclaim timers.
    reclaim_generation: u64,
}

fn should_run_delayed_media_reclaim(
    scheduled_generation: u64,
    current_generation: u64,
    in_call: bool,
    active_streams: usize,
    require_no_call: bool,
) -> bool {
    scheduled_generation == current_generation
        && active_streams == 0
        && (!require_no_call || !in_call)
}

/// Whether our own outgoing screen share should schedule GPU->CPU NV12 readbacks for the local preview tile.
///
/// Returns `false` whenever the window is minimized/occluded, the client is unfocused with pause-preview enabled,
/// the user hid their own stream tile, or the tile already has a picture and is currently covered or not drawn —
/// unless an overlay, zoom minimap, or RTC debug preview window needs it.
fn should_read_own_stream_preview(
    pause_all: bool,
    pause_own: bool,
    own_hidden: bool,
    has_picture: bool,
    covered: bool,
    drawn_recently: bool,
    secondary_needed: bool,
) -> bool {
    if pause_all {
        return false;
    }
    if secondary_needed {
        return true;
    }
    if pause_own || own_hidden {
        return false;
    }
    !(has_picture && (covered || !drawn_recently))
}

/// A CPU-backed NV12 picture's bytes, shared with the decoded picture rather than copied.
struct PictureBytes(Arc<dc_media::Picture>);

impl AsRef<[u8]> for PictureBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.cpu_bytes().unwrap_or(&[])
    }
}

/// Safe adapter exposing a zero-copy `dc_media::SharedNv12Handle` to GPUI's DirectX renderer.
#[cfg(windows)]
struct SharedPicture(dc_media::SharedNv12Handle);

#[cfg(windows)]
impl gpui::SharedD3d11Nv12 for SharedPicture {
    fn device_id(&self) -> u64 {
        self.0.device_id()
    }

    fn adapter_luid(&self) -> u64 {
        self.0.adapter_luid()
    }

    fn pool_id(&self) -> u64 {
        self.0.pool_id()
    }

    fn slot_index(&self) -> u32 {
        self.0.slot_index()
    }

    fn texture_nt_handle(&self) -> usize {
        self.0.texture_nt_handle()
    }

    fn ready_fence_nt_handle(&self) -> usize {
        self.0.ready_fence_nt_handle()
    }

    fn release_fence_nt_handle(&self) -> usize {
        self.0.release_fence_nt_handle()
    }

    fn ready_value(&self) -> u64 {
        self.0.ready_value()
    }

    fn next_release_value(&self) -> u64 {
        self.0.next_release_value()
    }

    fn mark_released(&self, release_value: u64) {
        self.0.mark_released(release_value);
    }

    fn report_device_error(&self) {
        self.0.report_device_error();
    }

    fn to_cpu_nv12(&self) -> Option<Arc<[u8]>> {
        self.0.to_cpu_nv12()
    }
}

pub(crate) fn nv12_source(picture: Arc<dc_media::Picture>) -> gpui::Nv12Source {
    #[cfg(windows)]
    if let Some(shared) = picture.shared_nv12() {
        return gpui::Nv12Source::SharedD3d11(Arc::new(SharedPicture(shared.clone())));
    }
    gpui::Nv12Source::Cpu(Arc::new(PictureBytes(picture)))
}

/// Whether the call view draws decoded NV12 pictures on the GPU, which converts and scales them as it draws, rather
/// than converting each to BGRA on the CPU first. `CLOUDCORD_VIDEO_RGB` keeps the CPU path (for comparisons).
pub(crate) fn gpu_video() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| cfg!(windows) && std::env::var_os("CLOUDCORD_VIDEO_RGB").is_none())
}

/// A picture the GPU path takes: NV12 of even sizes, which every hardware decode is.
pub(crate) fn gpu_picture(picture: &dc_media::Picture) -> bool {
    picture.layout == dc_media::Layout::Nv12
        && picture.width.is_multiple_of(2)
        && picture.height.is_multiple_of(2)
        && picture.is_valid()
}

/// How long a draw of the call view keeps a source's NV12 pictures coming, as `SHOWN_FRESH` does for the others.
const NV12_FRESH: Duration = Duration::from_secs(2);

/// How often a source whose pictures wait because no view drew it lately asks for a redraw when a new picture comes.
/// A view that still shows it draws it then and its pictures flow again, so a tile never stays stale because the
/// views around it had nothing else to draw; one that shows it nowhere costs a redraw this often.
const PROBE_EVERY: Duration = Duration::from_secs(2);

/// Whether a held source may ask for a redraw now (`PROBE_EVERY`); if so, the time is noted in `probed`.
fn probe_due(
    probed: &mut HashMap<Key, std::time::Instant>,
    key: &Key,
    now: std::time::Instant,
) -> bool {
    let due = probed
        .get(key)
        .is_none_or(|at| now.saturating_duration_since(*at) >= PROBE_EVERY);
    if due {
        probed.insert(*key, now);
    }
    due
}

fn frame_size(frame: &image::Frame) -> gpui::Size<gpui::DevicePixels> {
    let (width, height) = frame.buffer().dimensions();
    gpui::size(
        gpui::DevicePixels(width as i32),
        gpui::DevicePixels(height as i32),
    )
}

fn edges(bounds: gpui::Bounds<gpui::Pixels>) -> (f32, f32, f32, f32) {
    (
        f32::from(bounds.left()),
        f32::from(bounds.top()),
        f32::from(bounds.right()),
        f32::from(bounds.bottom()),
    )
}

impl Video {
    /// The owners of the streams this client sends or watches (plus any recently ended server-side).
    pub(super) fn held_owners(&self) -> Vec<u64> {
        let mut owners: Vec<u64> = self.streams.keys().map(|key| key.owner()).collect();
        for owner in &self.watched_owners {
            if !owners.contains(owner) {
                owners.push(*owner);
            }
        }
        owners
    }

    pub(super) fn prune_watched_owners(&mut self, active_streamers: &[u64]) {
        self.watched_owners.retain(|owner| {
            active_streamers.contains(owner) || self.streams.keys().any(|k| k.owner() == *owner)
        });
    }

    pub(super) fn clear_watched_owners(&mut self) {
        self.watched_owners.clear();
    }

    pub(super) fn sending_stream_key(&self) -> Option<StreamKey> {
        self.streams
            .iter()
            .find(|(_, live)| live.last.role == Role::Send)
            .map(|(key, _)| *key)
    }

    /// Retains only sources accepted by `keep`, clearing CPU and GPU NV12 tracking for all others and returning their
    /// dropped BGRA images and NV12 surface ids for renderer cleanup.
    pub(super) fn retain_sources(
        &mut self,
        keep: impl Fn(&Key) -> bool,
    ) -> (Vec<Arc<RenderImage>>, Vec<u64>) {
        self.frames.retain(&keep);
        let images = self.images.retain(&keep);
        self.spares.retain(|key, _| keep(key));
        self.nv12.retain(|key, _| keep(key));
        let mut surfaces = Vec::new();
        self.nv12_surfaces.retain(|key, &mut surface| {
            if keep(key) {
                true
            } else {
                surfaces.push(surface);
                false
            }
        });
        self.nv12_drawn.borrow_mut().retain(|key, _| keep(key));
        self.probed.retain(|key, _| keep(key));
        self.tile_bounds.borrow_mut().retain(&keep);
        self.regrow.borrow_mut().retain(|key| keep(key));
        self.held.retain(|key| keep(key));
        if self.debug_preview.get().is_some_and(|key| !keep(&key)) {
            self.debug_preview.set(None);
        }
        (images, surfaces)
    }

    /// Drops every cached picture, image, NV12 surface, and per-tile tracking entry for `key`.
    pub(super) fn forget_source(&mut self, key: &Key) -> (Vec<Arc<RenderImage>>, Vec<u64>) {
        let dropped = self.retain_sources(|candidate| candidate != key);
        self.health.borrow_mut().forget(key);
        dropped
    }

    /// Clears NV12 state for sources whose latest picture is no longer eligible for the GPU NV12 path (e.g. odd
    /// dimensions or a non-NV12 format). Returns whether any active NV12 picture was removed and the dropped surface
    /// ids to release from the renderer.
    pub(super) fn prune_non_gpu_nv12(&mut self, gpu_keys: &[Key]) -> (bool, Vec<u64>) {
        let mut dropped_keys = Vec::new();
        self.nv12.retain(|key, _| {
            if gpu_keys.contains(key) {
                true
            } else {
                dropped_keys.push(*key);
                false
            }
        });
        let mut dropped_surfaces = Vec::new();
        self.nv12_surfaces.retain(|key, &mut surface| {
            if gpu_keys.contains(key) {
                true
            } else {
                dropped_surfaces.push(surface);
                false
            }
        });
        self.nv12_drawn
            .borrow_mut()
            .retain(|key, _| gpu_keys.contains(key));
        for key in &dropped_keys {
            self.probed.remove(key);
        }
        (!dropped_keys.is_empty(), dropped_surfaces)
    }

    /// `describe` for capture logs: pictures received so far and the streams with their status.
    #[cfg(feature = "capture")]
    pub(super) fn describe(&self) -> String {
        let mut streams: Vec<String> = self
            .streams
            .values()
            .map(|live| {
                format!(
                    "{:?}/{:?}/viewers={}",
                    live.last.role, live.last.status, live.last.viewers
                )
            })
            .collect();
        streams.sort();
        format!(
            "frames={} streams=[{}]",
            self.frames.seen.load(Ordering::Relaxed),
            streams.join(",")
        )
    }
}

/// `pauseSelfStreamPreviewWhenUnfocused` of `UnsyncedUserSettingsStore` (module 964404): on until switched off.
pub(super) fn pause_own_preview_unfocused() -> bool {
    crate::storage::get("UnsyncedUserSettingsStore")
        .and_then(|store| store.get("pauseSelfStreamPreviewWhenUnfocused")?.as_bool())
        .unwrap_or(true)
}

/// Harness only: frames of what an unfocused client draws.
#[cfg(feature = "capture")]
pub(super) static FAKE_UNFOCUSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Harness only: whether `dmcall fake-unfocused` is forcing the client unfocused.
pub(in crate::ui) fn is_fake_unfocused() -> bool {
    #[cfg(feature = "capture")]
    {
        FAKE_UNFOCUSED.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(feature = "capture"))]
    {
        false
    }
}

/// Whether no window of the client has the focus.
pub(super) fn client_unfocused(cx: &gpui::App) -> bool {
    if is_fake_unfocused() {
        return true;
    }
    cx.active_window().is_none()
}

/// Pure geometry check: whether `cover` hides at least 95% of `target`'s area.
fn rect_substantially_covers(target: (i32, i32, i32, i32), cover: (i32, i32, i32, i32)) -> bool {
    let tw = i64::from(target.2 - target.0);
    let th = i64::from(target.3 - target.1);
    if tw <= 0 || th <= 0 {
        return false;
    }
    let iw = i64::from(target.2.min(cover.2) - target.0.max(cover.0)).max(0);
    let ih = i64::from(target.3.min(cover.3) - target.1.max(cover.1)).max(0);
    iw * ih * 100 >= tw * th * 95
}

/// Whether a foreground window's extended styles and layered attributes represent an opaque occluder.
fn foreground_window_is_opaque(
    ex_style: u32,
    ws_ex_transparent: u32,
    ws_ex_layered: u32,
    layered_attrs: Option<(u8, u32)>,
    lwa_alpha: u32,
    lwa_colorkey: u32,
) -> bool {
    if (ex_style & ws_ex_transparent) != 0 {
        return false;
    }
    if (ex_style & ws_ex_layered) != 0 {
        let Some((alpha, flags)) = layered_attrs else {
            return false;
        };
        if (flags & lwa_colorkey) != 0 || ((flags & lwa_alpha) != 0 && alpha < 255) {
            return false;
        }
    }
    true
}

/// On Windows, returns `true` only when the main window (`hwnd`) is minimized, hidden, or covered at least 95% by an
/// opaque foreground window on the same monitor. Unfocused background streams behind smaller, translucent, or
/// other-monitor windows continue updating normally.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn main_window_video_occluded(hwnd_raw: usize) -> bool {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowLongW,
        GetWindowRect, IsIconic, IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA,
        LWA_COLORKEY, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    // SAFETY: read-only Win32 window queries on the main window handle.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return true;
        }
        // Headless capture tests render into a hidden window; only treat hidden as occluded in real builds.
        #[cfg(not(feature = "capture"))]
        if !IsWindowVisible(hwnd).as_bool() {
            return true;
        }
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == hwnd {
            return false;
        }
        if IsIconic(fg).as_bool() || !IsWindowVisible(fg).as_bool() {
            return false;
        }
        let same_monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
            == MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !same_monitor {
            return false;
        }
        let ex_style = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
        let layered_attrs = if (ex_style & WS_EX_LAYERED.0) != 0 {
            let mut alpha = 0u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            GetLayeredWindowAttributes(fg, None, Some(&mut alpha), Some(&mut flags))
                .ok()
                .map(|()| (alpha, flags.0))
        } else {
            None
        };
        if !foreground_window_is_opaque(
            ex_style,
            WS_EX_TRANSPARENT.0,
            WS_EX_LAYERED.0,
            layered_attrs,
            LWA_ALPHA.0,
            LWA_COLORKEY.0,
        ) {
            return false;
        }
        let (mut our_rc, mut fg_rc) = (RECT::default(), RECT::default());
        if GetWindowRect(hwnd, &mut our_rc).is_ok() && GetWindowRect(fg, &mut fg_rc).is_ok() {
            return rect_substantially_covers(
                (our_rc.left, our_rc.top, our_rc.right, our_rc.bottom),
                (fg_rc.left, fg_rc.top, fg_rc.right, fg_rc.bottom),
            );
        }
        false
    }
}

#[cfg(not(windows))]
fn main_window_video_occluded(_hwnd_raw: usize) -> bool {
    false
}

/// Whether the main window (`hwnd`) is minimized. Windows can leave a minimized window active (no other window took
/// the activation), so this does not depend on the focus.
#[cfg(windows)]
#[allow(unsafe_code)]
fn main_window_iconic(hwnd_raw: usize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    // SAFETY: a read-only query on the main window handle.
    hwnd_raw != 0 && unsafe { IsIconic(HWND(hwnd_raw as *mut _)).as_bool() }
}

#[cfg(not(windows))]
fn main_window_iconic(_hwnd_raw: usize) -> bool {
    false
}

#[cfg(windows)]
pub(super) fn raw_hwnd_of(window: &gpui::Window) -> usize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window)
        .ok()
        .map(|h| h.as_raw())
    {
        Some(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as usize,
        _ => 0,
    }
}

#[cfg(not(windows))]
fn raw_hwnd_of(_window: &gpui::Window) -> usize {
    0
}

pub(super) fn set_pause_own_preview_unfocused(on: bool) {
    let mut store = crate::storage::get("UnsyncedUserSettingsStore")
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    store["pauseSelfStreamPreviewWhenUnfocused"] = serde_json::json!(on);
    crate::storage::set("UnsyncedUserSettingsStore", store);
}

impl Root {
    /// Records the main window's native handle (once) and wakes paused video conversion as soon as focus returns.
    pub(super) fn video_note_window(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        if self.video.main_hwnd == 0 {
            self.video.main_hwnd = raw_hwnd_of(window);
        }
        if self.video.main_window.is_none() {
            self.video.main_window = Some(window.window_handle());
        }
        let luid = window.gpu_adapter_luid();
        if self.video.gpu_adapter_luid != luid {
            self.video.gpu_adapter_luid = luid;
            if let Some(call) = &self.call {
                call.controls.set_video_gpu_adapter_luid(luid);
            }
        }
        let active = window.is_window_active();
        let active_changed = active != self.video.last_window_active;
        self.video.last_window_active = active;
        if active_changed
            && self.call.is_some()
            && (self.video.was_paused || self.video.own_preview_paused || self.own_stream_active())
        {
            self.video_convert(cx);
        }
    }

    /// A call was created: pictures of it go to the store, and the repaint task runs while the call lasts.
    pub(super) fn video_call_started(&mut self, cx: &mut Context<Self>) {
        if self.call.is_none() {
            return;
        }
        self.video.reclaim_generation = self.video.reclaim_generation.wrapping_add(1);
        let frames = self.video.frames.clone();
        frames.reset_for_call();
        self.video_release(cx);
        // A new call's engine decodes and allows local preview until told otherwise.
        self.video.decode_paused = false;
        self.video.own_preview_paused = false;
        let Some(call) = &self.call else {
            return;
        };
        call.controls
            .set_video_gpu_adapter_luid(self.video.gpu_adapter_luid);
        call.controls
            .set_video_sink(Some(Arc::new(move |frame| frames.store(frame))));
        self.apply_stream_attenuation();
        if self.video.pumping {
            return;
        }
        self.video.pumping = true;
        let frames = self.video.frames.clone();
        cx.spawn(async move |this, cx| {
            loop {
                frames
                    .arrival(cx.background_executor().timer(IDLE_CHECK))
                    .await;
                let alive = this.update(cx, |root, cx| {
                    if root.call.is_none() {
                        root.video.pumping = false;
                        root.video.frames.clear();
                        root.video_release(cx);
                        return false;
                    }
                    if root.video.frames.take_dirty()
                        || root.video.was_paused
                        || root.video.own_preview_paused
                    {
                        root.video_convert(cx);
                    }
                    root.video_health_check();
                    true
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Whether a call or stream picture is on screen: one was presented or drawn within the last [`NV12_FRESH`].
    /// Pictures presented in place do not count as window draws, so the idle trim would otherwise take such a window
    /// for a quiet one.
    pub(super) fn video_showing(&self, now: std::time::Instant) -> bool {
        !stream_wake_legacy()
            && self.call.is_some()
            && (self
                .video
                .nv12_drawn
                .borrow()
                .values()
                .any(|at| now.saturating_duration_since(*at) < NV12_FRESH)
                || self.video.shown.borrow().any_fresh(now))
    }

    /// A new picture needs a frame of the window that shows it. Notifying the view dirties the window, but a window
    /// already marked dirty is not woken again; a next-frame callback always wakes the window's frame source, so every
    /// picture gets its own frame whether or not anything else (pointer, motion, another view) asks for one.
    fn video_wake_frame(&self, cx: &mut Context<Self>) {
        if stream_wake_legacy() {
            return;
        }
        let popout = self.vv.popout.map(gpui::AnyWindowHandle::from);
        for handle in [self.video.main_window, popout].into_iter().flatten() {
            let _ = gpui::AppContext::update_window(cx, handle, |_, window, _| {
                window.on_next_frame(|_, _| {});
            });
        }
    }

    /// Whether the picture of a source can still be on a tile: a camera is on in the call's voice states (ours by
    /// `Event::VideoState`), a stream is one we send or watch.
    pub(super) fn video_source_live(&self, key: &Key) -> bool {
        let Some(call) = &self.call else {
            return false;
        };
        let (user, source) = *key;
        match source {
            VideoSource::Camera => {
                if self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user)
                {
                    call.camera
                } else {
                    self.stores
                        .voice_members(call.guild, call.channel)
                        .iter()
                        .any(|state| state.user_id == user && state.self_video)
                }
            }
            VideoSource::Stream(owner) => self.video.streams.keys().any(|key| key.owner() == owner),
        }
    }

    /// Starts the conversion of every picture that has no image yet, each on a worker, and releases the images of
    /// sources that are gone.
    pub(super) fn video_convert(&mut self, cx: &mut Context<Self>) {
        let keep: Vec<Key> = self
            .video
            .frames
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect();
        let gone: Vec<Key> = keep
            .into_iter()
            .filter(|key| !self.video_source_live(key))
            .collect();
        if !gone.is_empty() {
            let (images, surfaces) = self.video.retain_sources(|key| !gone.contains(key));
            for image in images {
                cx.drop_image(image, None);
            }
            self.release_nv12_surfaces(surfaces, cx);
            cx.notify();
        }
        // The sharer's own tile holds its picture while no window of the client is focused
        // (`pauseSelfStreamPreviewWhenUnfocused`, on unless the user turns it off: module 964404; module 555148 pauses
        // the self stream's video then). Additionally, when the main window is minimized, hidden, or covered at least
        // 95% by an opaque foreground window on the same monitor and neither the call popout nor the overlay video
        // window is showing video, pause all tile conversions/uploads; never pause merely because a smaller or
        // translucent window took focus over fullscreen.
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        let client_inactive = client_unfocused(cx);
        let pause_own = client_inactive && pause_own_preview_unfocused();
        let overlay_keys = self.overlay_video_keys();
        let pause_all = !self.call_popped_out()
            && overlay_keys.is_empty()
            && (main_window_iconic(self.video.main_hwnd)
                || (client_inactive && main_window_video_occluded(self.video.main_hwnd)));
        let was_paused = self.video.was_paused;
        self.video.was_paused = pause_all || pause_own;
        let pause = if pause_all {
            super::video_health::Pause::WindowOccluded
        } else if pause_own {
            super::video_health::Pause::OwnPreviewUnfocused
        } else {
            super::video_health::Pause::None
        };
        // Nothing of the call shows: the pictures are not even decoded. Each source resumes at a keyframe asked for
        // when this ends, so no picture is drawn from a broken chain.
        if self.video.decode_paused != pause_all
            && let Some(call) = &self.call
        {
            self.video.decode_paused = pause_all;
            call.controls.set_video_decode_paused(pause_all);
            debug!(paused = pause_all, "remote video decoding");
        }
        let now = std::time::Instant::now();
        // Snapshot sequence numbers and GPU-eligible NV12 handles once so `frames.latest` is never held across
        // `AppContext::update_window`.
        let use_gpu = gpu_video();
        let (all_keys, gpu_frames) = {
            let latest = self
                .video
                .frames
                .latest
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut all = Vec::with_capacity(latest.len());
            let mut gpu = Vec::new();
            for (key, (seq, picture, colour)) in latest.iter() {
                all.push((*key, *seq));
                if use_gpu && gpu_picture(picture) {
                    gpu.push((*key, *seq, picture.clone(), *colour));
                }
            }
            (all, gpu)
        };
        let gpu_keys: Vec<Key> = gpu_frames.iter().map(|(key, ..)| *key).collect();
        // If a source switches from even NV12 to odd dimensions or a non-NV12 format, clear its cached NV12 picture
        // so tiles and PiP fall through to the CPU BGRA image instead of freezing on the last even NV12 frame.
        let (nv12_dropped, dropped_surfaces) = self.video.prune_non_gpu_nv12(&gpu_keys);
        self.release_nv12_surfaces(dropped_surfaces, cx);
        // Secondary surfaces read BGRA images directly and do not redraw when `present_nv12` updates the GPU scene in
        // place: keep their sources eligible for CPU conversion even after a static gap longer than `SHOWN_FRESH`.
        let minimap_key = self
            .stream_zoom
            .shows_more(super::motion::now())
            .then(|| self.stream_zoom.owner())
            .flatten()
            .filter(|_| {
                self.call.as_ref().is_some_and(|call| {
                    self.channel == Some(call.channel) || self.call_popped_out()
                })
            })
            .map(|owner| (owner, VideoSource::Stream(owner)))
            .filter(|key| !self.video_tile_covered(key));
        let debug_key = super::voice_panel::rtc_debug::rtc_debug_window(cx)
            .and_then(|_| self.video.debug_preview.get());
        let secondary_cpu = |key: &Key| {
            overlay_keys.contains(key) || minimap_key == Some(*key) || debug_key == Some(*key)
        };
        // A source that has a picture but that no view drew lately (its tile is off screen, the call view is not
        // open) is not converted: the next view that draws it asks for its latest picture (`video_shown`). A source
        // the GPU draws is converted only for the views that need a BGRA image (the overlay, the zoom minimap, RTC
        // debug preview), while one of them draws it.
        let unseen: Vec<Key> = {
            let shown = self.video.shown.borrow();
            all_keys
                .iter()
                .map(|(key, _)| key)
                .filter(|key| {
                    (gpu_keys.contains(key) || self.video.images.image(key).is_some())
                        && !shown.fresh(key, now)
                        && !secondary_cpu(key)
                })
                .copied()
                .collect()
        };
        let mut holding: Vec<Key> = Vec::new();
        let mut root_changed = nv12_dropped;
        let mut popout_changed = false;
        let target_window = self
            .vv
            .popout
            .map(gpui::AnyWindowHandle::from)
            .or(self.video.main_window);
        if !gpu_frames.is_empty() {
            for (key, seq, picture, colour) in gpu_frames {
                let held = self.video.nv12.get(&key).map(|(shown, _)| *shown);
                let needs_cpu = secondary_cpu(&key);
                // Paused as the BGRA path is, or under an opaque layer: the picture waits.
                if pause_all
                    || (pause_own && Some(key.0) == me && key.1 == VideoSource::Stream(key.0))
                    || held.is_some_and(|held| held >= seq)
                {
                    continue;
                }
                if held.is_some() && self.video_tile_covered(&key) {
                    // Shown again by the tile's probe (`video_tile_probe`) once the layer stops hiding it.
                    if !needs_cpu {
                        holding.push(key);
                    }
                    continue;
                }
                let surface = *self
                    .video
                    .nv12_surfaces
                    .entry(key)
                    .or_insert_with(gpui::Nv12Frame::new_surface);
                let frame = Arc::new(gpui::Nv12Frame {
                    surface,
                    generation: seq,
                    width: picture.width,
                    height: picture.height,
                    source: {
                        let source = nv12_source(picture);
                        #[cfg(feature = "capture")]
                        let source = if matches!(key.1, VideoSource::Stream(_)) {
                            super::stream_probe::wrap(source, seq)
                        } else {
                            source
                        };
                        source
                    },
                    colour: gpui::Nv12Colour {
                        bt709: colour.bt709,
                        full_range: colour.full_range,
                        chroma_centred: colour.chroma_centred,
                    },
                });
                // The last drawn frame shows this source: the new picture goes in its place and that frame is
                // presented again, with no redraw of the view around it. Target the call popout when popped out so
                // the main window never starves it.
                let presented = held.is_some()
                    && target_window.is_some_and(|handle| {
                        #[cfg(windows)]
                        {
                            gpui::AppContext::update_window(cx, handle, |_, window, _| {
                                window.present_nv12(frame.clone())
                            })
                            .unwrap_or(false)
                        }
                        #[cfg(not(windows))]
                        {
                            let _ = (handle, &frame);
                            false
                        }
                    });
                if presented {
                    #[cfg(feature = "capture")]
                    if matches!(key.1, VideoSource::Stream(_)) {
                        super::stream_probe::taken();
                    }
                    self.video.nv12_drawn.borrow_mut().insert(key, now);
                    self.video.nv12.insert(key, (seq, frame));
                    self.video.nv12_tally[0] += 1;
                    let mut health = self.video.health.borrow_mut();
                    health.converted(key, true, now);
                    health.drawn(key, now);
                    if needs_cpu && !self.video.shown.borrow().fresh(&key, now) {
                        root_changed = true;
                    }
                    continue;
                }
                // Not in the last drawn frame (another size, another window, or not drawn): a redraw shows it. When
                // the call view has not drawn the source lately the picture waits, but a redraw is still asked for
                // every `PROBE_EVERY`: a view that shows it draws the newest picture and its pictures flow again.
                let unseen_nv12 = held.is_some()
                    && self
                        .video
                        .nv12_drawn
                        .borrow()
                        .get(&key)
                        .is_none_or(|at| now.saturating_duration_since(*at) >= NV12_FRESH);
                if unseen_nv12 && !probe_due(&mut self.video.probed, &key, now) {
                    self.video.nv12_tally[2] += 1;
                    if !needs_cpu {
                        holding.push(key);
                    }
                    continue;
                }
                #[cfg(feature = "capture")]
                if matches!(key.1, VideoSource::Stream(_)) {
                    super::stream_probe::taken();
                }
                self.video.nv12.insert(key, (seq, frame));
                self.video.nv12_tally[1] += 1;
                self.video.health.borrow_mut().converted(key, true, now);
                if self.call_popped_out() && held.is_some() && !needs_cpu {
                    popout_changed = true;
                } else {
                    root_changed = true;
                }
            }
            let since = *self.video.nv12_tally_at.get_or_insert(now);
            if now.saturating_duration_since(since) >= Duration::from_secs(5) {
                let [presented, redrawn, unseen] = std::mem::take(&mut self.video.nv12_tally);
                debug!(presented, redrawn, unseen, "nv12 pictures");
                self.video.nv12_tally_at = Some(now);
            }
        }
        if root_changed {
            cx.notify();
            self.video_wake_frame(cx);
        } else if popout_changed {
            if let Some(popout) = self.vv.popout
                && popout.update(cx, |_, _, cx| cx.notify()).is_err()
            {
                cx.notify();
            }
            self.video_wake_frame(cx);
        }
        // A source converted on the CPU that waits because no view drew it lately asks for a redraw now and then, as
        // an NV12 one does: a view that still shows it draws it and asks for its latest picture (`video_shown`).
        let mut probe = false;
        for &(key, seq) in &all_keys {
            if !unseen.contains(&key) || gpu_keys.contains(&key) {
                continue;
            }
            if !pause_all
                && self.video.images.behind(&key, seq)
                && probe_due(&mut self.video.probed, &key, now)
            {
                probe = true;
            }
            holding.push(key);
        }
        if probe {
            cx.notify();
            self.video_wake_frame(cx);
        }
        self.video.held = holding;
        // Gate outgoing screen-share GPU->CPU NV12 preview readbacks when own preview isn't visibly drawn.
        let own_hidden = self
            .call
            .as_ref()
            .is_some_and(|call| super::call_menus::own_stream_hidden(call.channel));
        let own_preview_wanted = me.is_some_and(|id| {
            let key = (id, VideoSource::Stream(id));
            let has_picture =
                self.video.nv12.contains_key(&key) || self.video.images.image(&key).is_some();
            let covered = self.video_tile_covered(&key);
            let drawn_recently = self
                .video
                .nv12_drawn
                .borrow()
                .get(&key)
                .is_some_and(|at| now.saturating_duration_since(*at) < NV12_FRESH)
                || self.video.shown.borrow().fresh(&key, now);
            should_read_own_stream_preview(
                pause_all,
                pause_own,
                own_hidden,
                has_picture,
                covered,
                drawn_recently,
                secondary_cpu(&key),
            )
        });
        let next_own_paused = !own_preview_wanted;
        if self.video.own_preview_paused != next_own_paused {
            self.video.own_preview_paused = next_own_paused;
            if self.own_stream_active() {
                debug!(
                    enabled = own_preview_wanted,
                    pause_all, pause_own, own_hidden, "own stream local preview readback"
                );
            }
        }
        for live in self.video.streams.values() {
            if live.last.role == Role::Send {
                live.controls.set_local_preview(own_preview_wanted);
            }
        }
        let paused = |key: &Key| {
            pause_all
                || unseen.contains(key)
                || (pause_own && Some(key.0) == me && key.1 == VideoSource::Stream(key.0))
        };
        {
            let mut health = self.video.health.borrow_mut();
            if health.pause != pause || was_paused != self.video.was_paused {
                debug!(from = ?health.pause, to = ?pause, "video tile conversion pause changed");
            }
            health.pause = pause;
            for key in &self.video.held {
                health.paused(*key);
            }
            if pause != super::video_health::Pause::None {
                for (key, _) in &all_keys {
                    if paused(key) && !self.video.held.contains(key) {
                        health.paused(*key);
                    }
                }
            }
        }
        for key in self.video.regrow.take() {
            self.video.images.redo(&key);
        }
        for (key, seq, picture, colour) in
            self.video
                .frames
                .pending(&mut self.video.images, paused, now)
        {
            let fit = self
                .video
                .shown
                .borrow()
                .fit(&key, picture.width, picture.height, now);
            let spare = self.video.spares.remove(&key).unwrap_or_default();
            let mirror = mirrored(
                key,
                me,
                super::plugin_hooks::equi_tweaks::no_mirrored_camera(),
            );
            cx.spawn(async move |this, cx| {
                let (pixels, spare) = cx
                    .background_executor()
                    .spawn(async move {
                        // A panic here must still free the tile for its next picture.
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let (mut pixels, spare) = bgra_fitted(&picture, fit, colour, spare);
                            if mirror && let Some(pixels) = pixels.as_mut() {
                                let width = pixels.width() as usize;
                                mirror_rows(pixels, width);
                            }
                            (pixels, spare)
                        }))
                        .unwrap_or_else(|_| {
                            warn!("video tile: a picture conversion panicked");
                            (None, Default::default())
                        })
                    })
                    .await;
                let _ = this.update(cx, |root, cx| {
                    let mut spare = spare;
                    // Verify `seq >= slot.shown` (and slot still exists) before mutating the shared atlas tile in
                    // place, so a reclaimed late conversion never overwrites a newer frame's GPU pixels.
                    let accepted = root.video.images.accepts(&key, seq);
                    let image = if accepted {
                        pixels.map(|pixels| {
                            let frame = image::Frame::new(pixels);
                            match root.video.images.image(&key) {
                                Some(old) if old.size(0) == frame_size(&frame) => {
                                    let next = Arc::new(old.succeed(vec![frame]));
                                    cx.replace_image(&next, None);
                                    next
                                }
                                _ => Arc::new(RenderImage::new(vec![frame]).transient()),
                            }
                        })
                    } else {
                        if let Some(pixels) = pixels {
                            spare.out = pixels.into_raw();
                        }
                        None
                    };
                    let had_image = image.is_some();
                    #[cfg(feature = "capture")]
                    if had_image && matches!(key.1, VideoSource::Stream(_)) {
                        super::stream_probe::taken();
                    }
                    if accepted {
                        root.video.health.borrow_mut().converted(
                            key,
                            had_image,
                            std::time::Instant::now(),
                        );
                    }
                    let id = image.as_ref().map(|image| image.id);
                    if let Some(old) = root.video.images.finish(key, seq, image) {
                        if Some(old.id) == id {
                            // Its pixels are in the atlas already; its buffer serves the next picture when no frame
                            // still holds it.
                            if let Some(frame) = Arc::try_unwrap(old)
                                .ok()
                                .and_then(|old| old.into_frames().into_iter().next())
                            {
                                spare.out = frame.into_buffer().into_raw();
                            }
                        } else {
                            cx.drop_image(old, None);
                        }
                    }
                    if root.video_source_live(&key) {
                        root.video.spares.insert(key, spare);
                    }
                    // A newer picture that came during the conversion goes next, without waiting for another one.
                    root.video_convert(cx);
                    if had_image {
                        cx.notify();
                        root.video_wake_frame(cx);
                    }
                });
            })
            .detach();
        }
    }

    /// The call view draws `key`'s picture this frame (unless its main-window tile is covered): `shown` in logical
    /// pixels of the main window, scaled to device pixels.
    pub(super) fn video_shown(&self, key: Key, shown: super::video_tiles::Shown) {
        if self.video_tile_covered_in_render(&key) {
            // Under a resting opaque layer: not drawn as far as the source goes (`fresh`), so its pictures wait.
            return;
        }
        self.video_shown_unmasked(key, shown);
    }

    /// A view draws `key`'s picture this frame outside main-window call-tile occlusion (in-app PiP, separate overlay
    /// window, or RTC debug window): `shown` in logical pixels of the main window, scaled to device pixels.
    /// A popped-out call or separate window has its own scale: its pictures stay whole. When the view now needs more
    /// pixels than the shown image has (the tile grew, the stream was zoomed or focused), the latest picture is
    /// converted again at once rather than with the next one, which a paused stream never sends.
    pub(super) fn video_shown_unmasked(&self, key: Key, shown: super::video_tiles::Shown) {
        use super::video_tiles::Shown;
        let scale = self.video.scale.get().max(1.);
        let shown = match shown {
            _ if self.call_popped_out() => Shown::Whole,
            Shown::Contain(w, h) => Shown::Contain(w * scale, h * scale),
            Shown::Whole => Shown::Whole,
        };
        let now = std::time::Instant::now();
        self.video.health.borrow_mut().drawn(key, now);
        #[cfg(feature = "capture")]
        if matches!(key.1, VideoSource::Stream(_))
            && let Some(seq) = self.video.images.shown_seq(&key)
        {
            super::stream_probe::drawn(seq);
        }
        let mut sizes = self.video.shown.borrow_mut();
        let was_drawn = sizes.fresh(&key, now);
        sizes.note(key, shown, now);
        if !was_drawn || self.video.decode_paused {
            // Its pictures were not converted while no view drew it (or remote decode was paused): wake immediately.
            self.video.frames.poke();
        }
        let (Some((width, height)), Some(image)) = (
            self.video.frames.size_of(&key),
            self.video.images.image(&key),
        ) else {
            return;
        };
        let wanted = sizes
            .fit(&key, width, height, now)
            .unwrap_or((width, height));
        let has = image.size(0);
        // A pixel or two of rounding is not a size change.
        if (has.width.0 as u32) + 2 < wanted.0 && (has.height.0 as u32) + 2 < wanted.1 {
            drop(sizes);
            if self.video.regrow.borrow_mut().insert(key) {
                self.video.frames.poke();
            }
        }
    }

    /// Starts a frame's cover: none until a layer built in this frame sets one (`video_cover`); the tiles of this frame
    /// are judged by the last frame's cover and tile bounds, and unmounted tiles drop out cleanly.
    pub(super) fn video_cover_frame(&self, base: Option<Cover>) {
        self.video.last_cover.set(self.video.cover.replace(base));
        self.video.tile_bounds.borrow_mut().begin_frame();
    }

    /// A resting opaque layer of this frame hides `cover` of the main window.
    pub(super) fn video_cover(&self, cover: Cover) {
        if self.video.cover.get().is_none() {
            self.video.cover.set(Some(cover));
        }
    }

    /// Whether `key`'s call view tile is under the most recently completed main-window frame's cover (called outside
    /// `Root::render`, e.g. from `video_convert`). Unmounted tiles have no current entry and are never reported
    /// covered; a popped-out call is never covered by what the main window shows.
    fn video_tile_covered(&self, key: &Key) -> bool {
        !self.call_popped_out()
            && self.video.cover.get().is_some_and(|cover| {
                self.video
                    .tile_bounds
                    .borrow()
                    .current_of(key)
                    .is_some_and(|bounds| cover.hides(bounds))
            })
    }

    /// Whether `key`'s call view tile was under the previous main-window frame's cover (called while `Root::render`
    /// builds the current frame before its layout probes run).
    fn video_tile_covered_in_render(&self, key: &Key) -> bool {
        !self.call_popped_out()
            && self.video.last_cover.get().is_some_and(|cover| {
                self.video
                    .tile_bounds
                    .borrow()
                    .previous_of(key)
                    .is_some_and(|bounds| cover.hides(bounds))
            })
    }

    /// Laid out over `key`'s call view tile: records where the tile is, and when the tile was taken as covered while
    /// it is not (the layer began to leave, the window grew), wakes the picture task and draws again, so the tile
    /// shows its latest picture at once.
    pub(super) fn video_tile_probe(&self, key: Key) -> gpui::AnyElement {
        use gpui::{IntoElement, Styled};
        if self.vv.popout_render {
            return gpui::div().into_any_element();
        }
        let covered = self.video_tile_covered_in_render(&key);
        let generation = self.video.tile_bounds.borrow().generation();
        let cover = self.video.cover.clone();
        let tile_bounds = self.video.tile_bounds.clone();
        let frames = self.video.frames.clone();
        gpui::canvas(
            move |bounds, window, _| {
                let rect = edges(bounds);
                tile_bounds.borrow_mut().record(generation, key, rect);
                if covered && !cover.get().is_some_and(|cover| cover.hides(rect)) {
                    frames.poke();
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// Writes the latest decoded picture of `owner`'s stream to `path`: one text line (width, height, layout, matrix,
    /// range, the tile's bounds in logical pixels and the window scale), then the samples as they are. Says what it
    /// wrote.
    #[cfg(feature = "capture")]
    pub(super) fn video_write_picture(&self, owner: u64, path: &std::path::Path) -> String {
        let key: Key = (owner, VideoSource::Stream(owner));
        let Some((seq, picture, colour)) = self
            .video
            .frames
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
        else {
            return "no picture".to_owned();
        };
        let bounds = {
            let bounds = self.video.tile_bounds.borrow();
            bounds.current_of(&key).or_else(|| bounds.previous_of(&key))
        };
        let header = format!(
            "width={} height={} layout={:?} bt709={} full_range={} chroma_centred={} seq={} tile={:?} scale={}\n",
            picture.width,
            picture.height,
            picture.layout,
            colour.bt709,
            colour.full_range,
            colour.chroma_centred,
            seq,
            bounds,
            self.video.scale.get(),
        );
        let Some(raw) = picture.materialize() else {
            return "not written: picture bytes unavailable".to_owned();
        };
        let mut bytes = header.clone().into_bytes();
        bytes.extend_from_slice(&raw);
        match std::fs::write(path, bytes) {
            Ok(()) => header.trim_end().to_owned(),
            Err(error) => format!("not written: {error}"),
        }
    }

    /// Whether a source has a picture to show: an NV12 one the GPU draws or a BGRA image.
    pub(super) fn video_has_picture(&self, key: &Key) -> bool {
        self.video.nv12.contains_key(key) || self.video.images.image(key).is_some()
    }

    /// The call view draws `key`'s NV12 picture this frame (unless its tile is covered): its pictures keep coming,
    /// and the latest one is taken at once when it had stopped.
    pub(super) fn video_nv12_drawn(&self, key: Key) {
        if self.video_tile_covered_in_render(&key) {
            return;
        }
        self.video_nv12_shown(key);
    }

    /// A view other than the call view's tile (picture in picture) draws `key`'s NV12 picture this frame.
    pub(super) fn video_nv12_shown(&self, key: Key) {
        let now = std::time::Instant::now();
        self.video.health.borrow_mut().drawn(key, now);
        let was = self.video.nv12_drawn.borrow_mut().insert(key, now);
        if was.is_none_or(|at| now.saturating_duration_since(at) >= NV12_FRESH) {
            self.video.frames.poke();
        }
    }

    /// The call view's element for an NV12 picture: drawn by the GPU, fitted inside its bounds as `ObjectFit::Contain`
    /// fits an image.
    pub(super) fn video_nv12_view(frame: Arc<gpui::Nv12Frame>) -> gpui::Canvas<()> {
        Self::video_nv12_view_rounded(frame, gpui::Pixels::ZERO)
    }

    #[cfg(windows)]
    pub(crate) fn nv12_source(picture: Arc<dc_media::Picture>) -> gpui::Nv12Source {
        nv12_source(picture)
    }

    pub(crate) fn gpu_video() -> bool {
        gpu_video()
    }

    #[cfg(windows)]
    pub(crate) fn gpu_picture(picture: &dc_media::Picture) -> bool {
        gpu_picture(picture)
    }

    /// [`Self::video_nv12_view`] with the fitted picture's corners rounded, as `img(..).rounded(..)` rounds them.
    pub(super) fn video_nv12_view_rounded(
        frame: Arc<gpui::Nv12Frame>,
        corner_radius: gpui::Pixels,
    ) -> gpui::Canvas<()> {
        gpui::canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                #[cfg(windows)]
                {
                    let fitted = gpui::ObjectFit::Contain.get_bounds(
                        bounds,
                        gpui::size(
                            gpui::DevicePixels(frame.width as i32),
                            gpui::DevicePixels(frame.height as i32),
                        ),
                    );
                    window.paint_nv12_rounded(fitted, corner_radius, frame);
                }
                #[cfg(not(windows))]
                let _ = (bounds, corner_radius, frame, window);
            },
        )
    }

    /// Releases GPU textures cached for dropped NV12 surface ids on the main and call-popout windows. Deferred so
    /// callers running inside a window update do not collide with the active window borrow.
    fn release_nv12_surfaces(&self, surfaces: Vec<u64>, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            if surfaces.is_empty() {
                return;
            }
            let handles: Vec<gpui::AnyWindowHandle> = self
                .video
                .main_window
                .into_iter()
                .chain(self.vv.popout.map(gpui::AnyWindowHandle::from))
                .collect();
            if handles.is_empty() {
                return;
            }
            cx.defer(move |cx| {
                for handle in handles {
                    let _ = gpui::AppContext::update_window(cx, handle, |_, window, _| {
                        for &surface in &surfaces {
                            window.drop_nv12_surface(surface);
                        }
                    });
                }
            });
        }
        #[cfg(not(windows))]
        let _ = (surfaces, cx);
    }

    /// Every image and NV12 surface goes back to gpui (the call ended).
    pub(super) fn video_release(&mut self, cx: &mut Context<Self>) {
        self.video.tile_bounds.borrow_mut().clear();
        self.video.spares.clear();
        self.video.spares.shrink_to_fit();
        self.video.nv12.clear();
        self.video.nv12.shrink_to_fit();
        let surfaces: Vec<u64> = self
            .video
            .nv12_surfaces
            .drain()
            .map(|(_, surface)| surface)
            .collect();
        self.video.nv12_surfaces.shrink_to_fit();
        {
            let mut drawn = self.video.nv12_drawn.borrow_mut();
            drawn.clear();
            drawn.shrink_to_fit();
        }
        self.video.held.clear();
        self.video.held.shrink_to_fit();
        self.video.probed.clear();
        self.video.probed.shrink_to_fit();
        {
            let mut regrow = self.video.regrow.borrow_mut();
            regrow.clear();
            regrow.shrink_to_fit();
        }
        self.video.debug_preview.set(None);
        for image in self.video.images.clear() {
            cx.drop_image(image, None);
        }
        self.release_nv12_surfaces(surfaces, cx);
    }

    /// Reclaims `dc-media` conversion scratch, GPUI/DXGI staging pools, and freed heap pages immediately (after any
    /// deferred image or NV12 surface drops queued right before this call) and once more after [`MEDIA_RECLAIM_FOLLOWUP`]
    /// so asynchronously stopping capture, encoder, and decoder threads have finished tearing down.
    pub(super) fn schedule_media_memory_reclaim(
        &mut self,
        require_no_call: bool,
        cx: &mut Context<Self>,
    ) {
        self.video.reclaim_generation = self.video.reclaim_generation.wrapping_add(1);
        let generation = self.video.reclaim_generation;
        dc_media::trim_scratch();
        cx.defer(|cx| {
            super::memory_trim::trim_gpui_buffers(cx);
            crate::heap_trim::wake();
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MEDIA_RECLAIM_FOLLOWUP).await;
            let _ = this.update(cx, |root, cx| {
                if !should_run_delayed_media_reclaim(
                    generation,
                    root.video.reclaim_generation,
                    root.call.is_some(),
                    root.video.streams.len(),
                    require_no_call,
                ) {
                    return;
                }
                if root.call.is_none() {
                    root.video.frames.stop_and_clear();
                    root.video_release(cx);
                }
                root.clear_go_live_thumbnails(cx);
                dc_media::trim_scratch();
                cx.defer(|cx| {
                    super::memory_trim::trim_gpui_buffers(cx);
                    crate::heap_trim::wake();
                });
            });
        })
        .detach();
    }

    /// Drops buffered remote video frames immediately and rejects late frames from teardown threads until the next
    /// call starts.
    pub(super) fn video_stop_frames(&self) {
        self.video.frames.stop_and_clear();
    }

    /// The picture, image, and NV12 state of `owner`'s stream belong to one stream session: when it ends or a new one
    /// starts, the tile must not show the last picture of the old one (it waits for the new stream's first picture
    /// instead).
    pub(super) fn video_forget_stream(&mut self, owner: u64, cx: &mut Context<Self>) {
        let key: Key = (owner, VideoSource::Stream(owner));
        let (images, surfaces) = self.video.forget_source(&key);
        for image in images {
            cx.drop_image(image, None);
        }
        self.release_nv12_surfaces(surfaces, cx);
        cx.notify();
    }

    /// Feeds the tile health log with what arrived and warns about tiles that stopped changing.
    fn video_health_check(&self) {
        let now = std::time::Instant::now();
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        let mut health = self.video.health.borrow_mut();
        for (key, count, at) in self.video.frames.arrivals() {
            health.arrivals(key, count, at);
        }
        let pause = health.pause;
        let images = &self.video.images;
        let held = &self.video.held;
        let own_preview_paused = self.video.own_preview_paused;
        health.check(
            now,
            |key| match pause {
                _ if held.contains(key) => true,
                _ if own_preview_paused
                    && Some(key.0) == me
                    && key.1 == VideoSource::Stream(key.0) =>
                {
                    true
                }
                super::video_health::Pause::None => false,
                super::video_health::Pause::WindowOccluded => true,
                super::video_health::Pause::OwnPreviewUnfocused => {
                    Some(key.0) == me && key.1 == VideoSource::Stream(key.0)
                }
            },
            |key| images.pending_for(key, now),
        );
    }

    /// The camera button of the panel and the bar: turns our camera on with the chosen device (`audio.video_device`,
    /// else the first one; an empty id lets the call pick the default), or off.
    pub(in crate::ui) fn voice_camera_clicked(&mut self, cx: &mut Context<Self>) {
        let turning_on = self
            .call
            .as_ref()
            .is_some_and(|call| !call.controls.camera_wanted());
        if turning_on && self.always_preview_video() {
            // "Always preview video": the modal opens first; its Turn On Camera calls `voice_camera_start`.
            self.open_camera_preview(cx);
            return;
        }
        self.voice_camera_toggle(cx);
    }

    /// Turns our camera on (the preview modal's Turn On Camera).
    pub(in crate::ui) fn voice_camera_start(&mut self, cx: &mut Context<Self>) {
        if self
            .call
            .as_ref()
            .is_some_and(|call| !call.controls.camera_wanted())
        {
            self.voice_camera_toggle(cx);
        }
    }

    pub(super) fn voice_camera_toggle(&mut self, cx: &mut Context<Self>) {
        // The Test Video camera and the call's camera never share the device.
        self.camera_test_stop(cx);
        // The stored Video Background is on the engine before the camera opens.
        self.video_background_restore(cx);
        let Some(call) = &self.call else {
            return;
        };
        let controls = &call.controls;
        if controls.camera_wanted() {
            controls.set_camera(None);
        } else {
            let devices = dc_voice::camera_devices();
            let device = super::settings::voice_camera::chosen(&devices).unwrap_or_default();
            match self.voice.camera.closing.take() {
                // The test camera is still closing: the call opens the device once it is free.
                Some(closing) => {
                    let controls = controls.clone();
                    cx.spawn(async move |_, _| {
                        closing.await;
                        controls.set_camera(Some(device));
                    })
                    .detach();
                }
                None => controls.set_camera(Some(device)),
            }
        }
        cx.notify();
    }

    /// `Event::VideoState` and `Event::CameraFailed`; true when the event was one of them.
    pub(super) fn on_video_event(&mut self, event: &dc_voice::Event) -> bool {
        match event {
            dc_voice::Event::VideoState { camera } => {
                info!(camera, "camera state");
                let background = self.stores.video_background().is_some();
                if let Some(call) = self.call.as_mut() {
                    let was = call.camera;
                    call.camera = *camera;
                    // `T` of VideoBackgroundStore (module 912630): video on in the channel with a background set.
                    call.used_background |= *camera && background;
                    if was != *camera {
                        crate::sounds::play_event(if *camera { "camera_on" } else { "camera_off" });
                    }
                    let (guild, channel) = (call.guild, call.channel);
                    self.send_voice_state(guild, Some(channel));
                }
                true
            }
            dc_voice::Event::CameraFailed { reason } => {
                debug!(%reason, "camera failed");
                warn!("camera failed: {reason}");
                self.camera_error = Some(camera_failure_text(reason));
                true
            }
            _ => false,
        }
    }

    pub(super) fn stream_previews_on(&self) -> bool {
        match self.setting_choices.get("streaming_show_stream_previews") {
            Some(super::settings::Choice::On(on)) => *on,
            _ => self
                .stores
                .prefs
                .get("streaming_show_stream_previews")
                .map_or_else(
                    || {
                        crate::storage::get("audio.stream_previews")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(true)
                    },
                    |raw| *raw == 0,
                ),
        }
    }

    /// Show Stream Previews changed: the stream we send follows at once.
    pub(super) fn stream_apply_previews(&self, on: bool) {
        for live in self.video.streams.values() {
            if live.last.role == Role::Send {
                live.controls.set_previews(on);
            }
        }
    }

    /// Our user id and the voice session id of the call, which a stream connection reuses.
    pub(super) fn stream_identity(&self) -> Option<(u64, String)> {
        let me = self.stores.current_user.as_ref()?.id;
        let call = self.call.as_ref()?;
        // The voice state must be this connection's own: the account may be in the call from another device, and a
        // stream asked for with that device's session is refused.
        let own = self.stores.session_id.as_deref();
        let session = self
            .stores
            .voice_members(call.guild, call.channel)
            .into_iter()
            .find(|state| state.user_id == me && own.is_none_or(|own| own == state.session_id))?
            .session_id
            .clone();
        Some((me, session))
    }

    /// Whether we are sending a stream (`getCurrentUserActiveStream() != null`).
    pub(in crate::ui) fn own_stream_active(&self) -> bool {
        self.video
            .streams
            .values()
            .any(|live| live.last.role == Role::Send)
    }

    /// Whether anyone but us is in the call's channel.
    #[cfg(feature = "capture")]
    fn others_present(&self) -> bool {
        let (Some(me), Some(call)) = (self.stores.current_user.as_ref(), self.call.as_ref()) else {
            return true;
        };
        self.stores
            .voice_members(call.guild, call.channel)
            .iter()
            .any(|state| state.user_id != me.id)
    }

    /// Go Live from `source`: op 18, then the dispatches lead to the stream connection.
    pub(super) fn stream_start(
        &mut self,
        source: StreamSource,
        started: Started,
        cx: &mut Context<Self>,
    ) {
        let Some((me, session)) = self.stream_identity() else {
            return;
        };
        let Some(call) = &self.call else {
            return;
        };
        let (guild, channel) = (call.guild, call.channel);
        let guild = (guild != 0).then_some(guild);
        self.clips_stream_starting(&started.name, started.info.id);
        let key = match guild {
            Some(guild) => StreamKey::Guild {
                guild,
                channel,
                owner: me,
            },
            None => StreamKey::Call { channel, owner: me },
        };
        if self.video.streams.contains_key(&key) {
            return;
        }
        let generation = STREAM_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        self.video.reclaim_generation = self.video.reclaim_generation.wrapping_add(1);
        self.video_forget_stream(me, cx);
        let controls = StreamControls::new();
        controls.set_previews(self.stream_previews_on());
        let initial_local_preview = should_read_own_stream_preview(
            !self.call_popped_out()
                && self.overlay_video_keys().is_empty()
                && main_window_iconic(self.video.main_hwnd),
            client_unfocused(cx) && pause_own_preview_unfocused(),
            super::call_menus::own_stream_hidden(channel),
            false,
            false,
            true,
            false,
        );
        controls.set_local_preview(initial_local_preview);
        self.video.own_preview_paused = !initial_local_preview;
        let tracker = Tracker::new(key, Role::Send, me, session, Instant::now());
        let last = tracker.current();
        self.video.streams.insert(
            key,
            Live {
                generation,
                tracker,
                controls,
                source: Some(source),
                connected: false,
                retry: stream_backoff(),
                last,
                started: Some(started),
                remote_quality: None,
                privacy_code: None,
                video_known: false,
            },
        );
        info!("stream: create");
        let _ = self.requests.send(Request::StreamOp {
            op: Op::StreamCreate,
            data: streams::create(guild, channel, None),
        });
        self.stream_watchdog(key, generation, cx);
        self.streamer_mode_on_stream(true);
        self.sync_quest_heartbeats(cx);
        // `STREAM_START` in the overlay's notifications store: the clips reminder.
        self.overlay_stream_started(cx);
        cx.notify();
    }

    /// Reconfigures our running stream in place when its transport is already connected (keeping the stream socket,
    /// DAVE group, and viewers alive); falls back to a stop + `STREAM_DELETE` restart only if it is not yet connected.
    pub(super) fn stream_restart(
        &mut self,
        source: StreamSource,
        started: Started,
        focus: Option<(u64, super::video_tiles::TileKind)>,
        cx: &mut Context<Self>,
    ) {
        let own = self
            .video
            .streams
            .iter()
            .find(|(_, live)| live.last.role == Role::Send)
            .map(|(key, live)| (*key, live.connected));
        let Some((key, connected)) = own else {
            self.stream_start(source, started, cx);
            self.vv.focus.tile = focus;
            return;
        };
        if connected && let Some(live) = self.video.streams.get_mut(&key) {
            let source_changed = live
                .started
                .as_ref()
                .is_none_or(|prev| prev.info.id != started.info.id || prev.name != started.name);
            let quality = started.quality;
            let clip_meta = source_changed.then(|| (started.name.clone(), started.info.id));
            live.source = Some(source);
            live.started = Some(started);
            live.controls.reconfigure(source);
            if let Some((name, id)) = clip_meta {
                self.clips_stream_starting(&name, id);
            }
            self.vv.focus.tile = focus;
            info!(
                resolution = ?quality.0,
                fps = ?quality.1,
                source_changed,
                "stream: reconfigure in place"
            );
            cx.notify();
            return;
        }
        self.stream_stop_key(key, cx);
        self.video.pending_restart = Some(PendingRestart {
            key,
            source,
            started,
            focus,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |root, cx| {
                if root
                    .video
                    .pending_restart
                    .as_ref()
                    .is_some_and(|pending| pending.key == key)
                    && let Some(PendingRestart {
                        source,
                        started,
                        focus,
                        ..
                    }) = root.video.pending_restart.take()
                {
                    root.stream_start(source, started, cx);
                    root.vv.focus.tile = focus;
                }
            });
        })
        .detach();
    }

    /// The harness's `voice` steps. They only ever name the fixture guild's General voice channel, so a script cannot
    /// join anything else: `voice join`, `voice leave`, `voice state`.
    #[cfg(feature = "capture")]
    pub(crate) fn script_voice(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        const FIXTURE_GUILD: u64 = 1_568_692_564_637_524_109;
        const FIXTURE_VOICE: u64 = 1_568_692_565_136_375_901;
        match words {
            ["pending-watch"] => format!("pending watch {:?}; call {:?}",self.video.pending_watch,self.call.as_ref().map(|call|(call.guild,call.channel))),
            // "Show Non-Video Participants" of the call's More menu, as its row sets it.
            ["non-video", value @ ("on" | "off")] => {
                super::voice_view::set_call_setting(super::voice_view::SHOW_NON_VIDEO, *value == "on");
                cx.notify();
                format!("show non-video participants={value}")
            }
            // The Start the Stage modal of a Stage channel, as its moderator opens it (module 128347).
            ["start-stage", id] => match id.parse::<u64>() {
                Ok(channel) => {
                    self.open_start_stage(channel, cx);
                    format!("start stage {channel}: open={}", self.start_stage.is_some())
                }
                Err(_) => "usage: voice start-stage <channel>".to_owned(),
            },
            ["start-stage-list"] => format!(
                "start stage blocked list open={:?}",
                self.start_stage.as_ref().map(|open| open.blocked_list_open())
            ),
            // A channel joined by id, through the same questions a click on its row asks (a Stage injected with `gw`
            // in an inert run: the voice state is refused, so the call only exists here).
            ["join-channel", id] => match id.parse::<u64>().ok().and_then(|id| {
                self.guild_of_channel(id).map(|guild| (guild, id))
            }) {
                Some((guild, channel)) => {
                    self.request_join_voice(guild, channel, cx);
                    format!("join {channel}: alert {:?}", self.voice_alert)
                }
                None => "no such channel".to_owned(),
            },
            // Our own voice state in a channel, as the gateway would send it after a join (`speaker` or `audience`,
            // a Stage's `suppress`; `invited`: a moderator's invitation to speak, unsuppressed with the hand still
            // up), fed to the stores only.
            ["self-in", id, role @ ("speaker" | "audience" | "invited")] => {
                let (Some(channel), Some(me)) = (
                    id.parse::<u64>().ok(),
                    self.stores.current_user.as_ref().map(|me| me.id),
                ) else {
                    return "no channel or user".to_owned();
                };
                let Some(guild) = self.guild_of_channel(channel) else {
                    return "no such channel".to_owned();
                };
                let session = self.stores.session_id.clone().unwrap_or_default();
                self.update(
                    crate::net::Update::Dispatch {
                        name: "VOICE_STATE_UPDATE".to_owned(),
                        data: serde_json::json!({
                            "guild_id": guild.to_string(),
                            "channel_id": channel.to_string(),
                            "user_id": me.to_string(),
                            "session_id": session,
                            "suppress": *role == "audience",
                            "request_to_speak_timestamp": if *role == "invited" {
                                serde_json::json!("2026-11-18T04:00:00.000000+00:00")
                            } else {
                                serde_json::Value::Null
                            },
                        }),
                    },
                    cx,
                );
                format!("in {channel} as {role}")
            }
            // The Stage view's leave button.
            ["leave-stage"] => match self.call.as_ref().map(|call| (call.guild, call.channel)) {
                Some((guild, channel)) => {
                    self.leave_stage_or_ask(guild, channel, cx);
                    format!("leave: alert {:?}", self.voice_alert)
                }
                None => "not in a call".to_owned(),
            },
            // "Show My Screen Share" of the call's More menu, off or on, for the call's channel.
            ["own-stream-hidden", value @ ("on" | "off")] => match self.call.as_ref().map(|call| call.channel) {
                Some(channel) => {
                    super::call_menus::set_own_stream_hidden(channel, *value == "on");
                    cx.notify();
                    format!("own stream hidden={value}")
                }
                None => "not in a call".to_owned(),
            },
            // Streamer Mode with Hide Personal Information, as their switches set them, on this run's storage.
            ["streamer", "on"] => {
                let me = self.stores.current_user.as_ref().map(|me| me.id);
                crate::notifications::set_switch("streaming_enable_streamer_mode", true, me);
                crate::notifications::set_switch("streamer_mode_hide_personal_information", true, me);
                cx.notify();
                format!("streamer mode on, hides personal information={}", self.streamer_hides_personal())
            }
            // The Stage's Requests to Speak sidebar, as its header toggle opens it.
            ["stage-requests", "open"] => {
                self.stage_requests_open = true;
                self.request_stage_requests_art();
                cx.notify();
                "stage requests open".to_owned()
            }
            ["participants", "open"] => {
                self.vv.participants_open = true;
                cx.notify();
                "participants popout open".to_owned()
            }
            ["ptt-mode", value @ ("on" | "off")] => {
                if self.kb_push_to_talk() != (*value == "on") {
                    self.kb_toggle_voice_mode();
                }
                cx.notify();
                format!("push-to-talk mode={}", self.kb_push_to_talk())
            }
            ["ptt-event", value @ ("on" | "off")] => {
                use crate::ui::settings::{Talk, set_push_to_talk_held};
                // A report of the system-wide hook.
                set_push_to_talk_held(Talk::Hook, *value == "on");
                self.ptt_held_changed();
                cx.notify();
                format!(
                    "ptt={} engine={}",
                    self.ptt_down,
                    dc_voice::prefs().processing.push_to_talk_held()
                )
            }
            ["speaking", "self", value @ ("on" | "off")] => {
                let Some(user_id) = self.stores.current_user.as_ref().map(|user| user.id) else {
                    return "no current user".to_owned();
                };
                if *value == "on" {
                    self.speaking.insert(user_id);
                } else {
                    self.speaking.remove(&user_id);
                }
                cx.notify();
                format!(
                    "local speaking={} mute={} deaf={}",
                    value, self.self_mute, self.self_deaf
                )
            }
            ["join"] => {
                self.join_voice(FIXTURE_GUILD, FIXTURE_VOICE, cx);
                "joining the fixture voice channel".to_owned()
            }
            ["leave"] => {
                self.leave_voice(cx);
                "left".to_owned()
            }
            // Before a live join: the microphone stays closed.
            ["mute"] => {
                if !self.self_mute {
                    self.toggle_self_mute(cx);
                }
                format!("self mute {}", self.self_mute)
            }
            ["state"] => match &self.call {
                Some(call) => format!(
                    "in call, connected {}, others present {}",
                    call.connected,
                    self.others_present()
                ),
                None => "not in a call".to_owned(),
            },
            ["engine"] => dc_voice::prefs().engine_report(),
            ["status", rest @ ..] => self.script_voice_status(rest),
            _ => "usage: voice join | voice leave | voice state | voice engine | voice status <text|clear>"
                .to_owned(),
        }
    }

    /// Capture only: a stream shown as live without a connection, ours (`watch` false) or the test person's that this
    /// client watches. Nothing is sent.
    #[cfg(feature = "capture")]
    pub(crate) fn fake_stream(
        &mut self,
        owner: u64,
        watch: bool,
        picture_size: (u32, u32),
        cx: &mut Context<Self>,
    ) -> &'static str {
        let Some((me, session)) = self.stream_identity() else {
            return "not in a call";
        };
        let Some(call) = &self.call else {
            return "not in a call";
        };
        let key = if call.guild != 0 {
            StreamKey::Guild {
                guild: call.guild,
                channel: call.channel,
                owner,
            }
        } else {
            StreamKey::Call {
                channel: call.channel,
                owner,
            }
        };
        let role = if watch { Role::Watch } else { Role::Send };
        let generation = STREAM_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        self.video.reclaim_generation = self.video.reclaim_generation.wrapping_add(1);
        let tracker = Tracker::new(key, role, me, session, Instant::now());
        let last = tracker.current();
        self.video.streams.insert(
            key,
            Live {
                generation,
                tracker,
                controls: StreamControls::new(),
                source: None,
                connected: false,
                retry: stream_backoff(),
                last,
                started: None,
                remote_quality: watch.then_some((Some(1440), 60)),
                privacy_code: None,
                video_known: false,
            },
        );
        if watch {
            // A stand-in picture, so the tile has something to draw: 64px squares, a lighter one each third.
            self.video_call_started(cx);
            let (width, height) = (picture_size.0.max(2), picture_size.1.max(2));
            let mut data = Vec::with_capacity((width * height * 4) as usize);
            for y in 0..height {
                for x in 0..width {
                    let cell = (x / 64 + y / 64) % 3;
                    let shade = [40u8, 110, 200][cell as usize];
                    data.extend_from_slice(&[shade, (x / 3) as u8, (y / 2) as u8, 255]);
                }
            }
            self.video.frames.store(dc_voice::RemoteFrame {
                user: owner,
                source: dc_voice::VideoSource::Stream(owner),
                picture: dc_media::Picture::from_bytes(width, height, dc_media::Layout::Rgba, data),
                colour: dc_media::Colour::default(),
            });
        }
        cx.notify();
        "a stream is shown without a connection; nothing was sent"
    }

    #[cfg(feature = "capture")]
    /// The capture-only start of the harness: the synthetic pattern at the lowest settings, ten seconds at most, and
    /// only when nobody else is in the channel. The answer says what happened.
    pub(crate) fn stream_start_synthetic(
        &mut self,
        with_others: bool,
        cx: &mut Context<Self>,
    ) -> &'static str {
        if self.call.as_ref().is_none_or(|call| !call.connected) {
            return "not in a connected call";
        }
        if self.others_present() && !with_others {
            return "refused: someone else is in the channel";
        }
        // `CLOUDCORD_SYNTH_STREAM=<width>x<height>@<fps>:<seconds>` (a live measurement in the fixture channel): the same
        // pattern at a real share's size and rate, for that long.
        let asked = std::env::var("CLOUDCORD_SYNTH_STREAM")
            .ok()
            .and_then(|text| synthetic_spec(&text));
        let (width, height, fps, bitrate) = match asked {
            Some((width, height, fps, _)) => (width, height, fps, 9_000_000),
            None => HARNESS_SOURCE,
        };
        let seconds = asked.map_or(HARNESS_STREAM_LIMIT, |spec| Duration::from_secs(spec.3));
        self.stream_start(
            StreamSource::Synthetic {
                width,
                height,
                fps,
                bitrate,
            },
            Started {
                name: "Synthetic".to_owned(),
                info: dc_media::screen::Source {
                    id: dc_media::screen::SourceId::Display(1),
                    name: "Synthetic".to_owned(),
                    width,
                    height,
                    refresh_hz: fps,
                    icon: None,
                },
                quality: if asked.is_some() {
                    (dc_media::screen::Resolution::Source, fps)
                } else {
                    (dc_media::screen::Resolution::P480, 5)
                },
                icon: None,
            },
            cx,
        );
        let own = self.video.streams.keys().copied().find(|key| {
            self.stores
                .current_user
                .as_ref()
                .is_some_and(|me| key.owner() == me.id)
        });
        if let Some(key) = own {
            cx.spawn(async move |this, cx| {
                let limit = if with_others {
                    Duration::from_secs(120)
                } else {
                    seconds
                };
                cx.background_executor().timer(limit).await;
                let _ = this.update(cx, |root, cx| root.stream_stop_key(key, cx));
            })
            .detach();
        }
        "started"
    }

    /// The call is left: every stream watched or sent in it ends, and no watch waits for it any more.
    pub(crate) fn streams_stop_all(&mut self, cx: &mut Context<Self>) {
        self.video.pending_watch = None;
        self.video.pending_restart = None;
        self.video.ended_focus = None;
        self.video.ended_failed = false;
        self.video.watched_owners.clear();
        let keys: Vec<StreamKey> = self.video.streams.keys().copied().collect();
        for key in keys {
            self.stream_stop_key(key, cx);
        }
    }

    /// After a voice state: the ended stream is forgotten once its owner streams again or leaves the channel, so a
    /// later end of a stream never watched does not bring its tile back.
    pub(super) fn ended_stream_voice_state(&mut self) {
        let Some(key) = self.video.ended_focus else {
            return;
        };
        let streaming = self
            .stores
            .voice_members(key.guild().unwrap_or(0), key.channel())
            .iter()
            .find(|state| state.user_id == key.owner())
            .map(|state| state.self_stream);
        // A failed stream stays until closed while its owner is in the channel (`FAILED` is not cleared by a voice
        // state); an ended one goes once its owner streams again or leaves.
        let keep = if self.video.ended_failed {
            streaming.is_some()
        } else {
            streaming == Some(false)
        };
        if !keep {
            self.video.ended_focus = None;
            self.video.ended_failed = false;
        }
    }

    /// Close Stream of the ended stream's tile (`Xi` of module 401843, `STREAM_CLOSE`): the tile goes, and the view
    /// with it.
    pub(super) fn close_ended_stream(&mut self, cx: &mut Context<Self>) {
        self.video.ended_failed = false;
        if let Some(key) = self.video.ended_focus.take()
            && self.vv.focus.tile == Some((key.owner(), super::video_tiles::TileKind::Stream))
        {
            self.vv.focus.tile = None;
        }
        cx.notify();
    }

    /// Ends the stream we send, if any (op 19 and the connection).
    pub(crate) fn stream_stop(&mut self, cx: &mut Context<Self>) {
        self.video.pending_restart = None;
        let own: Vec<StreamKey> = self
            .video
            .streams
            .iter()
            .filter(|(_, live)| live.last.role == Role::Send)
            .map(|(key, _)| *key)
            .collect();
        let stopped = !own.is_empty();
        for key in own {
            self.stream_stop_key(key, cx);
        }
        // What the desktop's picker gave ends with the stream, and the desktop stops showing it as shared.
        dc_media::screen::forget_pick();
        // `stopStream` (`D` of module 401843) closes the stream with `canShowFeedback` (module 220162, STREAM_CLOSE).
        if stopped {
            self.possibly_show_feedback(super::feedback::Kind::Stream { streamer: true }, cx);
        }
    }

    pub(super) fn stream_stop_key(&mut self, key: StreamKey, cx: &mut Context<Self>) {
        self.video.watched_owners.remove(&key.owner());
        let Some(mut live) = self.video.streams.remove(&key) else {
            return;
        };
        info!("stream: stop");
        live.controls.stop();
        self.video_forget_stream(key.owner(), cx);
        if live.last.role == Role::Send {
            self.streamer_mode_on_stream(false);
            self.sync_quest_heartbeats(cx);
        }
        let _ = live.tracker.stopped();
        let _ = self.requests.send(Request::StreamOp {
            op: Op::StreamDelete,
            data: streams::delete(&key),
        });
        if self.video.streams.is_empty() && self.video.pending_restart.is_none() {
            self.clear_go_live_thumbnails(cx);
            self.schedule_media_memory_reclaim(false, cx);
        }
        cx.notify();
    }

    /// Watching a stream: op 20; the connection starts when both dispatches arrive.
    pub(super) fn stream_watch(&mut self, key: StreamKey, cx: &mut Context<Self>) {
        let Some((me, session)) = self.stream_identity() else {
            return;
        };
        if self.video.streams.contains_key(&key) {
            return;
        }
        let generation = STREAM_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        self.video.reclaim_generation = self.video.reclaim_generation.wrapping_add(1);
        self.video_forget_stream(key.owner(), cx);
        self.video.watched_owners.insert(key.owner());
        let tracker = Tracker::new(key, Role::Watch, me, session, Instant::now());
        let last = tracker.current();
        self.video.streams.insert(
            key,
            Live {
                generation,
                tracker,
                controls: StreamControls::new(),
                source: None,
                connected: false,
                retry: stream_backoff(),
                last,
                started: None,
                remote_quality: None,
                privacy_code: None,
                video_known: false,
            },
        );
        // The Stream Volume and Mute of this owner, as last chosen.
        self.apply_stream_volume(key.owner());
        let _ = self.requests.send(Request::StreamOp {
            op: Op::StreamWatch,
            data: streams::watch(&key),
        });
        self.stream_watchdog(key, generation, cx);
        cx.notify();
    }

    /// The alert of `handleCameraUnavailable`: Camera Unavailable, the reason, Okay.
    pub(super) fn camera_error_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use gpui::{IntoElement, div, prelude::*};
        let reason = self.camera_error.clone()?;
        Some(super::modal::render_small(
            super::modal::Spec {
                id: "camera-error-modal",
                title: dc_intl::tr("Camera Unavailable").into(),
                subtitle: Some(div().child(reason).into_any_element()),
                body: None,
                buttons: vec![super::modal::button(
                    "camera-error-okay",
                    dc_intl::tr("Okay"),
                    super::modal::Tone::Primary,
                    |this, _, _| this.camera_error = None,
                )],
                close: Box::new(|this, _, _| this.camera_error = None),
            },
            cx,
        ))
    }

    /// What our own stream was started with.
    pub(super) fn own_started(&self) -> Option<Started> {
        let me = self.stores.current_user.as_ref()?.id;
        self.video
            .streams
            .iter()
            .find(|(key, live)| key.owner() == me && live.last.role == Role::Send)
            .and_then(|(_, live)| live.started.clone())
    }

    /// Wire stream key (`guild:...` / `call:...`) and title of our active outgoing Go Live stream.
    pub(super) fn own_stream_key(&self) -> Option<(String, String)> {
        let me = self.stores.current_user.as_ref()?.id;
        self.video
            .streams
            .iter()
            .find(|(key, live)| key.owner() == me && live.last.role == Role::Send)
            .map(|(key, live)| {
                (
                    key.to_string(),
                    live.started
                        .as_ref()
                        .map(|s| s.name.clone())
                        .unwrap_or_default(),
                )
            })
    }

    /// Picks the camera in Voice & Video or the camera menu: stored in `audio.video_device`, and switched to at once
    /// when our camera is on.
    pub(super) fn choose_camera(&mut self, id: String, cx: &mut Context<Self>) {
        crate::storage::set("audio.video_device", Value::String(id.clone()));
        if let Some(call) = &self.call
            && call.controls.camera_wanted()
        {
            call.controls.set_camera(Some(id));
        }
        cx.notify();
    }

    /// Module 773262 (`getSecureFramesState(streamKey)`): DAVE MLS epoch authenticator of `owner`'s stream.
    pub(super) fn stream_privacy_code_of(&self, owner: u64) -> Option<String> {
        self.video
            .streams
            .iter()
            .find(|(key, _)| key.owner() == owner)
            .and_then(|(_, live)| live.privacy_code.clone())
    }

    /// The stream of `owner` in our call, if we send it, watch it, or the voice state says they go live.
    pub(super) fn video_stream_of(&self, owner: u64) -> Option<StreamInfo> {
        let (_, live) = self
            .video
            .streams
            .iter()
            .find(|(key, _)| key.owner() == owner)?;
        Some(StreamInfo {
            role: live.last.role,
            label: live
                .started
                .as_ref()
                .map(|started| super::go_live::quality_badge(started.quality.0, started.quality.1))
                .or_else(|| {
                    live.remote_quality
                        .map(|(height, fps)| super::go_live::quality_text(height, fps))
                }),
            name: live.started.as_ref().map(|started| started.name.clone()),
            icon: live
                .started
                .as_ref()
                .and_then(|started| started.icon.clone()),
            viewer_ids: live.last.viewer_ids.clone(),
        })
    }

    /// `getActiveStreamForUser` of module 616356 as a stream tile reads it: `Some` for a stream this client sends or
    /// watches, and for one whose Watch Stream was pressed while voice still connects (`watchStream` of module 401843
    /// dispatches `STREAM_WATCH` at once, which sets it `CONNECTING`). The value: its picture has a stream id yet
    /// (always for our own).
    pub(super) fn stream_watch_progress(&self, owner: u64) -> Option<bool> {
        if let Some((_, live)) = self
            .video
            .streams
            .iter()
            .find(|(key, _)| key.owner() == owner)
        {
            return Some(live.last.role == Role::Send || live.video_known);
        }
        self.video
            .pending_watch
            .filter(|(pending, _)| *pending == owner)
            .map(|_| false)
    }

    /// The stream we send, if any.
    /// Whether this client sends a stream or watches one.
    pub(in crate::ui) fn in_a_stream(&self) -> bool {
        !self.video.streams.is_empty()
    }

    pub(super) fn own_stream(&self) -> Option<StreamInfo> {
        let me = self.stores.current_user.as_ref()?.id;
        self.video_stream_of(me)
            .filter(|info| info.role == Role::Send)
    }

    /// Watch Stream on a tile of `owner`'s stream in our call (`watchStream` of module 401843). Several streams
    /// stay watched when that was asked for (`forceMultiple`: the eye button, a shift click) or two of others
    /// already are; else the others stop and the tile is focused.
    pub(super) fn watch_stream_of(&mut self, owner: u64, cx: &mut Context<Self>) {
        self.watch_stream_with(owner, false, cx);
    }

    pub(super) fn watch_stream_with(
        &mut self,
        owner: u64,
        force_multiple: bool,
        cx: &mut Context<Self>,
    ) {
        self.video.unwatched_by_hand.remove(&owner);
        let Some(call) = &self.call else {
            return;
        };
        if !call.connected || self.stream_identity().is_none() {
            // Voice must connect before Go Live streams open (`225123.js` / `505293.js`): queue
            // the watch so `Event::Connected` launches it right after voice is up.
            let others_count = self
                .watched_streams()
                .into_iter()
                .filter(|(other, _)| *other != owner)
                .count();
            if !allows_multiple(force_multiple, others_count) {
                self.vv.focus.tile = Some((owner, super::video_tiles::TileKind::Stream));
                cx.notify();
            }
            self.video.pending_watch = Some((owner, force_multiple));
            return;
        }
        let (guild, channel) = (call.guild, call.channel);
        let others: Vec<u64> = self
            .watched_streams()
            .into_iter()
            .map(|(other, _)| other)
            .filter(|other| *other != owner)
            .collect();
        let multiple = allows_multiple(force_multiple, others.len());
        if !multiple {
            for other in others {
                self.unwatch_stream_of(other, cx);
            }
            self.vv.focus.tile = Some((owner, super::video_tiles::TileKind::Stream));
            cx.notify();
        }
        let key = if guild != 0 {
            StreamKey::Guild {
                guild,
                channel,
                owner,
            }
        } else {
            StreamKey::Call { channel, owner }
        };
        self.stream_watch(key, cx);
    }

    /// Module 505293 `x`: in a DM call every stream is watched without asking, and a watched stream that ended while
    /// its owner is still live is watched again, without moving the focus (`watchStream(..., {noFocus: true})`).
    /// Without it a stream the server ended (or a call that started over) left the Watch Stream card, and pressing it
    /// went through joining the call. Not for owners this account stopped watching by hand, until they stop streaming.
    pub(super) fn dm_auto_watch(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self
            .call
            .as_ref()
            .filter(|call| call.guild == 0 && call.connected)
        else {
            return;
        };
        let channel = call.channel;
        if self.stream_identity().is_none() {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let streamers = self.streamers_in_call().unwrap_or_default();
        self.video
            .unwatched_by_hand
            .retain(|owner| streamers.contains(owner));
        for owner in streamers {
            if Some(owner) == me || self.video.unwatched_by_hand.contains(&owner) {
                continue;
            }
            let watching = self.video.streams.iter().any(|(key, live)| {
                key.owner() == owner
                    && live.last.role == Role::Watch
                    && !matches!(live.last.status, streams::StreamStatus::Ended(_))
            });
            if !watching {
                info!("stream: watching a DM call stream on its own");
                self.stream_watch(StreamKey::Call { channel, owner }, cx);
            }
        }
    }

    /// Watch Stream on a tile of the call `(guild, channel)` (`handleSelectParticipant` of module 540462:
    /// `selectVoiceChannel` of the tile's own call when this account is not in it, then `watchStream`). The call is
    /// the one the tile belongs to, not the channel open in the main window: the popped-out or full-screen call shows
    /// tiles while the main window may show another conversation.
    pub(super) fn watch_stream_joining(
        &mut self,
        guild: u64,
        channel: u64,
        owner: u64,
        cx: &mut Context<Self>,
    ) {
        if self.call.as_ref().map(|c| (c.guild, c.channel)) != Some((guild, channel)) {
            if guild == 0 {
                self.join_dm_call(channel, false, cx);
            } else {
                self.join_voice(guild, channel, cx);
            }
        }
        self.watch_stream_of(owner, cx);
    }

    /// Whether `owner` is live in the call here.
    fn streams_in_call(&self, owner: u64) -> bool {
        self.call.as_ref().is_some_and(|call| {
            self.stores
                .voice_members(call.guild, call.channel)
                .into_iter()
                .any(|state| state.user_id == owner && state.self_stream)
        })
    }

    /// Voice connected (and our voice state is present), or the call is gone: launch or drop the pending watch.
    pub(super) fn stream_pending_watch(&mut self, cx: &mut Context<Self>) {
        let Some(call) = &self.call else {
            self.video.pending_watch = None;
            return;
        };
        if call.connected
            && self.stream_identity().is_some()
            && let Some((owner, multiple)) = self.video.pending_watch.take()
            && self.streams_in_call(owner)
        {
            self.watch_stream_with(owner, multiple, cx);
        }
    }

    /// Gives the call's stream audio mix the level stored for `owner`'s stream.
    pub(super) fn apply_stream_volume(&self, owner: u64) {
        if let Some(call) = &self.call {
            call.controls
                .hub()
                .set_stream_volume(owner, super::stream_volume::gain(owner));
        }
    }

    /// Stops watching `owner`'s stream (the tile menu).
    pub(super) fn unwatch_stream_of(&mut self, owner: u64, cx: &mut Context<Self>) {
        self.video.unwatched_by_hand.insert(owner);
        let key = self
            .video
            .streams
            .iter()
            .find(|(key, live)| key.owner() == owner && live.last.role == Role::Watch)
            .map(|(key, _)| *key);
        if let Some(key) = key {
            self.stream_stop_key(key, cx);
            self.possibly_show_feedback(super::feedback::Kind::Stream { streamer: false }, cx);
        }
    }

    /// The 30 second rendezvous bound: fails the stream when the gateway never names its server.
    fn stream_watchdog(&mut self, key: StreamKey, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(streams::RENDEZVOUS_TIMEOUT + Duration::from_secs(1))
                .await;
            let _ = this.update(cx, |root, cx| {
                let update = root
                    .video
                    .streams
                    .get_mut(&key)
                    .filter(|live| live.generation == generation)
                    .and_then(|live| live.tracker.tick(Instant::now()));
                if let Some(update) = update {
                    root.stream_changed(update, true, cx);
                }
            });
        })
        .detach();
    }

    /// The `STREAM_*` dispatches of the main gateway.
    pub(super) fn stream_dispatch(&mut self, name: &str, data: &Value, cx: &mut Context<Self>) {
        if !name.starts_with("STREAM_") {
            return;
        }
        let Some(dispatch) = streams::parse_dispatch(name, data) else {
            return;
        };
        let key = dispatch.key();
        let created = matches!(dispatch, Dispatch::Create { .. });
        let ended_by_server = matches!(dispatch, Dispatch::Delete { .. });
        let stage = self
            .call
            .as_ref()
            .is_some_and(|call| self.is_stage_voice_channel(call.guild, call.channel));
        if created
            && self
                .video
                .streams
                .get(&key)
                .is_some_and(|live| live.last.role == Role::Send)
            && let StreamKey::Guild { guild, owner, .. } = key
            && self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|me| me.id == owner)
        {
            let member_count = self.stores.member_counts.get_member_count(guild);
            if super::go_live::should_notify_friends_on_stream_create(
                Some(guild),
                member_count,
                self.notify_friends_on_go_live(),
            ) {
                let _ = self.requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::POST,
                    route: format!("/streams/{key}/notify"),
                    body: None,
                });
            }
        }
        if let Some(live) = self.video.streams.get_mut(&key) {
            let step = live.tracker.dispatch(&dispatch, Instant::now());
            if let Some(mut join) = step.join {
                join.stage = stage;
                let hub = match &self.call {
                    Some(call) => call.controls.hub(),
                    None => return,
                };
                if live.connected {
                    // `STREAM_SERVER_UPDATE` of a stream already connected (module 753181 `t.connect(endpoint,
                    // token)`): the old connection ends and its late events are dropped by generation.
                    live.controls = live.controls.renew();
                    live.generation = STREAM_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
                    live.remote_quality = None;
                    live.video_known = false;
                    info!("stream: server named again, reconnecting");
                } else {
                    info!("stream: both dispatches in, connecting");
                }
                live.connected = true;
                let source = live.source;
                let controls = live.controls.clone();
                let generation = live.generation;
                let _ = self.requests.send(Request::StreamConnect {
                    join,
                    source,
                    hub,
                    controls,
                    generation,
                });
            }
            if let Some(update) = step.update {
                self.stream_changed(update, !ended_by_server, cx);
            }
        }
        if ended_by_server
            && self
                .video
                .pending_restart
                .as_ref()
                .is_some_and(|pending| pending.key == key)
            && let Some(PendingRestart {
                source,
                started,
                focus,
                ..
            }) = self.video.pending_restart.take()
        {
            self.stream_start(source, started, cx);
            self.vv.focus.tile = focus;
        }
    }

    /// An event of a stream's own voice connection.
    pub(super) fn on_stream_event(
        &mut self,
        generation: u64,
        key: StreamKey,
        event: StreamEvent,
        cx: &mut Context<Self>,
    ) {
        info!(?event, "stream connection event");
        let Some(live) = self
            .video
            .streams
            .get_mut(&key)
            .filter(|live| live.generation == generation)
        else {
            return;
        };
        if matches!(event, StreamEvent::Video) {
            if !live.video_known {
                live.video_known = true;
                cx.notify();
            }
            return;
        }
        if let StreamEvent::Quality { height, fps } = event {
            live.remote_quality = Some((height, fps));
            cx.notify();
            return;
        }
        if let StreamEvent::Live { privacy_code } = &event {
            live.privacy_code = privacy_code.clone();
            live.retry.succeed();
        } else if matches!(event, StreamEvent::Connected) {
            live.retry.succeed();
        }
        if let StreamEvent::Ended { reason } = &event
            && !dc_voice::ended_locally(reason)
            && let Some((join, update)) = live.tracker.lost()
        {
            // Module 921747 `_handleDisconnect` + 225123 `StreamRTCConnectionStore`: ping the
            // stream server (`OP 21 STREAM_PING`) and reconnect after backoff once voice is up.
            let delay = live.retry.fail(&mut rand::rng());
            live.controls = live.controls.renew();
            live.generation = STREAM_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
            live.remote_quality = None;
            live.video_known = false;
            let generation = live.generation;
            info!(
                ?reason,
                delay_ms = delay.as_millis() as u64,
                "stream connection lost; reconnecting"
            );
            let _ = self.requests.send(Request::StreamOp {
                op: Op::StreamPing,
                data: streams::ping(&key),
            });
            if let Some(update) = update {
                self.stream_changed(update, true, cx);
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |root, cx| {
                    root.stream_reconnect(key, generation, join, cx)
                });
            })
            .detach();
            return;
        }
        if let Some(update) = live.tracker.connection(&event) {
            self.stream_changed(update, true, cx);
        }
    }

    /// Capture only: the watched stream of `owner` fails as a connection that ended for good would make it.
    #[cfg(feature = "capture")]
    pub(crate) fn script_stream_fail(&mut self, owner: u64, cx: &mut Context<Self>) -> String {
        let key = self
            .video
            .streams
            .iter()
            .find(|(key, live)| key.owner() == owner && live.last.role == Role::Watch)
            .map(|(key, _)| *key);
        let Some(key) = key else {
            return "no watched stream of that owner".to_owned();
        };
        let update = self.video.streams.get_mut(&key).and_then(|live| {
            live.tracker.connection(&StreamEvent::Ended {
                reason: dc_voice::DisconnectReason::Failed("harness"),
            })
        });
        match update {
            Some(update) => {
                self.stream_changed(update, true, cx);
                "stream failed".to_owned()
            }
            None => "no status change".to_owned(),
        }
    }

    /// The backoff of a lost stream connection ran out: connect again, unless the stream ended or another connection
    /// took its place meanwhile. If voice itself is still reconnecting, defer until voice connects first so the
    /// stream never races ahead of voice on a degraded link.
    fn stream_reconnect(
        &mut self,
        key: StreamKey,
        generation: u64,
        mut join: streams::StreamJoin,
        cx: &mut Context<Self>,
    ) {
        let Some(call) = self.call.as_ref() else {
            return;
        };
        join.stage = self.is_stage_voice_channel(call.guild, call.channel);
        let Some(live) = self
            .video
            .streams
            .get(&key)
            .filter(|live| live.generation == generation)
        else {
            return;
        };
        if !call.connected {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |root, cx| {
                    root.stream_reconnect(key, generation, join, cx)
                });
            })
            .detach();
            return;
        }
        let hub = call.controls.hub();
        let _ = self.requests.send(Request::StreamConnect {
            join,
            source: live.source,
            hub,
            controls: live.controls.clone(),
            generation,
        });
    }

    /// Records a status change; an ended stream is dropped, and the gateway told when it does not know yet.
    fn stream_changed(&mut self, update: StreamUpdate, tell_gateway: bool, cx: &mut Context<Self>) {
        info!(status = ?update.status, viewers = update.viewers, "stream status");
        let key = update.key;
        if let StreamStatus::Ended(reason) = update.status {
            if reason == EndReason::StreamFull {
                self.stream_was_full(key.to_string(), cx);
            }
            if let Some(live) = self.video.streams.remove(&key) {
                let focused =
                    self.vv.focus.tile == Some((key.owner(), super::video_tiles::TileKind::Stream));
                if live.last.role == Role::Send {
                    self.streamer_mode_on_stream(false);
                    self.video.pending_restart = None;
                    if focused {
                        self.vv.focus.tile = None;
                    }
                }
                // Both roles: a stream that starts again shows its new pictures, never the last one of this session.
                self.video_forget_stream(key.owner(), cx);
                // `STREAM_DELETE` (module 616356): ENDED unless unavailable or unauthorized; kept only for the
                // stream on screen (`b !== r && w(r)`), and never in a Stage (module 566331 closes it there).
                if !tell_gateway
                    && live.last.role == Role::Watch
                    && focused
                    && matches!(
                        reason,
                        EndReason::UserRequested | EndReason::Other | EndReason::RateLimited
                    )
                    && !self.is_stage_voice_channel(key.guild().unwrap_or(0), key.channel())
                {
                    self.video.ended_focus = Some(key);
                    self.video.ended_failed = false;
                }
                // Module 768088: a watched stream on screen that failed stays as "Stream failed to start :(".
                if reason == EndReason::Failed
                    && live.last.role == Role::Watch
                    && focused
                    && !self.is_stage_voice_channel(key.guild().unwrap_or(0), key.channel())
                {
                    self.video.ended_focus = Some(key);
                    self.video.ended_failed = true;
                }
                live.controls.stop();
                if let Some(message) = share_error_message(live.last.role, live.last.status, reason)
                {
                    self.put_critical_toast(message.to_owned(), cx);
                }
                if tell_gateway && reason != EndReason::StreamFull {
                    let _ = self.requests.send(Request::StreamOp {
                        op: Op::StreamDelete,
                        data: streams::delete(&key),
                    });
                }
            }
            if !self.streams_in_call(key.owner()) {
                self.video.watched_owners.remove(&key.owner());
            }
        } else if let Some(live) = self.video.streams.get_mut(&key) {
            // `SE`: a viewer came or went while the stream stayed live; we are not counted among a stream's viewers.
            let was = live.last.clone();
            if was.status == StreamStatus::Live && update.status == StreamStatus::Live {
                let own = |role: Role, viewers: usize| match role {
                    Role::Watch => viewers.saturating_sub(1),
                    Role::Send => viewers,
                };
                if let Some(sound) = super::voice_sounds::viewer_sound(
                    own(was.role, was.viewers),
                    own(update.role, update.viewers),
                ) {
                    crate::sounds::play_event(sound);
                }
            }
            live.last = update;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sender_failures_are_visible_without_warning_on_normal_stops_or_watched_streams() {
        for status in [
            StreamStatus::Starting,
            StreamStatus::Connecting,
            StreamStatus::Live,
            StreamStatus::Paused,
        ] {
            assert!(share_error_message(Role::Send, status, EndReason::Failed).is_some());
            assert!(share_error_message(Role::Watch, status, EndReason::Failed).is_none());
            assert!(share_error_message(Role::Send, status, EndReason::UserRequested).is_none());
        }
        assert_eq!(
            share_error_message(Role::Send, StreamStatus::Connecting, EndReason::Failed),
            Some(dc_intl::t("0jrNET"))
        );
        assert_eq!(
            share_error_message(Role::Send, StreamStatus::Live, EndReason::Failed),
            Some(dc_intl::t("GFr0GR"))
        );
    }

    #[cfg(feature = "capture")]
    #[test]
    fn a_failed_local_share_reports_once_and_a_stale_failure_does_not_stop_its_replacement() {
        std::thread::Builder::new()
            .stack_size(128 << 20)
            .spawn(|| {
                let mut app = gpui::TestAppContext::single();
                let (requests, _queue) = crate::net::request_channel();
                let (updates, _) = tokio::sync::mpsc::unbounded_channel();
                let (root, cx) = app.add_window_view(|_, cx| Root::new(requests, updates, cx));
                root.update(cx, |root, cx| {
                    let key = StreamKey::Call {
                        channel: 7,
                        owner: 9,
                    };
                    let failure = || StreamEvent::Ended {
                        reason: dc_voice::DisconnectReason::Failed(
                            "Screen capture could not start",
                        ),
                    };
                    for generation in [1, 2] {
                        let tracker =
                            Tracker::new(key, Role::Send, 9, "session".into(), Instant::now());
                        root.video.streams.insert(
                            key,
                            Live {
                                generation,
                                last: tracker.current(),
                                tracker,
                                controls: StreamControls::new(),
                                source: None,
                                connected: false,
                                retry: stream_backoff(),
                                started: None,
                                remote_quality: None,
                                privacy_code: None,
                                video_known: false,
                            },
                        );
                        root.on_stream_event(generation - 1, key, failure(), cx);
                        assert!(root.video.streams.contains_key(&key));
                        assert!(root.app_toast.is_none());
                        if generation == 1 {
                            root.on_stream_event(generation, key, failure(), cx);
                            let toast = root.app_toast.take().expect("sender failure");
                            assert!(toast.critical);
                            assert_eq!(toast.message, dc_intl::t("0jrNET"));
                            root.on_stream_event(generation, key, failure(), cx);
                        } else {
                            let stopped = StreamEvent::Ended {
                                reason: dc_voice::DisconnectReason::Requested,
                            };
                            root.on_stream_event(generation, key, stopped, cx);
                        }
                        assert!(!root.video.streams.contains_key(&key));
                        assert!(root.app_toast.is_none());
                    }
                });
                cx.run_until_parked();
                app.update(|cx| cx.quit());
                app.run_until_parked();
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn a_third_stream_joins_the_two_already_watched() {
        assert!(!super::allows_multiple(false, 0));
        assert!(!super::allows_multiple(false, 1));
        assert!(super::allows_multiple(false, 2));
        assert!(super::allows_multiple(true, 0));
    }

    use super::*;

    fn frame(user: u64, source: VideoSource) -> RemoteFrame {
        RemoteFrame {
            user,
            source,
            picture: dc_media::Picture::from_bytes(2, 2, dc_media::Layout::Rgba, vec![0; 16]),
            colour: dc_media::Colour::default(),
        }
    }

    #[test]
    fn the_latest_picture_per_source_is_kept_and_repaints_coalesce() {
        let frames = Frames::default();
        assert!(!frames.take_dirty());
        frames.store(frame(1, VideoSource::Camera));
        frames.store(frame(1, VideoSource::Camera));
        frames.store(frame(1, VideoSource::Stream(1)));
        assert!(frames.take_dirty(), "one repaint for three pictures");
        assert!(!frames.take_dirty());
        assert!(frames.latest(1, VideoSource::Camera).is_some());
        assert!(frames.latest(2, VideoSource::Camera).is_none());
        assert_eq!(frames.seen.load(Ordering::Relaxed), 3);
        frames.clear();
        assert!(frames.latest(1, VideoSource::Stream(1)).is_none());
    }

    #[test]
    fn a_picture_wakes_the_task_at_once_and_none_is_lost() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let frames = Frames::default();
        // Nothing arrived: the idle check ends the wait.
        let started = std::time::Instant::now();
        // The timer is made inside the runtime.
        runtime.block_on(async {
            frames
                .arrival(tokio::time::sleep(Duration::from_millis(30)))
                .await
        });
        assert!(started.elapsed() >= Duration::from_millis(25));
        // A picture stored before the task waits is not lost, and the wait ends without the idle check.
        frames.store(frame(1, VideoSource::Stream(1)));
        let started = std::time::Instant::now();
        runtime.block_on(frames.arrival(std::future::pending()));
        assert!(started.elapsed() < Duration::from_millis(25));
        assert!(frames.take_dirty());
        // Pictures until the task took the last one wake it once.
        frames.store(frame(1, VideoSource::Stream(1)));
        frames.store(frame(1, VideoSource::Stream(1)));
        runtime.block_on(frames.arrival(std::future::pending()));
        assert!(frames.take_dirty());
        // The timer is made inside the runtime.
        runtime.block_on(async {
            frames
                .arrival(tokio::time::sleep(Duration::from_millis(5)))
                .await
        });
        assert!(!frames.take_dirty());
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    /// A held source asks for a redraw at once, then at most once per `PROBE_EVERY`, each source on its own.
    #[test]
    fn a_held_source_asks_for_a_redraw_at_most_once_per_interval() {
        let mut probed = HashMap::new();
        let camera: Key = (1, VideoSource::Camera);
        let stream: Key = (2, VideoSource::Stream(2));
        let start = std::time::Instant::now();
        assert!(probe_due(&mut probed, &camera, start));
        assert!(!probe_due(&mut probed, &camera, start + PROBE_EVERY / 2));
        assert!(probe_due(&mut probed, &stream, start + PROBE_EVERY / 2));
        assert!(probe_due(&mut probed, &camera, start + PROBE_EVERY));
        assert!(!probe_due(&mut probed, &stream, start + PROBE_EVERY));
    }

    fn dummy_nv12(surface: u64, generation: u64) -> Arc<gpui::Nv12Frame> {
        Arc::new(gpui::Nv12Frame {
            surface,
            generation,
            width: 4,
            height: 2,
            source: gpui::Nv12Source::Cpu(Arc::new(vec![0u8; gpui::Nv12Frame::len(4, 2)])),
            colour: gpui::Nv12Colour::default(),
        })
    }

    #[test]
    fn switching_from_even_nv12_to_odd_or_non_nv12_clears_nv12_state() {
        let mut video = Video::default();
        let now = std::time::Instant::now();
        let kept: Key = (1, VideoSource::Stream(1));
        let switched_odd: Key = (2, VideoSource::Stream(2));
        let cpu_only: Key = (3, VideoSource::Camera);

        let even = dc_media::Picture::from_bytes(
            4,
            2,
            dc_media::Layout::Nv12,
            vec![0u8; dc_media::Layout::Nv12.len(4, 2).unwrap()],
        );
        let odd = dc_media::Picture::from_bytes(
            3,
            2,
            dc_media::Layout::Nv12,
            vec![0u8; dc_media::Layout::Nv12.len(3, 2).unwrap()],
        );
        let i420 = dc_media::Picture::from_bytes(
            4,
            2,
            dc_media::Layout::I420,
            vec![0u8; dc_media::Layout::I420.len(4, 2).unwrap()],
        );
        assert!(gpu_picture(&even));
        assert!(!gpu_picture(&odd));
        assert!(!gpu_picture(&i420));

        let s_kept = gpui::Nv12Frame::new_surface();
        let s_odd = gpui::Nv12Frame::new_surface();
        video.nv12.insert(kept, (1, dummy_nv12(s_kept, 1)));
        video.nv12_surfaces.insert(kept, s_kept);
        video.nv12_drawn.borrow_mut().insert(kept, now);
        video.probed.insert(kept, now);

        video.nv12.insert(switched_odd, (2, dummy_nv12(s_odd, 2)));
        video.nv12_surfaces.insert(switched_odd, s_odd);
        video.nv12_drawn.borrow_mut().insert(switched_odd, now);
        video.probed.insert(switched_odd, now);
        video.probed.insert(cpu_only, now);

        // `switched_odd` drops out of `gpu_keys` (e.g. odd NV12 1279x720 or I420 fallback).
        let (dropped, surfaces) = video.prune_non_gpu_nv12(&[kept]);
        assert!(dropped);
        assert_eq!(surfaces, vec![s_odd]);
        assert!(!video.nv12.contains_key(&switched_odd));
        assert!(!video.nv12_surfaces.contains_key(&switched_odd));
        assert!(!video.nv12_drawn.borrow().contains_key(&switched_odd));
        assert!(!video.probed.contains_key(&switched_odd));

        // The source still on even NV12 and an unrelated CPU-only source stay intact.
        assert!(video.nv12.contains_key(&kept));
        assert_eq!(video.nv12_surfaces.get(&kept), Some(&s_kept));
        assert!(video.nv12_drawn.borrow().contains_key(&kept));
        assert!(video.probed.contains_key(&kept));
        assert!(video.probed.contains_key(&cpu_only));

        // Now `kept` switches to I420 as well (`gpu_keys` empty).
        let (dropped, surfaces) = video.prune_non_gpu_nv12(&[]);
        assert!(dropped);
        assert_eq!(surfaces, vec![s_kept]);
        assert!(video.nv12.is_empty());
        assert!(video.nv12_surfaces.is_empty());
        assert!(video.nv12_drawn.borrow().is_empty());

        // Pruning again when already clear reports no transition.
        let (dropped, surfaces) = video.prune_non_gpu_nv12(&[]);
        assert!(!dropped);
        assert!(surfaces.is_empty());
    }

    #[test]
    fn forgetting_a_stream_clears_nv12_and_tracking_state_only_for_that_key() {
        let mut video = Video::default();
        let now = std::time::Instant::now();
        let target: Key = (10, VideoSource::Stream(10));
        let other: Key = (20, VideoSource::Stream(20));

        let s_target = gpui::Nv12Frame::new_surface();
        let s_other = gpui::Nv12Frame::new_surface();
        let frame_for = |user| RemoteFrame {
            user,
            source: VideoSource::Stream(user),
            picture: dc_media::Picture::from_bytes(
                4,
                2,
                dc_media::Layout::Nv12,
                vec![0u8; dc_media::Layout::Nv12.len(4, 2).unwrap()],
            ),
            colour: dc_media::Colour::default(),
        };
        video.frames.store(frame_for(10));
        video.frames.store(frame_for(20));

        let frame_gen = video.tile_bounds.borrow_mut().begin_frame();
        for (key, surface) in [(target, s_target), (other, s_other)] {
            video.nv12.insert(key, (1, dummy_nv12(surface, 1)));
            video.nv12_surfaces.insert(key, surface);
            video.nv12_drawn.borrow_mut().insert(key, now);
            video.spares.insert(
                key,
                Spare {
                    whole: vec![1; 8],
                    out: vec![2; 8],
                },
            );
            video.probed.insert(key, now);
            video
                .tile_bounds
                .borrow_mut()
                .record(frame_gen, key, (10., 10., 200., 120.));
            video.regrow.borrow_mut().insert(key);
            video.held.push(key);
        }
        video.debug_preview.set(Some(target));

        let (images, surfaces) = video.forget_source(&target);
        assert!(images.is_empty());
        assert_eq!(surfaces, vec![s_target]);
        assert!(video.frames.latest(10, VideoSource::Stream(10)).is_none());
        assert!(!video.nv12.contains_key(&target));
        assert!(!video.nv12_surfaces.contains_key(&target));
        assert!(!video.nv12_drawn.borrow().contains_key(&target));
        assert!(!video.spares.contains_key(&target));
        assert!(!video.probed.contains_key(&target));
        assert_eq!(video.tile_bounds.borrow().current_of(&target), None);
        assert!(!video.regrow.borrow().contains(&target));
        assert!(!video.held.contains(&target));
        assert_eq!(video.debug_preview.get(), None);

        // Other stream stays untouched.
        assert!(video.frames.latest(20, VideoSource::Stream(20)).is_some());
        assert!(video.nv12.contains_key(&other));
        assert_eq!(video.nv12_surfaces.get(&other), Some(&s_other));
        assert!(video.nv12_drawn.borrow().contains_key(&other));
        assert!(video.spares.contains_key(&other));
        assert!(video.probed.contains_key(&other));
        assert!(video.tile_bounds.borrow().current_of(&other).is_some());
        assert!(video.regrow.borrow().contains(&other));
        assert!(video.held.contains(&other));
    }
}

#[cfg(test)]
mod gpu_colour_tests {
    use std::sync::Arc;

    /// gpui's coefficients are the standard BT.601 and BT.709 ones.
    #[test]
    fn the_coefficients_are_the_standard_ones() {
        let close = |a: [f32; 6], b: [f32; 6]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.002);
        let of = |bt709, full_range| {
            gpui::Nv12Colour {
                bt709,
                full_range,
                chroma_centred: false,
            }
            .coefficients()
        };
        assert!(close(
            of(false, false),
            [16. / 255., 1.164, 1.596, 2.018, 0.391, 0.813]
        ));
        assert!(close(
            of(true, false),
            [16. / 255., 1.164, 1.793, 2.112, 0.213, 0.533]
        ));
        assert!(close(of(false, true), [0., 1., 1.402, 1.772, 0.344, 0.714]));
    }

    /// A GPU picture is NV12 of even sizes holding exactly its bytes.
    #[test]
    fn only_even_sizes_with_exact_data_are_valid() {
        let frame = |width: u32, height: u32, len: usize| gpui::Nv12Frame {
            surface: gpui::Nv12Frame::new_surface(),
            generation: 1,
            width,
            height,
            source: gpui::Nv12Source::Cpu(Arc::new(vec![0u8; len])),
            colour: gpui::Nv12Colour::default(),
        };
        assert_eq!(gpui::Nv12Frame::len(4, 2), 12);
        assert!(frame(4, 2, 12).is_valid());
        assert!(!frame(4, 2, 11).is_valid());
        assert!(!frame(3, 2, gpui::Nv12Frame::len(3, 2)).is_valid());
    }

    /// The GPU path's colour conversion (gpui's coefficients, applied as the NV12 shader applies them: Cb in the first
    /// chroma byte, Cr in the second) gives the CPU path's pixels for every matrix and range, on colours whose chroma
    /// differs in both components.
    #[test]
    fn the_gpu_matrices_give_the_cpu_pixels() {
        const BARS: [(u8, u8, u8); 8] = [
            (180, 128, 128),
            (162, 44, 142),
            (131, 156, 44),
            (112, 72, 58),
            (84, 184, 198),
            (65, 100, 212),
            (35, 212, 114),
            (16, 128, 128),
        ];
        let (width, height) = (32usize, 4usize);
        let mut data = vec![0u8; width * height * 3 / 2];
        for y in 0..height {
            for x in 0..width {
                data[y * width + x] = BARS[x / 4].0;
            }
        }
        for y in 0..height / 2 {
            for x in 0..width / 2 {
                let at = width * height + y * width + x * 2;
                data[at] = BARS[x / 2].1;
                data[at + 1] = BARS[x / 2].2;
            }
        }
        let picture = dc_media::Picture::from_bytes(
            width as u32,
            height as u32,
            dc_media::Layout::Nv12,
            data,
        );
        assert!(super::gpu_picture(&picture));
        for (bt709, full_range) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut cpu = vec![0u8; width * height * 4];
            picture
                .write_bgra_in(
                    &mut cpu,
                    dc_media::Colour {
                        bt709,
                        full_range,
                        chroma_centred: false,
                    },
                )
                .unwrap();
            let [black, luma, cr_r, cb_b, cb_g, cr_g] = gpui::Nv12Colour {
                bt709,
                full_range,
                chroma_centred: false,
            }
            .coefficients();
            for (bar, (y, cb, cr)) in BARS.iter().enumerate() {
                let l = (f32::from(*y) / 255. - black) * luma;
                let (cb, cr) = (
                    f32::from(*cb) / 255. - 128. / 255.,
                    f32::from(*cr) / 255. - 128. / 255.,
                );
                let gpu = [l + cb_b * cb, l - cb_g * cb - cr_g * cr, l + cr_r * cr]
                    .map(|value| (value.clamp(0., 1.) * 255.).round() as i32);
                for x in [bar * 4 + 1, bar * 4 + 2] {
                    let at = (width + x) * 4;
                    let cpu = [cpu[at], cpu[at + 1], cpu[at + 2]].map(i32::from);
                    for (gpu, cpu) in gpu.iter().zip(cpu) {
                        assert!(
                            (gpu - cpu).abs() <= 1,
                            "bt709 {bt709} full {full_range} bar {bar}: gpu {gpu:?} cpu {cpu:?}"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod camera_text_tests {
    use super::camera_failure_text;

    #[test]
    fn only_a_missing_camera_reads_as_undetected() {
        assert_eq!(
            camera_failure_text(dc_media::camera::NOT_FOUND),
            "Uh oh, we can't detect any camera."
        );
        let busy = "Camera is busy or unavailable.";
        assert_eq!(camera_failure_text(busy), busy);
        assert_eq!(
            camera_failure_text("Camera RGB frame is not 24-bit uncompressed"),
            "Camera RGB frame is not 24-bit uncompressed"
        );
    }

    #[test]
    fn occlusion_rect_check_distinguishes_covered_from_side_by_side() {
        use super::rect_substantially_covers;
        // Fullscreen window completely covered by another app on the same monitor.
        assert!(rect_substantially_covers(
            (0, 0, 1920, 1080),
            (0, 0, 1920, 1080)
        ));
        // Maximized app covering >=95% (leaving only taskbar strip).
        assert!(rect_substantially_covers(
            (0, 0, 1920, 1080),
            (0, 0, 1920, 1040)
        ));
        // Floating app window centered over a fullscreen call keeps the stream visible.
        assert!(!rect_substantially_covers(
            (0, 0, 1920, 1080),
            (200, 120, 1720, 960)
        ));
        // Taskbar focus on a fullscreen call must not pause the stream.
        assert!(!rect_substantially_covers(
            (0, 0, 1920, 1080),
            (0, 1032, 1920, 1080)
        ));
        // Large non-maximized window leaving border margins stays below 95% and keeps playing.
        assert!(!rect_substantially_covers(
            (0, 0, 1920, 1080),
            (60, 40, 1860, 1040)
        ));
        // Side-by-side half-screen window does NOT substantially cover it.
        assert!(!rect_substantially_covers(
            (0, 0, 1920, 1080),
            (0, 0, 960, 1080)
        ));
        // Window on a second monitor does not overlap at all.
        assert!(!rect_substantially_covers(
            (0, 0, 1920, 1080),
            (1920, 0, 3840, 1080)
        ));
    }

    #[test]
    fn foreground_opacity_rejects_transparent_and_layered_overlays() {
        use super::foreground_window_is_opaque;
        const TRANSPARENT: u32 = 0x20;
        const LAYERED: u32 = 0x80000;
        const LWA_COLORKEY: u32 = 0x1;
        const LWA_ALPHA: u32 = 0x2;

        // Normal opaque window.
        assert!(foreground_window_is_opaque(
            0,
            TRANSPARENT,
            LAYERED,
            None,
            LWA_ALPHA,
            LWA_COLORKEY
        ));
        // Click-through transparent overlay.
        assert!(!foreground_window_is_opaque(
            TRANSPARENT,
            TRANSPARENT,
            LAYERED,
            None,
            LWA_ALPHA,
            LWA_COLORKEY
        ));
        // Layered overlay with unreadable attributes or translucency/colorkey.
        assert!(!foreground_window_is_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            None,
            LWA_ALPHA,
            LWA_COLORKEY
        ));
        assert!(!foreground_window_is_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((200, LWA_ALPHA)),
            LWA_ALPHA,
            LWA_COLORKEY
        ));
        assert!(!foreground_window_is_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, LWA_COLORKEY)),
            LWA_ALPHA,
            LWA_COLORKEY
        ));
        // Layered overlay at full alpha without colorkey is opaque.
        assert!(foreground_window_is_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, LWA_ALPHA)),
            LWA_ALPHA,
            LWA_COLORKEY
        ));
    }

    #[test]
    fn delayed_media_reclaim_guard_cancels_on_rejoin_or_new_stream() {
        use super::should_run_delayed_media_reclaim;
        // Post-call reclaim runs only when generation matches, no call is active, and no streams remain.
        assert!(should_run_delayed_media_reclaim(5, 5, false, 0, true));
        assert!(!should_run_delayed_media_reclaim(5, 6, false, 0, true));
        assert!(!should_run_delayed_media_reclaim(5, 5, true, 0, true));
        assert!(!should_run_delayed_media_reclaim(5, 5, false, 1, true));

        // Post-stream reclaim inside an active call runs when no streams remain and generation matches.
        assert!(should_run_delayed_media_reclaim(7, 7, true, 0, false));
        assert!(!should_run_delayed_media_reclaim(7, 8, true, 0, false));
        assert!(!should_run_delayed_media_reclaim(7, 7, true, 1, false));
    }

    #[test]
    fn frames_stop_and_clear_drops_late_frames_until_next_call() {
        use super::{Frames, RemoteFrame, VideoSource};
        let frames = Frames::default();
        let make = |user| RemoteFrame {
            user,
            source: VideoSource::Stream(user),
            picture: dc_media::Picture::rgba(2, 2, vec![255; 16]).expect("rgba"),
            colour: dc_media::Colour::default(),
        };
        frames.store(make(1));
        assert!(frames.latest(1, VideoSource::Stream(1)).is_some());

        frames.stop_and_clear();
        assert!(frames.latest(1, VideoSource::Stream(1)).is_none());
        assert_eq!(frames.latest.lock().unwrap().capacity(), 0);
        // Late decoder callback arriving after end_voice must not retain a new frame.
        frames.store(make(2));
        assert!(frames.latest(2, VideoSource::Stream(2)).is_none());

        // Starting the next call re-enables frame delivery.
        frames.reset_for_call();
        frames.store(make(3));
        assert!(frames.latest(3, VideoSource::Stream(3)).is_some());
    }

    #[test]
    fn own_stream_local_preview_gate_skips_readback_when_hidden_unfocused_or_unseen() {
        use super::should_read_own_stream_preview;
        // Focused, visible, drawn recently -> readback enabled.
        assert!(should_read_own_stream_preview(
            false, false, false, true, false, true, false
        ));
        // First frame (no picture yet) -> enabled while visible & focused so the tile populates.
        assert!(should_read_own_stream_preview(
            false, false, false, false, false, false, false
        ));
        // Window occluded/minimized -> always disabled.
        assert!(!should_read_own_stream_preview(
            true, false, false, true, false, true, true
        ));
        // Client unfocused with pause-preview enabled -> disabled unless a secondary consumer needs it.
        assert!(!should_read_own_stream_preview(
            false, true, false, true, false, true, false
        ));
        assert!(should_read_own_stream_preview(
            false, true, false, true, false, true, true
        ));
        // Own stream preview toggled off -> disabled unless a secondary consumer needs it.
        assert!(!should_read_own_stream_preview(
            false, false, true, false, false, true, false
        ));
        assert!(should_read_own_stream_preview(
            false, false, true, true, false, true, true
        ));
        // Tile covered by an opaque layer or not drawn lately (after first frame) -> disabled.
        assert!(!should_read_own_stream_preview(
            false, false, false, true, true, true, false
        ));
        assert!(!should_read_own_stream_preview(
            false, false, false, true, false, false, false
        ));
        // Resumes immediately when drawn again or when a secondary view (overlay/minimap/debug) requests it.
        assert!(should_read_own_stream_preview(
            false, false, false, true, true, false, true
        ));
    }
}
