//! The app's side of the Clips engine (`crates/dc-clips`): the save keybind, the save itself with the official limits and
//! outcomes, the clips found in the storage folder, and the settings pushed to the recorder.
//!
//! Two sources feed the buffer: the stream's own encoder (Go Live) and, with no stream, the capture of the visible
//! game's window (`crate::clips_capture`, the decoupled branch of `yd`). Auto clips are not here; the gallery, the
//! editor and the toast are in `ui::clips`. What follows module 489496 `yd` (the save), module 419490 (the store's counters and its handling of
//! `CLIPS_SAVE_CLIP_*` and `CLIPS_LOAD_DIRECTORY_SUCCESS`) and module 596339 (the keybind).
use super::*;
#[cfg(windows)]
use crate::net::Update;
use dc_clips::{Clip, ClipMetadata, SnapshotError, SourceInfo};
use dc_voice::sound::Output;
use std::collections::BTreeMap;
use std::time::Duration;

/// `getIsAtMaxSaveClipOperations`: the counter at which a new save is refused.
pub(super) const MAX_SAVES_IN_FLIGHT: u32 = 15;
/// `ut`: how long a save may run before `CLIPS_SAVE_CLIP_TIMEOUT` is dispatched.
const SAVE_TIMEOUT: Duration = Duration::from_millis(60_000);
/// The volume of `clip_save` and `clip_error` (`Ak("clip_save", .5)`).
const SAVE_SOUND_VOLUME: f32 = 0.5;
/// How many lines of the engine's own trace are kept, for the harness.
const TRACE_LINES: usize = 64;

/// `R.RC`: why a save did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum NoOp {
    MaxConcurrentSaves,
    NoEligibleSource,
    BufferWarmingUp,
    RecordingNotReady,
}

impl NoOp {
    pub(in crate::ui) fn code(self) -> &'static str {
        match self {
            NoOp::MaxConcurrentSaves => "max_concurrent_saves",
            NoOp::NoEligibleSource => "no_eligible_source",
            NoOp::BufferWarmingUp => "buffer_warming_up",
            NoOp::RecordingNotReady => "recording_not_ready",
        }
    }
}

/// What pressing the keybind came to at once; the save itself finishes later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum SaveStart {
    Started,
    NoOp(NoOp),
}

/// The engine's part of the Clips state: the store's non-persisted fields (`clips`, `newClipIds`, `hasClips`, the save
/// counter, `lastClipsError`), the keybind hook, and a short trace of what happened.
#[derive(Default)]
pub(in crate::ui) struct Engine {
    /// `m` in the store: every clip loaded from the folder or saved since, by id.
    pub clips: BTreeMap<String, Clip>,
    /// `newClipIds`.
    pub new_clip_ids: Vec<String>,
    pub has_clips: bool,
    /// `S`: saves started and not finished.
    pub in_flight: u32,
    /// `L`: the last engine error, shown in the entry points' tooltip.
    pub last_error: Option<String>,
    /// The account is listed for Clips (Nitro): the settings the recorder gets depend on it.
    listed: std::cell::Cell<bool>,
    #[cfg(windows)]
    hook: Option<dc_hotkey::Hook>,
    /// What the engine did, newest last: dispatches, sounds and the texts of the notifications.
    pub trace: Vec<String>,
    /// `getVisibleGame()` with its `windowHandle`: the game the decoupled path records.
    #[cfg(windows)]
    pub game: Option<crate::clips_capture::Game>,
    /// The running capture of that game.
    #[cfg(windows)]
    pub capture: Option<crate::clips_capture::GameCapture>,
    #[cfg(windows)]
    pub capture_starting: bool,
    /// What the capture runs with, so a change of the page's quality restarts it: height, frame rate, percent.
    #[cfg(windows)]
    pub capture_quality: Option<(u32, u32, u32)>,
    /// The one-second loop that keeps the capture in step with the game, the settings and the stream runs.
    pub ticking: bool,
    /// Set by the harness: the visible game is given by a script, and the scan does not replace it.
    pub test_game: bool,
    /// The Quick Bar state and picture cache (`ui::clips`).
    pub ui: crate::ui::clips::State,
    /// When the visible game became the visible one, and how long it is left alone before its window is captured.
    #[cfg(windows)]
    pub game_since: Option<std::time::Instant>,
    #[cfg(windows)]
    pub game_delay: Duration,
    /// When each running game's process was first detected (`RUNNING_GAMES_CHANGE` `added`), by pid.
    #[cfg(windows)]
    pub detected: std::collections::HashMap<u32, std::time::Instant>,
    /// Debounces brief visible-game flaps while an active capture is still alive.
    #[cfg(windows)]
    pub game_change_debounce: crate::clips_capture::GameChangeDebounce,
}

impl Engine {
    /// `setClipsRecordingEnabled` and `setClipBufferLength`: the recorder keeps the stream's last `clipsLength` while
    /// clipping is on for this account, and nothing otherwise.
    pub(super) fn configure(&self, settings: &ClipsSettings) {
        dc_clips::recorder().configure(
            settings.clips_enabled && self.listed.get(),
            settings.clips_length.millis(),
        );
    }

