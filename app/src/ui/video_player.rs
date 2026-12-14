//! Discord classic `MediaPlayer` (`153440.js`, `317714.js`, `122641.js`, `20504.js`, `423562.js`, `96782.js`)
//! backed by the progressive H.264 decoder and A/V clock in `crate::video_vod`.

use super::audio_attachment::{
    BUFFER_MIN_SECONDS, MediaBarLook, clock, clock_pair, control_icon, control_tint,
    media_bar_parts,
};
use super::audio_menu::{slider_to_volume, volume_to_slider};
use super::tooltip::{Side, Tip};
use super::voice_message::{
    fraction_of, position_of, store_volume, stored_volume, unmute_restore_volume,
};
use super::{MONO, Root, color, icon};
use crate::parity::Parity;
use crate::video_vod::{KEY_PREFIX, LoadStatus, TickResult, VodFrame, VodPlayer};
use dc_state::{Attachment, Message};
use gpui::{
    AnyElement, Bounds, Context, Corners, DispatchPhase, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, RenderImage, Window, canvas,
    deferred, div, fill, hsla, img, point, prelude::*, px, rgba, size, svg,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MIN_ATT_WIDTH: f32 = 150.0;
const MIN_ATT_HEIGHT: f32 = 110.0;
const CLOCK_MIN_WIDTH: f32 = 250.0;
const CONTROL_BAR_HEIGHT: f32 = 32.0;
/// `mediaBarInteractionVolume_s1cr3c` turned upright: 14 by 88, an 8 px padding round a 6 by 72 rail, 4 px above the
/// volume button and centered over it inside a full-button-width zero-gap hover bridge.
const VOLUME_POPOUT_WIDTH: f32 = 14.0;
const VOLUME_POPOUT_HEIGHT: f32 = 88.0;
const VOLUME_HIDE_GRACE_MS: u64 = 150;
const INLINE_HIDE_SECS: f64 = 3.0;
const FULLSCREEN_HIDE_SECS: f64 = 1.0;
const CENTER_POP_MS: f64 = 400.0;
const MAX_CACHED_PLAYERS: usize = 16;
/// How long a paused VOD player keeps its background `dc-video-vod` worker, decoder, decoded lookahead ring, and
/// audio clip alive before suspending them while keeping its currently displayed frame and playhead.
pub(super) const IDLE_PAUSED_RELEASE: Duration = Duration::from_secs(30);
/// While a video plays the page is drawn again when its next frame is due, read at each display refresh; at the
/// latest this long after the last draw, for the clock and the progress bar when no frame comes (the picture ended
/// before the sound, or the decoder is behind).
const PLAYING_REDRAW_MAX: Duration = Duration::from_millis(250);
/// Module 953584: the store forgets the oldest source past ten.
const STATS_LIMIT: usize = 10;
/// Module 410694: "Copied!" shows for two seconds.
pub(super) const STATS_COPIED: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(super) struct AttachmentActions {
    pub message: Message,
    pub attachment: Attachment,
    pub can_edit: bool,
    pub can_remove: bool,
}

pub(super) struct PlayerSpec {
    pub key: String,
    pub src: String,
    pub width: f32,
    pub height: f32,
    pub aspect_size: (u32, u32),
    pub radius: f32,
    pub poster_key: Option<String>,
    pub auto_play: bool,
    pub allow_fullscreen: bool,
    pub is_fullscreen_view: bool,
    pub actions: Option<AttachmentActions>,
}

#[derive(Clone)]
pub(super) struct FullscreenVideo {
    pub key: String,
    pub src: String,
    pub aspect_size: (u32, u32),
    pub poster_key: Option<String>,
}

struct ScrubDrag {
    key: String,
    fraction: f32,
    resume_after: bool,
}

struct Entry {
    src: String,
    aspect_size: (u32, u32),
    player: VodPlayer,
    tick: TickResult,
    has_clicked_play: bool,
    mouse_inside: bool,
    last_interaction: Instant,
    /// When a running worker last became paused/stopped, cleared while playing or suspended.
    paused_since: Option<Instant>,
    center_flash: Option<(&'static str, Instant)>,
    scrub_bounds: Bounds<Pixels>,
    scrub_hover: Option<f32>,
    volume_hover_btn: bool,
    volume_hover_pop: bool,
    volume_hide_at: Option<Instant>,
    volume_track_bounds: Bounds<Pixels>,
    epoch: u64,
    /// The view whose render built the player last, and the frame that render began in (`motion::building_view`).
    /// The player is on screen while that view has not rendered again: a view gpui reuses from its cache shows it
    /// still, one that rendered again without building it scrolled it away. `None`: built in the main view's own tree
    /// (a region that is not a cached view, the lightbox), which is built again on every frame.
    drawn_in: Option<(gpui::EntityId, u64)>,
}

impl Entry {
    #[allow(clippy::too_many_arguments)]
    fn new(
        engine_key: String,
        key: &str,
        src: &str,
        aspect_size: (u32, u32),
        preloaded: Option<Arc<Vec<u8>>>,
        gpu_adapter_luid: Option<u64>,
        auto_play: bool,
        volume: f32,
        muted: bool,
    ) -> Self {
        let mut player = VodPlayer::new(engine_key, src, preloaded);
        player.set_gpu_adapter_luid(gpu_adapter_luid);
        if let Some(cfg) = super::plugin_hooks::media_playback_speed::settings() {
            player.set_playback_rate(super::plugin_hooks::media_playback_speed::speed_for(
                key, cfg.video,
            ));
        }
        if auto_play {
            player.play(volume, muted);
        }
        let tick = player.tick();
        Self {
            src: src.to_owned(),
            aspect_size,
            player,
            tick,
            has_clicked_play: auto_play,
            mouse_inside: false,
            last_interaction: Instant::now(),
            paused_since: None,
            center_flash: None,
            scrub_bounds: Bounds::default(),
            scrub_hover: None,
            volume_hover_btn: false,
            volume_hover_pop: false,
            volume_hide_at: None,
            volume_track_bounds: Bounds::default(),
            epoch: 0,
            drawn_in: None,
        }
    }

    fn effective_duration(&self) -> Option<f64> {
        self.tick.duration.filter(|d| *d > 0.0)
    }

    fn is_buffered(&self) -> bool {
        self.tick.buffered
            && self
                .effective_duration()
                .is_some_and(|d| d >= BUFFER_MIN_SECONDS)
    }

    fn display_dimensions(&self) -> (u32, u32) {
        self.tick
            .dimensions
            .filter(|(w, h)| *w > 0 && *h > 0)
            .unwrap_or((self.aspect_size.0.max(1), self.aspect_size.1.max(1)))
    }
}

pub(super) struct VideoHub {
    entries: HashMap<String, Entry>,
    preloaded: HashMap<String, Arc<Vec<u8>>>,
    pending_retired: Vec<Arc<RenderImage>>,
    pending_retired_surfaces: Vec<u64>,
    gpu_adapter_luid: Option<u64>,
    window_handle: Option<gpui::AnyWindowHandle>,
    pub(super) volume: f32,
    pub(super) muted: bool,
    scrub_drag: Option<ScrubDrag>,
    volume_drag: Option<String>,
    pub(super) fullscreen: Option<FullscreenVideo>,
    epoch: u64,
    next_instance: u64,
    /// The view being built and its render's frame, and the frame a view last rendered in: `motion`'s, replaced in
    /// tests.
    building_view: fn() -> Option<(gpui::EntityId, u64)>,
    view_frame: fn(gpui::EntityId) -> Option<u64>,
    timer_generation: u64,
    timer_deadline: Option<Instant>,
    /// A display-refresh poll for the next frame of a playing video is registered.
    frame_poll: bool,
    /// When the page was last drawn with the videos ticked.
    prepared_at: Instant,
    /// `VideoStatsStore` (module 953584): the sources whose "Stats for Nerds" is on, oldest first, at most ten.
    stats: Vec<String>,
    /// The source whose stats were just copied, and when: "Copied!" for two seconds.
    stats_copied: Option<(String, Instant)>,
    #[cfg(any(test, feature = "capture"))]
    forced_volume_open: Option<String>,
}

impl VideoHub {
    pub(super) fn new() -> Self {
        let (volume, muted) = stored_volume();
        Self {
            entries: HashMap::new(),
            preloaded: HashMap::new(),
            pending_retired: Vec::new(),
            pending_retired_surfaces: Vec::new(),
            gpu_adapter_luid: None,
            window_handle: None,
            volume,
            muted,
            scrub_drag: None,
            volume_drag: None,
            fullscreen: None,
            epoch: 0,
            next_instance: 0,
            building_view: super::motion::building_view,
            view_frame: super::motion::view_frame,
            timer_generation: 0,
            timer_deadline: None,
            frame_poll: false,
            prepared_at: Instant::now(),
            stats: Vec::new(),
            stats_copied: None,
            #[cfg(any(test, feature = "capture"))]
            forced_volume_open: None,
        }
    }

    /// `isVideoStatsEnabled`.
    pub(super) fn stats_on(&self, src: &str) -> bool {
        self.stats.iter().any(|known| known == src)
    }

    pub(super) fn set_stats_copied(&mut self, src: &str) {
        self.stats_copied = Some((src.to_owned(), Instant::now()));
    }

    fn stats_copied(&self, src: &str, now: Instant) -> bool {
        self.stats_copied
            .as_ref()
            .is_some_and(|(known, at)| known == src && now.duration_since(*at) < STATS_COPIED)
    }

    /// Module 338659 `getStats` of the player under `key`, when its stats are on.
    fn stats_of(
        &self,
        key: &str,
        src: &str,
        viewport: (f32, f32),
        file_size: Option<u64>,
    ) -> Option<super::video_stats::VideoStats> {
        if !self.stats_on(src) {
            return None;
        }
        let entry = self.entries.get(key)?;
        let media = entry.player.media_info();
        let codec = media.as_ref().map(|media| media.codec.clone());
        let (video_width, video_height, resolution) = match codec
            .as_ref()
            .and_then(|codec| Some((codec.video_width?, codec.video_height?)))
        {
            Some((width, height)) => (width, height, format!("{width}x{height}")),
            None => match entry.tick.dimensions {
                Some((width, height)) if width > 0 && height > 0 => {
                    (width, height, format!("{width}x{height}"))
                }
                _ => (0, 0, "Unknown".to_owned()),
            },
        };
        let duration = entry.effective_duration();
        // The whole file is fetched before it plays, so everything after the playhead is buffered once it is read.
        let buffered_seconds = match (&entry.tick.status, duration) {
            (LoadStatus::Ready, Some(duration)) => (duration - entry.tick.position).max(0.0),
            _ => 0.0,
        };
        // `MediaError` codes: 2 network, 3 decode, 4 source not supported.
        let error = match &entry.tick.status {
            LoadStatus::Failed(reason) => {
                let code = if reason.starts_with("decoder") {
                    3
                } else if reason.starts_with("unsupported")
                    || reason.starts_with("container")
                    || reason.starts_with("MP4")
                    || reason.starts_with("WebM")
                    || reason.starts_with("MKV")
                    || reason.starts_with("timing")
                {
                    4
                } else {
                    2
                };
                Some((code, reason.clone()))
            }
            _ => None,
        };
        Some(super::video_stats::VideoStats {
            resolution,
            video_width,
            video_height,
            viewport: (viewport.0.round() as u32, viewport.1.round() as u32),
            current_time: entry.tick.position,
            duration,
            buffered_seconds,
            dropped_frames: entry.player.dropped_frames(),
            total_frames: entry.player.decoded_frames(),
            frame_rate: codec.as_ref().and_then(|codec| codec.frame_rate),
            file_size: file_size.or(media.map(|media| media.file_size as u64)),
            codec,
            error,
        })
    }

    /// `toggleVideoStats`: on moves the source to the newest place and keeps the ten newest.
    pub(super) fn toggle_stats(&mut self, src: &str) {
        let was = self.stats_on(src);
        self.stats.retain(|known| known != src);
        if !was {
            self.stats.push(src.to_owned());
            let extra = self.stats.len().saturating_sub(STATS_LIMIT);
            self.stats.drain(..extra);
        }
    }

    /// Registers offline encoded MP4 bytes under `src` (used by capture demos and tests).
    #[cfg(any(test, feature = "capture"))]
    pub(super) fn seed_bytes(&mut self, src: impl Into<String>, bytes: Arc<Vec<u8>>) {
        let src = src.into();
        for entry in self.entries.values_mut() {
            if entry.src == src {
                entry.player.preload_bytes(bytes.clone());
            }
        }
        self.preloaded.insert(src, bytes);
    }

    fn sync_stored_volume(&mut self) {
        if self.volume_drag.is_some() {
            return;
        }
        let (volume, muted) = stored_volume();
        if (self.volume - volume).abs() > 1e-6 || self.muted != muted {
            self.volume = volume;
            self.muted = muted;
            for entry in self.entries.values_mut() {
                entry.player.set_audio_output(volume, muted);
            }
        }
    }

    fn next_engine_key(&mut self, key: &str) -> String {
        self.next_instance = self.next_instance.wrapping_add(1);
        format!("{KEY_PREFIX}{key}#{}", self.next_instance)
    }

    fn ensure_entry(
        &mut self,
        key: &str,
        src: &str,
        aspect_size: (u32, u32),
        auto_play: bool,
    ) -> &mut Entry {
        self.sync_stored_volume();
        let epoch = self.epoch;
        let canonical_src = super::shop::art_cache::canonical_url(src);
        let preloaded = self.preloaded.get(src).cloned().or_else(|| {
            self.entries
                .values()
                .find(|entry| super::shop::art_cache::canonical_url(&entry.src) == canonical_src)
                .and_then(|entry| entry.player.live_bytes())
        });
        let (volume, muted, gpu_adapter_luid) = (self.volume, self.muted, self.gpu_adapter_luid);
        if !self.entries.contains_key(key) {
            if auto_play {
                self.pause_others(key);
            }
            let engine_key = self.next_engine_key(key);
            let entry = Entry::new(
                engine_key,
                key,
                src,
                aspect_size,
                preloaded.clone(),
                gpu_adapter_luid,
                auto_play,
                volume,
                muted,
            );
            self.entries.insert(key.to_owned(), entry);
        }
        let need_swap = self
            .entries
            .get(key)
            .is_some_and(|entry| super::shop::art_cache::canonical_url(&entry.src) != canonical_src);
        if need_swap {
            if auto_play {
                self.pause_others(key);
            }
            let engine_key = self.next_engine_key(key);
            let mut old_images = Vec::new();
            let mut old_surfaces = Vec::new();
            if let Some(entry) = self.entries.get_mut(key) {
                (old_images, old_surfaces) = entry.player.take_all_images();
                entry.src = src.to_owned();
                entry.aspect_size = aspect_size;
                entry.has_clicked_play = auto_play;
                entry.paused_since = None;
                entry.player = VodPlayer::new(engine_key, src, preloaded);
                entry.player.set_gpu_adapter_luid(gpu_adapter_luid);
                if let Some(cfg) = super::plugin_hooks::media_playback_speed::settings() {
                    entry.player.set_playback_rate(
                        super::plugin_hooks::media_playback_speed::speed_for(key, cfg.video),
                    );
                }
                if auto_play {
                    entry.player.play(volume, muted);
                }
                entry.tick = entry.player.tick();
            }
            self.pending_retired.extend(old_images);
            self.pending_retired_surfaces.extend(old_surfaces);
        } else if let Some(entry) = self.entries.get_mut(key) {
            entry.src = src.to_owned();
            entry.player.set_gpu_adapter_luid(gpu_adapter_luid);
        }
        let entry = self
            .entries
            .get_mut(key)
            .expect("inserted video entry is present");
        entry.epoch = epoch;
        entry.drawn_in = (self.building_view)();
        entry
    }

    fn pause_others(&mut self, active_key: &str) {
        let now = Instant::now();
        for (key, entry) in &mut self.entries {
            if key != active_key && entry.player.playing() {
                entry.player.pause();
                entry.paused_since = entry.player.has_worker().then_some(now);
            }
        }
    }

    fn play_or_toggle(&mut self, key: &str, now: Instant) {
        self.sync_stored_volume();
        let was_playing = self
            .entries
            .get(key)
            .is_some_and(|entry| entry.player.playing());
        if !was_playing {
            self.pause_others(key);
        }
        let (volume, muted, gpu_adapter_luid) = (self.volume, self.muted, self.gpu_adapter_luid);
        if let Some(entry) = self.entries.get_mut(key) {
            let ended = entry.player.ended();
            entry.has_clicked_play = true;
            entry.last_interaction = now;
            if was_playing {
                entry.player.pause();
                entry.paused_since = entry.player.has_worker().then_some(now);
                entry.center_flash = Some(("clips_pause", now));
            } else {
                entry.player.set_gpu_adapter_luid(gpu_adapter_luid);
                if let Some(cfg) = super::plugin_hooks::media_playback_speed::settings() {
                    entry.player.set_playback_rate(
                        super::plugin_hooks::media_playback_speed::speed_for(key, cfg.video),
                    );
                }
                entry.player.play(volume, muted);
                entry.paused_since = None;
                entry.center_flash = Some((if ended { "media_replay" } else { "clips_play" }, now));
            }
            let tick = entry.player.tick();
            self.pending_retired.extend(tick.retired.iter().cloned());
            self.pending_retired_surfaces
                .extend(tick.retired_surfaces.iter().copied());
            entry.tick = tick;
        }
    }

    fn toggle_mute(&mut self) {
        self.sync_stored_volume();
        self.muted = !self.muted;
        if !self.muted && self.volume <= 0.0 {
            self.volume = unmute_restore_volume();
        }
        store_volume(self.volume, self.muted);
        for entry in self.entries.values_mut() {
            entry.player.set_audio_output(self.volume, self.muted);
        }
    }

    pub(super) fn entries_pos_and_pause(&mut self, key: &str) -> Option<f64> {
        let entry = self.entries.get_mut(key)?;
        let pos = entry.tick.position;
        if entry.player.playing() {
            entry.player.pause();
            entry.paused_since = entry.player.has_worker().then(Instant::now);
        }
        let tick = entry.player.tick();
        let retired = tick.retired.clone();
        let retired_surfaces = tick.retired_surfaces.clone();
        entry.tick = tick;
        self.pending_retired.extend(retired);
        self.pending_retired_surfaces.extend(retired_surfaces);
        Some(pos)
    }

    pub(super) fn audio_settings(&self) -> (f32, bool) {
        (self.volume, self.muted)
    }

    pub(super) fn preloaded_bytes(&self, src: &str) -> Option<Arc<Vec<u8>>> {
        self.preloaded.get(src).cloned()
    }

    fn set_slider_volume(&mut self, slider: f32) {
        self.volume = (slider_to_volume(slider.clamp(0.0, 100.0)) / 100.0).clamp(0.0, 1.0);
        self.muted = self.volume <= 0.0;
        store_volume(self.volume, self.muted);
        for entry in self.entries.values_mut() {
            entry.player.set_audio_output(self.volume, self.muted);
        }
    }

    /// `handleDragStart` of the DURATION bar (module 122641) and `handleDragStart`/`handleDrag` of module 153440: the
    /// element pauses while dragged and seeks to the pointer.
    fn start_scrub(&mut self, key: &str, x: Pixels) {
        if let Some(entry) = self.entries.get_mut(key) {
            let frac = fraction_of(x, entry.scrub_bounds) as f32;
            let resume_after = entry.player.playing();
            if resume_after {
                entry.player.pause();
            }
            if let Some(dur) = entry.effective_duration() {
                entry.player.seek(f64::from(frac) * dur);
            }
            entry.last_interaction = Instant::now();
            self.scrub_drag = Some(ScrubDrag {
                key: key.to_owned(),
                fraction: frac,
                resume_after,
            });
        }
    }

    /// `handleDragMove`: the pointer anywhere in the window sets the time (`setTime(duration * fraction)`). Whether it
    /// moved the bar.
    fn drag_scrub_to(&mut self, x: Pixels) -> bool {
        let Some(mut drag) = self.scrub_drag.take() else {
            return false;
        };
        let mut moved = false;
        if let Some(entry) = self.entries.get_mut(&drag.key) {
            let frac = fraction_of(x, entry.scrub_bounds) as f32;
            if (frac - drag.fraction).abs() > 0.0005 {
                drag.fraction = frac;
                if let Some(dur) = entry.effective_duration() {
                    entry.player.seek(f64::from(frac) * dur);
                }
                moved = true;
            }
            entry.last_interaction = Instant::now();
        }
        self.scrub_drag = Some(drag);
        moved
    }

    /// `handleDragEnd`: the element plays again if it played before the drag.
    fn end_scrub(&mut self) {
        let Some(drag) = self.scrub_drag.take() else {
            return;
        };
        let (volume, muted) = (self.volume, self.muted);
        if let Some(entry) = self.entries.get_mut(&drag.key) {
            let now = Instant::now();
            if drag.resume_after {
                entry.player.play(volume, muted);
                entry.paused_since = None;
            } else {
                entry.paused_since = entry.player.has_worker().then_some(now);
            }
            entry.last_interaction = now;
            let tick = entry.player.tick();
            self.pending_retired.extend(tick.retired.iter().cloned());
            self.pending_retired_surfaces
                .extend(tick.retired_surfaces.iter().copied());
            entry.tick = tick;
        }
    }

    /// The VOLUME bar's press: the volume follows the pointer from there.
    fn start_volume_drag(&mut self, key: &str, y: Pixels) {
        if let Some(bounds) = self.entries.get(key).map(|entry| entry.volume_track_bounds)
            && f32::from(bounds.size.height) > 0.0
        {
            self.set_slider_volume(position_of(y, bounds) * 100.0);
            self.volume_drag = Some(key.to_owned());
        }
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_interaction = Instant::now();
        }
    }

    fn drag_volume_to(&mut self, y: Pixels) -> bool {
        let Some(key) = self.volume_drag.clone() else {
            return false;
        };
        let Some(bounds) = self
            .entries
            .get(&key)
            .map(|entry| entry.volume_track_bounds)
            .filter(|bounds| f32::from(bounds.size.height) > 0.0)
        else {
            return false;
        };
        self.set_slider_volume(position_of(y, bounds) * 100.0);
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_interaction = Instant::now();
        }
        true
    }

    /// The release ends the volume drag; the slider hides 150 ms later unless the pointer is over it.
    fn end_volume_drag(&mut self) {
        if let Some(key) = self.volume_drag.take()
            && let Some(entry) = self.entries.get_mut(&key)
        {
            Self::schedule_volume_hide(entry, Instant::now());
        }
    }

    fn is_volume_open(&self, key: &str, entry: &Entry, now: Instant) -> bool {
        if self.volume_drag.as_deref() == Some(key)
            || entry.volume_hover_btn
            || entry.volume_hover_pop
        {
            return true;
        }
        #[cfg(any(test, feature = "capture"))]
        if self.forced_volume_open.as_deref() == Some(key) {
            return true;
        }
        entry.volume_hide_at.is_some_and(|until| now < until)
    }

    fn controls_visible(
        &self,
        key: &str,
        entry: &Entry,
        is_fullscreen: bool,
        now: Instant,
    ) -> bool {
        if !entry.has_clicked_play || matches!(entry.tick.status, LoadStatus::Failed(_)) {
            return false;
        }
        let volume_open = self.is_volume_open(key, entry, now);
        let scrubbing = self.scrub_drag.as_ref().is_some_and(|d| d.key == key);
        if !entry.tick.playing || volume_open || scrubbing {
            return true;
        }
        if !entry.mouse_inside {
            return false;
        }
        let timeout = if is_fullscreen {
            FULLSCREEN_HIDE_SECS
        } else {
            INLINE_HIDE_SECS
        };
        now.saturating_duration_since(entry.last_interaction)
            .as_secs_f64()
            < timeout
    }

    fn schedule_volume_hide(entry: &mut Entry, now: Instant) {
        if !entry.volume_hover_btn && !entry.volume_hover_pop {
            entry.volume_hide_at = Some(now + Duration::from_millis(VOLUME_HIDE_GRACE_MS));
        } else {
            entry.volume_hide_at = None;
        }
    }

    /// Whether the page must be drawn again for a playing video that the latest frame drew: its next frame is due,
    /// or its clock has not been drawn for [`PLAYING_REDRAW_MAX`]. A video scrolled out of the list keeps playing (its
    /// sound and clock go on), but nothing of it is on screen, so it asks for no frame, as a browser composites no
    /// frame of an offscreen `<video>`; it is followed again from the frame that draws it.
    fn playing_redraw_due(&self, now: Instant) -> bool {
        let mut shown = self.shown_entries().filter(|entry| entry.player.playing());
        let Some(first) = shown.next() else {
            return false;
        };
        now.saturating_duration_since(self.prepared_at) >= PLAYING_REDRAW_MAX
            || first.player.frame_due()
            || shown.any(|entry| entry.player.frame_due())
    }

    /// The players on screen. One built in a cached region view is shown while that view has not rendered again:
    /// the main view renders on every frame, also those where only another region redraws (a typing indicator, a
    /// sticker) and the message list is reused from gpui's cache with its playing video on it, so a main view render
    /// alone never takes it off screen. One built in the main view's own tree, which is built again on every frame, is
    /// shown when the latest frame built it.
    fn shown_entries(&self) -> impl Iterator<Item = &Entry> {
        let view_frame = self.view_frame;
        let epoch = self.epoch;
        self.entries
            .values()
            .filter(move |entry| match entry.drawn_in {
                Some((view, frame)) => view_frame(view) == Some(frame),
                None => entry.epoch == epoch,
            })
    }

    /// Whether a video the latest frame drew plays: the display's refreshes are followed only for those.
    fn any_shown_playing(&self) -> bool {
        self.shown_entries().any(|entry| entry.player.playing())
    }

    /// Ticks every player for the frame being drawn. Returns the pictures and NV12 surface ids to free, the next time
    /// the page must be drawn for a timed change, and whether a video plays (its frames are followed at the display's
    /// refresh).
    fn prepare(&mut self, now: Instant) -> (Vec<Arc<RenderImage>>, Vec<u64>, Option<Instant>, bool) {
        self.epoch = self.epoch.wrapping_add(1);
        self.prepared_at = now;
        let mut retired = std::mem::take(&mut self.pending_retired);
        let mut retired_surfaces = std::mem::take(&mut self.pending_retired_surfaces);
        let mut next_deadline: Option<Instant> = None;
        let mut playing = false;

        for (key, entry) in &mut self.entries {
            if let Some(until) = entry.volume_hide_at
                && now >= until
                && !entry.volume_hover_btn
                && !entry.volume_hover_pop
            {
                entry.volume_hide_at = None;
            }
            if let Some((_, at)) = entry.center_flash
                && now.saturating_duration_since(at).as_secs_f64() * 1000.0 >= CENTER_POP_MS
            {
                entry.center_flash = None;
            }
            let tick = entry.player.tick();
            retired.extend(tick.retired.iter().cloned());
            retired_surfaces.extend(tick.retired_surfaces.iter().copied());
            entry.tick = tick;
            if entry.tick.playing || !entry.player.has_worker() {
                entry.paused_since = None;
            } else if entry.paused_since.is_none() {
                entry.paused_since = Some(now);
            }

            // A playing video is followed at the display's refresh rather than by a timer, whose period on Windows
            // is the system tick (15.6 ms): a 16 ms timer fired every other tick, about 32 times a second and
            // unevenly, so a 30 fps video showed frames for one, two or three ticks and a 60 fps one lost half.
            if entry.tick.playing {
                playing = true;
            }
            if (entry.tick.needs_redraw && !entry.tick.playing) || entry.center_flash.is_some() {
                let candidate = now + Duration::from_millis(16);
                next_deadline = Some(match next_deadline {
                    Some(prev) => prev.min(candidate),
                    None => candidate,
                });
            }
            if let Some(until) = entry.volume_hide_at
                && until > now
            {
                next_deadline = Some(match next_deadline {
                    Some(prev) => prev.min(until),
                    None => until,
                });
            }
            if entry.tick.playing && entry.mouse_inside {
                let timeout = if self.fullscreen.as_ref().is_some_and(|fs| fs.key == *key) {
                    FULLSCREEN_HIDE_SECS
                } else {
                    INLINE_HIDE_SECS
                };
                let hide_at = entry.last_interaction + Duration::from_secs_f64(timeout);
                if hide_at > now {
                    next_deadline = Some(match next_deadline {
                        Some(prev) => prev.min(hide_at),
                        None => hide_at,
                    });
                }
            }
        }

        // Evict stale inactive players once cache exceeds MAX_CACHED_PLAYERS.
        if self.entries.len() > MAX_CACHED_PLAYERS {
            let mut candidates: Vec<(String, u64)> = self
                .entries
                .iter()
                .filter(|(key, entry)| {
                    !entry.player.playing()
                        && self.fullscreen.as_ref().is_none_or(|fs| fs.key != **key)
                })
                .map(|(key, entry)| (key.clone(), entry.epoch))
                .collect();
            candidates.sort_by_key(|(_, epoch)| *epoch);
            let excess = self.entries.len().saturating_sub(MAX_CACHED_PLAYERS);
            for (key, _) in candidates.into_iter().take(excess) {
                if let Some(mut old) = self.entries.remove(&key) {
                    let (images, surfaces) = old.player.take_all_images();
                    retired.extend(images);
                    retired_surfaces.extend(surfaces);
                }
            }
        }

        (retired, retired_surfaces, next_deadline, playing)
    }

    /// Drops the players of messages in the chat, as the official list unmounting its `<video>` elements does: a
    /// video started in a channel that was left starts over from the poster when the channel opens again. The
    /// lightbox's and the full-screen one stay. Their pictures are freed on the next frame.
    pub(super) fn release_inline(&mut self) {
        let fullscreen = self.fullscreen.as_ref().map(|fs| fs.key.clone());
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|key| !key.starts_with("lb:") && fullscreen.as_ref() != Some(*key))
            .cloned()
            .collect();
        for key in keys {
            if self
                .scrub_drag
                .as_ref()
                .is_some_and(|drag| drag.key == key)
            {
                self.scrub_drag = None;
            }
            if self.volume_drag.as_deref() == Some(key.as_str()) {
                self.volume_drag = None;
            }
            if let Some(mut entry) = self.entries.remove(&key) {
                if entry.player.playing() {
                    entry.player.pause();
                }
                let (images, surfaces) = entry.player.take_all_images();
                self.pending_retired.extend(images);
                self.pending_retired_surfaces.extend(surfaces);
            }
        }
        self.prune_unused_preloaded();
    }

    /// Whether a lightbox or full-screen video plays (its sound is the shared engine's).
    pub(super) fn fullscreen_or_lightbox_playing(&self) -> bool {
        let fullscreen = self.fullscreen.as_ref().map(|fs| fs.key.as_str());
        self.entries.iter().any(|(key, entry)| {
            (key.starts_with("lb:") || fullscreen == Some(key.as_str())) && entry.player.playing()
        })
    }

    /// Whether a video plays that can be seen or heard: a lightbox or full-screen one, a message's video the latest
    /// frame drew while `window_shown`, or any playing one while the sound is on (a video scrolled away or in a hidden
    /// window keeps playing aloud). GIFVs and every other animation stop while the client is unfocused.
    pub(super) fn media_playing(&self, window_shown: bool) -> bool {
        let audible = !self.muted && self.volume > 0.0;
        self.fullscreen_or_lightbox_playing()
            || (window_shown && self.any_shown_playing())
            || (audible && self.entries.values().any(|entry| entry.player.playing()))
    }

    pub(super) fn pause_all(&mut self) {
        let now = Instant::now();
        for entry in self.entries.values_mut() {
            if entry.player.playing() {
                entry.player.pause();
                entry.paused_since = entry.player.has_worker().then_some(now);
            }
        }
    }

    fn prune_unused_preloaded(&mut self) {
        if self.preloaded.is_empty() {
            return;
        }
        let entries = &self.entries;
        self.preloaded
            .retain(|src, _| entries.values().any(|entry| entry.src == *src));
        self.preloaded.shrink_to_fit();
    }

    /// Suspends idle paused `dc-video-vod` workers that have remained paused for at least `min_idle`, returning the
    /// number of suspended workers and any retired lookahead textures to drop from GPUI. Currently displayed paused
    /// frames, playheads, durations, and `media_info` stay intact so resuming is seamless with zero blank flash.
    pub(super) fn release_idle_paused(
        &mut self,
        now: Instant,
        min_idle: Duration,
        lightbox_open: bool,
        pip_source_key: Option<&str>,
    ) -> (usize, Vec<Arc<RenderImage>>, Vec<u64>) {
        let fullscreen = self.fullscreen.as_ref().map(|fs| fs.key.clone());
        let scrubbing = self.scrub_drag.as_ref().map(|drag| drag.key.clone());
        let mut suspended = 0usize;
        let mut retired = std::mem::take(&mut self.pending_retired);
        let mut retired_surfaces = std::mem::take(&mut self.pending_retired_surfaces);
        for (key, entry) in &mut self.entries {
            if entry.player.playing() || !entry.player.has_worker() {
                entry.paused_since = None;
                continue;
            }
            if fullscreen.as_deref() == Some(key.as_str())
                || (lightbox_open && key.starts_with("lb:"))
                || pip_source_key == Some(key.as_str())
                || scrubbing.as_deref() == Some(key.as_str())
            {
                continue;
            }
            if !min_idle.is_zero() {
                let since = *entry.paused_since.get_or_insert(now);
                if now.saturating_duration_since(since) < min_idle {
                    continue;
                }
            }
            let (did_suspend, images, surfaces) = entry.player.suspend_idle();
            retired.extend(images);
            retired_surfaces.extend(surfaces);
            if did_suspend {
                suspended += 1;
                entry.paused_since = None;
                let tick = entry.player.tick();
                retired.extend(tick.retired.iter().cloned());
                retired_surfaces.extend(tick.retired_surfaces.iter().copied());
                entry.tick = tick;
            }
        }
        self.prune_unused_preloaded();
        (suspended, retired, retired_surfaces)
    }

    pub(super) fn release_prefix(&mut self, prefix: &str) -> (Vec<Arc<RenderImage>>, Vec<u64>) {
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        let mut out = std::mem::take(&mut self.pending_retired);
        let mut surfaces = std::mem::take(&mut self.pending_retired_surfaces);
        for key in keys {
            if let Some(mut entry) = self.entries.remove(&key) {
                let (imgs, srfs) = entry.player.take_all_images();
                out.extend(imgs);
                surfaces.extend(srfs);
            }
        }
        self.prune_unused_preloaded();
        (out, surfaces)
    }
}

