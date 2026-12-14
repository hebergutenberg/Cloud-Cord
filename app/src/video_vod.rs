//! Progressive VOD video decoding and A/V-synchronized playback for attached and proxied videos.
//!
//! Each started [`VodPlayer`] runs decoding on its own worker thread so COM / Media Foundation (`!Send`
//! [`dc_media::decode::VodDecoder`]) stays pinned to that thread and the UI thread never blocks on frame decode or I/O.
//! Audio (when present) is decoded once with [`dc_voice::voice_player::Clip::from_file`] and played through the shared
//! voice player engine so video PTS slaves tightly to the live audio playhead and honors `MediaPlayerVolume`. Videos
//! without an audio stream advance cleanly on a monotonic [`Instant`] clock.

use crate::video_container::{ContainerError, VideoTrack};
use crate::video_source::{self, Index, ReadError, Source};
use dc_media::{
    Picture,
    decode::{VideoCodec, VodConfig, VodDecoder},
};
use dc_voice::voice_player::{self, Clip};
use gpui::RenderImage;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, warn};

pub(crate) const KEY_PREFIX: &str = "video:";
/// Bounded decoded frame queue (`4..=8` GPUI textures ahead of the playhead).
pub(crate) const RING_CAPACITY: usize = 6;
/// How far past the first picture a seek's target must be for that picture to show while the rest is decoded: a
/// tenth of a second, so a seek near its keyframe shows only the exact picture.
const PREVIEW_AHEAD_100NS: i64 = 1_000_000;
/// Maximum downloadable VOD MP4 size (100 MiB).
pub(crate) const MAX_VIDEO_BYTES: usize = 100 * 1024 * 1024;
const DEFAULT_FRAME_SECS: f64 = 1.0 / 30.0;
/// How much of a downloading video's sound is decoded before it starts playing (48 kHz samples): half a second, so the
/// sound runs ahead of what is heard.
const SOUND_HEAD_SAMPLES: usize = 24_000;
const SEEK_END_EPSILON: f64 = 0.02;
/// How long a Play waits for the audio engine to apply it before its status is believed anyway (a stuck engine). The
/// first sound of a session opens the output device, which takes a few hundred milliseconds on some machines.
const ENGINE_ACK_GRACE: Duration = Duration::from_secs(5);
/// How far the picture's clock may stray from the sound's before it jumps to it instead of easing (a stall of the
/// speaker, a device change). Below it the gap closes by [`AV_GAIN`] at each look, so the steps in which the sound
/// engine reports its playhead do not reach the picture.
const AV_SNAP_SECS: f64 = 0.15;
/// The share of the gap to the sound's clock closed at each frame.
const AV_GAIN: f64 = 0.08;
/// How long the sound's last reported playhead is carried forward on the wall clock: longer than the engine's
/// reports are apart (its loop wakes every 5 ms, the speaker takes 10 ms blocks), short enough that the picture holds
/// soon after the sound when the speaker stalls.
const AV_CARRY_SECS: f64 = 0.05;
/// A frame counts as due this much before its time, for the rounding of 100 ns timestamps.
const PICK_EPSILON: f64 = 0.000_5;
/// Late frames the decoder may skip in a row before it hands one over anyway, so an overloaded machine still sees
/// the picture move.
const MAX_SKIPPED_IN_A_ROW: u32 = 4;

/// The clock the picture follows while the sound plays, as a browser's media element follows its audio output: the
/// sound's last reported playhead is carried forward on the wall clock for a little while ([`AV_CARRY_SECS`]), and the
/// picture's clock eases toward that. It never runs backwards unless the gap is too large to ease
/// ([`AV_SNAP_SECS`]), and it stops soon after the sound does.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AvClock {
    media: f64,
    wall: f64,
    /// The last playhead the sound reported, and when it changed.
    audio: f64,
    audio_at: f64,
    live: bool,
}

impl AvClock {
    /// Forgets the last reading: the next one is taken as it is (after a play, a pause or a seek).
    pub(crate) fn reset(&mut self) {
        self.live = false;
    }

    /// The position to show at `wall` seconds, given the sound engine's playhead `audio` read then.
    pub(crate) fn follow(&mut self, wall: f64, audio: f64) -> f64 {
        if !self.live || audio != self.audio {
            self.audio = audio;
            self.audio_at = wall;
        }
        if !self.live {
            self.live = true;
            self.media = audio;
            self.wall = wall;
            return audio;
        }
        let sound = self.audio + (wall - self.audio_at).clamp(0.0, AV_CARRY_SECS);
        let free = self.media + (wall - self.wall).max(0.0);
        let error = sound - free;
        let next = if error.abs() > AV_SNAP_SECS {
            sound
        } else {
            // Never ahead of where the sound could be by now, and never back.
            (free + error * AV_GAIN)
                .min(self.audio + AV_CARRY_SECS)
                .max(self.media)
        };
        self.media = next;
        self.wall = wall;
        next
    }
}

/// How many frames at the front of the ring (presentation order) are due at `clock`. The last of them is the one to
/// show; the ones before it came too late and are dropped, as a browser drops late video frames.
pub(crate) fn frames_due(ring: impl IntoIterator<Item = f64>, clock: f64) -> usize {
    ring.into_iter()
        .take_while(|pts| *pts <= clock + PICK_EPSILON)
        .count()
}

/// Whether a decoded frame shown from `pts` for `duration` seconds is already over at `clock` and will never be seen.
pub(crate) fn frame_is_late(pts: f64, duration: f64, clock: f64) -> bool {
    pts + duration.max(0.001) < clock
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoadStatus {
    Idle,
    Loading,
    Ready,
    Failed(String),
}

/// The file facts module 338659 `getStats` reports: the codec information and the file's size.
#[derive(Debug)]
pub(crate) struct MediaInfo {
    pub codec: crate::mp4_info::CodecInfo,
    pub file_size: usize,
}

/// A single decoded VOD picture, either a CPU-converted BGRA `RenderImage` or (on Windows) an NV12 frame drawn by
/// GPUI's DirectX YUV shader (zero-copy `SharedD3d11` when backed by D3D11VA, or `Cpu` NV12 for CPU/10-bit decode).
#[derive(Clone)]
pub(crate) enum VodFrame {
    Image(Arc<RenderImage>),
    #[cfg(windows)]
    Nv12(Arc<gpui::Nv12Frame>),
}

#[cfg(test)]
impl VodFrame {
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Image(img) => {
                let sz = img.size(0);
                (sz.width.0.max(0) as u32, sz.height.0.max(0) as u32)
            }
            #[cfg(windows)]
            Self::Nv12(nv12) => (nv12.width, nv12.height),
        }
    }
}

#[cfg(windows)]
struct CpuNv12Bytes(Arc<[u8]>);

#[cfg(windows)]
impl AsRef<[u8]> for CpuNv12Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

fn retire_frame(retired: &mut Vec<Arc<RenderImage>>, frame: VodFrame) {
    match frame {
        VodFrame::Image(image) => retired.push(image),
        #[cfg(windows)]
        VodFrame::Nv12(_) => {}
    }
}

fn push_unique_surface(retired_surfaces: &mut Vec<u64>, surface: u64) {
    if !retired_surfaces.contains(&surface) {
        retired_surfaces.push(surface);
    }
}

#[derive(Clone)]
pub(crate) struct DecodedFrame {
    pub pts_secs: f64,
    pub duration_secs: f64,
    pub frame: VodFrame,
}

pub(crate) struct TickResult {
    pub frame: Option<VodFrame>,
    pub retired: Vec<Arc<RenderImage>>,
    pub retired_surfaces: Vec<u64>,
    pub status: LoadStatus,
    pub dimensions: Option<(u32, u32)>,
    pub duration: Option<f64>,
    #[cfg(test)]
    pub has_audio: bool,
    pub playing: bool,
    pub ended: bool,
    pub position: f64,
    pub buffered: bool,
    pub needs_redraw: bool,
}

/// When each step of the worker's load was first reached, for the start's latency span.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LoadTimeline {
    pub container: &'static str,
    pub codec: &'static str,
    pub backend: &'static str,
    pub first_byte: Option<Instant>,
    pub indexed: Option<Instant>,
    pub decoder_open: Option<Instant>,
    pub first_picture: Option<Instant>,
    pub downloaded: Option<Instant>,
    pub audio_ready: Option<Instant>,
}

/// A start being timed: from the play that began a load to its first picture on screen and its sound moving.
#[derive(Clone, Copy, Debug)]
struct StartSpan {
    asked: Instant,
    shown: Option<Instant>,
    audio: Option<Instant>,
}

/// How long a start span waits for its picture and sound before it is reported with what it reached.
const START_SPAN_GIVE_UP: Duration = Duration::from_secs(120);

struct WorkerShared {
    status: LoadStatus,
    timeline: LoadTimeline,
    /// The file the worker plays, as it arrives.
    source: Option<Arc<Source>>,
    /// The file has a sound track: the picture waits for the sound before its clock runs.
    audio_expected: bool,
    preloaded: Option<Arc<Vec<u8>>>,
    /// Weak reference to the worker's downloaded file buffer so another player for the same URL (e.g. Lightbox)
    /// can reuse the bytes without re-downloading or extending their lifetime.
    live_bytes: std::sync::Weak<Vec<u8>>,
    adapter_luid: Option<u64>,
    #[cfg(windows)]
    nv12_surface: Option<u64>,
    #[cfg(windows)]
    nv12_generation: u64,
    #[cfg(windows)]
    used_shared_nv12: bool,
    dimensions: Option<(u32, u32)>,
    duration_secs: Option<f64>,
    audio: Option<Arc<Clip>>,
    audio_done: bool,
    /// What "Stats for Nerds" shows of the file, read once its bytes are in.
    media: Option<Arc<MediaInfo>>,
    /// Frames decoded into the ring (`getVideoPlaybackQuality().totalVideoFrames`).
    decoded_frames: u64,
    /// Frames decoded too late to be shown (`droppedVideoFrames`).
    dropped_frames: u64,
    /// The playhead while the video plays: frames that end before it are not converted for the screen.
    late_before: Option<f64>,
    loaded_at: Option<Instant>,
    ring: VecDeque<DecodedFrame>,
    retired: Vec<Arc<RenderImage>>,
    retired_surfaces: Vec<u64>,
    pending_seek_secs: Option<f64>,
    seek_generation: u64,
    eof_decoded: bool,
    shutdown: bool,
    #[cfg(feature = "capture")]
    forced_clock_secs: Option<f64>,
}

impl WorkerShared {
    fn new(preloaded: Option<Arc<Vec<u8>>>) -> Self {
        Self {
            status: LoadStatus::Idle,
            timeline: LoadTimeline::default(),
            source: None,
            audio_expected: false,
            preloaded,
            live_bytes: std::sync::Weak::new(),
            adapter_luid: None,
            #[cfg(windows)]
            nv12_surface: None,
            #[cfg(windows)]
            nv12_generation: 0,
            #[cfg(windows)]
            used_shared_nv12: false,
            dimensions: None,
            duration_secs: None,
            audio: None,
            audio_done: false,
            media: None,
            decoded_frames: 0,
            dropped_frames: 0,
            late_before: None,
            loaded_at: None,
            ring: VecDeque::with_capacity(RING_CAPACITY),
            retired: Vec::new(),
            retired_surfaces: Vec::new(),
            pending_seek_secs: None,
            seek_generation: 0,
            eof_decoded: false,
            shutdown: false,
            #[cfg(feature = "capture")]
            forced_clock_secs: None,
        }
    }

    /// Counts a picture put in the ring, and stamps the first.
    fn picture_pushed(&mut self) {
        self.decoded_frames += 1;
        if self.timeline.first_picture.is_none() {
            self.timeline.first_picture = Some(Instant::now());
        }
    }

    fn clear_ring(&mut self) {
        while let Some(frame) = self.ring.pop_front() {
            retire_frame(&mut self.retired, frame.frame);
        }
        self.eof_decoded = false;
    }
}

struct SyncState {
    shared: Mutex<WorkerShared>,
    wake: Condvar,
}

/// Manages one video stream: loading, off-thread H.264 decode ring, audio sync, and accurate keyframe seeking.
pub(crate) struct VodPlayer {
    key: String,
    url: String,
    sync: Arc<SyncState>,
    started: bool,
    /// `true` after [`Self::suspend_idle`] stopped the worker while keeping the displayed paused frame and position.
    suspended: bool,
    playing: bool,
    ended: bool,
    position_secs: f64,
    volume: f32,
    muted: bool,
    playback_rate: f32,
    clock_anchor: Option<Instant>,
    clock_base_secs: f64,
    audio_started: bool,
    /// The number and time of the last play this video asked of the shared audio engine, until the engine's status
    /// shows it applied ([`voice_player::Status::play_seq`]). The status is published after the engine's next
    /// render, which can take long when the output device opens for the first sound; until then it describes what
    /// came before (another clip, or this one ended) and must not undo the Play click.
    engine_asked: Option<(u64, Instant)>,
    active_seek_generation: u64,
    current_frame: Option<DecodedFrame>,
    /// The frame shown is from before the last seek: it stays until the first one after it is decoded, as a seeking
    /// `<video>` keeps its last picture.
    frame_stale: bool,
    /// The picture's clock while the sound plays.
    av: AvClock,
    epoch: Instant,
    worker: Option<std::thread::JoinHandle<()>>,
    start_span: Option<StartSpan>,
    #[cfg(test)]
    test_engine: Option<Arc<voice_player::Engine>>,
    #[cfg(test)]
    last_applied_output: Option<(f32, bool)>,
    #[cfg(test)]
    last_start: Option<(StartSpan, LoadTimeline)>,
}