    fn note(&mut self, line: impl Into<String>) {
        let line = line.into();
        tracing::debug!("clips: {line}");
        self.trace.push(line);
        if self.trace.len() > TRACE_LINES {
            self.trace.remove(0);
        }
    }

    /// `CLIPS_LOAD_DIRECTORY_SUCCESS`: the loaded clips replace the known ones; `hasClips` follows.
    fn directory_loaded(&mut self, clips: Vec<Clip>) {
        self.clips = clips
            .into_iter()
            .filter(|clip| clip.meta.is_candidate != Some(true))
            .map(|clip| (clip.meta.id.clone(), clip))
            .collect();
        self.has_clips = !self.clips.is_empty();
    }

    /// `CLIPS_SAVE_CLIP`: the counter goes down, the clip is stored with its new-clip mark.
    fn clip_saved(&mut self, clip: Clip) {
        self.in_flight = self.in_flight.saturating_sub(1);
        if clip.meta.is_candidate != Some(true) {
            self.new_clip_ids.push(clip.meta.id.clone());
            self.clips.insert(clip.meta.id.clone(), clip);
            self.has_clips = true;
        }
    }
}

/// The wall clock in milliseconds since the Unix epoch.
fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// A data URL for the clip's first picture, made as the official client makes it when the engine returns none
/// (module 956050: the picture scaled to fit 640 x 360, JPEG at 0.9). Empty when the picture cannot be decoded (the
/// document allows an empty thumbnail).
fn thumbnail(first_unit: &[u8]) -> String {
    use base64::Engine as _;
    use image::{DynamicImage, RgbaImage, codecs::jpeg::JpegEncoder};
    let Some(picture) = crate::ui::clips::decode_keyframe(first_unit) else {
        return String::new();
    };
    let Some((width, height, rgba)) = dc_clips::preview::scaled_rgba_area(&picture, 640, 360)
    else {
        return String::new();
    };
    let Some(image) = RgbaImage::from_raw(width, height, rgba) else {
        return String::new();
    };
    let rgb = DynamicImage::ImageRgba8(image).to_rgb8();
    let mut jpeg = Vec::new();
    if JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .is_err()
    {
        return String::new();
    }
    format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(jpeg)
    )
}

/// What the save thread hands back.
struct Saved {
    clip: Clip,
}

enum SaveFailure {
    /// `buffer_warming_up`: no keyframe held yet.
    WarmingUp,
    Error(String),
}

/// Cuts the window, populates speaking participants/timeline/auto-clip metadata, makes the thumbnail,
/// and writes the file. Runs off the interface thread.
fn run_save(
    dir: PathBuf,
    mut meta: ClipMetadata,
    auto_trigger: Option<dc_clips::AutoClipTrigger>,
) -> Result<Saved, SaveFailure> {
    let snapshot = match dc_clips::recorder().snapshot() {
        Ok(snapshot) => snapshot,
        Err(SnapshotError::WarmingUp) => return Err(SaveFailure::WarmingUp),
        Err(other) => return Err(SaveFailure::Error(other.to_string())),
    };
    meta.application_name = snapshot.source.name.clone();
    meta.application_id = snapshot.source.application_id.clone();
    // Union existing participants (`[me]`) with everyone who spoke or contributed a voice track.
    for uid in &snapshot.speaking_users {
        let id_str = uid.to_string();
        if !meta.users.contains(&id_str) {
            meta.users.push(id_str);
        }
    }
    // Prepend speaking transitions and anchor `decision.timestamp = snapshot.end_ms` so the
    // speaking overlay aligns exactly with `[snapshot.start_ms, snapshot.end_ms]`.
    let mut timeline = snapshot.speaking_timeline.clone();
    if let Some(trigger) = auto_trigger {
        meta.clip_method = "auto".to_owned();
        let decision = trigger.decision_json(snapshot.end_ms);
        timeline.push(decision.clone());
        meta.decision = Some(decision);
        meta.audio_events = Some(trigger.audio_events_json(snapshot.start_ms, snapshot.duration_ms));
        let duration_s = snapshot.duration_ms as f64 / 1000.0;
        let start_s = trigger.trim_start_ms.saturating_sub(snapshot.start_ms) as f64 / 1000.0;
        let end_s = (trigger.trim_end_ms.saturating_sub(snapshot.start_ms) as f64 / 1000.0)
            .min(duration_s);
        if end_s >= start_s + 5.0 && (start_s > 0.5 || end_s + 0.5 < duration_s) {
            meta.edit_metadata = Some(serde_json::json!({
                "start": start_s,
                "end": end_s,
                "applicationAudio": true,
                "voiceAudio": true,
                "soundboardAudio": true,
                "crop": {"preset": "original"},
            }));
        }
    } else {
        let signal = serde_json::json!({"type": "manual"});
        let decision = serde_json::json!({"signal": signal, "timestamp": snapshot.end_ms});
        timeline.push(decision.clone());
        meta.decision = Some(decision);
    }
    meta.timeline = timeline;
    meta.thumbnail = thumbnail(&snapshot.first_keyframe);
    let path = dir.join(dc_clips::file_name(&meta.application_name, &meta.id));
    let size = snapshot
        .write(&path, &mut meta)
        .map_err(|error| SaveFailure::Error(format!("could not write the clip: {error}")))?;
    Ok(Saved {
        clip: Clip {
            meta,
            filepath: path,
            size_bytes: size,
        },
    })
}