/// At each display refresh: draws the page again once a playing video's next frame is due, as a browser presents a
/// `<video>` frame at the refresh after its time. The check reads the players only, so the refreshes between two
/// frames cost nothing.
fn poll_video_frames(
    hub: std::rc::Rc<std::cell::RefCell<VideoHub>>,
    root: gpui::EntityId,
    window: &Window,
) {
    window.on_next_frame(move |window, cx| {
        let (due, playing) = {
            let hub = hub.borrow();
            (
                hub.playing_redraw_due(Instant::now()),
                hub.any_shown_playing(),
            )
        };
        if due || !playing {
            hub.borrow_mut().frame_poll = false;
            if due {
                cx.notify(root);
            }
        } else {
            poll_video_frames(hub, root, window);
        }
    });
}

fn fit_contain(bounds: Bounds<Pixels>, aspect: (u32, u32)) -> Bounds<Pixels> {
    let bw = f32::from(bounds.size.width).max(1.0);
    let bh = f32::from(bounds.size.height).max(1.0);
    let vw = (aspect.0.max(1)) as f32;
    let vh = (aspect.1.max(1)) as f32;
    let scale = (bw / vw).min(bh / vh);
    let dw = (vw * scale).min(bw);
    let dh = (vh * scale).min(bh);
    let ox = f32::from(bounds.origin.x) + (bw - dw) * 0.5;
    let oy = f32::from(bounds.origin.y) + (bh - dh) * 0.5;
    Bounds::new(point(px(ox), px(oy)), size(px(dw), px(dh)))
}