impl VodPlayer {
    pub(crate) fn new(
        key: impl Into<String>,
        url: impl Into<String>,
        preloaded: Option<Arc<Vec<u8>>>,
    ) -> Self {
        Self {
            key: key.into(),
            url: url.into(),
            sync: Arc::new(SyncState {
                shared: Mutex::new(WorkerShared::new(preloaded)),
                wake: Condvar::new(),
            }),
            started: false,
            suspended: false,
            playing: false,
            ended: false,
            position_secs: 0.0,
            volume: 1.0,
            muted: false,
            playback_rate: 1.0,
            clock_anchor: None,
            clock_base_secs: 0.0,
            audio_started: false,
            engine_asked: None,
            active_seek_generation: 0,
            current_frame: None,
            frame_stale: false,
            av: AvClock::default(),
            epoch: Instant::now(),
            worker: None,
            start_span: None,
            #[cfg(test)]
            test_engine: None,
            #[cfg(test)]
            last_applied_output: None,
            #[cfg(test)]
            last_start: None,
        }
    }

    /// Targets subsequent [`VodDecoder::new_gpu`] worker opens at the window's DXGI adapter LUID.
    pub(crate) fn set_gpu_adapter_luid(&mut self, luid: Option<u64>) {
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.adapter_luid = luid;
        }
    }

    fn start_audio_clip(&mut self, clip: Arc<Clip>, from: f64) {
        let (volume, muted) = (self.volume, self.muted);
        #[cfg(test)]
        {
            self.last_applied_output = Some((volume, muted));
        }
        let key = self.key.clone();
        let rate = self.playback_rate;
        let engine = self.audio_engine();
        engine.set_speed(rate);
        engine.set_volume(volume);
        engine.set_muted(muted);
        let seq = engine.play(&key, clip, from);
        self.engine_asked = Some((seq, Instant::now()));
        self.audio_started = true;
    }

    fn audio_engine(&self) -> &voice_player::Engine {
        #[cfg(test)]
        {
            if let Some(engine) = &self.test_engine {
                return engine;
            }
            voice_player::set_silent(true);
        }
        voice_player::engine()
    }

    /// Replaces any pending source bytes (e.g. offline demo fixtures) before or while starting.
    #[cfg(any(test, feature = "capture"))]
    pub(crate) fn preload_bytes(&mut self, bytes: Arc<Vec<u8>>) {
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.preloaded = Some(bytes);
            if matches!(shared.status, LoadStatus::Failed(_)) {
                shared.status = LoadStatus::Idle;
                self.started = false;
            }
        }
        self.sync.wake.notify_all();
    }

    /// Spawns the decode thread if not yet started (retries cleanly if a previous load failed).
    pub(crate) fn start_load(&mut self) {
        if self.started {
            return;
        }
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.status = LoadStatus::Loading;
            shared.shutdown = false;
        }
        self.started = true;
        self.suspended = false;
        let sync = self.sync.clone();
        let url = self.url.clone();
        let key = self.key.clone();
        match std::thread::Builder::new()
            .name("dc-video-vod".to_owned())
            .spawn(move || worker_main(key, url, sync))
        {
            Ok(handle) => self.worker = Some(handle),
            Err(error) => {
                if let Ok(mut shared) = self.sync.shared.lock() {
                    shared.status = LoadStatus::Failed(format!("worker spawn failed: {error}"));
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn attach_audio_for_test(&mut self, clip: Arc<Clip>) {
        if self.test_engine.is_none() {
            self.test_engine = Some(Arc::new(voice_player::Engine::start(true)));
        }
        if let Ok(mut shared) = self.sync.shared.lock() {
            let clip_secs = clip.seconds();
            shared.audio = Some(clip);
            shared.duration_secs = Some(shared.duration_secs.unwrap_or(0.0).max(clip_secs));
        }
    }

    #[cfg(feature = "capture")]
    pub(crate) fn force_clock_for_test(&mut self, secs: Option<f64>) {
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.forced_clock_secs = secs;
        }
        if let Some(secs) = secs {
            self.position_secs = secs;
            self.clock_base_secs = secs;
            self.clock_anchor = Some(Instant::now());
        }
    }

    /// The file facts of "Stats for Nerds", once the file is read.
    pub(crate) fn media_info(&self) -> Option<Arc<MediaInfo>> {
        self.sync
            .shared
            .lock()
            .ok()
            .and_then(|shared| shared.media.clone())
    }

    /// The frames decoded so far.
    pub(crate) fn decoded_frames(&self) -> u64 {
        self.sync
            .shared
            .lock()
            .map_or(0, |shared| shared.decoded_frames)
    }

    /// The position the last seek or tick set.
    #[cfg(test)]
    pub(crate) fn tick_position(&self) -> f64 {
        self.position_secs
    }

    /// The frames that came too late to be shown.
    pub(crate) fn dropped_frames(&self) -> u64 {
        self.sync
            .shared
            .lock()
            .map_or(0, |shared| shared.dropped_frames)
    }

    /// Whether a newer frame than the one shown is due now, or a seek waits: the page needs drawing again. Asked at
    /// every display refresh while the video plays, so it only reads.
    pub(crate) fn frame_due(&self) -> bool {
        if !self.playing {
            return false;
        }
        let clock = match self.clock_anchor {
            Some(anchor) => self.clock_base_secs + anchor.elapsed().as_secs_f64(),
            None => self.position_secs,
        };
        self.sync.shared.lock().is_ok_and(|shared| {
            shared.pending_seek_secs.is_some()
                || shared
                    .ring
                    .front()
                    .is_some_and(|frame| frame.pts_secs <= clock + PICK_EPSILON)
        })
    }

    pub(crate) fn playing(&self) -> bool {
        self.playing
    }

    pub(crate) fn has_worker(&self) -> bool {
        self.started && self.worker.is_some()
    }

    pub(crate) fn ended(&self) -> bool {
        self.ended
    }

    pub(crate) fn live_bytes(&self) -> Option<Arc<Vec<u8>>> {
        self.sync
            .shared
            .lock()
            .ok()
            .and_then(|shared| {
                shared
                    .live_bytes
                    .upgrade()
                    .or_else(|| shared.source.as_ref()?.whole())
            })
    }

    /// Shuts down an idle paused `dc-video-vod` worker, its decoder, decoded lookahead ring, and decoded audio clip
    /// while preserving `current_frame`, `position_secs`, duration, dimensions, and `media_info` so the paused tile
    /// keeps painting without a blank flash and transparently restarts on Play or Seek.
    ///
    /// On Windows, any GPU-backed `SharedD3d11` paused frame is demoted to CPU NV12 (releasing `SharedNv12Handle` ->
    /// `SharedNv12Pool` -> `D3d11Core`) and its old NV12 surface id is returned so the caller drops GPUI's opened
    /// shared textures and fences immediately via `window.drop_nv12_surface`.
    pub(crate) fn suspend_idle(&mut self) -> (bool, Vec<Arc<RenderImage>>, Vec<u64>) {
        if self.playing || !self.has_worker() {
            return (false, Vec::new(), Vec::new());
        }
        let mut retired = Vec::new();
        let mut retired_surfaces = Vec::new();
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut preserved = match self.sync.shared.lock() {
            Ok(mut shared) => {
                shared.shutdown = true;
                shared.clear_ring();
                retired.append(&mut shared.retired);
                for surface in shared.retired_surfaces.drain(..) {
                    push_unique_surface(&mut retired_surfaces, surface);
                }
                shared.audio = None;
                let status = match &shared.status {
                    LoadStatus::Loading => LoadStatus::Idle,
                    other => other.clone(),
                };
                WorkerShared {
                    status,
                    timeline: LoadTimeline::default(),
                    source: None,
                    audio_expected: false,
                    preloaded: shared.preloaded.clone(),
                    live_bytes: std::sync::Weak::new(),
                    adapter_luid: shared.adapter_luid,
                    #[cfg(windows)]
                    nv12_surface: shared.nv12_surface,
                    #[cfg(windows)]
                    nv12_generation: shared.nv12_generation,
                    #[cfg(windows)]
                    used_shared_nv12: shared.used_shared_nv12,
                    dimensions: shared.dimensions,
                    duration_secs: shared.duration_secs,
                    audio: None,
                    audio_done: false,
                    media: shared.media.clone(),
                    decoded_frames: shared.decoded_frames,
                    dropped_frames: shared.dropped_frames,
                    late_before: None,
                    loaded_at: shared.loaded_at,
                    ring: VecDeque::new(),
                    retired: Vec::new(),
                    retired_surfaces: Vec::new(),
                    pending_seek_secs: None,
                    seek_generation: shared.seek_generation,
                    eof_decoded: false,
                    shutdown: false,
                    #[cfg(feature = "capture")]
                    forced_clock_secs: shared.forced_clock_secs,
                }
            }
            Err(_) => return (false, retired, retired_surfaces),
        };
        #[cfg(windows)]
        {
            let tracked_surface = preserved.nv12_surface;
            match self.current_frame.take() {
                Some(DecodedFrame {
                    pts_secs,
                    duration_secs,
                    frame: VodFrame::Nv12(nv12),
                }) => {
                    let old_surface = nv12.surface;
                    match &nv12.source {
                        gpui::Nv12Source::SharedD3d11(shared) => {
                            let width = nv12.width;
                            let height = nv12.height;
                            let colour = nv12.colour;
                            let cpu_bytes = shared.to_cpu_nv12();
                            // Drop `nv12` right away so `SharedNv12Handle` lease releases immediately.
                            drop(nv12);
                            push_unique_surface(&mut retired_surfaces, old_surface);
                            if let Some(s) = tracked_surface {
                                push_unique_surface(&mut retired_surfaces, s);
                            }
                            if let Some(bytes) = cpu_bytes
                                && bytes.len() == gpui::Nv12Frame::len(width, height)
                            {
                                let fresh_surface = gpui::Nv12Frame::new_surface();
                                preserved.nv12_generation =
                                    preserved.nv12_generation.wrapping_add(1);
                                preserved.nv12_surface = Some(fresh_surface);
                                preserved.used_shared_nv12 = false;
                                self.current_frame = Some(DecodedFrame {
                                    pts_secs,
                                    duration_secs,
                                    frame: VodFrame::Nv12(Arc::new(gpui::Nv12Frame {
                                        surface: fresh_surface,
                                        generation: preserved.nv12_generation,
                                        width,
                                        height,
                                        source: gpui::Nv12Source::Cpu(Arc::new(CpuNv12Bytes(
                                            bytes,
                                        ))),
                                        colour,
                                    })),
                                });
                            } else {
                                // Device lost / readback unavailable: fall back to static poster cleanly.
                                preserved.nv12_surface = None;
                                preserved.used_shared_nv12 = false;
                            }
                        }
                        gpui::Nv12Source::Cpu(cpu) => {
                            if preserved.used_shared_nv12 {
                                // Earlier frames on `old_surface` used shared D3D11 slots: rotate surface id so GPUI
                                // drops cached opened NT textures and fences for `old_surface` right away.
                                let fresh_surface = gpui::Nv12Frame::new_surface();
                                preserved.nv12_generation =
                                    preserved.nv12_generation.wrapping_add(1);
                                preserved.nv12_surface = Some(fresh_surface);
                                preserved.used_shared_nv12 = false;
                                push_unique_surface(&mut retired_surfaces, old_surface);
                                if let Some(s) = tracked_surface {
                                    push_unique_surface(&mut retired_surfaces, s);
                                }
                                self.current_frame = Some(DecodedFrame {
                                    pts_secs,
                                    duration_secs,
                                    frame: VodFrame::Nv12(Arc::new(gpui::Nv12Frame {
                                        surface: fresh_surface,
                                        generation: preserved.nv12_generation,
                                        width: nv12.width,
                                        height: nv12.height,
                                        source: gpui::Nv12Source::Cpu(Arc::clone(cpu)),
                                        colour: nv12.colour,
                                    })),
                                });
                            } else {
                                self.current_frame = Some(DecodedFrame {
                                    pts_secs,
                                    duration_secs,
                                    frame: VodFrame::Nv12(nv12),
                                });
                            }
                        }
                    }
                }
                other => {
                    self.current_frame = other;
                    if let Some(surface) = preserved.nv12_surface.take() {
                        push_unique_surface(&mut retired_surfaces, surface);
                    }
                    preserved.used_shared_nv12 = false;
                }
            }
        }
        let old_sync = std::mem::replace(
            &mut self.sync,
            Arc::new(SyncState {
                shared: Mutex::new(preserved),
                wake: Condvar::new(),
            }),
        );
        old_sync.wake.notify_all();
        drop(self.worker.take());
        self.started = false;
        self.suspended = true;
        if self.audio_started {
            let engine = self.audio_engine();
            let status = engine.status();
            let still_ours = status.key.as_deref() == Some(&self.key)
                || self.engine_asked.is_some_and(|(seq, _)| status.play_seq < seq);
            if still_ours {
                engine.stop();
            }
            self.audio_started = false;
            self.engine_asked = None;
        }
        (true, retired, retired_surfaces)
    }

    pub(crate) fn play(&mut self, volume: f32, muted: bool) {
        self.volume = volume.clamp(0.0, 1.0);
        self.muted = muted;
        let failed = self
            .sync
            .shared
            .lock()
            .ok()
            .and_then(|shared| match &shared.status {
                LoadStatus::Failed(reason) => Some(reason.clone()),
                _ => None,
            });
        if let Some(reason) = failed {
            let unrecoverable = reason.starts_with("unsupported")
                || reason.starts_with("container")
                || reason.starts_with("MP4")
                || reason.starts_with("WebM")
                || reason.starts_with("MKV")
                || reason.starts_with("decoder");
            if unrecoverable {
                self.playing = false;
                self.clock_anchor = None;
                return;
            }
            self.started = false;
        }
        let was_suspended = self.suspended;
        let (audio, duration) = self
            .sync
            .shared
            .lock()
            .map(|shared| (shared.audio.clone(), shared.duration_secs))
            .unwrap_or((None, None));
        let restart = self.ended
            || duration
                .is_some_and(|dur| dur > 0.0 && self.position_secs >= dur - SEEK_END_EPSILON);
        if was_suspended && !restart {
            if self.position_secs > 0.0
                && let Ok(mut shared) = self.sync.shared.lock()
            {
                shared.seek_generation = shared.seek_generation.wrapping_add(1);
                self.active_seek_generation = shared.seek_generation;
                shared.pending_seek_secs = Some(self.position_secs);
                shared.late_before = None;
            }
            self.frame_stale = self.current_frame.is_some();
        }
        if self.current_frame.is_none() && self.start_span.is_none() {
            self.start_span = Some(StartSpan {
                asked: Instant::now(),
                shown: None,
                audio: None,
            });
        }
        self.start_load();
        if restart {
            self.seek(0.0);
        }
        self.ended = false;
        self.playing = true;
        self.clock_base_secs = self.position_secs;
        self.clock_anchor = Some(Instant::now());
        self.av.reset();
        if let Some(clip) = audio {
            self.start_audio_clip(clip, self.position_secs);
        } else {
            // Pause any active audio/voice clip when a silent video starts so only one media plays.
            let (vol, is_muted) = (self.volume, self.muted);
            let engine = self.audio_engine();
            engine.pause();
            engine.set_volume(vol);
            engine.set_muted(is_muted);
        }
        self.sync.wake.notify_all();
    }

    pub(crate) fn pause(&mut self) {
        if !self.playing {
            return;
        }
        self.sync_clock_before_stop();
        self.playing = false;
        self.clock_anchor = None;
        self.av.reset();
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.late_before = None;
        }
        // A play the engine has not applied yet is ours to cancel even though its status still names another clip.
        let pending = self.engine_asked.take().is_some();
        let has_audio = self
            .sync
            .shared
            .lock()
            .is_ok_and(|shared| shared.audio.is_some());
        if has_audio && self.audio_started {
            let engine = self.audio_engine();
            if pending || engine.status().key.as_deref() == Some(&self.key) {
                engine.pause();
            }
        }
        self.sync.wake.notify_all();
    }

    pub(crate) fn set_playback_rate(&mut self, rate: f32) {
        let clamped = rate.clamp(0.25, 3.5);
        if (self.playback_rate - clamped).abs() < 0.005 {
            return;
        }
        self.sync_clock_before_stop();
        self.clock_base_secs = self.position_secs;
        self.clock_anchor = self.playing.then(Instant::now);
        self.playback_rate = clamped;
        let has_audio = self
            .sync
            .shared
            .lock()
            .is_ok_and(|shared| shared.audio.is_some());
        if has_audio
            && self.audio_started
            && self.audio_engine().status().key.as_deref() == Some(&self.key)
        {
            self.audio_engine().set_speed(clamped);
        }
    }

    pub(crate) fn set_audio_output(&mut self, volume: f32, muted: bool) {
        self.volume = volume.clamp(0.0, 1.0);
        self.muted = muted;
        let has_audio = self
            .sync
            .shared
            .lock()
            .is_ok_and(|shared| shared.audio.is_some());
        if !has_audio || !self.audio_started {
            return;
        }
        let (vol, is_muted) = (self.volume, self.muted);
        let key = self.key.clone();
        let active_key = self.audio_engine().status().key;
        if active_key.as_deref() == Some(key.as_str())
            || (self.playing && active_key.is_none())
            || (self.playing && self.engine_asked.is_some())
        {
            let engine = self.audio_engine();
            engine.set_volume(vol);
            engine.set_muted(is_muted);
            #[cfg(test)]
            {
                self.last_applied_output = Some((vol, is_muted));
            }
        }
    }

    /// Seeks cleanly to `target_secs`, dropping stale ring textures via `retired`, resetting the H.264 decoder to
    /// the nearest preceding `stss` keyframe, and aligning audio if loaded.
    pub(crate) fn seek(&mut self, target_secs: f64) {
        self.start_load();
        let (audio, duration) = self
            .sync
            .shared
            .lock()
            .map(|shared| (shared.audio.clone(), shared.duration_secs))
            .unwrap_or((None, None));
        let clamped = match duration {
            Some(dur) if dur > 0.0 => target_secs.clamp(0.0, dur),
            _ => target_secs.max(0.0),
        };
        self.position_secs = clamped;
        self.clock_base_secs = clamped;
        self.clock_anchor = self.playing.then(Instant::now);
        self.ended = duration.is_some_and(|dur| dur > 0.0 && clamped >= dur - SEEK_END_EPSILON);
        if self.ended && self.playing {
            self.playing = false;
            self.clock_anchor = None;
            // A play the engine has not applied yet would start the sound under the ended picture.
            if self.engine_asked.take().is_some() {
                self.audio_engine().pause();
            }
        }
        self.av.reset();
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.seek_generation = shared.seek_generation.wrapping_add(1);
            self.active_seek_generation = shared.seek_generation;
            shared.pending_seek_secs = Some(clamped);
            shared.late_before = None;
            shared.clear_ring();
        }
        // The picture from before the seek stays until the first one after it is decoded.
        self.frame_stale = self.current_frame.is_some();
        if self.audio_started
            && let Some(clip) = audio
        {
            let status = self.audio_engine().status();
            if self.playing && self.engine_asked.is_some() {
                // The play has not reached the engine yet: it is asked again from the new position.
                self.start_audio_clip(clip, clamped);
            } else if status.key.as_deref() == Some(&self.key) {
                if self.playing {
                    // A play from the new position rather than a seek: the engine answers a play with its number, so
                    // the picture waits at the new position until the sound is there instead of following the old
                    // playhead the engine reports until it reads the seek.
                    self.start_audio_clip(clip, clamped);
                } else {
                    let engine = self.audio_engine();
                    engine.pause();
                    engine.seek(clamped);
                }
            }
        }
        self.sync.wake.notify_all();
    }

    fn sync_clock_before_stop(&mut self) {
        let (audio, duration, forced) = self
            .sync
            .shared
            .lock()
            .map(|shared| {
                (
                    shared.audio.is_some(),
                    shared.duration_secs,
                    #[cfg(feature = "capture")]
                    shared.forced_clock_secs,
                    #[cfg(not(feature = "capture"))]
                    None::<f64>,
                )
            })
            .unwrap_or((false, None, None));
        if let Some(secs) = forced {
            self.position_secs = secs;
            return;
        }
        if audio && self.audio_started && self.engine_asked.is_none() {
            let status = self.audio_engine().status();
            if status.key.as_deref() == Some(&self.key) {
                self.position_secs = status.position.max(0.0);
                if let Some(dur) = duration {
                    self.position_secs = self.position_secs.min(dur);
                }
                return;
            }
        }
        if let Some(anchor) = self.clock_anchor {
            self.position_secs = self.clock_base_secs
                + anchor.elapsed().as_secs_f64() * f64::from(self.playback_rate);
            if let Some(dur) = duration {
                self.position_secs = self.position_secs.min(dur);
            }
        }
    }

    /// Advances playback state for the current UI frame, pulling ready frames and returning retired GPU images (for
    /// `cx.drop_image(...)`) and retired NV12 surface ids (for `window.drop_nv12_surface(...)`).
    pub(crate) fn tick(&mut self) -> TickResult {
        let mut retired = Vec::new();
        let mut retired_surfaces = Vec::new();
        let (
            status,
            dimensions,
            duration,
            has_audio,
            audio_clip,
            loaded_at,
            seek_gen,
            pending_seek,
            forced_clock,
            sound_pending,
        ) = match self.sync.shared.lock() {
            Ok(mut shared) => {
                retired.append(&mut shared.retired);
                for surface in shared.retired_surfaces.drain(..) {
                    push_unique_surface(&mut retired_surfaces, surface);
                }
                let forced = {
                    #[cfg(feature = "capture")]
                    {
                        shared.forced_clock_secs
                    }
                    #[cfg(not(feature = "capture"))]
                    {
                        None::<f64>
                    }
                };
                (
                    shared.status.clone(),
                    shared.dimensions,
                    shared.duration_secs,
                    shared.audio.is_some(),
                    shared.audio.clone(),
                    shared.loaded_at,
                    shared.seek_generation,
                    shared.pending_seek_secs.is_some(),
                    forced,
                    shared.audio_expected && !shared.audio_done && shared.audio.is_none(),
                )
            }
            Err(_) => {
                return TickResult {
                    frame: self.current_frame.as_ref().map(|f| f.frame.clone()),
                    retired,
                    retired_surfaces,
                    status: LoadStatus::Failed("state lock poisoned".to_owned()),
                    dimensions: None,
                    duration: None,
                    #[cfg(test)]
                    has_audio: false,
                    playing: false,
                    ended: false,
                    position: self.position_secs,
                    buffered: false,
                    needs_redraw: false,
                };
            }
        };

        if matches!(status, LoadStatus::Failed(_)) {
            self.playing = false;
            self.audio_started = false;
            self.clock_anchor = None;
            self.av.reset();
        } else if self.playing && has_audio {
            if !self.audio_started {
                if let Some(clip) = audio_clip {
                    self.start_audio_clip(clip, self.position_secs);
                }
                self.clock_base_secs = self.position_secs;
                self.clock_anchor = Some(Instant::now());
                self.av.reset();
            } else {
                let engine_status = self.audio_engine().status();
                let waiting_for_engine = match self.engine_asked {
                    Some((seq, _)) if engine_status.play_seq >= seq => {
                        self.engine_asked = None;
                        false
                    }
                    Some((_, asked)) => asked.elapsed() < ENGINE_ACK_GRACE,
                    None => false,
                };
                if waiting_for_engine {
                    // The sound has not started yet: the picture waits with it (a browser's `play()` before data).
                    self.clock_base_secs = self.position_secs;
                    self.clock_anchor = Some(Instant::now());
                    self.av.reset();
                } else if engine_status.key.as_deref() == Some(&self.key) {
                    if !engine_status.playing && !engine_status.ended {
                        if engine_status.error.is_some() {
                            if let Some(anchor) = self.clock_anchor {
                                self.position_secs = self.clock_base_secs
                                    + anchor.elapsed().as_secs_f64() * f64::from(self.playback_rate);
                            } else {
                                self.clock_anchor = Some(Instant::now());
                            }
                        } else {
                            self.playing = false;
                            self.clock_anchor = None;
                        }
                    } else if engine_status.ended {
                        let clip_end = audio_clip.as_ref().map_or(0.0, |clip| clip.seconds());
                        if duration.is_none_or(|dur| dur <= clip_end + SEEK_END_EPSILON) {
                            self.position_secs = duration.unwrap_or(clip_end);
                            self.playing = false;
                            self.ended = true;
                            self.clock_anchor = None;
                        } else if self.clock_anchor.is_none() {
                            self.clock_base_secs = clip_end;
                            self.clock_anchor = Some(Instant::now());
                        } else if let Some(anchor) = self.clock_anchor {
                            self.position_secs = self.clock_base_secs
                                + anchor.elapsed().as_secs_f64() * f64::from(self.playback_rate);
                        }
                    } else {
                        // The sound is the master clock; the picture eases toward its reports.
                        let wall = self.epoch.elapsed().as_secs_f64();
                        self.position_secs = self.av.follow(wall, engine_status.position.max(0.0));
                        self.clock_base_secs = self.position_secs;
                        self.clock_anchor = Some(Instant::now());
                    }
                } else if engine_status.key.is_some() && engine_status.playing {
                    // Another voice message, audio card, or video took exclusive playback.
                    self.playing = false;
                    self.audio_started = false;
                    self.clock_anchor = None;
                } else if let Some(clip) = audio_clip {
                    // Worker just finished loading audio after user clicked Play.
                    self.start_audio_clip(clip, self.position_secs);
                }
            }
        } else if self.playing {
            if !matches!(status, LoadStatus::Ready) || sound_pending {
                // Still loading (or the file's sound is still on its way): nothing plays, so time stands still until
                // the media is ready instead of skipping its start or playing it silent.
                self.clock_base_secs = self.position_secs;
                self.clock_anchor = Some(Instant::now());
            } else if let Some(anchor) = self.clock_anchor {
                self.position_secs = self.clock_base_secs
                    + anchor.elapsed().as_secs_f64() * f64::from(self.playback_rate);
            } else {
                self.clock_anchor = Some(Instant::now());
            }
        }

        if let Some(forced) = forced_clock {
            self.position_secs = forced;
        }

        if let Some(dur) = duration
            && dur > 0.0
            && self.position_secs >= dur
        {
            self.position_secs = dur;
            if self.playing {
                self.playing = false;
                self.ended = true;
                self.clock_anchor = None;
            }
        }

        let target = self.position_secs;
        let mut wake_worker = false;
        if seek_gen != self.active_seek_generation {
            self.active_seek_generation = seek_gen;
            if let Some(old) = self.current_frame.take() {
                retire_frame(&mut retired, old.frame);
            }
        }

        if !pending_seek && let Ok(mut shared) = self.sync.shared.lock() {
            // Advance displayed frame only once `seek_generation` matches the current seek.
            if shared.seek_generation == self.active_seek_generation {
                // The newest frame whose time has come; the ones before it were not shown in time.
                let due = frames_due(shared.ring.iter().map(|frame| frame.pts_secs), target);
                let mut newest: Option<DecodedFrame> = None;
                for _ in 0..due {
                    if let Some(frame) = shared.ring.pop_front()
                        && let Some(skipped) = newest.replace(frame)
                    {
                        retire_frame(&mut retired, skipped.frame);
                        if self.playing {
                            shared.dropped_frames += 1;
                        }
                    }
                }
                if let Some(frame) = newest {
                    if let Some(old) = self.current_frame.replace(frame) {
                        retire_frame(&mut retired, old.frame);
                    }
                    self.frame_stale = false;
                }
                if (self.current_frame.is_none() || self.frame_stale)
                    && let Some(first) = shared.ring.front()
                    && (first.pts_secs <= target + 0.05 || !self.playing)
                    && let Some(frame) = shared.ring.pop_front()
                {
                    if let Some(old) = self.current_frame.replace(frame) {
                        retire_frame(&mut retired, old.frame);
                    }
                    self.frame_stale = false;
                }
                shared.late_before = self.playing.then_some(target);
                if shared.eof_decoded
                    && shared.ring.is_empty()
                    && self.playing
                    && !self.frame_stale
                    && let Some(cur) = &self.current_frame
                    && target >= cur.pts_secs + cur.duration_secs.max(DEFAULT_FRAME_SECS)
                {
                    self.playing = false;
                    self.ended = true;
                    self.clock_anchor = None;
                    if let Some(dur) = shared.duration_secs {
                        self.position_secs = dur;
                    }
                }
                wake_worker = !shared.eof_decoded && shared.ring.len() < RING_CAPACITY;
            }
        }
        if wake_worker {
            self.sync.wake.notify_all();
        }
        if self.start_span.is_some() {
            self.update_start_span(has_audio, &status);
        }

        let buffered = loaded_at.is_some_and(|at| {
            duration.is_some_and(|d| d >= 1.0) && at.elapsed() >= Duration::from_millis(400)
        });
        let needs_redraw = self.playing
            || matches!(status, LoadStatus::Loading)
            || (self.started
                && self.current_frame.is_none()
                && matches!(status, LoadStatus::Ready))
            || pending_seek;

        TickResult {
            frame: self.current_frame.as_ref().map(|f| f.frame.clone()),
            retired,
            retired_surfaces,
            status,
            dimensions,
            duration,
            #[cfg(test)]
            has_audio,
            playing: self.playing,
            ended: self.ended,
            position: self.position_secs,
            buffered,
            needs_redraw,
        }
    }

    /// Stamps the start span's picture and sound, and reports it to the latency spans once both are in (or the sound
    /// is known to be missing), when the load failed, or after [`START_SPAN_GIVE_UP`].
    fn update_start_span(&mut self, has_audio: bool, status: &LoadStatus) {
        let Some(mut span) = self.start_span else {
            return;
        };
        let now = Instant::now();
        if span.shown.is_none() && self.current_frame.is_some() {
            span.shown = Some(now);
        }
        if span.audio.is_none() && has_audio && self.audio_started && self.engine_asked.is_none() {
            let engine = self.audio_engine().status();
            if engine.key.as_deref() == Some(&self.key) && engine.playing && engine.rendered > 0 {
                span.audio = Some(now);
            }
        }
        let (timeline, audio_done) = self
            .sync
            .shared
            .lock()
            .map(|shared| {
                let mut timeline = shared.timeline;
                if let Some(at) = shared.source.as_ref().and_then(|source| source.completed_at()) {
                    timeline.downloaded = Some(at);
                }
                (timeline, shared.audio_done)
            })
            .unwrap_or_default();
        let silent = audio_done && !has_audio;
        let done = span.shown.is_some() && (span.audio.is_some() || silent);
        let failed = matches!(status, LoadStatus::Failed(_));
        if !(done || failed || now.saturating_duration_since(span.asked) >= START_SPAN_GIVE_UP) {
            self.start_span = Some(span);
            return;
        }
        self.start_span = None;
        let since = |at: Option<Instant>| {
            at.map(|at| at.saturating_duration_since(span.asked).as_secs_f64() * 1000.0)
        };
        crate::latency::video_started(crate::latency::VideoRecord {
            seq: 0,
            container: timeline.container,
            codec: timeline.codec,
            backend: timeline.backend,
            first_byte_ms: since(timeline.first_byte),
            indexed_ms: since(timeline.indexed),
            decoder_ms: since(timeline.decoder_open),
            first_picture_ms: since(timeline.first_picture),
            shown_ms: since(span.shown),
            audio_ms: since(span.audio),
            downloaded_ms: since(timeline.downloaded),
        });
        #[cfg(test)]
        {
            self.last_start = Some((span, timeline));
        }
    }

    /// Drains all GPU images and NV12 surface ids held by this player so the caller can release them via
    /// `cx.drop_image(...)` and `window.drop_nv12_surface(...)`.
    pub(crate) fn take_all_images(&mut self) -> (Vec<Arc<RenderImage>>, Vec<u64>) {
        let mut images = Vec::new();
        let mut surfaces = Vec::new();
        if let Some(frame) = self.current_frame.take() {
            match frame.frame {
                VodFrame::Image(img) => images.push(img),
                #[cfg(windows)]
                VodFrame::Nv12(nv12) => push_unique_surface(&mut surfaces, nv12.surface),
            }
        }
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.shutdown = true;
            shared.clear_ring();
            images.append(&mut shared.retired);
            for surface in shared.retired_surfaces.drain(..) {
                push_unique_surface(&mut surfaces, surface);
            }
            #[cfg(windows)]
            {
                if let Some(surface) = shared.nv12_surface.take() {
                    push_unique_surface(&mut surfaces, surface);
                }
                shared.used_shared_nv12 = false;
            }
        }
        self.sync.wake.notify_all();
        (images, surfaces)
    }

    #[cfg(test)]
    pub(crate) fn engine_key(&self) -> &str {
        &self.key
    }
}