impl Root {
    /// Whether Nitro Tier 2 Auto Clipping is active for this account.
    pub(in crate::ui) fn clips_autoclip_active(&self) -> bool {
        self.stores.account.premium_type == Some(2)
            && self.clips_enabled()
            && self
                .clips
                .store
                .settings
                .enable_autoclipping
                .unwrap_or(false)
    }

    /// The account's tier decides whether the recorder may keep anything; it is read where it can change (the
    /// connection opening, a stream starting, a setting changing).
    pub(in crate::ui) fn clips_sync_engine(&mut self) {
        self.clips.engine.listed.set(self.clips_listed());
        self.clips.engine.configure(&self.clips.store.settings);
        dc_clips::recorder().set_autoclip_enabled(self.clips_autoclip_active());
    }

    /// The game the decoupled path records changed (`getVisibleGame()`): `None` when there is none or it has no window.
    #[cfg(windows)]
    pub(in crate::ui) fn clips_game_changed(
        &mut self,
        game: Option<crate::clips_capture::Game>,
        cx: &mut Context<Self>,
    ) {
        if self.clips.engine.game != game {
            let same_target = match (&self.clips.engine.game, &game) {
                (Some(prev), Some(next)) => prev.same_target(next),
                _ => false,
            };
            if same_target {
                if let Some(ref next) = game {
                    if let Some(capture) = self.clips.engine.capture.as_mut()
                        && capture.game.same_target(next)
                    {
                        capture.game.name = next.name.clone();
                        capture.game.application_id = next.application_id.clone();
                        dc_clips::recorder().update_source(SourceInfo {
                            name: next.name.clone(),
                            application_id: next.application_id.clone(),
                        });
                    }
                    self.clips.engine.game = game;
                }
            } else {
                // A game newly added to the running list waits 30 s from its detection before its window is captured;
                // one that was already running starts at once (module 516130). A test game does not wait.
                let new_process = self.clips.engine.game.as_ref().map(|game| game.pid)
                    != game.as_ref().map(|game| game.pid);
                if new_process {
                    let now = std::time::Instant::now();
                    self.clips.engine.game_since = Some(
                        game.as_ref()
                            .and_then(|game| self.clips.engine.detected.get(&game.pid).copied())
                            .unwrap_or(now),
                    );
                    self.clips.engine.game_delay = if self.clips.engine.test_game {
                        Duration::ZERO
                    } else {
                        crate::clips_capture::NEW_GAME_DELAY
                    };
                }
                self.clips.engine.note(match &game {
                    Some(game) => format!(
                        "visible game {} pid {} window {:#x}",
                        game.name, game.pid, game.window
                    ),
                    None => "visible game none".to_owned(),
                });
                // `CLIPS_SESSION_STOP` / `CLIPS_SESSION_START` (module 516130): the game that was running offers its
                // clips, and a session that starts with no game before it closes the panel.
                let previous = self.clips.engine.game.take();
                match previous.and_then(|previous| {
                    crate::ui::clips::clip_session_key(
                        previous.application_id.as_deref(),
                        &previous.name,
                    )
                }) {
                    Some(id) => self.clips_session_stop(Some(id), cx),
                    None => self.clips_session_start(cx),
                }
                self.clips.engine.game = game;
            }
        }
        self.clips_ensure_ticking(cx);
        self.clips_sync_capture(cx);
    }