fn control_bar_bg() -> gpui::Hsla {
    hsla(0.0, 0.0, 0.0, 0.6)
}

fn play_circle_bg(hover: bool) -> gpui::Hsla {
    hsla(0.0, 0.0, 0.0, if hover { 0.8 } else { 0.6 })
}

/// Concise user-facing subtitle for the video error overlay derived from `LoadStatus::Failed(reason)`.
fn error_overlay_detail(reason: &str) -> String {
    if let Some(rest) = reason.strip_prefix("unsupported codec (")
        && let Some(codec) = rest.split(')').next()
        && !codec.is_empty()
    {
        return format!("Unsupported video codec ({codec}).");
    }
    if reason.starts_with("unsupported")
        || reason.starts_with("container")
        || reason.starts_with("MP4")
        || reason.starts_with("WebM")
        || reason.starts_with("MKV")
        || reason.starts_with("timing")
    {
        "This video format is not supported or the file is corrupt.".to_owned()
    } else if reason.starts_with("decoder") {
        "Unable to decode this video stream.".to_owned()
    } else {
        "Could not load the video file.".to_owned()
    }
}

impl Root {
    fn drop_vod_nv12_surfaces_deferred(
        window_handle: Option<gpui::AnyWindowHandle>,
        surfaces: Vec<u64>,
        cx: &mut gpui::App,
    ) {
        #[cfg(windows)]
        {
            if surfaces.is_empty() {
                return;
            }
            let Some(handle) = window_handle else {
                return;
            };
            cx.defer(move |cx| {
                let _ = gpui::AppContext::update_window(cx, handle, |_, window, _| {
                    for &surface in &surfaces {
                        window.drop_nv12_surface(surface);
                    }
                });
            });
        }
        #[cfg(not(windows))]
        let _ = (window_handle, surfaces, cx);
    }

    pub(super) fn prepare_videos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A video started, paused, ended or scrolled away: EcoQoS follows (`crate::power`). Read before the players
        // are ticked, while what is shown is still the latest frame's.
        self.update_power_mode(cx);
        let now = Instant::now();
        let luid = window.gpu_adapter_luid();
        let handle = window.window_handle();
        let (retired, retired_surfaces, deadline, playing) = {
            let mut hub = self.video_hub.borrow_mut();
            hub.gpu_adapter_luid = luid;
            hub.window_handle = Some(handle);
            hub.prepare(now)
        };
        for image in retired {
            cx.drop_image(image, Some(window));
        }
        #[cfg(windows)]
        for surface in retired_surfaces {
            window.drop_nv12_surface(surface);
        }
        #[cfg(not(windows))]
        let _ = retired_surfaces;
        if playing && !self.video_hub.borrow().frame_poll {
            self.video_hub.borrow_mut().frame_poll = true;
            poll_video_frames(self.video_hub.clone(), cx.entity().entity_id(), window);
        }

        let schedule = deadline.and_then(|at| {
            let mut hub = self.video_hub.borrow_mut();
            let reschedule = match hub.timer_deadline {
                Some(prev) => at + Duration::from_millis(2) < prev,
                None => true,
            };
            if reschedule {
                hub.timer_generation = hub.timer_generation.wrapping_add(1);
                hub.timer_deadline = Some(at);
                Some((hub.timer_generation, at))
            } else {
                None
            }
        });
        if deadline.is_none() {
            self.video_hub.borrow_mut().timer_deadline = None;
        }