impl Drop for VodPlayer {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.sync.shared.lock() {
            shared.shutdown = true;
            shared.clear_ring();
        }
        self.sync.wake.notify_all();
        if self.audio_started {
            let engine = self.audio_engine();
            let status = engine.status();
            let still_ours = status.key.as_deref() == Some(&self.key)
                || self.engine_asked.is_some_and(|(seq, _)| status.play_seq < seq);
            if still_ours {
                engine.stop();
            }
        }
    }
}

/// Closes a worker's file when the worker ends, so its fetches stop.
struct CloseOnExit(Arc<Source>);

impl Drop for CloseOnExit {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Ends the load with `reason`, letting go of the part of the file that arrived.
fn fail(sync: &SyncState, reason: String) {
    if let Ok(mut shared) = sync.shared.lock() {
        shared.status = LoadStatus::Failed(reason);
        shared.source = None;
    }
}

/// The file a worker plays: in memory already (seeded bytes, a test or capture file), or fetched from `url` as it plays.
fn open_source(url: &str, sync: &SyncState) -> Result<Arc<Source>, String> {
    let preloaded = sync
        .shared
        .lock()
        .ok()
        .and_then(|shared| shared.preloaded.clone());
    if let Some(bytes) = preloaded {
        return Ok(Source::complete(bytes));
    }
    #[cfg(any(test, feature = "capture"))]
    if (cfg!(test) || crate::storage::is_capture_run())
        && let Some(path) = url.strip_prefix("file:")
    {
        let local = path.trim_start_matches("//");
        return std::fs::read(local)
            .map(|bytes| Source::complete(Arc::new(bytes)))
            .map_err(|error| format!("file read failed: {error}"));
    }
    let source = Source::pending();
    video_source::fetch(url, &source, MAX_VIDEO_BYTES)?;
    Ok(source)
}

/// The number of sound tracks in an MP4 header.
fn sound_tracks(header: &[u8]) -> usize {
    use crate::spinner::{boxes, child, path};
    let Some(moov) = child(header, b"moov") else {
        return 0;
    };
    boxes(moov)
        .into_iter()
        .filter(|entry| &entry.kind == b"trak")
        .filter(|trak| {
            path(trak.payload, &[b"mdia", b"hdlr"]).and_then(|hdlr| hdlr.get(8..12)) == Some(b"soun")
        })
        .count()
}

/// Gives the decoded sound to the player.
fn publish_sound(sync: &SyncState, clip: &Arc<Clip>) {
    if let Ok(mut shared) = sync.shared.lock()
        && !shared.shutdown
    {
        shared.timeline.audio_ready.get_or_insert_with(Instant::now);
        shared.audio = Some(Arc::clone(clip));
    }
}

/// Decodes a video's sound on its own thread: as the file downloads when it is an MP4 with one AAC track (the clip
/// grows while it plays), else from the whole file once it is in. Opening the picture never waits for it.
fn decode_sound(source: Arc<Source>, progressive: bool, capacity: usize, sync: Arc<SyncState>) {
    let stopped = {
        let sync = Arc::clone(&sync);
        move || sync.shared.lock().map_or(true, |shared| shared.shutdown)
    };
    let mut done = false;
    if progressive {
        let capacity = capacity.min(dc_voice::sound::ATTACHMENT_MAX_SECONDS * 48_000);
        let (clip, writer) = Clip::growing(capacity);
        let clip = Arc::new(clip);
        let mut published = false;
        let reader = video_source::Reader::new(Arc::clone(&source), Arc::new(stopped.clone()));
        let scanned = source.demux_len().map(|len| len as u64);
        let decoded = dc_voice::sound::decode_stream(reader, scanned, |samples| {
            writer.push(samples);
            if !published && writer.len() >= SOUND_HEAD_SAMPLES {
                publish_sound(&sync, &clip);
                published = true;
            }
            !stopped()
        });
        writer.finish();
        if let Err(error) = decoded {
            debug!("VOD streamed sound stopped: {error}");
        }
        if !writer.is_empty() {
            if !published {
                publish_sound(&sync, &clip);
            }
            done = true;
        }
    }
    if !done
        && let Ok(bytes) = source.whole_when_in(&stopped)
    {
        let audio = dc_clips::mp4::read_clip(&mut std::io::Cursor::new(bytes.as_slice()))
            .ok()
            .filter(|clip| !clip.audio.is_empty())
            .map(|clip| clip.decode_mixed_mono(None))
            .filter(|samples| !samples.is_empty())
            .map(|samples| Arc::new(Clip::from_samples(samples)))
            .or_else(|| Clip::from_shared_file(bytes).ok().map(Arc::new));
        if let Some(clip) = audio {
            publish_sound(&sync, &clip);
        }
    }
    if let Ok(mut shared) = sync.shared.lock()
        && !shared.shutdown
    {
        if let Some(clip_secs) = shared.audio.as_ref().map(|clip| clip.seconds())
            && let Some(duration) = shared.duration_secs
        {
            shared.duration_secs = Some(duration.max(clip_secs));
        }
        shared.audio_done = true;
    }
}

fn worker_main(key: String, url: String, sync: Arc<SyncState>) {
    let source = match open_source(&url, &sync) {
        Ok(source) => source,
        Err(error) => {
            fail(&sync, error);
            return;
        }
    };
    let _close = CloseOnExit(Arc::clone(&source));
    if let Ok(mut shared) = sync.shared.lock() {
        shared.source = Some(Arc::clone(&source));
    }
    let shutdown = || sync.shared.lock().map_or(true, |shared| shared.shutdown);
    let index = match source.index(&shutdown) {
        Ok(index) => index,
        Err(ReadError::Cancelled) => return,
        Err(ReadError::Failed(error)) => {
            fail(&sync, error);
            return;
        }
    };
    // Exactly one of these holds what the track is read from: the whole file, or its head (`ftyp`, `moov`) while the
    // rest arrives.
    let (whole, header, file_size) = match index {
        Index::Whole(bytes) => {
            let size = bytes.len();
            (Some(bytes), Vec::new(), size)
        }
        Index::Moov { header, total } => (None, header, total),
    };
    let info_bytes: &[u8] = whole.as_deref().map_or(&header, Vec::as_slice);
    let codec = crate::mp4_info::read(info_bytes);
    let progressive_sound = whole.is_none()
        && codec
            .audio_codec
            .as_deref()
            .is_some_and(|codec| codec.starts_with("mp4a"))
        && sound_tracks(&header) == 1;
    let audio_expected = codec.audio_codec.is_some();
    if let Ok(mut shared) = sync.shared.lock() {
        shared.timeline.first_byte = source.first_byte();
        shared.audio_expected = audio_expected;
        shared.media = Some(Arc::new(MediaInfo { codec, file_size }));
        if let Some(bytes) = &whole {
            shared.live_bytes = Arc::downgrade(bytes);
        }
        if shared.shutdown {
            return;
        }
    }
    let track = match whole.as_deref() {
        Some(bytes) => VideoTrack::read(bytes),
        None => VideoTrack::read_mp4_moov(&header, file_size),
    };
    let track = match track {
        Ok(track) => {
            if let Ok(mut shared) = sync.shared.lock() {
                shared.timeline.indexed.get_or_insert_with(Instant::now);
                shared.timeline.container = track.container().label();
                shared.timeline.codec = track.codec().label();
            }
            track
        }
        Err(error) => {
            let reason = match error {
                ContainerError::UnsupportedCodec { container, codec } => {
                    format!("unsupported codec ({codec}) in {}", container.label())
                }
                ContainerError::NoVideoTrack(container) => {
                    format!("{} parse error ({key}): no video track", container.label())
                }
                ContainerError::Malformed(msg) => format!("container error ({key}): {msg}"),
            };
            fail(&sync, reason);
            return;
        }
    };
    // The sound decodes on its own thread so opening the video decoder and rendering frame 0 never wait on it.
    {
        let capacity = {
            let (_, total_100ns, _) = track.vod_timing();
            usize::try_from(total_100ns.max(0) / 10_000_000 + 1).unwrap_or(0) * 48_000
        };
        let audio_source = Arc::clone(&source);
        let audio_sync = Arc::clone(&sync);
        let spawned = if audio_expected || whole.is_some() {
            std::thread::Builder::new()
                .name("dc-video-vod-audio".to_owned())
                .spawn(move || decode_sound(audio_source, progressive_sound, capacity, audio_sync))
                .is_ok()
        } else {
            false
        };
        if !spawned && let Ok(mut shared) = sync.shared.lock() {
            shared.audio_done = true;
        }
    }
    // A sample of the file: from memory, or once its bytes arrive. A newer seek or the player stopping cancels the
    // wait.
    let read_unit = |index: usize, generation: u64| -> Result<Vec<u8>, ReadError> {
        if whole.is_some() {
            return track.vod_sample(index).map_err(ReadError::Failed);
        }
        let (offset, len) = track
            .sample_location(index)
            .ok_or_else(|| ReadError::Failed("sample not found".to_owned()))?;
        let cancel = || {
            sync.shared.lock().map_or(true, |shared| {
                shared.shutdown || shared.seek_generation != generation
            })
        };
        source
            .read(offset, len, &cancel, |raw| track.unit_from(index, raw))?
            .map_err(ReadError::Failed)
    };
    let (samples, total_100ns, reorder_depth) = {
        let (samples, total_100ns, reorder_depth) = track.vod_timing();
        (samples.to_vec(), total_100ns, reorder_depth)
    };
    let transform = track.transform();
    let mut dimensions = track.dimensions();
    let mut display_dimensions = track.display_dimensions();
    let config = VodConfig {
        codec: track.codec(),
        width: dimensions.map(|(w, _)| w),
        height: dimensions.map(|(_, h)| h),
        extra_data: track.extra_data(),
    };
    let mut colour = dc_media::Colour::default();
    update_h264_colour(config.codec, &config.extra_data, &mut colour);
    let adapter_luid = sync
        .shared
        .lock()
        .ok()
        .and_then(|shared| shared.adapter_luid);
    let use_gpu_nv12 = crate::ui::Root::gpu_video() && transform.is_identity();
    let opened = if use_gpu_nv12 {
        VodDecoder::new_gpu(config, adapter_luid)
    } else {
        VodDecoder::new(config)
    };
    let mut decoder = match opened {
        Ok(decoder) => decoder,
        Err(error) => {
            if let Ok(mut shared) = sync.shared.lock() {
                shared.status = LoadStatus::Failed(format!(
                    "unsupported codec ({}): {error}",
                    track.codec().label()
                ));
            }
            return;
        }
    };
    decoder.set_reorder(reorder_depth);
    if let Ok(mut shared) = sync.shared.lock() {
        shared
            .timeline
            .decoder_open
            .get_or_insert_with(Instant::now);
        shared.timeline.backend = decoder.backend_name();
    }
    debug!(
        key,
        container = track.container().label(),
        codec = track.codec().label(),
        backend = decoder.backend_name(),
        samples = samples.len(),
        "VOD video decoder started"
    );
    let video_secs = (total_100ns as f64) / 10_000_000.0;
    if let Ok(mut shared) = sync.shared.lock() {
        let duration_secs = shared
            .audio
            .as_ref()
            .map_or(video_secs, |clip| video_secs.max(clip.seconds()));
        shared.dimensions = display_dimensions;
        shared.duration_secs = Some(duration_secs);
        shared.loaded_at = Some(Instant::now());
        shared.status = LoadStatus::Ready;
    }

    let sample_durations: Vec<f64> = {
        let mut pts_sorted: Vec<(usize, i64, i64)> = samples
            .iter()
            .map(|s| (s.index, s.pts_100ns, s.duration_100ns))
            .collect();
        pts_sorted.sort_by_key(|entry| (entry.1, entry.0));
        let mut by_idx = vec![DEFAULT_FRAME_SECS; samples.len()];
        for (index, pts, dur) in pts_sorted {
            by_idx[index] = (dur as f64 / 10_000_000.0).max(0.001);
            let _ = pts;
        }
        by_idx
    };
    let lookup_duration = |pts_100ns: i64| -> f64 {
        samples
            .iter()
            .min_by_key(|s| (s.pts_100ns - pts_100ns).abs())
            .and_then(|s| sample_durations.get(s.index).copied())
            .unwrap_or(DEFAULT_FRAME_SECS)
    };

    let mut decode_idx = 0usize;
    // The presentation time of the last picture the decoder gave, since it last started from a keyframe: a seek
    // forward past it, within the same keyframe's reach, goes on decoding from here instead of starting over.
    let mut last_out_100ns: Option<i64> = None;
    let mut skipped_in_a_row = 0u32;

    loop {
        let (seek_req, seek_gen, ring_len, eof_done, shutdown) = {
            let mut shared = match sync.shared.lock() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            while !shared.shutdown
                && shared.pending_seek_secs.is_none()
                && (shared.eof_decoded || shared.ring.len() >= RING_CAPACITY)
            {
                shared = match sync.wake.wait(shared) {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
            }
            (
                shared.pending_seek_secs.take(),
                shared.seek_generation,
                shared.ring.len(),
                shared.eof_decoded,
                shared.shutdown,
            )
        };
        if shutdown {
            return;
        }
        let active_gen = seek_gen;

        if let Some(target_secs) = seek_req {
            let target_100ns = (target_secs * 10_000_000.0).round() as i64;
            let key_idx = track.keyframe_before(target_100ns);
            // Dragging the seek bar forward asks for one target after another: when the decoder has already passed
            // the target's keyframe and given nothing at or after the target, the pictures it holds lead straight to
            // it, so it goes on from where it is. Anything else (backward, or a newer keyframe on the way) starts
            // again from the keyframe.
            if !resumes_toward(decode_idx, key_idx, samples.len(), last_out_100ns, target_100ns) {
                if let Err(error) = decoder.flush() {
                    warn!("VOD flush failed on {key}: {error}");
                }
                decode_idx = key_idx;
                last_out_100ns = None;
            }
            // Decode forward from the nearest keyframe, keeping only the latest frame covering `target_100ns` plus
            // lookahead frames starting at `target_100ns`.
            // Frames before the target are only converted for the screen once the last of them is known.
            let mut pre_target: Option<(i64, Picture)> = None;
            let mut lookahead: Vec<DecodedFrame> = Vec::with_capacity(RING_CAPACITY);
            let mut seek_done = false;
            let mut aborted = false;
            // A target well past the first picture decoded shows that picture straight away, while the rest of the
            // way is decoded: dragging the seek bar then moves the picture at once, and the exact one follows.
            let mut previewed = false;

            while !seek_done && decode_idx <= samples.len() {
                if let Ok(shared) = sync.shared.lock()
                    && (shared.shutdown || shared.seek_generation != active_gen)
                {
                    aborted = true;
                    break;
                }
                let batch = if decode_idx < samples.len() {
                    let sample = &samples[decode_idx];
                    decode_idx += 1;
                    match read_unit(sample.index, active_gen) {
                        Ok(au) => {
                            if sample.is_sync {
                                update_h264_colour(track.codec(), &au, &mut colour);
                            }
                            decoder.decode(&au, sample.pts_100ns, sample.is_sync)
                        }
                        Err(ReadError::Cancelled) => {
                            decode_idx -= 1;
                            aborted = true;
                            break;
                        }
                        Err(ReadError::Failed(error)) => {
                            if let Some(reason) = source.failure() {
                                fail(&sync, reason);
                                return;
                            }
                            debug!("VOD sample error at {}: {error}", sample.index);
                            continue;
                        }
                    }
                } else {
                    decode_idx += 1;
                    decoder.finish()
                };
                let frames = match batch {
                    Ok(frames) => frames,
                    Err(error) => {
                        debug!("VOD decode error during seek: {error}");
                        continue;
                    }
                };
                for (pts_100ns, picture) in frames {
                    last_out_100ns = Some(last_out_100ns.map_or(pts_100ns, |last| last.max(pts_100ns)));
                    if dimensions.is_none() {
                        dimensions = Some((picture.width, picture.height));
                        display_dimensions =
                            Some(transform.display_dimensions(picture.width, picture.height));
                    }
                    if pts_100ns < target_100ns && lookahead.is_empty() {
                        if !previewed && target_100ns - pts_100ns > PREVIEW_AHEAD_100NS {
                            previewed = true;
                            if let Some(frame_visual) =
                                picture_to_vod_frame(picture.clone(), transform, &sync, colour)
                            {
                                let frame = DecodedFrame {
                                    pts_secs: (pts_100ns as f64) / 10_000_000.0,
                                    duration_secs: lookup_duration(pts_100ns),
                                    frame: frame_visual,
                                };
                                if let Ok(mut shared) = sync.shared.lock() {
                                    if shared.seek_generation == active_gen && !shared.shutdown {
                                        shared.ring.push_back(frame);
                                        shared.picture_pushed();
                                    } else {
                                        retire_frame(&mut shared.retired, frame.frame);
                                    }
                                }
                            }
                        }
                        pre_target = Some((pts_100ns, picture));
                    } else {
                        let Some(frame_visual) =
                            picture_to_vod_frame(picture, transform, &sync, colour)
                        else {
                            continue;
                        };
                        lookahead.push(DecodedFrame {
                            pts_secs: (pts_100ns as f64) / 10_000_000.0,
                            duration_secs: lookup_duration(pts_100ns),
                            frame: frame_visual,
                        });
                        if lookahead.len() >= 2 {
                            seek_done = true;
                        }
                    }
                }
                if decode_idx > samples.len() {
                    seek_done = true;
                }
            }

            let pre_target = if aborted {
                None
            } else {
                pre_target.and_then(|(pts_100ns, picture)| {
                    Some(DecodedFrame {
                        pts_secs: (pts_100ns as f64) / 10_000_000.0,
                        duration_secs: lookup_duration(pts_100ns),
                        frame: picture_to_vod_frame(picture, transform, &sync, colour)?,
                    })
                })
            };
            if let Ok(mut shared) = sync.shared.lock() {
                if aborted || shared.shutdown || shared.seek_generation != active_gen {
                    if let Some(old) = pre_target {
                        retire_frame(&mut shared.retired, old.frame);
                    }
                    for old in lookahead {
                        retire_frame(&mut shared.retired, old.frame);
                    }
                } else {
                    if shared.dimensions.is_none() {
                        shared.dimensions = display_dimensions;
                    }
                    if let Some(frame) = pre_target {
                        shared.ring.push_back(frame);
                        shared.picture_pushed();
                    }
                    for frame in lookahead {
                        shared.ring.push_back(frame);
                        shared.picture_pushed();
                    }
                    if decode_idx > samples.len() {
                        shared.eof_decoded = true;
                    }
                }
            }
            continue;
        }

        if eof_done || ring_len >= RING_CAPACITY {
            continue;
        }

        let batch = if decode_idx < samples.len() {
            let sample = &samples[decode_idx];
            decode_idx += 1;
            match read_unit(sample.index, active_gen) {
                Ok(au) => {
                    if sample.is_sync {
                        update_h264_colour(track.codec(), &au, &mut colour);
                    }
                    decoder.decode(&au, sample.pts_100ns, sample.is_sync)
                }
                Err(ReadError::Cancelled) => {
                    // A seek or the player stopping: the loop's top takes it up, and this sample is read again.
                    decode_idx -= 1;
                    continue;
                }
                Err(ReadError::Failed(error)) => {
                    if let Some(reason) = source.failure() {
                        fail(&sync, reason);
                        return;
                    }
                    debug!("VOD sample read error: {error}");
                    continue;
                }
            }
        } else {
            decode_idx += 1;
            decoder.finish()
        };

        let frames = match batch {
            Ok(frames) => frames,
            Err(error) => {
                debug!("VOD sample decode error: {error}");
                if decode_idx > samples.len()
                    && let Ok(mut shared) = sync.shared.lock()
                    && shared.decoded_frames == 0
                {
                    shared.status = LoadStatus::Failed(format!(
                        "decoder error ({}): {error}",
                        track.codec().label()
                    ));
                    return;
                }
                continue;
            }
        };

        let late_before = sync
            .shared
            .lock()
            .ok()
            .and_then(|shared| shared.late_before);
        let mut converted = Vec::with_capacity(frames.len());
        let mut late = 0u64;
        for (pts_100ns, picture) in frames {
            last_out_100ns = Some(last_out_100ns.map_or(pts_100ns, |last| last.max(pts_100ns)));
            if dimensions.is_none() {
                dimensions = Some((picture.width, picture.height));
                display_dimensions =
                    Some(transform.display_dimensions(picture.width, picture.height));
            }
            let pts_secs = (pts_100ns as f64) / 10_000_000.0;
            let duration_secs = lookup_duration(pts_100ns);
            // A frame whose time is already over is decoded (the next ones refer to it) but not converted for the
            // screen, so a decoder that fell behind catches up with the sound instead of staying behind it.
            if skipped_in_a_row < MAX_SKIPPED_IN_A_ROW
                && late_before.is_some_and(|clock| frame_is_late(pts_secs, duration_secs, clock))
            {
                skipped_in_a_row += 1;
                late += 1;
                continue;
            }
            skipped_in_a_row = 0;
            if let Some(frame_visual) = picture_to_vod_frame(picture, transform, &sync, colour) {
                converted.push(DecodedFrame {
                    pts_secs,
                    duration_secs,
                    frame: frame_visual,
                });
            }
        }

        if let Ok(mut shared) = sync.shared.lock() {
            if shared.shutdown || shared.seek_generation != active_gen {
                for old in converted {
                    retire_frame(&mut shared.retired, old.frame);
                }
                continue;
            }
            if shared.dimensions.is_none() {
                shared.dimensions = display_dimensions;
            }
            shared.decoded_frames += late;
            shared.dropped_frames += late;
            for frame in converted {
                shared.ring.push_back(frame);
                shared.picture_pushed();
            }
            if decode_idx > samples.len() {
                shared.eof_decoded = true;
                if shared.decoded_frames == 0 {
                    shared.status = LoadStatus::Failed(format!(
                        "decoder error ({}): no decodable video frames",
                        track.codec().label()
                    ));
                    return;
                }
            }
        }
    }
}

/// Whether a seek to `target_100ns` can go on decoding from `decode_idx` (the next sample in decode order) instead
/// of starting over from `key_idx`, the target's keyframe: the decoder must have passed that keyframe, not reached
/// the end, and given no picture at or after the target yet.
fn resumes_toward(
    decode_idx: usize,
    key_idx: usize,
    samples: usize,
    last_out_100ns: Option<i64>,
    target_100ns: i64,
) -> bool {
    decode_idx > key_idx
        && decode_idx <= samples
        && last_out_100ns.is_some_and(|last| last < target_100ns)
}

fn update_h264_colour(codec: VideoCodec, data: &[u8], colour: &mut dc_media::Colour) {
    if codec != VideoCodec::H264 || data.is_empty() {
        return;
    }
    if let Some(sps) =
        dc_media::h264::nals(data).find(|nal| nal[0] & 31 == dc_media::h264::NAL_SPS)
    {
        *colour = dc_media::Colour::from_signal(dc_media::h264::video_signal(sps));
    }
}

fn picture_to_vod_frame(
    picture: Picture,
    transform: crate::video_container::VideoTransform,
    sync: &SyncState,
    colour: dc_media::Colour,
) -> Option<VodFrame> {
    #[cfg(windows)]
    if crate::ui::Root::gpu_video()
        && transform.is_identity()
        && crate::ui::Root::gpu_picture(&picture)
    {
        let (surface, generation) = {
            let mut shared = sync.shared.lock().ok()?;
            if shared.shutdown {
                return None;
            }
            let surface = *shared
                .nv12_surface
                .get_or_insert_with(gpui::Nv12Frame::new_surface);
            shared.nv12_generation = shared.nv12_generation.wrapping_add(1);
            if picture.is_gpu() {
                shared.used_shared_nv12 = true;
            }
            (surface, shared.nv12_generation)
        };
        let width = picture.width;
        let height = picture.height;
        return Some(VodFrame::Nv12(Arc::new(gpui::Nv12Frame {
            surface,
            generation,
            width,
            height,
            source: crate::ui::Root::nv12_source(Arc::new(picture)),
            colour: gpui::Nv12Colour {
                bt709: colour.bt709,
                full_range: colour.full_range,
                chroma_centred: colour.chroma_centred,
            },
        })));
    }
    #[cfg(windows)]
    if let Ok(mut shared) = sync.shared.lock()
        && let Some(old_surface) = shared.nv12_surface.take()
    {
        push_unique_surface(&mut shared.retired_surfaces, old_surface);
        shared.used_shared_nv12 = false;
    }
    #[cfg(not(windows))]
    let _ = (sync, colour);
    picture_to_render_image(&picture, transform).map(VodFrame::Image)
}

fn picture_to_render_image(
    picture: &Picture,
    transform: crate::video_container::VideoTransform,
) -> Option<Arc<RenderImage>> {
    let (w, h, bgra) = if picture.width.max(picture.height) > 1920
        || picture.width.min(picture.height) > 1080
    {
        let (max_w, max_h) = if picture.height > picture.width {
            (1080, 1920)
        } else {
            (1920, 1080)
        };
        let (w, h, mut rgba) = dc_clips::preview::scaled_rgba_area(picture, max_w, max_h)?;
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        (w, h, rgba)
    } else {
        (picture.width, picture.height, picture.to_bgra()?)
    };
    let mut buffer = image::RgbaImage::from_raw(w, h, bgra)?;
    if !transform.is_identity() {
        buffer = transform.apply_rgba(buffer);
    }
    // Transient: a new picture shows several times a second, and gpui would otherwise make a scaled-down copy of each
    // one on the window's thread, as it does for a picture shown smaller than its file. The GPU scales it instead, as
    // a call's video tiles are drawn (`ui/video_tiles.rs`).
    Some(Arc::new(
        RenderImage::new(vec![image::Frame::new(buffer)]).transient(),
    ))
}

/// Generates an offline multi-frame H.264 MP4 fixture with `stss` keyframes and distinct colored frames (`[R, G, B]`)
/// for unit tests and headless capture verification.
#[cfg(any(test, feature = "capture"))]
pub(crate) fn synthetic_mp4(
    width: u32,
    height: u32,
    fps: u32,
    palette: &[[u8; 3]],
    keyframe_interval: usize,
) -> Result<Vec<u8>, String> {
    use openh264::encoder::{
        BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode, UsageType,
    };
    use openh264::formats::YUVSlices;

    let (w, h) = (width as usize, height as usize);
    if w < 16 || h < 16 || !w.is_multiple_of(2) || !h.is_multiple_of(2) || palette.is_empty() {
        return Err("invalid synthetic MP4 geometry".to_owned());
    }
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(1_500_000))
        .max_frame_rate(FrameRate::from_hz(fps as f32))
        .rate_control_mode(RateControlMode::Bitrate)
        .intra_frame_period(IntraFramePeriod::from_num_frames(
            keyframe_interval.max(1) as u32
        ))
        .usage_type(UsageType::ScreenContentRealTime);
    let mut encoder = Encoder::with_api_config(openh264::OpenH264API::from_source(), config)
        .map_err(|e| format!("openh264 encoder: {e}"))?;

    let frame_ticks = dc_clips::mp4::VIDEO_TIMESCALE / fps.max(1);
    let mut sps_out: Option<Vec<u8>> = None;
    let mut pps_out: Option<Vec<u8>> = None;
    let mut samples = Vec::with_capacity(palette.len());

    let mut y_plane = vec![16u8; w * h];
    let mut u_plane = vec![128u8; (w / 2) * (h / 2)];
    let mut v_plane = vec![128u8; (w / 2) * (h / 2)];

    for (idx, &[r, g, b]) in palette.iter().enumerate() {
        // BT.601 limited range from RGB.
        let rf = f32::from(r);
        let gf = f32::from(g);
        let bf = f32::from(b);
        let y_val = (16.0 + 0.257 * rf + 0.504 * gf + 0.098 * bf).round() as u8;
        let u_val = (128.0 - 0.148 * rf - 0.291 * gf + 0.439 * bf).round() as u8;
        let v_val = (128.0 + 0.439 * rf - 0.368 * gf - 0.071 * bf).round() as u8;
        y_plane.fill(y_val);
        u_plane.fill(u_val);
        v_plane.fill(v_val);

        // Bright white moving progress stripe so visual frame motion is unmistakable.
        let stripe_w = (w / 6).max(8);
        let step_span = w.saturating_sub(stripe_w).max(1);
        let stripe_x = (idx * step_span) / palette.len().saturating_sub(1).max(1);
        for row in (h / 4)..((h * 3) / 4) {
            for col in stripe_x..(stripe_x + stripe_w).min(w) {
                y_plane[row * w + col] = 235;
                u_plane[(row / 2) * (w / 2) + (col / 2)] = 128;
                v_plane[(row / 2) * (w / 2) + (col / 2)] = 128;
            }
        }

        if idx % keyframe_interval.max(1) == 0 {
            encoder.force_intra_frame();
        }
        let slices = YUVSlices::new((&y_plane, &u_plane, &v_plane), (w, h), (w, w / 2, w / 2));
        let bit = encoder
            .encode(&slices)
            .map_err(|e| format!("encode frame {idx}: {e}"))?;
        let mut annex_b = Vec::new();
        bit.write_vec(&mut annex_b);
        for nal in dc_media::h264::nals(&annex_b) {
            match nal[0] & 31 {
                dc_media::h264::NAL_SPS if sps_out.is_none() => sps_out = Some(nal.to_vec()),
                dc_media::h264::NAL_PPS if pps_out.is_none() => pps_out = Some(nal.to_vec()),
                _ => {}
            }
        }
        let data = dc_clips::mp4::to_length_prefixed(&annex_b);
        let sync = dc_media::h264::is_keyframe(&annex_b);
        samples.push(dc_clips::mp4::VideoSample {
            data,
            duration: frame_ticks,
            sync,
        });
    }

    let sps = sps_out.ok_or("no SPS produced")?;
    let pps = pps_out.ok_or("no PPS produced")?;
    let info = dc_clips::sps::parse(&sps).ok_or("unreadable SPS")?;
    let video = dc_clips::mp4::VideoInput {
        sps,
        pps,
        info,
        samples,
    };
    let mut mp4 = Vec::new();
    dc_clips::mp4::write(&mut mp4, &video, &[], b"{}").map_err(|e| e.to_string())?;
    Ok(mp4)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sound engine's playhead as the player reads it: the speaker callback takes 10 ms blocks, the engine's loop
    /// publishes every 5 ms, and the sound card's crystal runs `skew` fast against the wall clock.
    fn reported_audio(wall: f64, skew: f64) -> (f64, f64) {
        let heard = wall * (1.0 + skew);
        let published_at = (wall / 0.005).floor() * 0.005;
        let reported = ((published_at * (1.0 + skew)) / 0.010).floor() * 0.010;
        (heard, reported)
    }

    #[test]
    fn av_clock_smooths_the_stepped_audio_playhead_and_keeps_with_it() {
        for skew in [0.0, 0.003, -0.003] {
            let mut clock = AvClock::default();
            let mut last = f64::MIN;
            let mut worst = 0.0f64;
            // A 144 Hz screen for 20 seconds, its refreshes a little uneven.
            let mut wall = 0.0;
            let mut step = 0;
            while wall < 20.0 {
                let (heard, reported) = reported_audio(wall, skew);
                let shown = clock.follow(wall, reported);
                assert!(shown >= last, "the picture's clock went back at {wall}");
                if last > f64::MIN {
                    // No stalls and no leaps between two refreshes.
                    assert!(shown - last < 0.02, "a leap of {} at {wall}", shown - last);
                }
                if wall > 1.0 {
                    worst = worst.max((shown - heard).abs());
                }
                last = shown;
                step += 1;
                wall += if step % 3 == 0 { 0.0080 } else { 0.0065 };
            }
            // Within a frame of a 60 fps video of the sound, over twenty seconds of a skewed sound card.
            assert!(
                worst < 0.016,
                "drifted {worst} s from the sound (skew {skew})"
            );
        }
    }

    #[test]
    fn av_clock_holds_with_a_stalled_sound_jumps_with_a_moved_one_and_restarts_after_a_reset() {
        let mut clock = AvClock::default();
        assert_eq!(clock.follow(5.0, 2.0), 2.0);
        // Half a second of the speaker stalled: the reports stop while the wall clock goes on. The picture stops
        // too, a little after the sound, and does not run on or jump back and forth.
        let mut wall = 5.0;
        let mut last = 2.0;
        while wall < 5.5 {
            wall += 0.016;
            let shown = clock.follow(wall, 2.0);
            assert!(
                shown >= last && shown <= 2.0 + AV_CARRY_SECS + 1e-9,
                "{shown} at {wall}"
            );
            last = shown;
        }
        // The sound goes on from where it stopped: the picture waits for it rather than going back.
        let resumed = clock.follow(wall + 0.016, 2.01);
        assert!(resumed >= last && resumed - 2.01 < AV_CARRY_SECS);
        // The sound is somewhere else entirely (another device took over): the picture goes there at once.
        let moved = clock.follow(wall + 0.032, 7.0);
        assert!((moved - 7.0).abs() < 1e-9, "eased to {moved}");
        clock.reset();
        assert_eq!(clock.follow(9.0, 40.0), 40.0);
    }

    #[test]
    fn frame_pick_shows_the_newest_due_frame_and_drops_the_late_ones() {
        let ring = [0.0, 1.0 / 30.0, 2.0 / 30.0, 3.0 / 30.0];
        // 40 ms in, the frame of 33 ms is on screen (the one of 0 ms is over).
        assert_eq!(frames_due(ring, 0.040), 2);
        // Exactly at a frame's time it is due.
        assert_eq!(frames_due(ring, 2.0 / 30.0), 3);
        assert_eq!(frames_due(ring, -0.01), 0);
        // Behind by more than the ring: everything is due, only the last is shown.
        assert_eq!(frames_due(ring, 9.0), 4);
        assert!(frame_is_late(0.0, 1.0 / 30.0, 0.034));
        assert!(!frame_is_late(0.0, 1.0 / 30.0, 0.033));
    }

    #[test]
    fn a_30_fps_video_on_a_60_hz_screen_shows_every_frame_twice_in_step_with_the_sound() {
        let frame = 1.0 / 30.0;
        let mut clock = AvClock::default();
        let mut ring: VecDeque<f64> = (0..300).map(|index| f64::from(index) * frame).collect();
        let mut shown: Option<f64> = None;
        let mut times_shown: Vec<u32> = vec![0; 300];
        let mut wall = 0.0;
        while wall < 9.5 {
            let (_, reported) = reported_audio(wall, 0.002);
            let now = clock.follow(wall, reported);
            let due = frames_due(ring.iter().copied(), now);
            for _ in 0..due {
                shown = ring.pop_front();
            }
            let pts = shown.expect("a frame is on screen");
            // The frame on screen is the one whose time it is: never one behind, never ahead.
            assert!(
                pts <= now + PICK_EPSILON && now - pts < frame + 0.001,
                "{pts} at {now}"
            );
            times_shown[(pts / frame).round() as usize] += 1;
            wall += 1.0 / 60.0;
        }
        // Past the first second every frame is shown, and none of them more than three refreshes.
        for (index, count) in times_shown.iter().enumerate().take(270).skip(30) {
            assert!((1..=3).contains(count), "frame {index} shown {count} times");
        }
    }

    fn wait_ready(player: &mut VodPlayer) -> TickResult {
        for _ in 0..200 {
            let tick = player.tick();
            let audio_done = player
                .sync
                .shared
                .lock()
                .is_ok_and(|shared| shared.audio_done);
            if matches!(tick.status, LoadStatus::Ready) && tick.frame.is_some() && audio_done {
                return tick;
            }
            if let LoadStatus::Failed(ref err) = tick.status
                && !err.is_empty()
            {
                panic!("VOD player load failed: {:?}", tick.status);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for VOD player frame");
    }

    #[test]
    fn a_seek_forward_within_reach_goes_on_and_anything_else_starts_from_the_keyframe() {
        // Decoder at sample 40, last picture at 1.0 s, the target's keyframe at sample 30.
        assert!(resumes_toward(40, 30, 600, Some(10_000_000), 12_000_000));
        // Backward, or onto a picture already given: start over.
        assert!(!resumes_toward(40, 30, 600, Some(10_000_000), 9_000_000));
        assert!(!resumes_toward(40, 30, 600, Some(10_000_000), 10_000_000));
        // A newer keyframe on the way (the target's is ahead of the decoder): start from it.
        assert!(!resumes_toward(40, 60, 600, Some(10_000_000), 25_000_000));
        // Nothing given since the last keyframe start, or past the end: start over.
        assert!(!resumes_toward(40, 30, 600, None, 12_000_000));
        assert!(!resumes_toward(601, 30, 600, Some(10_000_000), 12_000_000));
    }

    #[test]
    fn decodes_synthetic_mp4_seeks_to_keyframe_and_advances_silent_clock() {
        // 8 frames at 2 fps = 4.0 s total duration, keyframes every 2 frames (0, 2, 4, 6 -> 0s, 1s, 2s, 3s).
        let palette = [
            [230, 30, 30],  // t=0.0s red
            [230, 30, 30],  // t=0.5s red
            [30, 220, 30],  // t=1.0s green (keyframe 2)
            [30, 220, 30],  // t=1.5s green
            [30, 80, 235],  // t=2.0s blue (keyframe 4)
            [30, 80, 235],  // t=2.5s blue
            [235, 200, 30], // t=3.0s yellow (keyframe 6)
            [235, 200, 30], // t=3.5s yellow
        ];
        let mp4 = synthetic_mp4(64, 48, 2, &palette, 2).unwrap();
        let bytes = Arc::new(mp4);
        let mut player = VodPlayer::new(
            "video:test-silent",
            "https://example.invalid/v.mp4",
            Some(bytes),
        );
        player.start_load();
        let initial = wait_ready(&mut player);
        assert_eq!(initial.dimensions, Some((64, 48)));
        assert!((initial.duration.unwrap() - 4.0).abs() < 0.05);
        assert!(!initial.has_audio);

        // Seek to blue segment (t = 2.1 s) while paused -> decodes from stss keyframe 4 and yields a frame.
        player.seek(2.1);
        let mut seek_tick = None;
        for _ in 0..100 {
            let tick = player.tick();
            if let Some(frame) = tick.frame.as_ref() {
                assert_eq!(frame.dimensions(), (64, 48));
                seek_tick = Some(tick);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let seek_tick = seek_tick.expect("paused seek displays decoded frame");
        assert!((seek_tick.position - 2.1).abs() < 0.01);

        // Playing without audio advances monotonically via Instant.
        player.play(1.0, false);
        assert!(player.playing());
        std::thread::sleep(Duration::from_millis(80));
        let playing_tick = player.tick();
        assert!(playing_tick.position > 2.1);
        player.pause();
        let (images, surfaces) = player.take_all_images();
        assert!(
            !images.is_empty() || !surfaces.is_empty(),
            "take_all_images must return retired images or NV12 surfaces"
        );
    }

    #[test]
    fn slaves_video_clock_to_voice_player_when_audio_is_present() {
        voice_player::set_silent(true);
        let palette = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40]];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).unwrap());
        let mut player = VodPlayer::new(
            "video:test-audio",
            "https://example.invalid/a.mp4",
            Some(mp4),
        );
        player.start_load();
        let _ = wait_ready(&mut player);
        let clip = Arc::new(Clip::from_samples(vec![0.1; 48_000 * 3]));
        player.attach_audio_for_test(clip);

        player.play(0.75, false);
        let mut advanced = None;
        for _ in 0..50 {
            let tick = player.tick();
            if tick.playing && tick.position > 0.02 {
                advanced = Some(tick);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let tick = advanced.expect("audio-synced video clock advances while playing");
        assert!(tick.has_audio);
        assert!(tick.playing);
        assert!(tick.position > 0.02);

        // Seek propagates to audio engine and pauses cleanly.
        player.pause();
        player.seek(1.5);
        std::thread::sleep(Duration::from_millis(20));
        let after_seek = player.tick();
        assert!((after_seek.position - 1.5).abs() < 0.01);
        player.audio_engine().stop();
        let _ = player.take_all_images();
    }

    /// The first Play click must survive the engine publishing its status late: while it still reports the previous
    /// clip (or this one, not yet playing) the video stays playing and its clock does not run ahead of the sound.
    #[test]
    fn a_play_click_waits_for_the_engine_to_report_it() {
        let palette = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40]];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).unwrap());
        let mut player = VodPlayer::new(
            "video:test-first-click",
            "https://example.invalid/first.mp4",
            Some(mp4),
        );
        let (engine, reported) = voice_player::Engine::stalled(voice_player::Status {
            key: Some("audio:previous".into()),
            playing: true,
            ..Default::default()
        });
        player.test_engine = Some(Arc::new(engine));
        player.start_load();
        let _ = wait_ready(&mut player);
        player.attach_audio_for_test(Arc::new(Clip::from_samples(vec![0.1; 48_000 * 3])));