    /// Starts the one-second loop once.
    pub(in crate::ui) fn clips_ensure_ticking(&mut self, cx: &mut Context<Self>) {
        if self.clips.engine.ticking {
            return;
        }
        self.clips.engine.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update(cx, |this, cx| {
                        #[cfg(windows)]
                        this.clips_sync_capture(cx);
                        this.clips_poll_autoclip(cx);
                        this.clips_ui_tick(cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// The decoupled path (module 489496 `yd`, `B = U && x && k`): while Enable Clipping is on, a visible game has a
    /// window and no stream of ours feeds the buffer, the game's window is captured with the page's quality. It stops
    /// when the game goes, Clipping is turned off, a stream takes the buffer (its sender feeds the same clips: one
    /// capture serves both) or the quality changes (it restarts).
    #[cfg(windows)]
    pub(in crate::ui) fn clips_sync_capture(&mut self, cx: &mut Context<Self>) {
        self.clips_sync_engine();
        let quality = &self.clips.store.settings.clips_quality;
        let wanted_quality = (
            quality.resolution.height() as u32,
            quality.frame_rate.fps() as u32,
            quality.bitrate_percent as u32,
        );
        let location = self.clips.store.settings.storage_location.clone();
        let location_set = !location.is_empty() && location != DEFAULT_LOCATION;
        let enabled = self.clips_enabled();
        let own_stream = self.own_stream_active() && dc_clips::recorder().is_stream_attached();
        let engine = &mut self.clips.engine;
        if !engine.test_game
            && let Some(current) = engine.game.as_mut()
            && let Some(fresh) = dc_detect::main_window(current.pid)
        {
            current.window = fresh;
        }
        let now = std::time::Instant::now();
        let game = engine.game.clone();
        let ended = engine.capture.as_ref().and_then(|capture| capture.ended());
        let planned_game = engine.game_change_debounce.resolve(
            engine.capture.as_ref().map(|capture| &capture.game),
            ended.is_some(),
            game.as_ref(),
            now,
        );
        let plan = crate::clips_capture::plan(&crate::clips_capture::Situation {
            enabled,
            own_stream,
            location_set,
            game: planned_game,
            game_age: crate::clips_capture::game_age(engine.game_since, now),
            delay: engine.game_delay,
            quality: wanted_quality,
            running: engine
                .capture
                .as_ref()
                .zip(engine.capture_quality)
                .map(|(capture, quality)| (&capture.game, quality, ended)),
            starting: engine.capture_starting,
            exclusive_fullscreen: !engine.test_game
                && planned_game
                    .is_some_and(|game| crate::clips_capture::exclusive_fullscreen(game.window)),
        });
        let mut capture_stopped = false;
        if let Some(why) = plan.stop
            && let Some(capture) = engine.capture.take()
        {
            engine.game_change_debounce.clear();
            let (captured, encoded) = capture.counts();
            let line = format!(
                "clip buffer stopped for {}: {why} ({captured} pictures captured, {encoded} encoded)",
                capture.game.name
            );
            tracing::info!("{line}");
            engine.note(line);
            drop(capture);
            capture_stopped = true;
        }
        if let Some(capture) = engine.capture.as_mut() {
            if let Some(latest) = game.as_ref()
                && capture.game.same_target(latest)
                && (capture.game.name != latest.name
                    || capture.game.application_id != latest.application_id)
            {
                capture.game.name = latest.name.clone();
                capture.game.application_id = latest.application_id.clone();
                dc_clips::recorder().update_source(SourceInfo {
                    name: latest.name.clone(),
                    application_id: latest.application_id.clone(),
                });
            }
            capture.tick_keyframe();
        }
        if capture_stopped {
            self.update_power_mode(cx);
        }
        if !plan.start {
            return;
        }
        let engine = &mut self.clips.engine;
        let Some(mut game) = game else { return };
        if !engine.test_game
            && let Some(fresh) = dc_detect::main_window(game.pid)
        {
            if let Some(current) = engine.game.as_mut() {
                current.window = fresh;
            }
            game.window = fresh;
        }
        engine.capture_starting = true;
        let (height, fps, percent) = wanted_quality;
        let started = game.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::clips_capture::GameCapture::start(started, height, fps, percent)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut started_ok = false;
                {
                    let engine = &mut this.clips.engine;
                    engine.capture_starting = false;
                    match result {
                        Ok(capture) => {
                            let line = format!(
                                "clip buffer started for {}: {}x{} at {} fps, {} b/s, encoder {}, game sound {}",
                                capture.game.name,
                                capture.settings.width,
                                capture.settings.height,
                                capture.settings.fps,
                                capture.settings.bitrate,
                                capture.backend(),
                                capture.audio_error.as_deref().unwrap_or("recorded")
                            );
                            tracing::info!("{line}");
                            engine.capture = Some(capture);
                            engine.capture_quality = Some((height, fps, percent));
                            engine.game_change_debounce.clear();
                            engine.last_error = None;
                            engine.note(line);
                            started_ok = true;
                        }
                        Err(error) => {
                            let line = format!("clip buffer could not start: {error}");
                            tracing::info!("{line}");
                            engine.note(line);
                            engine.last_error = Some(error);
                            // Try again in ten seconds, not every second.
                            engine.game_since = Some(std::time::Instant::now());
                            engine.game_delay = Duration::from_secs(10);
                        }
                    }
                }
                if started_ok {
                    this.clips_ensure_ticking(cx);
                    this.update_power_mode(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A stream of ours is about to start: the recorder learns what it shows (`sourceName`) and the settings are
    /// current.
    pub(in crate::ui) fn clips_stream_starting(
        &mut self,
        source_name: &str,
        source_id: dc_media::screen::SourceId,
    ) {
        self.clips_sync_engine();
        let application_id = match source_id {
            dc_media::screen::SourceId::Window(hwnd) => {
                #[cfg(windows)]
                {
                    self.clips
                        .engine
                        .game
                        .as_ref()
                        .filter(|game| {
                            game.window == hwnd || game.name.eq_ignore_ascii_case(source_name)
                        })
                        .and_then(|game| game.application_id.clone())
                        .or_else(|| {
                            self.detect
                                .store
                                .visible_running_games()
                                .into_iter()
                                .find(|game| {
                                    game.pid.is_some_and(|pid| {
                                        dc_detect::main_window(pid) == Some(hwnd)
                                    }) || game
                                        .name
                                        .as_deref()
                                        .is_some_and(|name| name.eq_ignore_ascii_case(source_name))
                                })
                                .and_then(|game| game.id.clone())
                        })
                }
                #[cfg(not(windows))]
                {
                    let _ = hwnd;
                    self.detect
                        .store
                        .visible_running_games()
                        .into_iter()
                        .find(|game| {
                            game.name
                                .as_deref()
                                .is_some_and(|name| name.eq_ignore_ascii_case(source_name))
                        })
                        .and_then(|game| game.id.clone())
                }
            }
            dc_media::screen::SourceId::Display(_) => None,
        };
        dc_clips::recorder().announce_source(SourceInfo {
            name: source_name.to_owned(),
            application_id,
        });
    }

    /// The connection opened: the engine is configured, the keybind watched, and the clips in the storage folder
    /// loaded (`Fb` in module 489496 runs at `CONNECTION_OPEN`).
    pub(in crate::ui) fn clips_connection_open(&mut self, cx: &mut Context<Self>) {
        self.clips_sync_engine();
        self.sync_clips_hook();
        self.clips_reload_directory(cx);
    }

    /// Loads the clips of `dir` into the library as the folder scan does, without saving it as the location.
    #[cfg(feature = "capture")]
    pub(super) fn clips_load_library(&mut self, dir: &Path) -> usize {
        let clips = dc_clips::load_directory(dir);
        let count = clips.len();
        self.clips.engine.directory_loaded(clips);
        count
    }

    /// `loadClipsDirectory(storageLocation)` and `CLIPS_LOAD_DIRECTORY_SUCCESS`. Does nothing while the location is
    /// still the unresolved default.
    pub(super) fn clips_reload_directory(&mut self, cx: &mut Context<Self>) {
        let location = self.clips.store.settings.storage_location.clone();
        if location == DEFAULT_LOCATION || location.is_empty() {
            return;
        }
        let dir = PathBuf::from(location);
        cx.spawn(async move |this, cx| {
            let scan = dir.clone();
            let clips = cx
                .background_executor()
                .spawn(async move { dc_clips::load_directory(&scan) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The folder may have changed while the scan ran.
                if Path::new(&this.clips.store.settings.storage_location) == dir.as_path() {
                    let count = clips.len();
                    this.clips.engine.directory_loaded(clips);
                    this.clips
                        .engine
                        .note(format!("CLIPS_LOAD_DIRECTORY_SUCCESS clips={count}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The system-wide `SAVE_CLIP` keybind (module 596339): watched while Enable Clipping is on, never in a capture run,
    /// and not while the keybind is being recorded. It fires on key down only.
    pub(in crate::ui) fn sync_clips_hook(&mut self) {
        let wanted = !storage::is_capture_run()
            && !self.clips.recording
            && self.clips_enabled()
            && !self.clips.keybind.is_empty();
        #[cfg(windows)]
        {
            if !wanted {
                if let Some(hook) = self.clips.engine.hook.take() {
                    hook.stop();
                }
                return;
            }
            let shortcut = self.clips.keybind.clone();
            match &self.clips.engine.hook {
                Some(hook) => hook.set_shortcut(shortcut),
                None => {
                    let updates = self.updates.clone();
                    match dc_hotkey::start(shortcut, move |down| {
                        if down {
                            let _ = updates.send(Update::ClipSaveKey);
                        }
                    }) {
                        Ok(hook) => {
                            hook.set_trigger_on_main(true);
                            self.clips.engine.hook = Some(hook);
                        }
                        Err(error) => tracing::warn!("clip keybind hook not started: {error}"),
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = wanted;
    }

    /// The keybind went down (`[H.hCu.SAVE_CLIP]`): ignored unless `T()` is true, then the manual signal and the save.
    pub(in crate::ui) fn clips_save_key(&mut self, cx: &mut Context<Self>) {
        if self.clips.recording || !self.clips_enabled() {
            return;
        }
        self.clips_save(cx);
    }

    /// `yd` for a manual clip on the Go Live path.
    pub(in crate::ui) fn clips_save(&mut self, cx: &mut Context<Self>) -> SaveStart {
        self.clips_sync_engine();
        let noop = |this: &mut Self, reason: NoOp| {
            this.clips
                .engine
                .note(format!("CLIPS_SAVE_CLIP_NO_OP reason={}", reason.code()));
            SaveStart::NoOp(reason)
        };
        if self.clips.engine.in_flight >= MAX_SAVES_IN_FLIGHT {
            return noop(self, NoOp::MaxConcurrentSaves);
        }
        // The native module is part of this client, so it is always loaded. A source: the account is clipping and
        // streaming (`F`), or clipping with a visible game whose window is being captured (`B`).
        let streaming = self.own_stream_active();
        #[cfg(windows)]
        let decoupled = self.clips.engine.game.is_some() && self.clips.engine.capture.is_some();
        #[cfg(not(windows))]
        let decoupled = false;
        if !self.clips_enabled() || !(streaming || decoupled) {
            return noop(self, NoOp::NoEligibleSource);
        }
        let recorder = dc_clips::recorder();
        if !recorder.has_source() || !recorder.is_ready() {
            return noop(self, NoOp::RecordingNotReady);
        }
        let location = self.clips.store.settings.storage_location.clone();
        if location == DEFAULT_LOCATION || location.is_empty() {
            self.clips.engine.last_error = Some("No storage location".to_owned());
            return noop(self, NoOp::NoEligibleSource);
        }
        // `CLIPS_SAVE_CLIP_START`, the `clip_save` sound for a manual clip, and the "Saving clip" notification.
        self.clips.engine.in_flight += 1;
        let sound = crate::sounds::play_with("clip_save", SAVE_SOUND_VOLUME, Output::Default);
        self.clips.engine.note(format!(
            "CLIPS_SAVE_CLIP_START clipType={} clipMethod=manual",
            if streaming { "streamer" } else { "decoupled" }
        ));
        self.clips.engine.note("sound clip_save volume=0.5");
        self.clips
            .engine
            .note("notification \"Saving clip\" (not drawn: no capture of it)");
        if !crate::storage::is_capture_run() {
            self.overlay_clip_notice("NBMK9m", cx);
        }
        let me = self
            .stores
            .current_user
            .as_ref()
            .map(|user| user.id.to_string())
            .into_iter()
            .collect::<Vec<_>>();
        let mut meta = ClipMetadata::new_manual(
            uuid::Uuid::new_v4().to_string(),
            epoch_ms(),
            String::new(),
            me,
        );
        let moment = dc_clips::now_ms();
        let signal = serde_json::json!({"type": "manual"});
        meta.timeline = vec![serde_json::json!({"signal": signal, "timestamp": moment})];
        meta.decision = Some(serde_json::json!({"signal": signal, "timestamp": moment}));
        if let Some(call) = &self.call {
            meta.channel_id = Some(call.channel.to_string());
            meta.guild_id = (call.guild != 0).then(|| call.guild.to_string());
        }
        let id = meta.id.clone();
        let dir = PathBuf::from(location);
        cx.spawn(async move |this, cx| {
            let watched = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { run_save(dir, meta, None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.clips_save_finished(&watched, result, Some(sound), false, cx);
            });
        })
        .detach();
        // The 60 second watchdog: `CLIPS_SAVE_CLIP_TIMEOUT` changes nothing but the record of it.
        let pending = self.clips.engine.in_flight;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_TIMEOUT).await;
            let _ = this.update(cx, |this, _| {
                if this.clips.engine.in_flight >= pending && pending > 0 {
                    this.clips
                        .engine
                        .note("CLIPS_SAVE_CLIP_TIMEOUT elapsedMs=60000");
                }
            });
        })
        .detach();
        cx.notify();
        SaveStart::Started
    }

    /// Polls the real-time Nitro Auto Clipping detector on the 1-second tick and triggers a silent save when due.
    fn clips_poll_autoclip(&mut self, cx: &mut Context<Self>) {
        if !self.clips_autoclip_active() || self.clips.engine.in_flight >= MAX_SAVES_IN_FLIGHT {
            return;
        }
        let Some(trigger) = dc_clips::recorder().take_due_autoclip() else {
            return;
        };
        self.clips_save_auto(trigger, cx);
    }

    /// Saves a Nitro Auto Clip silently (no shutter sound, smart-trimmed to the highlight moment) and
    /// enforces the configured `max_auto_clips` cap by pruning oldest unstarred auto clips.
    fn clips_save_auto(&mut self, trigger: dc_clips::AutoClipTrigger, cx: &mut Context<Self>) {
        let location = self.clips.store.settings.storage_location.clone();
        if location == DEFAULT_LOCATION || location.is_empty() {
            return;
        }
        self.clips.engine.in_flight += 1;
        let toast_msg = match trigger.kind {
            dc_clips::SignalKind::Shouting => "Auto Clip captured (Shouting)",
            dc_clips::SignalKind::Laughter => "Auto Clip captured (LOL)",
        };
        self.clips.engine.note(format!(
            "CLIPS_SAVE_CLIP_START clipMethod=auto signal={}",
            trigger.kind.as_str()
        ));
        let me = self
            .stores
            .current_user
            .as_ref()
            .map(|user| user.id.to_string())
            .into_iter()
            .collect::<Vec<_>>();
        let mut meta = ClipMetadata::new_manual(
            uuid::Uuid::new_v4().to_string(),
            epoch_ms(),
            String::new(),
            me,
        );
        meta.clip_method = "auto".to_owned();
        if let Some(call) = &self.call {
            meta.channel_id = Some(call.channel.to_string());
            meta.guild_id = (call.guild != 0).then(|| call.guild.to_string());
        }
        let id = meta.id.clone();
        let dir = PathBuf::from(location);
        let debug_toast = self.clips.store.settings.debug_tooltips_enabled;
        cx.spawn(async move |this, cx| {
            let watched = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { run_save(dir, meta, Some(trigger)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.clips_save_finished(&watched, result, None, true, cx);
                if debug_toast && !crate::storage::is_capture_run() {
                    this.show_app_toast(toast_msg, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Removes the oldest unstarred auto clips when the total auto-clip count exceeds `max_auto_clips`.
    fn clips_prune_auto_clips(&mut self, cx: &mut Context<Self>) {
        let limit = self.clips.store.settings.max_auto_clips as usize;
        if limit == 0 {
            return;
        }
        let mut auto_clips: Vec<(u64, String, PathBuf, bool)> = self
            .clips
            .engine
            .clips
            .values()
            .filter(|clip| clip.meta.clip_method == "auto")
            .map(|clip| {
                (
                    clip.meta.created_at,
                    clip.meta.id.clone(),
                    clip.filepath.clone(),
                    clip.meta.is_favorite.unwrap_or(false),
                )
            })
            .collect();
        if auto_clips.len() <= limit {
            return;
        }
        auto_clips.sort_by_key(|(created, _, _, _)| *created);
        let mut excess = auto_clips.len() - limit;
        for (_, id, path, fav) in auto_clips {
            if excess == 0 {
                break;
            }
            if fav {
                continue;
            }
            self.clips.engine.clips.remove(&id);
            self.clips.engine.new_clip_ids.retain(|new| *new != id);
            if let Some(Some(old)) = self.clips.engine.ui.pictures.borrow_mut().remove(&id) {
                cx.drop_image(old, None);
            }
            self.clips.engine.ui.thumb_fallback.borrow_mut().forget(&id);
            let _ = std::fs::remove_file(&path);
            excess -= 1;
        }
    }

    fn clips_save_finished(
        &mut self,
        id: &str,
        result: Result<Saved, SaveFailure>,
        sound: Option<dc_voice::sound::Handle>,
        is_auto: bool,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(Saved { clip }) => {
                self.clips.engine.note(format!(
                    "CLIPS_SAVE_CLIP id={id} file={} bytes={} lengthMs={}",
                    clip.filepath.display(),
                    clip.size_bytes,
                    clip.meta.length
                ));
                self.clips.engine.clip_saved(clip);
                if is_auto {
                    self.clips_prune_auto_clips(cx);
                } else {
                    self.clips_after_save(cx);
                    if !crate::storage::is_capture_run() {
                        self.show_success_toast("Clip saved".to_owned(), cx);
                    }
                }
            }
            Err(SaveFailure::WarmingUp) => {
                // A no-op that gives the counter back: the sound stops, nothing is shown.
                if let Some(sound) = sound {
                    sound.stop();
                }
                self.clips.engine.in_flight = self.clips.engine.in_flight.saturating_sub(1);
                self.clips.engine.note(format!(
                    "CLIPS_SAVE_CLIP_NO_OP reason={}",
                    NoOp::BufferWarmingUp.code()
                ));
                if !is_auto && !crate::storage::is_capture_run() {
                    self.show_app_toast("Clip buffer is still warming up", cx);
                }
            }
            Err(SaveFailure::Error(message)) => {
                // `CLIPS_SAVE_CLIP_ERROR`: the sound stops, `clip_error` plays, "Unable to save clip" is shown.
                if let Some(sound) = sound {
                    sound.stop();
                }
                self.clips.engine.in_flight = self.clips.engine.in_flight.saturating_sub(1);
                self.clips
                    .engine
                    .note(format!("CLIPS_SAVE_CLIP_ERROR {message}"));
                if !is_auto {
                    crate::sounds::play_with("clip_error", SAVE_SOUND_VOLUME, Output::Default);
                    self.clips.engine.note("sound clip_error volume=0.5");
                    self.clips
                        .engine
                        .note("notification \"Unable to save clip\" (not drawn: no capture of it)");
                    if !crate::storage::is_capture_run() {
                        self.show_app_toast("Unable to save clip", cx);
                        self.overlay_clip_notice("1ZbZuh", cx);
                    }
                    self.clips.engine.last_error = Some(message);
                }
            }
        }
        cx.notify();
    }

    /// The harness's `clips status`.
    #[cfg(feature = "capture")]
    pub(super) fn clips_status_line(&self) -> String {
        let engine = &self.clips.engine;
        let recorder = dc_clips::recorder();
        let (video, application, voice) = recorder.held();
        format!(
            "enabled {} source {} ready {} held video {} B, audio packets {}/{} in_flight {} clips {} new {:?} has_clips {} last_error {:?}\n{}",
            recorder.is_enabled(),
            recorder.has_source(),
            recorder.is_ready(),
            video,
            application,
            voice,
            engine.in_flight,
            engine.clips.len(),
            engine.new_clip_ids,
            engine.has_clips,
            engine.last_error,
            engine.trace.join("\n")
        )
    }

    /// The harness's `clips list`: what the store knows of each clip.
    #[cfg(feature = "capture")]
    pub(super) fn clips_list_line(&self) -> String {
        let mut lines = Vec::new();
        for clip in self.clips.engine.clips.values() {
            lines.push(format!(
                "{} {} {} bytes length {} ms app {:?} method {} new {}",
                clip.meta.id,
                clip.filepath.display(),
                clip.size_bytes,
                clip.meta.length,
                clip.meta.application_name,
                clip.meta.clip_method,
                self.clips.engine.new_clip_ids.contains(&clip.meta.id)
            ));
        }
        if lines.is_empty() {
            "no clips".to_owned()
        } else {
            lines.join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: &str, candidate: bool) -> Clip {
        let mut meta = ClipMetadata::new_manual(id.into(), 1, "G".into(), vec![]);
        meta.is_candidate = Some(candidate);
        Clip {
            meta,
            filepath: PathBuf::from(format!("{id}.mp4")),
            size_bytes: 10,
        }
    }

    #[test]
    fn the_save_counter_and_the_new_clip_mark_follow_the_store() {
        let mut engine = Engine {
            in_flight: 2,
            ..Engine::default()
        };
        engine.clip_saved(clip("a", false));
        assert_eq!(engine.in_flight, 1);
        assert_eq!(engine.new_clip_ids, ["a"]);
        assert!(engine.has_clips);
        // A candidate frees a slot but is neither stored nor marked.
        engine.clip_saved(clip("b", true));
        assert_eq!(engine.in_flight, 0);
        assert_eq!(engine.clips.len(), 1);
        // The counter never goes below zero.
        engine.clip_saved(clip("c", false));
        assert_eq!(engine.in_flight, 0);
    }

    #[test]
    fn a_loaded_directory_replaces_the_clips_but_keeps_the_new_marks() {
        let mut engine = Engine::default();
        engine.clip_saved(clip("old", false));
        engine.directory_loaded(vec![clip("x", false), clip("y", true)]);
        assert_eq!(engine.clips.keys().collect::<Vec<_>>(), ["x"]);
        assert!(engine.has_clips);
        assert_eq!(engine.new_clip_ids, ["old"]);
        engine.directory_loaded(Vec::new());
        assert!(!engine.has_clips);
    }

    #[test]
    fn the_limits_are_the_official_ones() {
        assert_eq!(MAX_SAVES_IN_FLIGHT, 15);
        assert_eq!(SAVE_TIMEOUT, Duration::from_secs(60));
        assert_eq!(NoOp::MaxConcurrentSaves.code(), "max_concurrent_saves");
        assert_eq!(NoOp::NoEligibleSource.code(), "no_eligible_source");
        assert_eq!(NoOp::BufferWarmingUp.code(), "buffer_warming_up");
        assert_eq!(NoOp::RecordingNotReady.code(), "recording_not_ready");
    }

    #[test]
    fn the_trace_keeps_the_newest_lines() {
        let mut engine = Engine::default();
        for index in 0..(TRACE_LINES + 5) {
            engine.note(format!("line {index}"));
        }
        assert_eq!(engine.trace.len(), TRACE_LINES);
        assert_eq!(
            engine.trace.last().unwrap(),
            &format!("line {}", TRACE_LINES + 4)
        );
    }

    #[test]
    fn thumbnail_decodes_profile_main_keyframe_to_jpeg_data_url() {
        use base64::Engine as _;

        let mut generator = dc_media::synthetic::Generator::new(160, 96, 30, 800_000).unwrap();
        let keyframe = generator.next(true).unwrap().expect("encoded keyframe");
        assert!(keyframe.keyframe);
        let sps = dc_media::h264::nals(&keyframe.data)
            .find(|nal| nal[0] & 31 == dc_media::h264::NAL_SPS)
            .expect("SPS present in keyframe");
        // `profile_idc = 77` is H.264 Main profile.
        assert_eq!(sps[1], 77);

        let url = thumbnail(&keyframe.data);
        let payload = url
            .strip_prefix("data:image/jpeg;base64,")
            .expect("non-empty JPEG data URL");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .expect("valid base64");
        let decoded = image::load_from_memory(&bytes).expect("valid JPEG");
        assert_eq!((decoded.width(), decoded.height()), (160, 96));

        // Invalid or non-keyframe input returns empty string cleanly.
        assert!(thumbnail(&[]).is_empty());
        assert!(thumbnail(&[0, 0, 0, 1, 0x41, 0x9a]).is_empty());
    }
}