        if let Some((generation, at)) = schedule {
            let hub = self.video_hub.clone();
            cx.spawn(async move |this, cx| {
                let wait = at.saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let _ = this.update(cx, |_, cx| {
                    let mut hub = hub.borrow_mut();
                    if hub.timer_generation == generation {
                        hub.timer_deadline = None;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Another channel opened: its message list is no longer drawn, so its media stop as an unmounted `<video>` or
    /// `<audio>` element does in the official client (modules 153440, 527388 and 989161 pause nothing themselves; the
    /// element leaving the page does). Inline videos are dropped, so they start over when the channel opens again; the
    /// shared sound engine pauses, and a Play still waiting for its download is dropped rather than starting later in
    /// a channel no longer shown.
    pub(super) fn media_left_channel(&mut self) {
        self.video_hub.borrow_mut().release_inline();
        self.voice_hub.borrow_mut().drop_play_intents();
        // Sent whatever the status says: it lags, and a play clicked just before leaving may not show in it yet. The
        // clip editor's preview is not a message's media and keeps playing.
        let engine = dc_voice::voice_player::engine();
        let lightbox = self.video_hub.borrow().fullscreen_or_lightbox_playing();
        if !lightbox {
            let active_key = engine.status().key;
            if active_key
                .as_deref()
                .is_some_and(|key| key.starts_with("clip-editor:"))
            {
            } else if active_key.as_deref().is_some_and(|key| {
                key.starts_with(crate::video_vod::KEY_PREFIX) && !key.starts_with("video:lb:")
            }) {
                engine.stop();
            } else {
                engine.pause();
            }
        }
    }

    pub(super) fn release_videos(&mut self, cx: &mut gpui::App) {
        let (images, surfaces, window_handle) = {
            let mut hub = self.video_hub.borrow_mut();
            hub.fullscreen = None;
            let mut images = std::mem::take(&mut hub.pending_retired);
            let mut surfaces = std::mem::take(&mut hub.pending_retired_surfaces);
            for (_, mut entry) in hub.entries.drain() {
                let (imgs, srfs) = entry.player.take_all_images();
                images.extend(imgs);
                surfaces.extend(srfs);
            }
            (images, surfaces, hub.window_handle)
        };
        cx.defer(move |cx| {
            for image in images {
                cx.drop_image(image, None);
            }
        });
        Self::drop_vod_nv12_surfaces_deferred(window_handle, surfaces, cx);
    }

    /// Suspends idle paused VOD workers (immediately under hide/pressure, or after [`IDLE_PAUSED_RELEASE`] on the
    /// periodic trim tick), releases retired lookahead images and demoted NV12 surfaces, and trims conversion scratch
    /// and GPU/heap pools when any worker stopped.
    pub(super) fn release_idle_paused_videos(&mut self, immediate: bool, cx: &mut gpui::App) -> usize {
        let min_idle = if immediate {
            Duration::ZERO
        } else {
            IDLE_PAUSED_RELEASE
        };
        let pip_key = super::plugin_hooks::picture_in_picture::active_source_key();
        let (suspended, retired, retired_surfaces, window_handle) = {
            let mut hub = self.video_hub.borrow_mut();
            let (suspended, retired, retired_surfaces) = hub.release_idle_paused(
                Instant::now(),
                min_idle,
                self.lightbox.is_some(),
                pip_key.as_deref(),
            );
            (suspended, retired, retired_surfaces, hub.window_handle)
        };
        for image in retired {
            cx.drop_image(image, None);
        }
        Self::drop_vod_nv12_surfaces_deferred(window_handle, retired_surfaces, cx);
        if suspended > 0 {
            dc_media::trim_scratch();
            cx.defer(|cx| {
                super::memory_trim::trim_gpui_buffers(cx);
                crate::heap_trim::wake();
            });
        }
        suspended
    }

    pub(super) fn release_lightbox_videos(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut gpui::App,
    ) {
        let (images, surfaces, window_handle) = {
            let mut hub = self.video_hub.borrow_mut();
            let (images, surfaces) = hub.release_prefix("lb:");
            (images, surfaces, hub.window_handle)
        };
        if let Some(window) = window {
            for image in images {
                cx.drop_image(image, Some(window));
            }
            #[cfg(windows)]
            for surface in surfaces {
                window.drop_nv12_surface(surface);
            }
            #[cfg(not(windows))]
            let _ = surfaces;
        } else {
            cx.defer(move |cx| {
                for image in images {
                    cx.drop_image(image, None);
                }
            });
            Self::drop_vod_nv12_surfaces_deferred(window_handle, surfaces, cx);
        }
    }

    #[cfg(feature = "capture")]
    pub(super) fn seed_video_bytes(&mut self, url: impl Into<String>, bytes: Arc<Vec<u8>>) {
        self.video_hub.borrow_mut().seed_bytes(url, bytes);
    }

    /// Reads the live playback state for `key`: `(position_secs, duration_secs, playing, ended, failed)`.
    pub(super) fn video_entry_snapshot(&self, key: &str) -> Option<(f64, Option<f64>, bool, bool, bool)> {
        let hub = self.video_hub.borrow();
        let entry = hub.entries.get(key)?;
        Some((
            entry.tick.position,
            entry.effective_duration(),
            entry.tick.playing,
            entry.tick.ended,
            matches!(entry.tick.status, LoadStatus::Failed(_)),
        ))
    }

    /// Drops and stops a standalone modal video player cleanly when its modal closes.
    pub(super) fn stop_video_key(&mut self, key: &str) {
        let mut hub = self.video_hub.borrow_mut();
        if let Some(mut entry) = hub.entries.remove(key) {
            entry.player.pause();
            let (retired, surfaces) = entry.player.take_all_images();
            hub.pending_retired.extend(retired);
            hub.pending_retired_surfaces.extend(surfaces);
        }
    }

    pub(super) fn toggle_video_fullscreen(
        &mut self,
        spec: FullscreenVideo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let want_toggle_os_fullscreen = {
            let mut hub = self.video_hub.borrow_mut();
            hub.gpu_adapter_luid = window.gpu_adapter_luid();
            hub.window_handle = Some(window.window_handle());
            let same = hub
                .fullscreen
                .as_ref()
                .is_some_and(|open| open.key == spec.key);
            if same {
                hub.fullscreen = None;
                if let Some(entry) = hub.entries.get_mut(&spec.key) {
                    entry.last_interaction = Instant::now();
                }
                !crate::storage::is_capture_run() && window.is_fullscreen()
            } else {
                hub.sync_stored_volume();
                hub.fullscreen = Some(spec.clone());
                let (vol, muted) = (hub.volume, hub.muted);
                let entry = hub.ensure_entry(&spec.key, &spec.src, spec.aspect_size, false);
                entry.last_interaction = Instant::now();
                if !entry.has_clicked_play {
                    entry.has_clicked_play = true;
                    entry.player.play(vol, muted);
                    let tick = entry.player.tick();
                    let retired = tick.retired.clone();
                    let retired_surfaces = tick.retired_surfaces.clone();
                    entry.tick = tick;
                    hub.pending_retired.extend(retired);
                    hub.pending_retired_surfaces.extend(retired_surfaces);
                }
                !crate::storage::is_capture_run() && !window.is_fullscreen()
            }
        };
        // Release `video_hub` RefCell borrow before OS fullscreen transition dispatches resize/paint.
        if want_toggle_os_fullscreen {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    pub(super) fn exit_video_fullscreen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let had = {
            let mut hub = self.video_hub.borrow_mut();
            let had = hub.fullscreen.take().is_some();
            if had && !crate::storage::is_capture_run() && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            had
        };
        if had {
            cx.notify();
        }
        had
    }

    pub(super) fn video_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform {
            return false;
        }
        let fs_key = {
            let hub = self.video_hub.borrow();
            hub.fullscreen.as_ref().map(|fs| fs.key.clone())
        };
        let Some(fs_key) = fs_key else {
            return false;
        };
        match keystroke.key.as_str() {
            "escape" => {
                self.exit_video_fullscreen(window, cx);
                true
            }
            "space" | "k" => {
                self.video_hub
                    .borrow_mut()
                    .play_or_toggle(&fs_key, Instant::now());
                cx.notify();
                true
            }
            "m" => {
                self.video_hub.borrow_mut().toggle_mute();
                cx.notify();
                true
            }
            "left" | "right" => {
                let delta = if keystroke.key == "left" { -5.0 } else { 5.0 };
                let mut hub = self.video_hub.borrow_mut();
                if let Some(entry) = hub.entries.get_mut(&fs_key) {
                    let target = (entry.tick.position + delta).max(0.0);
                    entry.player.seek(target);
                    entry.last_interaction = Instant::now();
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub(super) fn resume_from_video_pip(
        &mut self,
        key: &str,
        pos: f64,
        cx: &mut Context<Self>,
    ) {
        let mut hub = self.video_hub.borrow_mut();
        let (vol, muted) = hub.audio_settings();
        let luid = hub.gpu_adapter_luid;
        if let Some(entry) = hub.entries.get_mut(key) {
            entry.player.set_gpu_adapter_luid(luid);
            entry.player.seek(pos);
            entry.player.play(vol, muted);
            entry.paused_since = None;
            let tick = entry.player.tick();
            let retired = tick.retired.clone();
            let retired_surfaces = tick.retired_surfaces.clone();
            entry.tick = tick;
            hub.pending_retired.extend(retired);
            hub.pending_retired_surfaces.extend(retired_surfaces);
        }
        cx.notify();
    }

    pub(super) fn attachment_video_player(
        &self,
        message: &Message,
        attachment: &Attachment,
        size: (Pixels, Pixels),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let w = f32::from(size.0).max(MIN_ATT_WIDTH);
        let h = f32::from(size.1).max(MIN_ATT_HEIGHT);
        let key = format!("attachment:{}", attachment.id);
        let own = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == message.author.id);
        let can_remove = own && (message.attachments.len() > 1 || !message.content.is_empty());
        let src = if attachment.proxy_url.is_empty() {
            attachment.url.clone()
        } else {
            attachment.proxy_url.clone()
        };
        self.render_media_player(
            PlayerSpec {
                key: key.clone(),
                src,
                width: w,
                height: h,
                aspect_size: (
                    attachment.width.unwrap_or(16).max(1),
                    attachment.height.unwrap_or(9).max(1),
                ),
                radius: 8.0,
                poster_key: Some(key),
                auto_play: false,
                allow_fullscreen: true,
                is_fullscreen_view: false,
                actions: Some(AttachmentActions {
                    message: message.clone(),
                    attachment: attachment.clone(),
                    can_edit: own,
                    can_remove,
                }),
            },
            cx,
        )
    }

    pub(super) fn video_fullscreen_layer(
        &self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let fs = self.video_hub.borrow().fullscreen.clone()?;
        let vw = self.viewport.0.max(320.0);
        let vh = self.viewport.1.max(240.0);
        let player = self.render_media_player(
            PlayerSpec {
                key: fs.key,
                src: fs.src,
                width: vw,
                height: vh,
                aspect_size: fs.aspect_size,
                radius: 0.0,
                poster_key: fs.poster_key,
                auto_play: false,
                allow_fullscreen: true,
                is_fullscreen_view: true,
                actions: None,
            },
            cx,
        );
        Some(
            deferred(
                div()
                    .id("video-fullscreen-layer")
                    .parity("video-fullscreen")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(gpui::black())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(player),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    pub(super) fn render_media_player(
        &self,
        spec: PlayerSpec,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = Instant::now();
        let hub = self.video_hub.clone();
        let key = spec.key.clone();
        let key_hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::hash::DefaultHasher::new();
            key.hash(&mut h);
            h.finish()
        };

        let (
            has_clicked_play,
            tick_playing,
            tick_ended,
            tick_pos,
            tick_dur,
            tick_buffered,
            tick_dims,
            tick_frame,
            tick_status,
            controls_visible,
            volume_open,
            volume,
            muted,
            scrub_fraction_override,
            scrub_hover,
            center_flash,
            is_fullscreen_open,
        ) = {
            let mut hub_mut = hub.borrow_mut();
            let entry = hub_mut.ensure_entry(&key, &spec.src, spec.aspect_size, spec.auto_play);
            let dims = entry.display_dimensions();
            let dur = entry.effective_duration();
            let buffered = entry.is_buffered();
            let frame = entry.tick.frame.clone();
            let status = entry.tick.status.clone();
            let pos = entry.tick.position;
            let playing = entry.tick.playing;
            let ended = entry.tick.ended;
            let has_clicked = entry.has_clicked_play;
            let flash = entry.center_flash;
            let shover = entry.scrub_hover;
            let fs_active = hub_mut.fullscreen.as_ref().is_some_and(|fs| fs.key == key);
            let drag = hub_mut.scrub_drag.as_ref().filter(|d| d.key == key);
            let drag_frac = drag.map(|d| d.fraction);
            // Module 153440 keeps `state.playing` through a drag and only pauses the element: the button stays Pause.
            let playing = playing || drag.is_some_and(|d| d.resume_after);
            let entry_ref = hub_mut.entries.get(&key).expect("entry present");
            let vol_open = hub_mut.is_volume_open(&key, entry_ref, now);
            let ctrl_vis = hub_mut.controls_visible(
                &key,
                entry_ref,
                spec.is_fullscreen_view || fs_active,
                now,
            );
            (
                has_clicked,
                playing,
                ended,
                pos,
                dur,
                buffered,
                dims,
                frame,
                status,
                ctrl_vis,
                vol_open,
                hub_mut.volume,
                hub_mut.muted,
                drag_frac,
                shover,
                flash,
                fs_active,
            )
        };

        let stats_overlay = {
            let hub_ref = hub.borrow();
            let size = spec.actions.as_ref().map(|actions| actions.attachment.size);
            hub_ref
                .stats_of(&key, &spec.src, (spec.width, spec.height), size)
                .map(|stats| (stats, hub_ref.stats_copied(&spec.src, now)))
        }
        .map(|(stats, copied)| self.video_stats_overlay(&spec.src, &stats, copied, cx));

        let poster = spec
            .poster_key
            .as_ref()
            .and_then(|k| self.images.get(k).cloned());

        let show_frame = has_clicked_play && !(is_fullscreen_open && !spec.is_fullscreen_view);
        let stage_visual: AnyElement = if show_frame && let Some(frame_visual) = tick_frame {
            let aspect = tick_dims;
            let r = spec.radius;
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let fit = fit_contain(bounds, aspect);
                    let corners = if (f32::from(fit.size.width) - f32::from(bounds.size.width))
                        .abs()
                        < 1.5
                        && (f32::from(fit.size.height) - f32::from(bounds.size.height)).abs() < 1.5
                    {
                        Corners::all(px(r))
                    } else {
                        Corners::all(px(0.0))
                    };
                    match &frame_visual {
                        VodFrame::Image(img) => {
                            let _ = window.paint_image(fit, fit, corners, img.clone(), 0, false);
                        }
                        #[cfg(windows)]
                        VodFrame::Nv12(nv12) => {
                            window.paint_nv12_rounded(fit, corners.top_left, nv12.clone());
                        }
                    }
                },
            )
            .size_full()
            .into_any_element()
        } else if let Some(poster_img) = poster {
            img(poster_img)
                .size_full()
                .rounded(px(spec.radius))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            div().size_full().bg(gpui::black()).into_any_element()
        };

        let center_overlay: Option<AnyElement> = if let LoadStatus::Failed(ref reason) = tick_status
        {
            // Modeled on Discord's `videoOverlayMessage_hFq1lM` + `endScreenOverlay_hFq1lM` (module 931853):
            // dimmed scrim with a centered translucent card instead of a stuck 0:00 / -:-- bar.
            let detail = error_overlay_detail(reason);
            Some(
                div()
                    .parity("video-error-overlay")
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x191a1cbf))
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(12.0))
                    .child(
                        div()
                            .max_w(px(320.0))
                            .px(px(16.0))
                            .py(px(12.0))
                            .rounded(px(12.0))
                            .bg(color("--opacity-black-72"))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .child(icon("warning_triangle", 20.0, "--text-feedback-critical"))
                            .child(
                                div()
                                    .text_center()
                                    .text_size(px(14.0))
                                    .line_height(px(18.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui::white())
                                    .child(dc_intl::tr("Unable to play embedded video.")),
                            )
                            .child(
                                div()
                                    .text_center()
                                    .text_size(px(12.0))
                                    .line_height(px(16.0))
                                    .text_color(color("--text-muted"))
                                    .child(detail),
                            ),
                    )
                    .into_any_element(),
            )
        } else if !has_clicked_play {
            let play_hub = hub.clone();
            let play_key = key.clone();
            Some(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(("vp-init-play", key_hash))
                            .size(px(48.0))
                            .rounded_full()
                            .bg(play_circle_bg(false))
                            .hover(|style| style.bg(play_circle_bg(true)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(
                                svg()
                                    .path("icons/clips_play.svg")
                                    .size(px(24.0))
                                    .ml(px(1.0))
                                    .mr(px(-1.0))
                                    .text_color(gpui::white()),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                play_hub
                                    .borrow_mut()
                                    .play_or_toggle(&play_key, Instant::now());
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else if let Some((flash_icon, flash_at)) = center_flash {
            let elapsed_ms = now.saturating_duration_since(flash_at).as_secs_f64() * 1000.0;
            let progress = (elapsed_ms / CENTER_POP_MS).clamp(0.0, 1.0) as f32;
            let size_px = 48.0 + progress * 14.0;
            let alpha = (1.0 - progress).clamp(0.0, 1.0);
            Some(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(size_px))
                            .rounded_full()
                            .bg(hsla(0.0, 0.0, 0.0, 0.6 * alpha))
                            .opacity(alpha)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path(format!("icons/{flash_icon}.svg"))
                                    .size(px(24.0))
                                    .text_color(gpui::white()),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            // While a started video loads, module 153440 draws nothing over it (`onWaiting` only reports analytics).
            None
        };

        // Top-right hover bar (`96782.js`): only on attachments when hovered, hidden in fullscreen.
        let hovered_key = format!("vp-att:{}", key);
        let actions_bar: Option<AnyElement> = if !spec.is_fullscreen_view
            && let Some(actions) = spec.actions.as_ref()
            && (self.hovered_media.as_deref() == Some(hovered_key.as_str())
                || self.hovered_media.as_deref() == Some(key.as_str()))
        {
            let max_buttons = ((spec.width - 8.0) / 32.0).floor().max(0.0) as usize;
            let mut items: Vec<AnyElement> = Vec::new();
            if actions.can_edit && items.len() < max_buttons {
                let (msg, att) = (actions.message.clone(), actions.attachment.clone());
                items.push(
                    self.with_tip(
                        format!("vp-edit-{}", att.id),
                        Tip::text(dc_intl::tr("Modify Attachment"), Side::Top),
                        div()
                            .id(("vp-edit", att.id))
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(color("--interactive-text-default"))
                            .hover(|s| {
                                s.bg(color("--interactive-background-hover"))
                                    .text_color(color("--interactive-text-hover"))
                            })
                            .child(icon("clips_pencil", 20.0, "--interactive-text-default"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_modify_sent(&msg, &att, cx);
                                cx.stop_propagation();
                            })),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            if actions.can_remove && items.len() < max_buttons {
                let (msg, att) = (actions.message.clone(), actions.attachment.clone());
                items.push(
                    self.with_tip(
                        format!("vp-rm-{}", att.id),
                        Tip::text(dc_intl::tr("Remove Message Attachment"), Side::Top),
                        div()
                            .id(("vp-rm", att.id))
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(color("--interactive-text-default"))
                            .hover(|s| {
                                s.bg(color("--interactive-background-hover"))
                                    .text_color(color("--text-feedback-critical"))
                            })
                            .child(icon("clips_trash", 20.0, "--interactive-text-default"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_remove_sent(&msg, &att, cx);
                                cx.stop_propagation();
                            })),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            if let Some(pip_btn) = self.picture_in_picture_button(
                super::plugin_hooks::picture_in_picture::PipButtonSpec {
                    id_suffix: format!("att-{}", actions.attachment.id),
                    video_key: key.clone(),
                    src: spec.src.clone(),
                    aspect_size: spec.aspect_size,
                    mime_type: actions.attachment.content_type.clone(),
                    icon_size: 20.0,
                    btn_size: 32.0,
                    white_tint: false,
                },
                cx,
            ) {
                items.push(pip_btn);
            }
            if items.len() <= max_buttons {
                let att = actions.attachment.clone();
                items.push(
                    self.with_tip(
                        format!("vp-dl-{}", att.id),
                        Tip::text(dc_intl::tr("Download"), Side::Top),
                        div()
                            .id(("vp-dl", att.id))
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(color("--interactive-text-default"))
                            .hover(|s| {
                                s.bg(color("--interactive-background-hover"))
                                    .text_color(color("--interactive-text-hover"))
                            })
                            .child(icon("lb_download", 20.0, "--interactive-text-default"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.download_attachment(&att, cx);
                                cx.stop_propagation();
                            })),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            (!items.is_empty()).then(|| {
                div()
                    .absolute()
                    .top(px(8.0))
                    .right(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .bg(color("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .shadow_sm()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(items)
                    .into_any_element()
            })
        } else {
            None
        };

        // Bottom 32px control bar + volume popout (`153440.js`, `122641.js`, `20504.js`, `423562.js`).
        let (bottom_bar, volume_popout): (Option<AnyElement>, Option<AnyElement>) =
            if controls_visible {
                let play_icon = if tick_playing {
                    "clips_pause"
                } else if tick_ended {
                    "media_replay"
                } else {
                    "clips_play"
                };
                let play_tip = dc_intl::tr(if tick_playing {
                    "Pause"
                } else if tick_ended {
                    "Play again"
                } else {
                    "Play"
                });
                let (play_hub, play_key) = (hub.clone(), key.clone());
                let play_btn = self.with_tip(
                    format!("vp-play-tip-{key_hash}"),
                    Tip::text(play_tip, Side::Top),
                    div()
                        .id(("vp-play", key_hash))
                        .size(px(CONTROL_BAR_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(control_tint())
                        .hover(|s| s.text_color(gpui::white()))
                        .child(control_icon(play_icon))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            play_hub
                                .borrow_mut()
                                .play_or_toggle(&play_key, Instant::now());
                            cx.stop_propagation();
                            cx.notify();
                        })),
                    cx,
                );

                // `en`: only on a player wider than 250 px.
                let show_clock = spec.width > CLOCK_MIN_WIDTH || spec.is_fullscreen_view;
                let display_pos = scrub_fraction_override
                    .zip(tick_dur)
                    .map(|(f, d)| f64::from(f) * d)
                    .unwrap_or(tick_pos);
                let clock_el: Option<AnyElement> = show_clock.then(|| {
                    let (elapsed_str, total_str) = clock_pair(
                        Some(display_pos),
                        tick_dur.or(if matches!(tick_status, LoadStatus::Ready) {
                            Some(0.0)
                        } else {
                            None
                        }),
                    );
                    // `durationTimeWrapper_FJ99sr`: 12 px `--font-code`, medium, a 4 px margin, 2 px round the slash;
                    // the wrapper's `color: var(--white)`.
                    let digits = |text: String| {
                        let width = text.chars().count() as f32 * 7.2;
                        div()
                            .flex_none()
                            .w(px(width))
                            .h(px(12.0))
                            .whitespace_nowrap()
                            .child(text)
                    };
                    div()
                        .parity("video-time")
                        .flex()
                        .flex_none()
                        .m(px(4.0))
                        .h(px(12.0))
                        .font_family(MONO)
                        .text_size(px(12.0))
                        .line_height(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(gpui::white())
                        .child(digits(elapsed_str))
                        .child(
                            div()
                                .flex_none()
                                .mx(px(2.0))
                                .w(px(7.2))
                                .h(px(12.0))
                                .child("/"),
                        )
                        .child(digits(total_str))
                        .into_any_element()
                });

                let played_pct = scrub_fraction_override.unwrap_or_else(|| match tick_dur {
                    Some(dur) if dur > 0.0 => (tick_pos / dur).clamp(0.0, 1.0) as f32,
                    _ => 0.0,
                });
                let dragging = scrub_fraction_override.is_some();
                let over = scrub_hover.is_some();
                // Module 122641: the bubble follows the pointer, and the progress while dragging; it and the grabber
                // show while the bar is hovered or dragged.
                let bubble_at = if dragging {
                    played_pct
                } else {
                    scrub_hover.unwrap_or(played_pct)
                };
                let bubble_text = match tick_dur {
                    Some(dur) => clock(f64::from(bubble_at) * dur),
                    None => "-:--".to_owned(),
                };
                let (track, grabber, bubble) = media_bar_parts(MediaBarLook {
                    fraction: played_pct,
                    preview: scrub_hover.unwrap_or(0.0),
                    // `mediaBarPreview_s1cr3c` shows under `.mediaBarInteraction:hover` only, not while dragging.
                    preview_shown: over && !dragging,
                    buffered: tick_buffered,
                    bubble_text,
                    bubble_at,
                });
                let hot = (over || dragging) && tick_dur.is_some();

                let (bounds_hub, bounds_key) = (hub.clone(), key.clone());
                let (down_hub, down_key) = (hub.clone(), key.clone());
                let (move_hub, move_key) = (hub.clone(), key.clone());
                let (hover_hub, hover_key) = (hub.clone(), key.clone());
                let entity = cx.entity().downgrade();

                // `mediaBarInteraction_s1cr3c`: `margin: 0 7px`, the whole height of the controls.
                let scrubber = div()
                    .id(("vp-scrub", key_hash))
                    .parity("video-scrubber")
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .mx(px(7.0))
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        let dragging = {
                                            let mut hub = bounds_hub.borrow_mut();
                                            if let Some(entry) = hub.entries.get_mut(&bounds_key) {
                                                entry.scrub_bounds = bounds;
                                            }
                                            hub.scrub_drag
                                                .as_ref()
                                                .is_some_and(|d| d.key == bounds_key)
                                        };
                                        // `handleDragStart` listens on the window: the drag goes on wherever the
                                        // pointer goes until the button is released.
                                        if dragging {
                                            let (move_hub, move_entity) =
                                                (bounds_hub.clone(), entity.clone());
                                            window.on_mouse_event(
                                                move |event: &MouseMoveEvent, phase, _, cx| {
                                                    if phase != DispatchPhase::Capture {
                                                        return;
                                                    }
                                                    if move_hub
                                                        .borrow_mut()
                                                        .drag_scrub_to(event.position.x)
                                                    {
                                                        let _ = move_entity
                                                            .update(cx, |_, cx| cx.notify());
                                                    }
                                                },
                                            );
                                            let (up_hub, up_entity) =
                                                (bounds_hub.clone(), entity.clone());
                                            window.on_mouse_event(
                                                move |event: &MouseUpEvent, phase, _, cx| {
                                                    if phase != DispatchPhase::Capture
                                                        || event.button != MouseButton::Left
                                                    {
                                                        return;
                                                    }
                                                    up_hub.borrow_mut().end_scrub();
                                                    let _ =
                                                        up_entity.update(cx, |_, cx| cx.notify());
                                                },
                                            );
                                        }
                                    },
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            )
                            .child(track)
                            .when(hot, |this| this.child(grabber).child(bubble)),
                    )
                    .on_hover(cx.listener(move |_, inside: &bool, _, cx| {
                        if !*inside {
                            if let Some(entry) = hover_hub.borrow_mut().entries.get_mut(&hover_key)
                            {
                                entry.scrub_hover = None;
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_move(cx.listener(move |_, event: &MouseMoveEvent, _, cx| {
                        let mut hub = move_hub.borrow_mut();
                        if let Some(entry) = hub.entries.get_mut(&move_key) {
                            let frac = fraction_of(event.position.x, entry.scrub_bounds) as f32;
                            entry.scrub_hover = Some(frac);
                            entry.last_interaction = Instant::now();
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                            down_hub
                                .borrow_mut()
                                .start_scrub(&down_key, event.position.x);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    );

                // Mute + hover popout (`20504.js`).
                let vol_icon = if muted || volume <= 0.0 {
                    "clips_voice_off"
                } else if volume < 0.5 {
                    "vm_voice_low"
                } else {
                    "clips_voice_on"
                };
                let (vol_click_hub, vol_click_key) = (hub.clone(), key.clone());
                let (vol_hover_hub, vol_hover_key) = (hub.clone(), key.clone());
                let vol_btn = div()
                    .id(("vp-vol", key_hash))
                    .size(px(CONTROL_BAR_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(control_tint())
                    .hover(|s| s.text_color(gpui::white()))
                    .child(icon(vol_icon, 20.0, "--interactive-text-active"))
                    .on_hover(cx.listener(move |_, inside: &bool, _, cx| {
                        let mut hub = vol_hover_hub.borrow_mut();
                        if let Some(entry) = hub.entries.get_mut(&vol_hover_key) {
                            entry.volume_hover_btn = *inside;
                            VideoHub::schedule_volume_hide(entry, Instant::now());
                            entry.last_interaction = Instant::now();
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let mut hub = vol_click_hub.borrow_mut();
                        hub.toggle_mute();
                        if let Some(entry) = hub.entries.get_mut(&vol_click_key) {
                            entry.last_interaction = Instant::now();
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }));

                let fs_btn: Option<AnyElement> = spec.allow_fullscreen.then(|| {
                    let fs_spec = FullscreenVideo {
                        key: key.clone(),
                        src: spec.src.clone(),
                        aspect_size: spec.aspect_size,
                        poster_key: spec.poster_key.clone(),
                    };
                    let fs_icon = if spec.is_fullscreen_view || is_fullscreen_open {
                        "fullscreen_exit"
                    } else {
                        "voice_view_fullscreen"
                    };
                    let fs_tip = dc_intl::tr(if spec.is_fullscreen_view || is_fullscreen_open {
                        "Exit Full Screen"
                    } else {
                        "Full Screen"
                    });
                    self.with_tip(
                        format!("vp-fs-tip-{key_hash}"),
                        Tip::text(fs_tip, Side::Top),
                        div()
                            .id(("vp-fs", key_hash))
                            .size(px(CONTROL_BAR_HEIGHT))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(control_tint())
                            .hover(|s| s.text_color(gpui::white()))
                            .child(icon(fs_icon, 18.0, "--interactive-text-active"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_video_fullscreen(fs_spec.clone(), window, cx);
                                cx.stop_propagation();
                            })),
                        cx,
                    )
                    .into_any_element()
                });

                // The volume box sits 4 px above the control bar inside a full-button-width zero-gap hit bridge.
                let fs_offset = if spec.allow_fullscreen {
                    CONTROL_BAR_HEIGHT
                } else {
                    0.0
                };
                let popout: Option<AnyElement> = volume_open.then(|| {
                    let position = if muted || volume <= 0.0 {
                        0.0
                    } else {
                        (volume_to_slider(volume * 100.0) / 100.0).clamp(0.0, 1.0)
                    };
                    let (pop_hover_hub, pop_hover_key) = (hub.clone(), key.clone());
                    let (down_hub, down_key) = (hub.clone(), key.clone());
                    let (paint_hub, paint_key) = (hub.clone(), key.clone());
                    let entity = cx.entity().downgrade();
                    let pill = div()
                        .id(("vp-vol-pop", key_hash))
                        .parity("video-volume-popout")
                        .w(px(VOLUME_POPOUT_WIDTH))
                        .h(px(VOLUME_POPOUT_HEIGHT))
                        .rounded(px(8.0))
                        .bg(color("--opacity-black-68"))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                                down_hub
                                    .borrow_mut()
                                    .start_volume_drag(&down_key, event.position.y);
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| {
                                    // The rail: 6 by 72, 4 px in from the sides and 8 px from the ends.
                                    let track = Bounds::new(
                                        point(bounds.origin.x + px(4.0), bounds.origin.y + px(8.0)),
                                        size(px(6.0), bounds.size.height - px(16.0)),
                                    );
                                    let dragging = {
                                        let mut hub = paint_hub.borrow_mut();
                                        if let Some(entry) = hub.entries.get_mut(&paint_key) {
                                            entry.volume_track_bounds = track;
                                        }
                                        hub.volume_drag.as_deref() == Some(paint_key.as_str())
                                    };
                                    if dragging {
                                        let (move_hub, move_entity) =
                                            (paint_hub.clone(), entity.clone());
                                        window.on_mouse_event(
                                            move |event: &MouseMoveEvent, phase, _, cx| {
                                                if phase != DispatchPhase::Capture {
                                                    return;
                                                }
                                                if move_hub
                                                    .borrow_mut()
                                                    .drag_volume_to(event.position.y)
                                                {
                                                    let _ =
                                                        move_entity.update(cx, |_, cx| cx.notify());
                                                }
                                            },
                                        );
                                        let (up_hub, up_entity) =
                                            (paint_hub.clone(), entity.clone());
                                        window.on_mouse_event(
                                            move |event: &MouseUpEvent, phase, _, cx| {
                                                if phase != DispatchPhase::Capture
                                                    || event.button != MouseButton::Left
                                                {
                                                    return;
                                                }
                                                up_hub.borrow_mut().end_volume_drag();
                                                let _ = up_entity.update(cx, |_, cx| cx.notify());
                                            },
                                        );
                                    }
                                    // `mediaBarWrapperVolume_s1cr3c`: `--primary-300` at 30%.
                                    let mut rail = color("--primary-300");
                                    rail.a *= 0.3;
                                    window.paint_quad(fill(track, rail).corner_radii(px(3.0)));
                                    let filled = track.size.height * position;
                                    let top = track.origin.y + track.size.height - filled;
                                    let bar = Bounds::new(
                                        point(track.origin.x, top),
                                        size(track.size.width, filled),
                                    );
                                    window.paint_quad(
                                        fill(bar, color("--brand-500")).corner_radii(px(3.0)),
                                    );
                                    // The grabber shows only while dragging (`transform: scale(0)` otherwise).
                                    if dragging {
                                        let grabber = Bounds::new(
                                            point(track.origin.x - px(2.0), top - px(5.0)),
                                            size(px(10.0), px(10.0)),
                                        );
                                        window.paint_quad(
                                            fill(grabber, color("--brand-560"))
                                                .corner_radii(px(5.0)),
                                        );
                                    }
                                },
                            )
                            .size_full(),
                        );
                    div()
                        .id(("vp-vol-bridge", key_hash))
                        .absolute()
                        .bottom(px(CONTROL_BAR_HEIGHT))
                        .right(px(fs_offset))
                        .w(px(CONTROL_BAR_HEIGHT))
                        .pb(px(4.0))
                        .occlude()
                        .flex()
                        .justify_center()
                        .on_hover(cx.listener(move |_, inside: &bool, _, cx| {
                            let mut hub = pop_hover_hub.borrow_mut();
                            if let Some(entry) = hub.entries.get_mut(&pop_hover_key) {
                                entry.volume_hover_pop = *inside;
                                VideoHub::schedule_volume_hide(entry, Instant::now());
                                entry.last_interaction = Instant::now();
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(pill)
                        .into_any_element()
                });

                let speed_btn = super::plugin_hooks::media_playback_speed::settings().map(|cfg| {
                    let rate =
                        super::plugin_hooks::media_playback_speed::speed_for(&key, cfg.video);
                    let label = super::plugin_hooks::media_playback_speed::format_rate(rate);
                    let (spd_hub, spd_key) = (hub.clone(), key.clone());
                    div()
                        .id(("vp-speed", key_hash))
                        .flex_none()
                        .mr(px(4.0))
                        .px(px(5.0))
                        .h(px(20.0))
                        .rounded(px(4.0))
                        .bg(rgba(0xffffff1a))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .font_weight(FontWeight(600.))
                        .text_color(control_tint())
                        .hover(|s| s.bg(rgba(0xffffff2a)).text_color(gpui::white()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let next = super::plugin_hooks::media_playback_speed::cycle_for(
                                &spd_key, cfg.video,
                            );
                            let mut hub = spd_hub.borrow_mut();
                            if let Some(entry) = hub.entries.get_mut(&spd_key) {
                                entry.player.set_playback_rate(next);
                                entry.last_interaction = Instant::now();
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(label)
                });

                let pip_btn = self.picture_in_picture_button(
                    super::plugin_hooks::picture_in_picture::PipButtonSpec {
                        id_suffix: format!("bar-{key_hash}"),
                        video_key: key.clone(),
                        src: spec.src.clone(),
                        aspect_size: spec.aspect_size,
                        mime_type: spec.actions.as_ref().and_then(|a| a.attachment.content_type.clone()),
                        icon_size: 18.0,
                        btn_size: CONTROL_BAR_HEIGHT,
                        white_tint: true,
                    },
                    cx,
                );

                let bar = div()
                    .id(("vp-bar", key_hash))
                    .parity("video-controls")
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(CONTROL_BAR_HEIGHT))
                    .rounded_b(px(spec.radius))
                    .bg(control_bar_bg())
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(div().flex_none().mr(px(8.0)).child(play_btn))
                    .children(clock_el)
                    .child(scrubber)
                    .children(speed_btn)
                    .children(pip_btn)
                    .child(vol_btn)
                    .children(fs_btn)
                    .into_any_element();

                (Some(bar), popout)
            } else {
                (None, None)
            };

        let (hover_hub, hover_key) = (hub.clone(), key.clone());
        let (move_hub, move_key) = (hub.clone(), key.clone());
        let (click_hub, click_key) = (hub.clone(), key.clone());
        let show_actions = spec.actions.is_some();
        // Module 761304: the media mosaic passes the attachment (`mediaItem`), so the message menu's link rows use its
        // address (module 777933: a video by its extension reads Copy Media Link / Open Media Link).
        let menu_url = spec
            .actions
            .as_ref()
            .map(|actions| (actions.attachment.url.clone(), spec.src.clone()));

        div()
            .id(("video-player", key_hash))
            .parity("media-player")
            .relative()
            .w(px(spec.width))
            .h(px(spec.height))
            .flex_none()
            .when_some(menu_url, |this, (url, src)| {
                this.on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, _| {
                        this.menu_hit = Some((
                            event.position,
                            super::menu::Hit::Video {
                                url: url.clone(),
                                src: src.clone(),
                            },
                        ));
                    }),
                )
            })
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if let Some(entry) = hover_hub.borrow_mut().entries.get_mut(&hover_key) {
                    entry.mouse_inside = *inside;
                    if *inside {
                        entry.last_interaction = Instant::now();
                    }
                }
                if show_actions {
                    this.media_hover(&hovered_key, *inside, cx);
                } else {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |_, _, _, cx| {
                if let Some(entry) = move_hub.borrow_mut().entries.get_mut(&move_key) {
                    entry.last_interaction = Instant::now();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id(("vp-stage", key_hash))
                    .relative()
                    .size_full()
                    .rounded(px(spec.radius))
                    .overflow_hidden()
                    .bg(gpui::black())
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        click_hub
                            .borrow_mut()
                            .play_or_toggle(&click_key, Instant::now());
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(stage_visual)
                    .children(center_overlay)
                    .children(bottom_bar),
            )
            .children(stats_overlay)
            .children(actions_bar)
            .children(volume_popout)
            .into_any_element()
    }
}

#[cfg(feature = "capture")]
impl Root {
    /// Capture script helper routed via `embeds video ...`:
    /// `state | play <k> | play-latest | pause <k> | clock <s> <k> | seek <s> <k> | volume-open <k|off>`.
    pub(super) fn script_video_cx(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        let mut hub = self.video_hub.borrow_mut();
        match words {
            ["state"] => {
                let mut parts: Vec<String> = hub
                    .entries
                    .iter()
                    .map(|(k, e)| {
                        format!(
                            "{k}(status={:?},pos={:.3},dur={:?},playing={},clicked={},frame={},muted={},vol={:.1},fs={})",
                            e.tick.status,
                            e.tick.position,
                            e.tick.duration,
                            e.tick.playing,
                            e.has_clicked_play,
                            e.tick.frame.is_some(),
                            hub.muted,
                            hub.volume,
                            hub.fullscreen.as_ref().is_some_and(|fs| fs.key == *k)
                        )
                    })
                    .collect();
                parts.sort();
                format!("video: {}", parts.join("; "))
            }
            // `play-latest`: the player made last (a demo's attachment, whose key carries a fresh id).
            ["play-latest"] => {
                let (vol, muted) = (hub.volume, hub.muted);
                let latest = hub.entries.keys().max().cloned();
                match latest.and_then(|key| hub.entries.get_mut(&key).map(|entry| (key, entry))) {
                    Some((key, entry)) => {
                        entry.has_clicked_play = true;
                        entry.player.play(vol, muted);
                        entry.tick = entry.player.tick();
                        cx.notify();
                        format!("video: played {key}")
                    }
                    None => "video: no player".to_owned(),
                }
            }
            ["play", key] => {
                let (vol, muted) = (hub.volume, hub.muted);
                if let Some(entry) = hub.entries.get_mut(*key) {
                    entry.has_clicked_play = true;
                    entry.mouse_inside = true;
                    entry.last_interaction = Instant::now();
                    entry.player.play(vol, muted);
                    entry.tick = entry.player.tick();
                    cx.notify();
                    format!("video: played {key}")
                } else {
                    format!("video: missing entry {key}")
                }
            }
            ["pause", key] => {
                if let Some(entry) = hub.entries.get_mut(*key) {
                    entry.mouse_inside = true;
                    entry.last_interaction = Instant::now();
                    entry.player.pause();
                    entry.tick = entry.player.tick();
                    cx.notify();
                    format!("video: paused {key}")
                } else {
                    format!("video: missing entry {key}")
                }
            }
            ["clock", secs, key] => match secs.parse::<f64>() {
                Ok(secs) => {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    loop {
                        let ready = {
                            if let Some(entry) = hub.entries.get_mut(*key) {
                                entry.player.force_clock_for_test(Some(secs));
                                entry.tick = entry.player.tick();
                                matches!(entry.tick.status, LoadStatus::Ready)
                                    && entry.tick.frame.is_some()
                            } else {
                                break format!("video: missing entry {key}");
                            }
                        };
                        if ready || Instant::now() >= deadline {
                            cx.notify();
                            break format!("video: clock {key} -> {secs:.2}s");
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                Err(_) => "video: bad clock seconds".to_owned(),
            },
            ["seek", secs, key] => match secs.parse::<f64>() {
                Ok(secs) => {
                    if let Some(entry) = hub.entries.get_mut(*key) {
                        entry.has_clicked_play = true;
                        entry.mouse_inside = true;
                        entry.last_interaction = Instant::now();
                        entry.player.seek(secs);
                        entry.player.force_clock_for_test(Some(secs));
                        let deadline = Instant::now() + Duration::from_secs(2);
                        while Instant::now() < deadline {
                            entry.tick = entry.player.tick();
                            if entry.tick.frame.is_some() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        cx.notify();
                        format!("video: seeked {key} -> {secs:.2}s")
                    } else {
                        format!("video: missing entry {key}")
                    }
                }
                Err(_) => "video: bad seek seconds".to_owned(),
            },
            ["volume-open", "off"] => {
                hub.forced_volume_open = None;
                cx.notify();
                "video: volume popout cleared".to_owned()
            }
            ["volume-open", key] => {
                hub.forced_volume_open = Some((*key).to_owned());
                cx.notify();
                format!("video: volume popout opened on {key}")
            }
            ["demo-file", filename, path] => {
                drop(hub);
                let Some(channel) = self.channel else {
                    return "video: no channel open".to_owned();
                };
                let bytes = match std::fs::read(path) {
                    Ok(bytes) => Arc::new(bytes),
                    Err(error) => return format!("video: read failed: {error}"),
                };
                let now = chrono::Utc::now();
                let base = ((now.timestamp_millis() - 1_420_070_400_000) as u64) << 22;
                let msg_id = (base + 501).to_string();
                let att_id = (base + 601).to_string();
                let proxy = format!("https://media.example/{att_id}/{filename}");
                let ct = if filename.ends_with(".webm") {
                    "video/webm"
                } else {
                    "video/mp4"
                };
                self.seed_video_bytes(proxy.clone(), bytes.clone());
                self.update(
                    crate::net::Update::Dispatch {
                        name: "MESSAGE_CREATE".to_owned(),
                        data: serde_json::json!({
                            "id": msg_id,
                            "channel_id": channel.to_string(),
                            "type": 0,
                            "flags": 0,
                            "content": format!("Local clip: {filename}"),
                            "author": {"id": "900", "username": "ada"},
                            "timestamp": now.to_rfc3339_opts(chrono::SecondsFormat::Micros, false),
                            "embeds": [],
                            "attachments": [{
                                "id": att_id,
                                "filename": filename,
                                "size": bytes.len(),
                                "url": format!("https://cdn.example/{att_id}/{filename}"),
                                "proxy_url": proxy,
                                "content_type": ct,
                                "width": 320,
                                "height": 180
                            }],
                            "mentions": [],
                            "mention_roles": []
                        }),
                    },
                    cx,
                );
                cx.notify();
                format!("video: dispatched attachment:{att_id}")
            }
            ["demo-error", filename] => {
                drop(hub);
                let Some(channel) = self.channel else {
                    return "video: no channel open".to_owned();
                };
                let now = chrono::Utc::now();
                let base = ((now.timestamp_millis() - 1_420_070_400_000) as u64) << 22;
                let msg_id = (base + 502).to_string();
                let att_id = (base + 602).to_string();
                let proxy = format!("https://media.example/{att_id}/{filename}");
                self.seed_video_bytes(proxy.clone(), Arc::new(b"not a valid video file".to_vec()));
                self.update(
                    crate::net::Update::Dispatch {
                        name: "MESSAGE_CREATE".to_owned(),
                        data: serde_json::json!({
                            "id": msg_id,
                            "channel_id": channel.to_string(),
                            "type": 0,
                            "flags": 0,
                            "content": format!("Undecodable clip: {filename}"),
                            "author": {"id": "900", "username": "ada"},
                            "timestamp": now.to_rfc3339_opts(chrono::SecondsFormat::Micros, false),
                            "embeds": [],
                            "attachments": [{
                                "id": att_id,
                                "filename": filename,
                                "size": 22,
                                "url": format!("https://cdn.example/{att_id}/{filename}"),
                                "proxy_url": proxy,
                                "content_type": "video/mp4",
                                "width": 320,
                                "height": 180
                            }],
                            "mentions": [],
                            "mention_roles": []
                        }),
                    },
                    cx,
                );
                cx.notify();
                format!("video: dispatched attachment:{att_id}")
            }
            _ => "video: usage `embeds video state | play <k> | play-latest | pause <k> | clock <s> <k> | seek <s> <k> | volume-open <k|off> | demo-file <name> <path> | demo-error <name>`".to_owned(),
        }
    }
}

/// Module 40705 (`discord-web-video-player`) playback speed snap stops (`playbackSpeedPopout_hFq1lM`).
pub(super) const DVP_SPEED_STOPS: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

/// Size presets for module 40705 (`530567.X4`: SM, MD, LG).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum DvpSize {
    Sm,
    Md,
    Lg,
}

impl DvpSize {
    fn bar_height(self) -> f32 {
        match self {
            Self::Sm => 40.0,
            Self::Md => 64.0,
            Self::Lg => 72.0,
        }
    }

    fn pad_x(self) -> f32 {
        match self {
            Self::Sm => 12.0,
            Self::Md | Self::Lg => 20.0,
        }
    }

    fn gap(self) -> f32 {
        match self {
            Self::Sm => 12.0,
            Self::Md | Self::Lg => 16.0,
        }
    }

    fn volume_slider_width(self) -> f32 {
        match self {
            Self::Sm => 48.0,
            Self::Md | Self::Lg => 100.0,
        }
    }
}

/// Interactive control bar state for module 40705 (`discord-web-video-player`, callers `91982` / `955368`).
#[derive(Clone, Debug)]
pub(crate) struct DvpControlState {
    pub playing: bool,
    pub ended: bool,
    pub current_secs: u32,
    pub max_watched_secs: u32,
    pub duration_secs: u32,
    pub volume: f32,
    pub muted: bool,
    pub show_remaining: bool,
    pub transcript_open: bool,
    pub captions_enabled: bool,
    pub speed_open: bool,
    pub playback_rate: f32,
    pub fullscreen: bool,
}

impl Default for DvpControlState {
    fn default() -> Self {
        Self {
            playing: true,
            ended: false,
            current_secs: 0,
            max_watched_secs: 0,
            duration_secs: 0,
            volume: 1.0,
            muted: false,
            show_remaining: false,
            transcript_open: false,
            captions_enabled: false,
            speed_open: false,
            playback_rate: 1.0,
            fullscreen: false,
        }
    }
}

impl DvpControlState {
    pub(crate) fn for_video(watch_secs: u32, duration_secs: u32, ended: bool) -> Self {
        Self {
            playing: !ended,
            ended,
            current_secs: watch_secs.min(duration_secs),
            max_watched_secs: watch_secs.min(duration_secs),
            duration_secs,
            playback_rate: super::plugin_hooks::media_playback_speed::settings()
                .map_or(1.0, |cfg| cfg.video),
            ..Self::default()
        }
    }

    /// Module 40705 `seekForwardEnabled`: cannot skip past already-watched sections (`current + 1 < max_watched`).
    pub(crate) fn seek_forward_enabled(&self) -> bool {
        !self.ended && self.current_secs.saturating_add(1) < self.max_watched_secs
    }

    pub(crate) fn seek_back_10(&mut self) {
        self.current_secs = self.current_secs.saturating_sub(10);
        if self.ended && self.current_secs < self.duration_secs {
            self.ended = false;
        }
    }

    pub(crate) fn seek_forward_10(&mut self) {
        if !self.seek_forward_enabled() {
            return;
        }
        let ceiling = self.max_watched_secs.min(self.duration_secs);
        self.current_secs = self.current_secs.saturating_add(10).min(ceiling);
    }

    pub(crate) fn toggle_play(&mut self) {
        if self.ended {
            self.ended = false;
            self.current_secs = 0;
            self.playing = true;
        } else {
            self.playing = !self.playing;
        }
    }

    pub(crate) fn adjust_volume(&mut self, delta: f32) {
        self.volume = (self.volume + delta).clamp(0.0, 1.0);
        if self.volume > 0.0 {
            self.muted = false;
        }
    }

    /// Module 40705 `O` (`discord-web-video-player-duration`): elapsed `m:ss` or remaining `-m:ss`, optionally
    /// followed by ` / m:ss` unless `compact` is true; placeholder `"-:--"` when duration is unknown.
    pub(crate) fn duration_text(&self, compact: bool) -> String {
        if self.duration_secs == 0 {
            return "-:--".to_owned();
        }
        let fmt = |secs: u32| format!("{}:{:02}", secs / 60, secs % 60);
        let cur = self.current_secs.min(self.duration_secs);
        let lead = if self.show_remaining {
            format!("-{}", fmt(self.duration_secs.saturating_sub(cur)))
        } else {
            fmt(cur)
        };
        if compact {
            lead
        } else {
            format!("{lead} / {}", fmt(self.duration_secs))
        }
    }

    /// Keyboard shortcuts of module 876230 (`TJ`) / module 40705: `k`/`Space`, `j`/`left`, `l`/`right`, `c`, `f`,
    /// `m`, `up`/`down` (±10% volume).
    pub(crate) fn handle_shortcut(&mut self, key: &str) -> bool {
        match key {
            "k" | "space" | " " => self.toggle_play(),
            "j" | "left" => self.seek_back_10(),
            "l" | "right" => self.seek_forward_10(),
            "c" => self.captions_enabled = !self.captions_enabled,
            "f" => self.fullscreen = !self.fullscreen,
            "m" => self.muted = !self.muted,
            "up" => self.adjust_volume(0.10),
            "down" => self.adjust_volume(-0.10),
            _ => return false,
        }
        true
    }
}

/// Callback updating the host's `DvpControlState` (e.g. `VideoQuestModal.dvp`).
pub(super) type DvpMutator =
    std::rc::Rc<dyn Fn(&mut Root, Box<dyn FnOnce(&mut DvpControlState)>, &mut Context<Root>)>;

impl Root {
    /// Newer `discord-web-video-player` 3-group control bar (module 40705 `er`, size presets `530567.X4`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_dvp_control_bar(
        &self,
        id_prefix: &'static str,
        state: &DvpControlState,
        size: DvpSize,
        hide_transcript: bool,
        hide_captions: bool,
        hide_speed: bool,
        download_url: Option<String>,
        on_mutate: DvpMutator,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let seek_fwd = state.seek_forward_enabled();
        let play_icon = if state.ended {
            "media_replay"
        } else if state.playing {
            "clips_pause"
        } else {
            "clips_play"
        };
        let play_tip = dc_intl::t(if state.ended {
            "hsvh0i"
        } else if state.playing {
            "ZcgDJX"
        } else {
            "RscU7I"
        });
        let m_play = on_mutate.clone();
        let play_btn = self.with_tip(
            format!("{id_prefix}-play-tip"),
            Tip::text(play_tip, Side::Top),
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-play")))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff1a)))
                .child(icon(play_icon, 18., "--white"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    m_play(this, Box::new(DvpControlState::toggle_play), cx);
                })),
            cx,
        );
        let m_back = on_mutate.clone();
        let rewind_btn = self.with_tip(
            format!("{id_prefix}-rewind-tip"),
            Tip::text(dc_intl::t("dRVF+Z"), Side::Top),
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-rewind")))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff1a)))
                .child(icon("clips_skip_back", 18., "--white"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    m_back(this, Box::new(DvpControlState::seek_back_10), cx);
                })),
            cx,
        );
        let m_fwd = on_mutate.clone();
        let fwd_tip = dc_intl::t(if seek_fwd { "yV2FLL" } else { "YWbiPw" });
        let skip_btn = self.with_tip(
            format!("{id_prefix}-fwd-tip"),
            Tip::text(fwd_tip, Side::Top),
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-fwd")))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .when(seek_fwd, |s| {
                    s.cursor_pointer().hover(|h| h.bg(rgba(0xffffff1a)))
                })
                .when(!seek_fwd, |s| s.opacity(0.4))
                .child(icon("clips_skip_forward", 18., "--white"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if seek_fwd {
                        m_fwd(this, Box::new(DvpControlState::seek_forward_10), cx);
                    }
                })),
            cx,
        );

        let vol_effective = if state.muted { 0.0 } else { state.volume };
        let vol_icon = if vol_effective <= 0.0 {
            "clips_voice_off"
        } else {
            "clips_voice_on"
        };
        let vol_tip = dc_intl::t(if vol_effective <= 0.0 {
            "YqAjXy"
        } else {
            "w4m945"
        });
        let m_mute = on_mutate.clone();
        let mute_btn = self.with_tip(
            format!("{id_prefix}-mute-tip"),
            Tip::text(vol_tip, Side::Top),
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-mute")))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff1a)))
                .child(icon(vol_icon, 18., "--white"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    m_mute(
                        this,
                        Box::new(|s| {
                            s.muted = !s.muted;
                            if !s.muted && s.volume <= 0.0 {
                                s.volume = 0.5;
                            }
                        }),
                        cx,
                    );
                })),
            cx,
        );

        let slider_w = size.volume_slider_width();
        let slider_bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
        let sb_write = slider_bounds.clone();
        let sb_read = slider_bounds.clone();
        let m_vol = on_mutate.clone();
        let vol_slider = self.with_tip(
            format!("{id_prefix}-vol-tip"),
            Tip::text(dc_intl::t("XiLvuG"), Side::Top),
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-vol-slider")))
                .relative()
                .w(px(slider_w))
                .h(px(20.))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(
                    canvas(move |b, _, _| sb_write.set(b), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded_full()
                        .bg(rgba(0xffffff33))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(vol_effective.clamp(0.0, 1.0)))
                                .bg(color("--white")),
                        ),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let area = sb_read.get();
                        if area.size.width > px(0.) {
                            let frac = ((event.position.x - area.origin.x) / area.size.width)
                                .clamp(0.0, 1.0);
                            m_vol(
                                this,
                                Box::new(move |s| {
                                    s.volume = frac;
                                    s.muted = frac <= 0.001;
                                }),
                                cx,
                            );
                        }
                    }),
                ),
            cx,
        );

        let m_time = on_mutate.clone();
        let duration_btn = div()
            .id(gpui::SharedString::from(format!("{id_prefix}-duration")))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xffffff14)))
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight(600.))
            .text_color(color("--white"))
            .child(state.duration_text(false))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                m_time(this, Box::new(|s| s.show_remaining = !s.show_remaining), cx);
            }));

        let transcript_active = state.transcript_open && !state.ended;
        let transcript_disabled = state.ended;
        let m_tr = on_mutate.clone();
        let transcript_btn = (!hide_transcript).then(|| {
            self.with_tip(
                format!("{id_prefix}-transcript-tip"),
                Tip::text(dc_intl::t("6EjGUv"), Side::Top),
                div()
                    .id(gpui::SharedString::from(format!("{id_prefix}-transcript")))
                    .size(px(28.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(transcript_active, |s| s.bg(color("--brand-500")))
                    .when(!transcript_disabled, |s| {
                        s.cursor_pointer().hover(|h| h.bg(rgba(0xffffff1a)))
                    })
                    .when(transcript_disabled, |s| s.opacity(0.4))
                    .child(icon("discover_doc", 16., "--white"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !transcript_disabled {
                            m_tr(
                                this,
                                Box::new(|s| s.transcript_open = !s.transcript_open),
                                cx,
                            );
                        }
                    })),
                cx,
            )
            .into_any_element()
        });

        let cc_on = state.captions_enabled;
        let m_cc = on_mutate.clone();
        let captions_btn = (!hide_captions).then(|| {
            self.with_tip(
                format!("{id_prefix}-cc-tip"),
                Tip::text(dc_intl::t("0DbPcL"), Side::Top),
                div()
                    .id(gpui::SharedString::from(format!("{id_prefix}-cc")))
                    .h(px(28.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(cc_on, |s| s.bg(color("--brand-500")))
                    .when(!cc_on, |s| s.hover(|h| h.bg(rgba(0xffffff1a))))
                    .child(
                        div()
                            .px(px(3.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(color("--white"))
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--white"))
                            .child("CC"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        m_cc(
                            this,
                            Box::new(|s| s.captions_enabled = !s.captions_enabled),
                            cx,
                        );
                    })),
                cx,
            )
            .into_any_element()
        });

        let download_btn = download_url.map(|url| {
            self.with_tip(
                format!("{id_prefix}-dl-tip"),
                Tip::text(dc_intl::t("1WjMbC"), Side::Top),
                div()
                    .id(gpui::SharedString::from(format!("{id_prefix}-dl")))
                    .size(px(28.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff1a)))
                    .child(icon("lb_download", 18., "--white"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url);
                    })),
                cx,
            )
            .into_any_element()
        });

        let rate = state.playback_rate;
        let speed_open = state.speed_open;
        let m_speed_toggle = on_mutate.clone();
        let speed_popout = speed_open.then(|| {
            let mut pills = Vec::new();
            for stop in DVP_SPEED_STOPS {
                let selected = (stop - rate).abs() < 0.01;
                let m_stop = on_mutate.clone();
                let label = if (stop - 1.0).abs() < 0.01 {
                    "1x".to_owned()
                } else {
                    format!("{stop}x")
                };
                pills.push(
                    div()
                        .id(gpui::SharedString::from(format!(
                            "{id_prefix}-spd-{}",
                            (stop * 100.0).round() as u32
                        )))
                        .flex_1()
                        .h(px(26.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.))
                        .font_weight(FontWeight(600.))
                        .bg(if selected {
                            color("--brand-500")
                        } else {
                            color("--background-surface-higher")
                        })
                        .text_color(color("--white"))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            m_stop(
                                this,
                                Box::new(move |s| {
                                    s.playback_rate = stop;
                                    s.speed_open = false;
                                }),
                                cx,
                            );
                        })),
                );
            }
            div()
                .id(gpui::SharedString::from(format!(
                    "{id_prefix}-speed-popout"
                )))
                .occlude()
                .absolute()
                .right(px(0.))
                .bottom(px(58.))
                .w(px(260.))
                .px(px(16.))
                .pt(px(14.))
                .pb(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-base-lowest"))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("ZwPhbB")),
                )
                .child(div().flex().gap(px(4.)).children(pills))
        });
        let speed_btn = (!hide_speed).then(|| {
            let badge = ((rate - 1.0).abs() > 0.01).then(|| {
                div()
                    .absolute()
                    .right(px(-2.))
                    .bottom(px(-2.))
                    .px(px(3.))
                    .rounded(px(4.))
                    .bg(color("--brand-500"))
                    .text_size(px(9.))
                    .line_height(px(11.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--white"))
                    .child(format!("{rate}x"))
            });
            div()
                .relative()
                .child(
                    self.with_tip(
                        format!("{id_prefix}-speed-tip"),
                        Tip::text(dc_intl::t("ZwPhbB"), Side::Top),
                        div()
                            .id(gpui::SharedString::from(format!("{id_prefix}-speed")))
                            .relative()
                            .size(px(28.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(speed_open, |s| s.bg(rgba(0xffffff22)))
                            .hover(|s| s.bg(rgba(0xffffff1a)))
                            .child(icon("emoji_error_speedometer", 18., "--white"))
                            .children(badge)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                m_speed_toggle(
                                    this,
                                    Box::new(|s| s.speed_open = !s.speed_open),
                                    cx,
                                );
                            })),
                        cx,
                    ),
                )
                .children(speed_popout)
                .into_any_element()
        });

        let fs_icon = if state.fullscreen {
            "fullscreen_exit"
        } else {
            "voice_view_fullscreen"
        };
        let m_fs = on_mutate;
        let fs_btn = self.with_tip(
            format!("{id_prefix}-fs-tip"),
            Tip::text(dc_intl::t("z9Cnzv"), Side::Top),
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-fs")))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff1a)))
                .child(icon(fs_icon, 18., "--white"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    m_fs(this, Box::new(|s| s.fullscreen = !s.fullscreen), cx);
                })),
            cx,
        );

        let gap = size.gap();
        div()
            .id(gpui::SharedString::from(format!("{id_prefix}-bar")))
            .relative()
            .w_full()
            .h(px(size.bar_height()))
            .px(px(size.pad_x()))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(gap))
            .child(
                // Start group: Play/Pause/Replay + Rewind 10s + Skip 10s
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(play_btn)
                    .child(rewind_btn)
                    .child(skip_btn),
            )
            .child(
                // Mid group: Volume + Duration
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(mute_btn)
                    .child(vol_slider)
                    .child(duration_btn),
            )
            .child(
                // End group: Transcript, Captions, Download, Speed, Fullscreen
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(transcript_btn)
                    .children(captions_btn)
                    .children(download_btn)
                    .children(speed_btn)
                    .child(fs_btn),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod dvp_tests {
    use super::*;

    #[test]
    fn dvp_control_bar_duration_seek_guard_and_shortcuts_match_40705() {
        let mut st = DvpControlState::for_video(15, 60, false);
        assert_eq!(st.duration_text(false), "0:15 / 1:00");
        assert_eq!(st.duration_text(true), "0:15");
        st.show_remaining = true;
        assert_eq!(st.duration_text(false), "-0:45 / 1:00");
        assert_eq!(DvpControlState::default().duration_text(false), "-:--");

        // At max watched: cannot seek forward (`YWbiPw`).
        assert!(!st.seek_forward_enabled());
        assert!(st.handle_shortcut("j"));
        assert_eq!(st.current_secs, 5);
        assert!(st.seek_forward_enabled());
        assert!(st.handle_shortcut("l"));
        assert_eq!(st.current_secs, 15);
        assert!(!st.seek_forward_enabled());

        assert!(st.handle_shortcut("k"));
        assert!(!st.playing);
        assert!(st.handle_shortcut("c"));
        assert!(st.captions_enabled);
        assert!(st.handle_shortcut("f"));
        assert!(st.fullscreen);
        assert!(st.handle_shortcut("m"));
        assert!(st.muted);
        assert!(st.handle_shortcut("up"));
        assert!(!st.muted);
        assert!(!st.handle_shortcut("x"));

        // Verify all 40705 i18n keys resolve cleanly.
        assert_eq!(dc_intl::t("dRVF+Z"), "Rewind 10 seconds");
        assert_eq!(dc_intl::t("yV2FLL"), "Skip ahead 10 seconds");
        assert_eq!(dc_intl::t("YWbiPw"), "Can't skip unwatched sections yet");
        assert_eq!(dc_intl::t("ZwPhbB"), "Playback speed");
        assert_eq!(dc_intl::t("6EjGUv"), "Toggle transcript");
        assert_eq!(dc_intl::t("0DbPcL"), "Toggle captions");
        assert_eq!(dc_intl::t("z9Cnzv"), "Toggle full screen");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_vod::synthetic_mp4;

    #[test]
    fn video_hub_toggles_play_controls_and_auto_hides_after_timeouts() {
        let mp4 = Arc::new(
            synthetic_mp4(64, 64, 10, &[[220, 40, 40], [40, 220, 40]], 1).expect("synthetic mp4"),
        );
        let mut hub = VideoHub::new();
        hub.seed_bytes("https://example.test/v.mp4", mp4);
        let t0 = Instant::now();
        {
            hub.ensure_entry("k1", "https://example.test/v.mp4", (320, 180), false);
            let entry = hub.entries.get("k1").unwrap();
            assert!(!entry.has_clicked_play);
            assert!(!hub.controls_visible("k1", entry, false, t0));
        }

        hub.play_or_toggle("k1", t0);
        {
            hub.entries.get_mut("k1").unwrap().mouse_inside = true;
            let entry = hub.entries.get("k1").unwrap();
            // Visible right after start while inside.
            assert!(hub.controls_visible("k1", entry, false, t0 + Duration::from_secs(1)));
            // Auto-hides after 3000 ms inline.
            assert!(!hub.controls_visible("k1", entry, false, t0 + Duration::from_secs(4)));
            // Fullscreen timeout is 1000 ms.
            assert!(!hub.controls_visible("k1", entry, true, t0 + Duration::from_millis(1200)));
            // Immediate hide on mouse leave while playing.
            hub.entries.get_mut("k1").unwrap().mouse_inside = false;
            let entry = hub.entries.get("k1").unwrap();
            assert!(!hub.controls_visible("k1", entry, false, t0 + Duration::from_millis(200)));
        }

        // Paused state keeps controls visible even when mouse is outside.
        hub.play_or_toggle("k1", t0 + Duration::from_secs(5));
        let entry = hub.entries.get("k1").unwrap();
        assert!(!entry.tick.playing);
        assert!(hub.controls_visible("k1", entry, false, t0 + Duration::from_secs(20)));
    }

    thread_local! {
        /// The views of the fake window: the view being built and the frame each view last rendered in.
        static BUILDING: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
        static FRAMES: std::cell::RefCell<HashMap<gpui::EntityId, u64>> =
            std::cell::RefCell::new(HashMap::new());
    }

    fn fake_building_view() -> Option<(gpui::EntityId, u64)> {
        let view: gpui::EntityId = BUILDING.get()?.into();
        Some((view, FRAMES.with(|frames| frames.borrow()[&view])))
    }

    fn fake_view_frame(view: gpui::EntityId) -> Option<u64> {
        FRAMES.with(|frames| frames.borrow().get(&view).copied())
    }

    /// `view` renders in `frame`; with `video`, its render builds the player.
    fn render(hub: &mut VideoHub, view: u64, frame: u64, video: Option<&str>) {
        FRAMES.with(|frames| frames.borrow_mut().insert(view.into(), frame));
        BUILDING.set(Some(view));
        if let Some(src) = video {
            hub.ensure_entry("att:1", src, (64, 64), false);
        }
        BUILDING.set(None);
    }

    /// The root view, rendered on every frame, and the message list's region, which gpui reuses from its cache
    /// unless it is notified.
    const ROOT: u64 = 1;
    const MESSAGES: u64 = 2;

    /// A playing video scrolled out of view asks for no frame (an inline player redrew the whole page at its frame
    /// rate, and four times a second for its clock, while nothing of it was on screen); drawn again, it is followed
    /// again. A frame that redraws only another region (a typing indicator, a sticker) renders the root without the
    /// message list: the video stays on screen and keeps asking for its frames. Paused, it asks for none.
    #[test]
    fn a_shown_video_asks_for_frames_whatever_else_redraws_and_a_scrolled_away_one_does_not() {
        let mp4 = Arc::new(
            synthetic_mp4(64, 64, 10, &[[220, 40, 40], [40, 220, 40]], 1).expect("synthetic mp4"),
        );
        let src = "https://example.test/offscreen.mp4";
        let mut hub = VideoHub::new();
        hub.building_view = fake_building_view;
        hub.view_frame = fake_view_frame;
        hub.seed_bytes(src, mp4);
        let t0 = Instant::now();
        hub.prepare(t0);
        render(&mut hub, ROOT, 1, None);
        render(&mut hub, MESSAGES, 1, Some(src));
        hub.play_or_toggle("att:1", t0);
        assert!(hub.any_shown_playing());
        // The clock is due once PLAYING_REDRAW_MAX passed since the last drawn frame.
        assert!(hub.playing_redraw_due(t0 + PLAYING_REDRAW_MAX));

        // Frames 2 to 20 redraw only another region (the typing dots): the root renders, the list is reused.
        let mut now = t0;
        for frame in 2..=20 {
            now += Duration::from_millis(16);
            hub.prepare(now);
            render(&mut hub, ROOT, frame, None);
            assert!(
                hub.any_shown_playing(),
                "frame {frame}: the video stays followed"
            );
        }
        assert!(hub.playing_redraw_due(now + PLAYING_REDRAW_MAX));

        // The list renders again without the player: it was scrolled away. It still plays.
        now += Duration::from_millis(16);
        hub.prepare(now);
        render(&mut hub, ROOT, 21, None);
        render(&mut hub, MESSAGES, 21, None);
        assert!(hub.entries["att:1"].player.playing());
        assert!(!hub.any_shown_playing());
        assert!(!hub.playing_redraw_due(now + PLAYING_REDRAW_MAX * 4));

        // Scrolled back into view: followed again.
        now += Duration::from_millis(16);
        hub.prepare(now);
        render(&mut hub, ROOT, 22, None);
        render(&mut hub, MESSAGES, 22, Some(src));
        assert!(hub.any_shown_playing());
        assert!(hub.playing_redraw_due(now + PLAYING_REDRAW_MAX));

        // Paused while shown: no frames.
        hub.play_or_toggle("att:1", now);
        assert!(!hub.any_shown_playing());
        assert!(!hub.playing_redraw_due(now + PLAYING_REDRAW_MAX * 4));
    }

    /// A message's video counts as playing media (no EcoQoS) while it plays on screen in a shown window, or anywhere
    /// with the sound on; muted and scrolled away or in a hidden window, or paused, it does not.
    #[test]
    fn a_video_is_playing_media_only_while_it_can_be_seen_or_heard() {
        let mp4 = Arc::new(
            synthetic_mp4(64, 64, 10, &[[220, 40, 40], [40, 220, 40]], 1).expect("synthetic mp4"),
        );
        let src = "https://example.test/media.mp4";
        let mut hub = VideoHub::new();
        hub.building_view = fake_building_view;
        hub.view_frame = fake_view_frame;
        hub.seed_bytes(src, mp4);
        let t0 = Instant::now();
        hub.prepare(t0);
        render(&mut hub, ROOT, 1, None);
        render(&mut hub, MESSAGES, 1, Some(src));
        assert!(!hub.media_playing(true), "not started");
        hub.play_or_toggle("att:1", t0);
        // Set the test state after play has read the shared volume preferences.
        hub.muted = true;
        assert!(hub.media_playing(true));
        assert!(!hub.media_playing(false), "muted in a hidden window");

        let now = t0 + Duration::from_millis(16);
        hub.prepare(now);
        render(&mut hub, ROOT, 2, None);
        render(&mut hub, MESSAGES, 2, None);
        assert!(!hub.media_playing(true), "muted and scrolled away");
        hub.muted = false;
        hub.volume = 0.5;
        assert!(hub.media_playing(true), "heard while scrolled away");
        assert!(hub.media_playing(false), "heard in a hidden window");

        hub.play_or_toggle("att:1", now);
        assert!(!hub.media_playing(true), "paused");
    }

    /// The render reads the signal before it ticks the players: a player built in the main view's own tree (no cached
    /// region) is still shown then, as the latest frame drew it.
    #[test]
    fn a_player_of_the_main_view_counts_until_the_next_frame_is_built() {
        let mp4 = Arc::new(
            synthetic_mp4(64, 64, 10, &[[220, 40, 40], [40, 220, 40]], 1).expect("synthetic mp4"),
        );
        let src = "https://example.test/root.mp4";
        let mut hub = VideoHub::new();
        hub.building_view = || None;
        hub.view_frame = fake_view_frame;
        hub.seed_bytes(src, mp4);
        let t0 = Instant::now();
        hub.prepare(t0);
        hub.ensure_entry("att:1", src, (64, 64), false);
        hub.play_or_toggle("att:1", t0);
        hub.muted = true;
        // The next render: the signal is read first, then the players are ticked and built again.
        assert!(hub.media_playing(true));
        assert!(!hub.media_playing(false), "muted in a hidden window");
        hub.prepare(t0 + Duration::from_millis(16));
        hub.ensure_entry("att:1", src, (64, 64), false);
        hub.muted = true;
        assert!(hub.media_playing(true));
    }

    /// Built in the main view's own tree (no cached region: the default), a player is shown when the latest frame
    /// built it, as every frame builds that tree again.
    #[test]
    fn a_player_in_the_main_views_tree_is_shown_when_the_latest_frame_built_it() {
        let mut hub = VideoHub::new();
        hub.building_view = || None;
        hub.view_frame = fake_view_frame;
        hub.prepare(Instant::now());
        hub.ensure_entry("att:2", "https://example.test/main.mp4", (64, 64), false);
        assert_eq!(hub.shown_entries().count(), 1);
        // The next frame scrolled it away.
        hub.prepare(Instant::now());
        assert_eq!(hub.shown_entries().count(), 0);
        // Built again.
        hub.ensure_entry("att:2", "https://example.test/main.mp4", (64, 64), false);
        assert_eq!(hub.shown_entries().count(), 1);
    }

    static VOLUME_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn volume_popout_honors_150ms_leave_grace_and_persists_slider() {
        let _guard = VOLUME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut hub = VideoHub::new();
        hub.ensure_entry("k2", "https://example.test/v2.mp4", (320, 180), false);
        let t0 = Instant::now();
        {
            let entry = hub.entries.get_mut("k2").unwrap();
            entry.volume_hover_btn = true;
            VideoHub::schedule_volume_hide(entry, t0);
        }
        assert!(hub.is_volume_open("k2", hub.entries.get("k2").unwrap(), t0));

        {
            let entry = hub.entries.get_mut("k2").unwrap();
            entry.volume_hover_btn = false;
            VideoHub::schedule_volume_hide(entry, t0);
        }
        let entry = hub.entries.get("k2").unwrap();
        assert!(hub.is_volume_open("k2", entry, t0 + Duration::from_millis(100)));
        assert!(!hub.is_volume_open("k2", entry, t0 + Duration::from_millis(200)));

        hub.set_slider_volume(50.0);
        assert!(!hub.muted);
        assert!(hub.volume > 0.0 && hub.volume < 1.0);
        hub.set_slider_volume(100.0);
        assert!((hub.volume - 1.0).abs() < 1e-4);
        assert!((volume_to_slider(hub.volume * 100.0) - 100.0).abs() < 1e-3);
        hub.toggle_mute();
        assert!(hub.muted);
        // Restore unmuted default so sibling in-process tests start clean.
        hub.toggle_mute();
        assert!(!hub.muted);
    }

    #[test]
    fn volume_and_mute_sync_between_video_and_voice_hubs() {
        let _guard = VOLUME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut video = VideoHub::new();
        let mut voice = super::super::voice_message::Hub::new();
        video.set_slider_volume(40.0);
        let expected = video.volume;
        assert!(!video.muted && expected > 0.0);

        voice.sync_stored_volume();
        assert!((voice.volume - expected).abs() < 1e-6);
        assert!(!voice.muted);

        voice.toggle_mute();
        assert!(voice.muted);
        video.ensure_entry(
            "sync-test",
            "https://example.test/sync.mp4",
            (320, 180),
            false,
        );
        assert!(video.muted);

        video.set_slider_volume(0.0);
        assert!(video.muted);
        voice.toggle_mute();
        assert!(!voice.muted);
        assert!((voice.volume - expected).abs() < 1e-5);
        video.ensure_entry(
            "sync-test",
            "https://example.test/sync.mp4",
            (320, 180),
            false,
        );
        assert!(!video.muted);
        assert!((video.volume - expected).abs() < 1e-5);
    }

    #[test]
    fn a_scrub_drag_seeks_live_follows_the_pointer_off_the_bar_and_resumes_on_release() {
        let mp4 = Arc::new(
            synthetic_mp4(64, 64, 10, &[[220, 40, 40], [40, 220, 40]], 1).expect("synthetic mp4"),
        );
        let mut hub = VideoHub::new();
        hub.seed_bytes("https://example.test/drag.mp4", mp4);
        hub.ensure_entry("att:drag", "https://example.test/drag.mp4", (64, 64), true);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let entry = hub.entries.get_mut("att:drag").expect("entry");
            entry.tick = entry.player.tick();
            if entry.effective_duration().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let duration = hub.entries["att:drag"]
            .effective_duration()
            .expect("the length is known");
        // The bar is 200 px wide from x = 100.
        hub.entries.get_mut("att:drag").expect("entry").scrub_bounds =
            Bounds::new(point(px(100.), px(0.)), size(px(200.), px(6.)));
        assert!(hub.entries["att:drag"].player.playing());

        hub.start_scrub("att:drag", px(150.));
        let entry = &hub.entries["att:drag"];
        // The element pauses under the drag, but the player keeps its Pause button (`state.playing`).
        assert!(!entry.player.playing());
        assert!(
            hub.scrub_drag
                .as_ref()
                .is_some_and(|drag| drag.resume_after)
        );
        assert!((entry.player.tick_position() - 0.25 * duration).abs() < 1e-6);

        // The pointer leaves the bar and the player: the time keeps following it, clamped to the ends.
        assert!(hub.drag_scrub_to(px(250.)));
        assert!((hub.entries["att:drag"].player.tick_position() - 0.75 * duration).abs() < 1e-6);
        assert!(hub.drag_scrub_to(px(900.)));
        assert!((hub.entries["att:drag"].player.tick_position() - duration).abs() < 1e-6);
        assert!(hub.drag_scrub_to(px(-40.)));
        assert!(hub.entries["att:drag"].player.tick_position().abs() < 1e-6);
        assert!(hub.controls_visible("att:drag", &hub.entries["att:drag"], false, Instant::now()));

        hub.end_scrub();
        assert!(hub.scrub_drag.is_none());
        assert!(hub.entries["att:drag"].player.playing());
        // Without a drag a move does nothing.
        assert!(!hub.drag_scrub_to(px(200.)));
    }

    #[test]
    fn video_hub_scrub_seek_and_release_drains_gpu_textures() {
        let mp4 = Arc::new(
            synthetic_mp4(
                64,
                64,
                3,
                &[
                    [200, 40, 40],
                    [200, 40, 40],
                    [200, 40, 40],
                    [40, 200, 40],
                    [40, 200, 40],
                    [40, 200, 40],
                ],
                3,
            )
            .expect("synthetic mp4"),
        );
        let mut hub = VideoHub::new();
        hub.seed_bytes("https://example.test/scrub.mp4", mp4.clone());
        hub.seed_bytes("https://example.test/scrub2.mp4", mp4);
        hub.ensure_entry("lb:att:1", "https://example.test/scrub.mp4", (64, 64), true);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Some(entry) = hub.entries.get_mut("lb:att:1") {
                entry.tick = entry.player.tick();
                if matches!(entry.tick.status, LoadStatus::Ready) && entry.tick.frame.is_some() {
                    ready = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready, "player should decode initial frame");

        if let Some(entry) = hub.entries.get_mut("lb:att:1") {
            entry.player.pause();
            entry.player.seek(1.0);
        }
        let seek_deadline = Instant::now() + Duration::from_secs(3);
        let mut seek_frame = false;
        while Instant::now() < seek_deadline {
            if let Some(entry) = hub.entries.get_mut("lb:att:1") {
                entry.tick = entry.player.tick();
                if entry.tick.frame.is_some() {
                    seek_frame = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(seek_frame, "seek should decode keyframe");

        // Replacing `src` on an active key must queue the prior player's GPU frames for drop.
        hub.ensure_entry(
            "lb:att:1",
            "https://example.test/scrub2.mp4",
            (64, 64),
            true,
        );
        let (retired_swap, retired_swap_surfaces, _, _) = hub.prepare(Instant::now());
        assert!(
            !retired_swap.is_empty() || !retired_swap_surfaces.is_empty(),
            "replacing src on an entry must drain its prior GPU textures or NV12 surfaces"
        );

        let swap_deadline = Instant::now() + Duration::from_secs(3);
        let mut swap_ready = false;
        while Instant::now() < swap_deadline {
            if let Some(entry) = hub.entries.get_mut("lb:att:1") {
                entry.tick = entry.player.tick();
                if matches!(entry.tick.status, LoadStatus::Ready) && entry.tick.frame.is_some() {
                    swap_ready = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(swap_ready, "replacement player should decode initial frame");

        let (retired, retired_surfaces) = hub.release_prefix("lb:");
        assert!(
            !retired.is_empty() || !retired_surfaces.is_empty(),
            "releasing player must yield its GPU frames or NV12 surfaces"
        );
        assert!(hub.entries.is_empty());
    }

    #[test]
    fn lightbox_items_include_video_attachments_and_proxied_embeds_only() {
        let message = dc_state::Message::from_value(&serde_json::json!({
            "id": "1400000000000005001",
            "channel_id": "1",
            "type": 0,
            "content": "",
            "timestamp": "2026-11-13T08:28:00+00:00",
            "author": {"id": "1", "username": "ada"},
            "attachments": [{
                "id": "10",
                "filename": "clip.mp4",
                "size": 1234,
                "url": "https://cdn.example/clip.mp4",
                "proxy_url": "https://media.example/clip.mp4",
                "width": 640,
                "height": 360
            }],
            "embeds": [
                {
                    "type": "video",
                    "url": "https://fxtwitter.com/example/status/1",
                    "video": {
                        "url": "https://video.example/fx.mp4",
                        "proxy_url": "https://media.example/fx.mp4",
                        "width": 640,
                        "height": 360
                    }
                },
                {
                    "type": "video",
                    "url": "https://www.youtube.com/watch?v=1",
                    "video": {
                        "url": "https://www.youtube.com/embed/1",
                        "width": 640,
                        "height": 360
                    }
                }
            ]
        }))
        .unwrap();
        let items = super::super::lightbox::items_of(&message);
        assert_eq!(items.len(), 2);
        assert!(items[0].is_video);
        assert_eq!(
            items[0].video_src.as_deref(),
            Some("https://media.example/clip.mp4")
        );
        assert!(items[1].is_video);
        assert_eq!(
            items[1].video_src.as_deref(),
            Some("https://media.example/fx.mp4")
        );
    }

    #[test]
    fn player_design_tokens_resolve_in_midnight_and_dark() {
        use dc_tokens::Theme;
        for token in [
            "--white",
            "--interactive-text-default",
            "--interactive-background-hover",
            "--interactive-text-hover",
            "--text-feedback-critical",
            "--background-surface-high",
            "--border-subtle",
            "--text-default",
            "--brand-500",
            "--interactive-text-active",
            "--background-surface-higher",
            "--primary-300",
        ] {
            assert!(Theme::Midnight.has(token), "Midnight missing {token}");
            assert!(Theme::Dark.has(token), "Dark missing {token}");
        }
    }

    #[test]
    fn failed_video_hides_stuck_controls_and_formats_error_detail() {
        let mut hub = VideoHub::new();
        hub.seed_bytes(
            "https://example.test/broken.mp4",
            Arc::new(b"not a valid video".to_vec()),
        );
        hub.ensure_entry("bad", "https://example.test/broken.mp4", (320, 180), true);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut failed = false;
        while Instant::now() < deadline {
            let entry = hub.entries.get_mut("bad").expect("entry");
            entry.tick = entry.player.tick();
            if matches!(entry.tick.status, LoadStatus::Failed(_)) {
                failed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(failed, "broken video should enter Failed state");
        let entry = hub.entries.get("bad").expect("entry");
        assert!(!entry.tick.playing);
        assert!(
            !hub.controls_visible("bad", entry, false, Instant::now()),
            "failed video must not show a stuck control bar"
        );
        assert_eq!(
            error_overlay_detail("unsupported codec (HEVC) in MP4"),
            "Unsupported video codec (HEVC)."
        );
        assert_eq!(
            error_overlay_detail("container error (x): no moov box"),
            "This video format is not supported or the file is corrupt."
        );
        assert_eq!(
            error_overlay_detail("decoder error (AV1): no frames"),
            "Unable to decode this video stream."
        );
        assert_eq!(
            error_overlay_detail("HTTP 404"),
            "Could not load the video file."
        );
    }

    #[test]
    fn channel_switch_release_inline_clears_drags_and_rotates_engine_key() {
        let palette = [[230, 30, 30], [30, 220, 30], [30, 80, 235], [235, 200, 30]];
        let mp4 = Arc::new(crate::video_vod::synthetic_mp4(64, 48, 2, &palette, 2).unwrap());
        let src = "https://example.invalid/switch.mp4";
        let key = "attachment:switch-1";

        let mut hub = VideoHub::new();
        hub.seed_bytes(src, mp4.clone());
        hub.ensure_entry(key, src, (64, 48), false);
        let first_engine_key = hub.entries[key].player.engine_key().to_owned();

        let t0 = Instant::now();
        hub.play_or_toggle(key, t0);
        assert!(hub.entries[key].has_clicked_play);
        assert!(hub.entries[key].tick.playing);
        hub.scrub_drag = Some(ScrubDrag {
            key: key.to_owned(),
            fraction: 0.4,
            resume_after: true,
        });
        hub.volume_drag = Some(key.to_owned());

        hub.release_inline();
        assert!(hub.scrub_drag.is_none());
        assert!(hub.volume_drag.is_none());
        assert!(!hub.entries.contains_key(key));

        // Returning to the channel mounts a fresh Entry and player with a new instance key.
        hub.seed_bytes(src, mp4);
        hub.ensure_entry(key, src, (64, 48), false);
        let entry = &hub.entries[key];
        assert!(!entry.has_clicked_play);
        assert_eq!(entry.tick.position, 0.0);
        assert!(!entry.tick.ended);
        assert!(!entry.tick.playing);
        assert!(!hub.controls_visible(key, entry, false, Instant::now()));
        assert_ne!(entry.player.engine_key(), first_engine_key);
        hub.release_inline();
    }

    #[test]
    fn ensure_entry_keeps_player_when_only_signature_query_changes() {
        let palette = [[230, 30, 30], [30, 220, 30], [30, 80, 235], [235, 200, 30]];
        let mp4 = Arc::new(crate::video_vod::synthetic_mp4(64, 48, 2, &palette, 2).unwrap());
        let src_a = "https://cdn.discordapp.com/attachments/1/2/clip.mp4?ex=1111&is=2222&hm=aaaa";
        let src_b = "https://cdn.discordapp.com/attachments/1/2/clip.mp4?ex=3333&is=4444&hm=bbbb";
        let other = "https://cdn.discordapp.com/attachments/1/2/other.mp4?ex=3333&is=4444&hm=bbbb";
        let key = "attachment:sig-1";

        let mut hub = VideoHub::new();
        hub.seed_bytes(src_a, mp4.clone());
        hub.ensure_entry(key, src_a, (64, 48), false);
        let engine_a = hub.entries[key].player.engine_key().to_owned();

        hub.seed_bytes(src_b, mp4.clone());
        hub.ensure_entry(key, src_b, (64, 48), false);
        assert_eq!(hub.entries[key].player.engine_key(), engine_a);
        assert_eq!(hub.entries[key].src, src_b);

        hub.seed_bytes(other, mp4);
        hub.ensure_entry(key, other, (64, 48), false);
        assert_ne!(hub.entries[key].player.engine_key(), engine_a);
        hub.release_inline();
    }

    #[test]
    fn video_hub_releases_idle_paused_workers_and_respects_exclusions() {
        let palette = [
            [230, 30, 30],
            [230, 30, 30],
            [30, 220, 30],
            [30, 220, 30],
            [30, 80, 235],
            [30, 80, 235],
        ];
        let mp4 = Arc::new(synthetic_mp4(64, 48, 2, &palette, 2).expect("synthetic mp4"));
        let mut hub = VideoHub::new();

        let wait_entry = |hub: &mut VideoHub, key: &str| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if let Some(entry) = hub.entries.get_mut(key) {
                    entry.tick = entry.player.tick();
                    if matches!(entry.tick.status, LoadStatus::Ready) && entry.tick.frame.is_some()
                    {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("entry {key} did not reach ready frame");
        };

        let keys = [
            ("att:idle", "https://example.test/idle.mp4"),
            ("att:playing", "https://example.test/playing.mp4"),
            ("att:fs", "https://example.test/fs.mp4"),
            ("lb:att:box", "https://example.test/box.mp4"),
            ("att:pip", "https://example.test/pip.mp4"),
            ("att:scrub", "https://example.test/scrub.mp4"),
        ];
        for (key, src) in keys {
            hub.seed_bytes(src, mp4.clone());
            hub.ensure_entry(key, src, (64, 48), true);
            wait_entry(&mut hub, key);
        }
        // Extra unreferenced preloaded blob must be evicted when idle sweep runs.
        hub.seed_bytes("https://example.test/orphan.mp4", mp4);

        let base = Instant::now();
        // Pause all except `att:playing`, seek `att:idle` to 1.0 s so position retention is verified.
        for (key, _) in keys {
            if key == "att:playing" {
                let (vol, muted) = (hub.volume, hub.muted);
                let entry = hub.entries.get_mut(key).unwrap();
                if !entry.player.playing() {
                    entry.player.play(vol, muted);
                }
                entry.paused_since = None;
                continue;
            }
            let entry = hub.entries.get_mut(key).unwrap();
            entry.player.pause();
            if key == "att:idle" {
                entry.player.seek(1.0);
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    entry.tick = entry.player.tick();
                    if entry.tick.frame.is_some() && (entry.tick.position - 1.0).abs() < 1e-6 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            entry.paused_since = Some(base);
        }
        hub.fullscreen = Some(FullscreenVideo {
            key: "att:fs".to_owned(),
            src: "https://example.test/fs.mp4".to_owned(),
            aspect_size: (64, 48),
            poster_key: None,
        });
        hub.scrub_drag = Some(ScrubDrag {
            key: "att:scrub".to_owned(),
            fraction: 0.25,
            resume_after: false,
        });

        // Before IDLE_PAUSED_RELEASE elapses, no worker is suspended (unreferenced preloaded entry is pruned).
        let (early, _, _) = hub.release_idle_paused(
            base + IDLE_PAUSED_RELEASE - Duration::from_secs(1),
            IDLE_PAUSED_RELEASE,
            true,
            Some("att:pip"),
        );
        assert_eq!(early, 0);
        assert!(hub.entries["att:idle"].player.has_worker());
        assert!(!hub.preloaded.contains_key("https://example.test/orphan.mp4"));

        // After IDLE_PAUSED_RELEASE, only `att:idle` suspends while preserving its frame & position.
        let (suspended, _, _) = hub.release_idle_paused(
            base + IDLE_PAUSED_RELEASE,
            IDLE_PAUSED_RELEASE,
            true,
            Some("att:pip"),
        );
        assert_eq!(suspended, 1);
        assert!(!hub.entries["att:idle"].player.has_worker());
        assert!(hub.entries["att:idle"].tick.frame.is_some());
        assert!((hub.entries["att:idle"].tick.position - 1.0).abs() < 1e-6);

        // Excluded entries keep their workers alive.
        assert!(hub.entries["att:playing"].player.has_worker());
        assert!(hub.entries["att:fs"].player.has_worker());
        assert!(hub.entries["lb:att:box"].player.has_worker());
        assert!(hub.entries["att:pip"].player.has_worker());
        assert!(hub.entries["att:scrub"].player.has_worker());

        // Once lightbox closes, the paused `lb:` worker suspends cleanly as well.
        let (lb_suspended, _, _) = hub.release_idle_paused(
            base + IDLE_PAUSED_RELEASE,
            IDLE_PAUSED_RELEASE,
            false,
            Some("att:pip"),
        );
        assert_eq!(lb_suspended, 1);
        assert!(!hub.entries["lb:att:box"].player.has_worker());
    }
}