        player.play(1.0, false);
        std::thread::sleep(Duration::from_millis(40));
        let tick = player.tick();
        assert!(
            tick.playing,
            "a stale status of the previous clip does not undo the click"
        );
        assert!(
            tick.position < 0.01,
            "the picture waits for the sound: {}",
            tick.position
        );

        // A stale status of this very video having ended (a replay) does not undo it either.
        *reported.lock().unwrap() = voice_player::Status {
            key: Some("video:test-first-click".into()),
            ended: true,
            position: 2.0,
            ..Default::default()
        };
        assert!(player.tick().playing);

        // A seek before the engine applied the play asks for the play again, from the new place.
        player.seek(0.5);
        assert_eq!(player.engine_asked.map(|(seq, _)| seq), Some(2));

        // The engine applied the second play: from now on its status is the clock.
        *reported.lock().unwrap() = voice_player::Status {
            key: Some("video:test-first-click".into()),
            playing: true,
            position: 0.75,
            play_seq: 2,
            ..Default::default()
        };
        let tick = player.tick();
        assert!(tick.playing);
        assert!((tick.position - 0.75).abs() < 0.01);
        assert!(player.engine_asked.is_none());

        // Another clip takes the engine after the click was applied: this video stops, as before.
        *reported.lock().unwrap() = voice_player::Status {
            key: Some("audio:other".into()),
            playing: true,
            play_seq: 3,
            ..Default::default()
        };
        assert!(!player.tick().playing);
        let _ = player.take_all_images();
    }

    #[test]
    fn delayed_audio_load_preserves_muted_and_volume_settings() {
        voice_player::set_silent(true);
        let palette = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40]];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).unwrap());
        let mut player = VodPlayer::new(
            "video:test-delayed-mute",
            "https://example.invalid/delayed.mp4",
            Some(mp4),
        );
        player.start_load();
        let _ = wait_ready(&mut player);

        player.play(0.4, true);
        assert!(player.muted);
        assert!((player.volume - 0.4).abs() < 1e-6);
        player.set_audio_output(0.25, true);

        let clip = Arc::new(Clip::from_samples(vec![0.1; 48_000 * 3]));
        player.attach_audio_for_test(clip);
        let mut started = None;
        for _ in 0..50 {
            let tick = player.tick();
            if tick.playing && tick.has_audio {
                started = Some(tick);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(started.is_some(), "late-arriving audio starts under tick");
        assert_eq!(player.last_applied_output, Some((0.25, true)));

        player.set_audio_output(0.7, false);
        assert_eq!(player.last_applied_output, Some((0.7, false)));
        player.audio_engine().stop();
        let _ = player.take_all_images();
    }

    #[test]
    fn decodes_av1_mp4_10bit_webm_and_mkv_with_audio_and_seeking() {
        voice_player::set_silent(true);
        let cases: &[(&str, &[u8], bool)] = &[
            (
                "av1.mp4",
                include_bytes!("../../tests/fixtures/av1_clip.mp4"),
                true,
            ),
            (
                "av1_10bit.mp4",
                include_bytes!("../../tests/fixtures/av1_10bit.mp4"),
                false,
            ),
            (
                "av1.webm",
                include_bytes!("../../tests/fixtures/av1_clip.webm"),
                true,
            ),
            (
                "av1.mkv",
                include_bytes!("../../tests/fixtures/av1_clip.mkv"),
                true,
            ),
        ];
        for (name, raw, expect_audio) in cases {
            let mut player = VodPlayer::new(
                format!("video:test-{name}"),
                format!("https://example.invalid/{name}"),
                Some(Arc::new(raw.to_vec())),
            );
            player.start_load();
            let tick = wait_ready(&mut player);
            assert_eq!(tick.dimensions, Some((64, 48)), "{name}");
            assert!(
                tick.duration.is_some_and(|d| d > 1.0),
                "{name} duration {:?}",
                tick.duration
            );
            assert_eq!(tick.has_audio, *expect_audio, "{name} audio");
            let frame = tick.frame.expect("first frame decoded");
            assert_eq!(frame.dimensions(), (64, 48), "{name}");

            // Seek into the second scene and confirm a decoded frame arrives cleanly.
            player.seek(0.75);
            let mut seek_frame = false;
            for _ in 0..100 {
                let st = player.tick();
                if st.frame.is_some() && (st.position - 0.75).abs() < 0.05 {
                    seek_frame = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(seek_frame, "{name} seek should yield a decoded frame");
            let _ = player.take_all_images();
        }
    }

    #[test]
    fn av1_software_rav1d_decodes_8bit_and_10bit_directly() {
        use crate::video_container::VideoTrack;
        use dc_media::decode::VideoCodec;

        for (name, raw) in [
            (
                "av1_clip.mp4",
                include_bytes!("../../tests/fixtures/av1_clip.mp4").as_slice(),
            ),
            (
                "av1_10bit.mp4",
                include_bytes!("../../tests/fixtures/av1_10bit.mp4").as_slice(),
            ),
            (
                "av1_clip.webm",
                include_bytes!("../../tests/fixtures/av1_clip.webm").as_slice(),
            ),
        ] {
            let track = VideoTrack::read(raw).unwrap();
            let (samples, _, reorder) = track.vod_timing();
            let mut decoder = VodDecoder::software(VideoCodec::Av1).unwrap();
            assert_eq!(decoder.backend_name(), "rav1d");
            decoder.set_reorder(reorder);
            let mut frames = Vec::new();
            for sample in samples {
                let au = track.vod_sample(sample.index).unwrap();
                frames.extend(
                    decoder
                        .decode(&au, sample.pts_100ns, sample.is_sync)
                        .unwrap(),
                );
            }
            frames.extend(decoder.finish().unwrap());
            assert_eq!(frames.len(), 6, "{name}: expected 6 decoded AV1 frames");
            assert_eq!((frames[0].1.width, frames[0].1.height), (64, 48), "{name}");
            // Verify distinct red -> green -> blue scenes survive 8-bit and 10-bit decode.
            let first = frames[0].1.to_rgba().unwrap();
            let mid = frames[2].1.to_rgba().unwrap();
            let last = frames[4].1.to_rgba().unwrap();
            let px = |buf: &[u8]| [buf[0], buf[1], buf[2]];
            let (p0, p2, p4) = (px(&first), px(&mid), px(&last));
            assert!(p0[0] > 180 && p0[1] < 80, "{name} frame 0 not red: {p0:?}");
            // CSS/ffmpeg "green" is #008000 (0, 128, 0).
            assert!(
                p2[1] > 100 && p2[0] < 40 && p2[2] < 40,
                "{name} frame 2 not green: {p2:?}"
            );
            assert!(p4[2] > 180 && p4[0] < 80, "{name} frame 4 not blue: {p4:?}");
        }
    }

    #[test]
    fn vod_decoder_matrix_reports_and_decodes_all_supported_codecs() {
        use crate::video_container::VideoTrack;

        let cases: &[(&str, &[u8])] = &[
            (
                "av1.mp4",
                include_bytes!("../../tests/fixtures/av1_clip.mp4"),
            ),
            (
                "av1_10bit.mp4",
                include_bytes!("../../tests/fixtures/av1_10bit.mp4"),
            ),
            (
                "av1.webm",
                include_bytes!("../../tests/fixtures/av1_clip.webm"),
            ),
            (
                "av1.mkv",
                include_bytes!("../../tests/fixtures/av1_clip.mkv"),
            ),
            (
                "vp9.webm",
                include_bytes!("../../tests/fixtures/vp9_clip.webm"),
            ),
            (
                "vp8.webm",
                include_bytes!("../../tests/fixtures/vp8_clip.webm"),
            ),
            (
                "hevc.mp4",
                include_bytes!("../../tests/fixtures/hevc_clip.mp4"),
            ),
        ];
        for (name, raw) in cases {
            let track = VideoTrack::read(raw).unwrap();
            let dims = track.dimensions();
            let (samples, _, reorder) = track.vod_timing();
            let cfg = VodConfig {
                codec: track.codec(),
                width: dims.map(|(w, _)| w),
                height: dims.map(|(_, h)| h),
                extra_data: track.extra_data(),
            };
            match VodDecoder::new(cfg) {
                Ok(mut dec) => {
                    dec.set_reorder(reorder);
                    let mut frames = Vec::new();
                    for sample in samples {
                        let au = track.vod_sample(sample.index).unwrap();
                        frames.extend(dec.decode(&au, sample.pts_100ns, sample.is_sync).unwrap());
                    }
                    frames.extend(dec.finish().unwrap());
                    eprintln!(
                        "DECODE_MATRIX {name}: codec={} backend={} ({:?}) frames={}",
                        track.codec().label(),
                        dec.backend_name(),
                        dec.backend(),
                        frames.len()
                    );
                    assert_eq!(frames.len(), 6, "{name}: expected 6 frames");
                    assert_eq!((frames[0].1.width, frames[0].1.height), (64, 48), "{name}");
                    let first = frames[0].1.to_rgba().unwrap();
                    assert!(
                        first[0] > 180 && first[1] < 80,
                        "{name} ({}) frame 0 not red: {:?}",
                        dec.backend_name(),
                        &first[..4]
                    );
                }
                Err(err) => {
                    // Only VP8/VP9/HEVC may be absent on machines without Windows video extensions; AV1 always has rav1d.
                    assert_ne!(
                        track.codec(),
                        dc_media::decode::VideoCodec::Av1,
                        "AV1 must always decode via hardware or rav1d: {err}"
                    );
                    eprintln!(
                        "DECODE_MATRIX {name}: codec={} unavailable ({err})",
                        track.codec().label()
                    );
                }
            }
        }
    }

    #[test]
    fn vp9_webm_and_hevc_mp4_follow_platform_codec_support() {
        voice_player::set_silent(true);
        // On Windows 11 with VP9VideoExtensions, VP9 WebM decodes cleanly; if absent, fails cleanly without hanging.
        for (name, raw) in [
            (
                "vp9_clip.webm",
                include_bytes!("../../tests/fixtures/vp9_clip.webm").as_slice(),
            ),
            (
                "hevc_clip.mp4",
                include_bytes!("../../tests/fixtures/hevc_clip.mp4").as_slice(),
            ),
        ] {
            let mut player = VodPlayer::new(
                format!("video:test-{name}"),
                format!("https://example.invalid/{name}"),
                Some(Arc::new(raw.to_vec())),
            );
            player.start_load();
            let mut settled = None;
            for _ in 0..200 {
                let tick = player.tick();
                if (matches!(tick.status, LoadStatus::Ready) && tick.frame.is_some())
                    || matches!(tick.status, LoadStatus::Failed(_))
                {
                    settled = Some(tick);
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let tick =
                settled.unwrap_or_else(|| panic!("{name} neither decoded nor failed cleanly"));
            if matches!(tick.status, LoadStatus::Ready) {
                assert_eq!(tick.dimensions, Some((64, 48)), "{name}");
                assert!(tick.frame.is_some(), "{name}");
            } else {
                assert!(!tick.playing, "{name}: failed player must not stay playing");
            }
            let _ = player.take_all_images();
        }
    }

    #[test]
    fn undecodable_video_transitions_to_failed_and_stops_playing() {
        let mut player = VodPlayer::new(
            "video:test-corrupt",
            "https://example.invalid/corrupt.mp4",
            Some(Arc::new(b"not a valid video".to_vec())),
        );
        player.play(1.0, false);
        let mut failed_tick = None;
        for _ in 0..100 {
            let tick = player.tick();
            if matches!(tick.status, LoadStatus::Failed(_)) {
                failed_tick = Some(tick);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let tick = failed_tick.expect("corrupt video reaches Failed state");
        assert!(!tick.playing, "failed video must stop playing");
        assert!(!tick.needs_redraw, "failed video must not spin redraws");
        // Clicking play again on an unrecoverable format error must not get stuck playing.
        player.play(1.0, false);
        assert!(!player.playing());
    }

    #[test]
    fn a_stale_ended_or_paused_engine_clip_does_not_block_fresh_vod_play() {
        let palette = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40]];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).unwrap());

        for (tag, stale_ended, stale_pos) in [
            ("video:test-stale-ended", true, 2.0),
            ("video:test-stale-paused", false, 1.0),
        ] {
            let mut player =
                VodPlayer::new(tag, "https://example.invalid/stale.mp4", Some(mp4.clone()));
            let (engine, _reported) = voice_player::Engine::stalled(voice_player::Status {
                key: Some(tag.into()),
                playing: false,
                ended: stale_ended,
                position: stale_pos,
                play_seq: 1,
                ..Default::default()
            });
            player.test_engine = Some(Arc::new(engine));
            player.start_load();
            let _ = wait_ready(&mut player);

            // Simulate clicking Play while worker audio hasn't arrived yet, then audio arriving later.
            player.play(1.0, false);
            assert!(player.playing(), "{tag}: play starts before audio arrives");
            assert!(
                player.engine_asked.is_none(),
                "{tag}: engine play deferred until audio exists"
            );

            player.attach_audio_for_test(Arc::new(Clip::from_samples(vec![0.1; 48_000 * 3])));
            let tick = player.tick();
            assert!(
                tick.playing,
                "{tag}: stale engine clip must not stop fresh player"
            );
            assert!(!tick.ended, "{tag}: fresh player must not inherit ended");
            assert!(
                tick.position < 0.05,
                "{tag}: fresh player starts at 0, got {}",
                tick.position
            );
            assert!(player.audio_started, "{tag}: audio_started armed");
            assert!(
                player.engine_asked.is_some(),
                "{tag}: fresh player submitted audio clip to engine"
            );
            let _ = player.take_all_images();
        }
    }

    #[test]
    fn dropping_an_ended_vod_player_unloads_the_engine() {
        let palette = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40]];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).unwrap());
        let engine = Arc::new(voice_player::Engine::start(true));

        let mut player = VodPlayer::new(
            "video:test-drop-ended",
            "https://example.invalid/drop.mp4",
            Some(mp4),
        );
        player.test_engine = Some(engine.clone());
        player.start_load();
        let _ = wait_ready(&mut player);
        player.attach_audio_for_test(Arc::new(Clip::from_samples(vec![0.1; 48_000 * 3])));
        player.play(1.0, false);

        let mut loaded = false;
        for _ in 0..50 {
            let _ = player.tick();
            if player.audio_started
                && engine.status().key.as_deref() == Some("video:test-drop-ended")
            {
                loaded = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(loaded, "engine loaded active VOD clip before end");

        // Simulate completed playback before channel switch drops the VodPlayer.
        player.playing = false;
        player.ended = true;
        drop(player);

        let mut unloaded = false;
        for _ in 0..40 {
            if engine.status().key.is_none() {
                unloaded = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            unloaded,
            "dropping an ended VodPlayer must unload the engine clip (got {:?})",
            engine.status().key
        );
    }

    #[test]
    fn suspend_idle_stops_worker_preserves_frame_and_resumes_at_saved_position() {
        let palette = [
            [220, 40, 40],
            [220, 40, 40],
            [40, 220, 40],
            [40, 220, 40],
            [40, 80, 220],
            [40, 80, 220],
        ];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).expect("synthetic mp4"));
        let engine = Arc::new(voice_player::Engine::start(true));
        let mut player = VodPlayer::new(
            "video:test-suspend-idle",
            "https://example.invalid/suspend.mp4",
            Some(mp4),
        );
        player.test_engine = Some(engine.clone());
        player.start_load();
        let ready = wait_ready(&mut player);
        assert!(ready.frame.is_some());
        assert!(player.has_worker());
        let saved_duration = ready.duration;
        let saved_media = player.media_info().expect("media info loaded").file_size;

        player.attach_audio_for_test(Arc::new(Clip::from_samples(vec![0.1; 48_000 * 3])));
        player.play(1.0, false);
        for _ in 0..50 {
            let _ = player.tick();
            if player.audio_started
                && engine.status().key.as_deref() == Some("video:test-suspend-idle")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        // Playing player must not be suspended.
        let (suspended_while_playing, _, _) = player.suspend_idle();
        assert!(!suspended_while_playing);
        assert!(player.has_worker());

        player.pause();
        player.seek(1.0);
        let seek_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < seek_deadline {
            let tick = player.tick();
            if !player.frame_stale && tick.frame.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let (suspended, _retired, _retired_surfaces) = player.suspend_idle();
        assert!(suspended);
        assert!(!player.has_worker());
        assert!(!player.suspend_idle().0, "second suspend is a no-op");

        let paused_tick = player.tick();
        assert!(paused_tick.frame.is_some(), "paused frame stays visible");
        #[cfg(windows)]
        if let Some(VodFrame::Nv12(nv12)) = paused_tick.frame.as_ref() {
            assert!(
                matches!(nv12.source, gpui::Nv12Source::Cpu(_)),
                "paused frame after suspend_idle must not retain SharedD3d11 handle"
            );
        }
        assert!((paused_tick.position - 1.0).abs() < 1e-6);
        assert_eq!(paused_tick.duration, saved_duration);
        assert_eq!(
            player.media_info().map(|info| info.file_size),
            Some(saved_media)
        );
        assert!(!paused_tick.needs_redraw);

        // Shared audio engine clip is released when suspended.
        let mut unloaded = false;
        for _ in 0..40 {
            if engine.status().key.is_none() {
                unloaded = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(unloaded, "suspending must release engine audio clip");

        // Resuming transparently spawns a fresh worker at the preserved position without dropping the frame.
        player.play(1.0, false);
        assert!(player.has_worker());
        assert!(player.tick().frame.is_some());
        let resumed = wait_ready(&mut player);
        assert!(resumed.frame.is_some());
        assert!(resumed.position >= 1.0);
    }

    #[cfg(windows)]
    #[test]
    fn suspend_idle_demotes_shared_d3d11_nv12_and_releases_handle_and_surface() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct FakeSharedNv12 {
            bytes: Option<Arc<[u8]>>,
            dropped: Arc<AtomicBool>,
        }

        impl Drop for FakeSharedNv12 {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::SeqCst);
            }
        }

        impl gpui::SharedD3d11Nv12 for FakeSharedNv12 {
            fn device_id(&self) -> u64 { 1 }
            fn adapter_luid(&self) -> u64 { 0x1234 }
            fn pool_id(&self) -> u64 { 1 }
            fn slot_index(&self) -> u32 { 0 }
            fn texture_nt_handle(&self) -> usize { 0 }
            fn ready_fence_nt_handle(&self) -> usize { 0 }
            fn release_fence_nt_handle(&self) -> usize { 0 }
            fn ready_value(&self) -> u64 { 1 }
            fn next_release_value(&self) -> u64 { 1 }
            fn mark_released(&self, _release_value: u64) {}
            fn report_device_error(&self) {}
            fn to_cpu_nv12(&self) -> Option<Arc<[u8]>> {
                self.bytes.clone()
            }
        }

        let (w, h) = (4u32, 4u32);
        let expected: Arc<[u8]> = Arc::from(vec![0x5Au8; gpui::Nv12Frame::len(w, h)]);
        let dropped = Arc::new(AtomicBool::new(false));
        let old_surface = gpui::Nv12Frame::new_surface();

        let mut player = VodPlayer::new("video:test-nv12-demote", "https://example.invalid/x.mp4", None);
        player.started = true;
        player.worker = Some(std::thread::spawn(|| {}));
        {
            let mut shared = player.sync.shared.lock().unwrap();
            shared.status = LoadStatus::Ready;
            shared.nv12_surface = Some(old_surface);
            shared.nv12_generation = 7;
            shared.used_shared_nv12 = true;
        }
        player.current_frame = Some(DecodedFrame {
            pts_secs: 1.5,
            duration_secs: 0.033,
            frame: VodFrame::Nv12(Arc::new(gpui::Nv12Frame {
                surface: old_surface,
                generation: 7,
                width: w,
                height: h,
                source: gpui::Nv12Source::SharedD3d11(Arc::new(FakeSharedNv12 {
                    bytes: Some(Arc::clone(&expected)),
                    dropped: Arc::clone(&dropped),
                })),
                colour: gpui::Nv12Colour::default(),
            })),
        });

        let (did_suspend, retired_imgs, retired_surfaces) = player.suspend_idle();
        assert!(did_suspend);
        assert!(retired_imgs.is_empty());
        assert_eq!(retired_surfaces, vec![old_surface]);
        assert!(
            dropped.load(Ordering::SeqCst),
            "SharedD3d11 handle must drop immediately on suspend_idle"
        );

        let tick = player.tick();
        let Some(VodFrame::Nv12(paused)) = tick.frame else {
            panic!("expected preserved CPU-backed Nv12Frame after suspend_idle");
        };
        assert_ne!(paused.surface, old_surface, "surface id must rotate on demotion");
        assert_eq!(paused.generation, 8);
        assert_eq!((paused.width, paused.height), (w, h));
        match &paused.source {
            gpui::Nv12Source::Cpu(cpu) => assert_eq!(cpu.as_ref().as_ref(), expected.as_ref()),
            gpui::Nv12Source::SharedD3d11(_) => panic!("paused frame stayed SharedD3d11"),
        }
        let new_surface = paused.surface;
        drop(paused);

        let (teardown_imgs, teardown_surfaces) = player.take_all_images();
        assert!(teardown_imgs.is_empty());
        assert_eq!(teardown_surfaces, vec![new_surface]);
        let (again_imgs, again_surfaces) = player.take_all_images();
        assert!(again_imgs.is_empty() && again_surfaces.is_empty());

        // Device-lost readback (`to_cpu_nv12() == None`): drops frame cleanly and still retires the surface id.
        let lost_dropped = Arc::new(AtomicBool::new(false));
        let lost_surface = gpui::Nv12Frame::new_surface();
        let mut lost = VodPlayer::new("video:test-nv12-lost", "https://example.invalid/y.mp4", None);
        lost.started = true;
        lost.worker = Some(std::thread::spawn(|| {}));
        lost.sync.shared.lock().unwrap().nv12_surface = Some(lost_surface);
        lost.current_frame = Some(DecodedFrame {
            pts_secs: 0.0,
            duration_secs: 0.033,
            frame: VodFrame::Nv12(Arc::new(gpui::Nv12Frame {
                surface: lost_surface,
                generation: 1,
                width: w,
                height: h,
                source: gpui::Nv12Source::SharedD3d11(Arc::new(FakeSharedNv12 {
                    bytes: None,
                    dropped: Arc::clone(&lost_dropped),
                })),
                colour: gpui::Nv12Colour::default(),
            })),
        });
        let (did_suspend, _, lost_surfaces) = lost.suspend_idle();
        assert!(did_suspend);
        assert!(lost_dropped.load(Ordering::SeqCst));
        assert_eq!(lost_surfaces, vec![lost_surface]);
        assert!(lost.tick().frame.is_none());
    }
}

#[cfg(test)]
#[path = "video_vod_bench.rs"]
mod bench;
