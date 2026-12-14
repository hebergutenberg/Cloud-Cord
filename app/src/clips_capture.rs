//! The clip path of a game without a stream (module 489496 `yd`, the decoupled branch: clips on, a visible game with a
//! `windowHandle`, and a capture source for it). The game's window is captured and encoded by the same worker Go Live
//! uses (`dc_media::screen::Worker`, Windows Graphics Capture and a hardware H.264 encoder) and its pictures go to the
//! clip buffer (`dc_clips::Tap`) instead of a network sender. The game's own sound is the process loopback of its
//! process tree, so nothing else on the machine ends up in a clip.
//!
//! The picture settings are the Clips page's: height (0 = the window's own size), frame rate and the bitrate percent
//! (`setClipsQualitySettings(width, height, fps, bitratePercent)`, module 516130 `applyNativeClipsSettings`).

use dc_clips::{SourceInfo, Tap, TapGuard, Track};
use dc_media::screen::{self, AudioCapture, Resolution, Settings, SourceId, Worker};
use dc_media::synthetic::Synthetic;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

/// How far apart the standalone clip buffer asks for compact IDR keyframes while recording: `Content::Screen` keeps
/// `SCREEN_GOP = u16::MAX` (no periodic MFT GOP keyframes, which are ~4x larger on hardware encoders), so the clip
/// capture explicitly requests a keyframe every two seconds, matching `dc-voice`'s stream sender.
pub const CLIP_KEYFRAME_INTERVAL: Duration = Duration::from_secs(2);

/// Whether the clip buffer needs a keyframe now: clipping records, the last keyframe arrived at least
/// [`CLIP_KEYFRAME_INTERVAL`] ago (or none did), and the last request for one is that old too.
pub fn clip_keyframe_due(
    recording: bool,
    since_keyframe: Option<Duration>,
    since_asked: Option<Duration>,
) -> bool {
    recording
        && since_keyframe.is_none_or(|since| since >= CLIP_KEYFRAME_INTERVAL)
        && since_asked.is_none_or(|since| since >= CLIP_KEYFRAME_INTERVAL)
}

fn encode_keyframe_ms(origin: Instant, at: Instant) -> u64 {
    at.saturating_duration_since(origin)
        .as_millis()
        .min((u64::MAX - 1) as u128) as u64
        + 1
}

fn since_keyframe(origin: Instant, raw: u64, now: Instant) -> Option<Duration> {
    let keyframe_ms = raw.checked_sub(1)?;
    let now_elapsed = now.saturating_duration_since(origin);
    Some(now_elapsed.saturating_sub(Duration::from_millis(keyframe_ms)))
}

/// The window handle of a test game: no window is captured (Windows Graphics Capture reports a zero size for a window
/// on the hidden desktop the harness runs on) and the moving test pattern is encoded in its place, at the size of a
/// 1080p window.
pub const TEST_WINDOW: u64 = 0;
const TEST_WINDOW_SIZE: (u32, u32) = (1920, 1080);

/// A detected game the clip path may capture: `getVisibleGame()` with its `windowHandle`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub pid: u32,
    /// The game's main window (an HWND value).
    pub window: u64,
    pub name: String,
    /// The detectable game's application id, when the process matched one.
    pub application_id: Option<String>,
}

impl Game {
    /// Stable capture identity `(pid, window)` so metadata refreshes (`name` / `application_id`) update in place
    /// instead of stopping capture and wiping the 2-minute rolling ring buffer.
    #[inline]
    pub const fn identity(&self) -> (u32, u64) {
        (self.pid, self.window)
    }

    #[inline]
    pub const fn same_target(&self, other: &Self) -> bool {
        let (pid, window) = self.identity();
        let (other_pid, other_window) = other.identity();
        pid == other_pid && window == other_window
    }
}

/// The reference rate from the Clips quality slider (`en` of module 31595), in bits per second:
/// `round(6000 * clamp(percent, 10, 100) / 100) * 1000`.
pub fn target_bitrate(percent: u32) -> u32 {
    (6_000 * percent.clamp(10, 100) + 50) / 100 * 1_000
}

/// Exact Phoenix `discord_clips.exe @ 0x14018c37f` Clips bitrate formula returning `(target_kbps, max_kbps)`.
///
/// Scales the slider's 6 000 kb/s reference by pixel area (`(w * h)^0.62 * 0.001455`) and frame rate
/// (`clamp((fps / 30)^0.4, 0.7, 1.3)`), clamped to `6..=15 Mb/s` base rate, with `max_kbps = 2 * target_kbps` for
/// `PeakConstrainedVBR`.
pub fn clips_bitrate_kbps(width: u32, height: u32, fps: f64, percent: u32) -> (u32, u32) {
    let ref_kbps = f64::from(target_bitrate(percent) / 1_000);
    let fps_factor = if fps > 0.0 {
        (fps / 30.0).powf(0.4).clamp(0.7, 1.3)
    } else {
        0.7
    };
    let pixels = (u64::from(width) * u64::from(height)) as f64;
    let base_kbps = (pixels.powf(0.62) * 0.001455 * fps_factor).clamp(6.0, 15.0) * 1000.0;
    let target_kbps = ((ref_kbps / 6000.0) * base_kbps).round() as u32;
    let max_kbps = target_kbps.saturating_mul(2);
    (target_kbps, max_kbps)
}

/// The box `setClipsQualitySettings(width, height, ...)` gets for a page resolution (module 516130
/// `applyNativeClipsSettings`): 4:3 up to 480, 16:9 above. `None` for Source (0): the window's own size.
pub fn quality_box(resolution_height: u32) -> Option<(u32, u32)> {
    match resolution_height {
        0 => None,
        h if h <= 480 => Some((h / 3 * 4, h)),
        h => Some((h / 9 * 16, h)),
    }
}

/// The picture size for a window of `width` x `height` in the page's box: the window's aspect, fitted inside the box,
/// never larger than the window, even numbers. `None` when the window is too small to encode.
pub fn capture_size(width: u32, height: u32, resolution_height: u32) -> Option<(u32, u32)> {
    if width < 2 || height < 2 {
        return None;
    }
    let (box_width, box_height) =
        quality_box(resolution_height).unwrap_or((screen::MAX_WIDTH, screen::MAX_HEIGHT));
    let scale = (f64::from(box_width) / f64::from(width))
        .min(f64::from(box_height) / f64::from(height))
        .min(1.0);
    let out_width = ((f64::from(width) * scale).round() as u32) & !1;
    let out_height = ((f64::from(height) * scale).round() as u32) & !1;
    (out_width >= 2 && out_height >= 2).then_some((out_width, out_height))
}

/// What to capture for a window of `width` x `height` at the page's quality: the size is the page's box (the
/// window's own when the page says source or the window is smaller: nothing is scaled up), the rate the page's.
/// `None` when the window is too small to capture.
pub fn settings_for(
    window: u64,
    width: u32,
    height: u32,
    resolution_height: u32,
    fps: u32,
    percent: u32,
) -> Option<Settings> {
    let (out_width, out_height) = capture_size(width, height, resolution_height)?;
    // The bitrate ladder is keyed by the largest preset not above the picture's height.
    let resolution = Resolution::ALL
        .into_iter()
        .filter(|preset| preset.height() > 0 && preset.height() <= out_height)
        .max_by_key(|preset| preset.height())
        .unwrap_or(Resolution::ALL[0]);
    // Not in the pinned client: ClipsEnhancements' extra rates are kept (`ui/plugin_hooks/clips_enhancements.rs`);
    // the bit rate ladder takes any rate.
    let extra_rate = !crate::plugins::bypassed()
        && crate::plugins::on("ClipsEnhancements")
        && [45, 90, 120, 144, 165, 240].contains(&fps);
    let fps = if extra_rate || screen::required_quality(resolution, fps).is_some() {
        fps
    } else {
        30
    };
    let (target_kbps, _max_kbps) =
        clips_bitrate_kbps(out_width, out_height, f64::from(fps), percent);
    let target_bps = target_kbps.saturating_mul(1_000);
    Some(Settings {
        source: SourceId::Window(window),
        width: out_width,
        height: out_height,
        fps,
        bitrate: target_bps,
        cursor: false,
        audio: false,
        max_resolution: Some((out_width, out_height)),
        codec: dc_media::VideoCodec::H264,
        overrides: dc_media::screen::Overrides {
            max_bitrate: Some(target_bps.max(screen::BITRATE_HIGH)),
            clips_preset: true,
            ..dc_media::screen::Overrides::default()
        },
    })
}

/// Whether `window` is a Direct3D game in exclusive fullscreen: the shell reports one running and it is the
/// foreground window. The official capturer stops its window capture then ("Stopping graphics capture (window) since
/// exclusive fullscreen mode detected!" in `discord_media`), so the clip path does not capture such a window.
#[cfg(windows)]
pub fn exclusive_fullscreen(window: u64) -> bool {
    use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    if window == TEST_WINDOW {
        return false;
    }
    // SAFETY: plain queries.
    unsafe {
        SHQueryUserNotificationState().is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
            && GetForegroundWindow().0 as usize as u64 == window
    }
}

/// Whether `window` is currently minimized (iconic), in which case WGC naturally pauses delivering frames
/// until the user restores it.
#[cfg(windows)]
fn is_window_minimized(window: u64) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    if window == TEST_WINDOW {
        return false;
    }
    // SAFETY: `IsIconic` safely returns FALSE for invalid or closed handles.
    unsafe { IsIconic(HWND(window as usize as _)).as_bool() }
}

#[cfg(not(windows))]
fn is_window_minimized(_window: u64) -> bool {
    false
}

/// How long after a game is first detected its window capture starts: `handleClipsInitOnGamesChange` of module
/// 516130 fires the clips init `setTimeout(..., 3e4)` after a `RUNNING_GAMES_CHANGE` that added the visible game, and
/// at once for a game that was already running.
pub const NEW_GAME_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a different visible game must persist while an active capture is still alive before tearing down and
/// restarting capture (`the game changed`). Absorbs brief HWND or game-detection flaps without thrashing WGC/NVENC.
pub const GAME_CHANGE_GRACE: Duration = Duration::from_secs(3);

/// Debounces transient `Some(running) -> Some(other)` visible-game switches while the running capture is still alive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameChangeDebounce {
    pending: Option<(Game, Instant)>,
}

impl GameChangeDebounce {
    /// Clears any pending switch (for example when capture stops or a fresh capture starts).
    pub fn clear(&mut self) {
        self.pending = None;
    }

    /// Resolves the effective visible game passed into [`plan`].
    ///
    /// While `running_game` is active and alive (`!ended`), a switch to a different `Some(other)` returns
    /// `Some(running_game)` until `other` has remained unchanged for [`GAME_CHANGE_GRACE`]. Returning to
    /// `running_game` before that deadline cancels the pending switch with zero teardown. When `ended` is `true`,
    /// no capture is running, or `visible` is `None`, clears any pending switch and returns `visible` immediately.
    pub fn resolve<'a>(
        &mut self,
        running_game: Option<&'a Game>,
        ended: bool,
        visible: Option<&'a Game>,
        now: Instant,
    ) -> Option<&'a Game> {
        let (Some(running), Some(candidate)) = (running_game, visible) else {
            self.pending = None;
            return visible;
        };
        if ended || candidate.same_target(running) {
            self.pending = None;
            return visible;
        }
        match &self.pending {
            Some((pending_game, since)) if pending_game.same_target(candidate) => {
                if now.saturating_duration_since(*since) >= GAME_CHANGE_GRACE {
                    self.pending = None;
                    Some(candidate)
                } else {
                    Some(running)
                }
            }
            _ => {
                self.pending = Some((candidate.clone(), now));
                Some(running)
            }
        }
    }
}

/// How long ago the visible game was first detected, for [`Situation::game_age`]: from its `first_seen` time in the
/// running list, or from `now` when the list has no time for it.
pub fn game_age(
    first_seen: Option<std::time::Instant>,
    now: std::time::Instant,
) -> std::time::Duration {
    first_seen.map_or(std::time::Duration::ZERO, |seen| {
        now.saturating_duration_since(seen)
    })
}

/// The capture that runs: its game, the quality it started with and why it ended, if it did.
pub type Running<'a> = (&'a Game, (u32, u32, u32), Option<String>);

/// What the clip path knows when it decides whether the game window is captured.
pub struct Situation<'a> {
    /// Enable Clipping is on and the account is listed for it.
    pub enabled: bool,
    /// Our own stream feeds the buffer (one capture serves both).
    pub own_stream: bool,
    /// A storage location was chosen.
    pub location_set: bool,
    pub game: Option<&'a Game>,
    /// How long the game has been the visible one, and the wait a new game gets.
    pub game_age: std::time::Duration,
    pub delay: std::time::Duration,
    /// The page's quality now: height, frame rate, percent.
    pub quality: (u32, u32, u32),
    /// The running capture, if any: its game, the quality it started with and why it ended, if it did.
    pub running: Option<Running<'a>>,
    /// A start is already underway.
    pub starting: bool,
    /// The game's window is in exclusive fullscreen ([`exclusive_fullscreen`]).
    pub exclusive_fullscreen: bool,
}

/// What to do about the capture.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// Stop the running capture, and why.
    pub stop: Option<String>,
    pub start: bool,
}

/// The decoupled branch of `yd` (module 489496): capture the visible game window while Clipping is on, nothing of
/// ours streams and a game with a window is visible; stop when that no longer holds, the game or the quality changes,
/// or the capture ended by itself.
pub fn plan(s: &Situation) -> Plan {
    let wanted = s.enabled && !s.own_stream && s.location_set && s.game.is_some();
    let mut stop = None;
    let mut running = false;
    if let Some((game, quality, ended)) = &s.running {
        running = true;
        if let Some(why) = ended {
            stop = Some(why.clone());
        } else if s.own_stream {
            stop = Some("a stream took over the clip buffer".to_owned());
        } else if !wanted {
            stop = Some("clipping off, no game or no storage location".to_owned());
        } else if s.game.is_none_or(|candidate| !candidate.same_target(game)) {
            stop = Some("the game changed".to_owned());
        } else if *quality != s.quality {
            stop = Some("the quality changed".to_owned());
        } else if s.exclusive_fullscreen {
            stop = Some("the game went exclusive fullscreen".to_owned());
        }
        if stop.is_some() {
            running = false;
        }
    }
    Plan {
        stop,
        start: wanted
            && !running
            && !s.starting
            && !s.exclusive_fullscreen
            && s.game_age >= s.delay,
    }
}

enum Source {
    Window(Worker),
    Test(Synthetic),
}

/// A running capture of one game: dropping it stops the capture and frees the buffer.
pub struct GameCapture {
    pub game: Game,
    source: Source,
    _audio: Option<AudioCapture>,
    tap: Tap,
    _guard: TapGuard,
    /// Origin used to encode `last_keyframe` timestamps in `AtomicU64` without locking on the encoder thread.
    origin: Instant,
    /// `0` before the first recorded keyframe, otherwise `(elapsed_ms + 1)` since `origin`.
    last_keyframe: Arc<AtomicU64>,
    /// When a clip keyframe was last requested via [`Self::tick_keyframe`].
    last_asked: Option<Instant>,
    /// Why the game's sound is not recorded, when it is not.
    pub audio_error: Option<String>,
    /// The size and rate actually captured.
    pub settings: Settings,
}

impl GameCapture {
    /// Starts capturing `game`'s window into the clip buffer. The buffer is announced with the game's name (the clip's
    /// application name) and emptied.
    pub fn start(
        game: Game,
        resolution_height: u32,
        fps: u32,
        percent: u32,
    ) -> Result<Self, String> {
        let (game, (window_width, window_height)) = if game.window == TEST_WINDOW {
            (game, TEST_WINDOW_SIZE)
        } else {
            let mut game = game;
            let direct = screen::window_dimensions(game.window).or_else(|| {
                let fresh = dc_detect::main_window(game.pid)?;
                game.window = fresh;
                screen::window_dimensions(fresh)
            });
            if let Some(dims) = direct {
                (game, dims)
            } else {
                let sources = screen::sources().map_err(|error| error.to_string())?;
                let source = sources
                    .iter()
                    .find(|source| source.id == SourceId::Window(game.window))
                    .or_else(|| {
                        let fresh = dc_detect::main_window(game.pid)?;
                        game.window = fresh;
                        sources
                            .iter()
                            .find(|source| source.id == SourceId::Window(fresh))
                    })
                    .ok_or_else(|| "the game's window is not capturable".to_owned())?;
                (game, (source.width, source.height))
            }
        };
        let settings = settings_for(
            game.window,
            window_width,
            window_height,
            resolution_height,
            fps,
            percent,
        )
        .ok_or_else(|| "the game's window is too small".to_owned())?;
        let recorder = dc_clips::recorder();
        recorder.announce_source(SourceInfo {
            name: game.name.clone(),
            application_id: game.application_id.clone(),
        });
        let tap = recorder.attach();
        let guard = TapGuard(tap.clone());
        let origin = Instant::now();
        let last_keyframe = Arc::new(AtomicU64::new(0));
        let video_tap = tap.clone();
        let video_keyframe = last_keyframe.clone();
        let on_video = move |frame: dc_media::EncodedFrame| {
            if frame.keyframe && video_tap.recording() {
                video_keyframe.store(encode_keyframe_ms(origin, Instant::now()), Ordering::Release);
            }
            video_tap.push_video(&frame);
        };
        let source = if game.window == TEST_WINDOW {
            Source::Test(
                Synthetic::start_detailed(
                    settings.width,
                    settings.height,
                    settings.fps,
                    settings.bitrate,
                    on_video,
                )
                .map_err(|error| error.to_string())?,
            )
        } else {
            Source::Window(
                Worker::start(settings, on_video, |_| {}).map_err(|error| error.to_string())?,
            )
        };
        let sound_tap = tap.clone();
        let (audio, audio_error) = if game.window == TEST_WINDOW {
            (None, Some("a test game has no sound".to_owned()))
        } else {
            match AudioCapture::start_process(game.pid, move |chunk| {
                sound_tap.push_audio(Track::Application, &chunk.samples);
            }) {
                Ok(audio) => (Some(audio), None),
                Err(error) => (None, Some(error.to_string())),
            }
        };
        Ok(Self {
            game,
            source,
            _audio: audio,
            tap,
            _guard: guard,
            origin,
            last_keyframe,
            last_asked: None,
            audio_error,
            settings,
        })
    }

    /// Requests an immediate compact IDR keyframe from the running encoder.
    pub fn force_keyframe(&self) {
        match &self.source {
            Source::Window(worker) => worker.force_keyframe(),
            Source::Test(test) => test.force_keyframe(),
        }
    }

    /// Requests a keyframe when the clip buffer is recording and at least [`CLIP_KEYFRAME_INTERVAL`] has passed since
    /// both the last recorded keyframe and the last request. Returns `true` when a keyframe was requested.
    pub fn tick_keyframe(&mut self) -> bool {
        self.tick_keyframe_at(Instant::now())
    }

    fn tick_keyframe_at(&mut self, now: Instant) -> bool {
        let elapsed_since_kf =
            since_keyframe(self.origin, self.last_keyframe.load(Ordering::Acquire), now);
        let elapsed_since_asked = self
            .last_asked
            .map(|asked| now.saturating_duration_since(asked));
        if clip_keyframe_due(self.tap.recording(), elapsed_since_kf, elapsed_since_asked) {
            self.last_asked = Some(now);
            self.force_keyframe();
            return true;
        }
        false
    }

    /// Why the capture has ended, when it has: the game's window went away, stalled on a frozen frame,
    /// or a stream took the buffer over (its sender feeds the same clips, so this capture steps aside).
    pub fn ended(&self) -> Option<String> {
        if !self.tap.is_live() {
            return Some("a stream took over the clip buffer".to_owned());
        }
        match &self.source {
            Source::Window(worker) if worker.finished() => Some(
                worker
                    .error()
                    .unwrap_or_else(|| "the capture ended".to_owned()),
            ),
            Source::Window(worker)
                if worker.captured() > 0
                    && worker.stale_for() >= Duration::from_secs(20)
                    && !is_window_minimized(self.game.window) =>
            {
                Some("the game capture stalled on a still frame; restarting".to_owned())
            }
            Source::Test(test) if test.finished() => Some("the test source ended".to_owned()),
            _ => None,
        }
    }

    /// `(captured, encoded)` pictures so far, for the log.
    pub fn counts(&self) -> (u64, u64) {
        match &self.source {
            Source::Window(worker) => (worker.captured(), worker.encoded()),
            Source::Test(test) => (test.produced(), test.produced()),
        }
    }

    /// The encoder behind the worker, for the log.
    pub fn backend(&self) -> String {
        match &self.source {
            Source::Window(worker) => worker
                .backend()
                .map_or_else(|| "none".to_owned(), |backend| format!("{backend:?}")),
            Source::Test(_) => "test pattern (openh264)".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_rate_is_the_official_share_of_six_megabits() {
        // Module 31595 `en`: 6000 kb/s times the percent, held to 10..=100.
        assert_eq!(target_bitrate(100), 6_000_000);
        assert_eq!(target_bitrate(75), 4_500_000);
        assert_eq!(target_bitrate(50), 3_000_000);
        assert_eq!(target_bitrate(25), 1_500_000);
        assert_eq!(target_bitrate(10), 600_000);
        assert_eq!(target_bitrate(0), 600_000);
        assert_eq!(target_bitrate(500), 6_000_000);
        // Math.round of the kb/s: 33 % is 1980 kb/s.
        assert_eq!(target_bitrate(33), 1_980_000);
    }

    #[test]
    fn the_page_box_is_the_official_one() {
        // Module 516130: width = r <= 480 ? r / 3 * 4 : r / 9 * 16.
        assert_eq!(quality_box(480), Some((640, 480)));
        assert_eq!(quality_box(720), Some((1280, 720)));
        assert_eq!(quality_box(1080), Some((1920, 1080)));
        assert_eq!(quality_box(1440), Some((2560, 1440)));
        assert_eq!(quality_box(0), None);
    }

    #[test]
    fn the_size_fits_the_box_and_never_goes_up() {
        assert_eq!(capture_size(2560, 1440, 1080), Some((1920, 1080)));
        // A 16:9 window in the 4:3 box of 480.
        assert_eq!(capture_size(1920, 1080, 480), Some((640, 360)));
        // A window smaller than the box is kept; Source keeps the window, rounded down to even.
        assert_eq!(capture_size(1280, 720, 1080), Some((1280, 720)));
        assert_eq!(capture_size(1281, 721, 0), Some((1280, 720)));
        // A tall window is bounded by the height.
        assert_eq!(capture_size(1000, 2000, 720), Some((360, 720)));
        assert_eq!(capture_size(1, 1, 0), None);
        // Source (0) clamps ultrawide/5K windows within 3840x2160.
        let source_5k = capture_size(5120, 2160, 0).unwrap();
        assert!(source_5k.0 <= 3840 && source_5k.1 <= 2160);
        assert_eq!(source_5k, (3840, 1620));
    }

    #[test]
    fn phoenix_bitrate_formula_matches_reference_points() {
        assert_eq!(clips_bitrate_kbps(1920, 1080, 60.0, 75), (11_250, 22_500));
        assert_eq!(clips_bitrate_kbps(1920, 1080, 60.0, 100), (15_000, 30_000));
        assert_eq!(clips_bitrate_kbps(1920, 1080, 30.0, 75), (9_001, 18_002));
        assert_eq!(clips_bitrate_kbps(1280, 720, 60.0, 75), (7_078, 14_156));
        assert_eq!(clips_bitrate_kbps(1280, 720, 30.0, 75), (5_444, 10_888));
        assert_eq!(clips_bitrate_kbps(2560, 1440, 60.0, 75), (11_250, 22_500));
        assert_eq!(clips_bitrate_kbps(1920, 1080, 60.0, 10), (1_500, 3_000));
        assert_eq!(clips_bitrate_kbps(640, 480, 0.0, 75), (4_500, 9_000));
    }

    #[test]
    fn settings_follow_the_page() {
        let big = settings_for(7, 2560, 1440, 1080, 60, 75).unwrap();
        assert_eq!((big.width, big.height, big.fps), (1920, 1080, 60));
        assert_eq!(big.source, SourceId::Window(7));
        assert!(!big.audio, "the game sound has its own capture");
        assert_eq!(big.bitrate, 11_250_000);
        assert_eq!(big.overrides.max_bitrate, Some(11_250_000));
        assert!(big.overrides.clips_preset);
        assert!(big.validate().is_ok());

        let max_q = settings_for(7, 1920, 1080, 1080, 60, 100).unwrap();
        assert_eq!(max_q.bitrate, 15_000_000);
        assert_eq!(max_q.overrides.max_bitrate, Some(15_000_000));
        assert!(max_q.validate().is_ok());

        let low = settings_for(7, 2560, 1440, 720, 30, 75).unwrap();
        assert_eq!((low.width, low.height, low.fps), (1280, 720, 30));
        assert_eq!(low.bitrate, 5_444_000);
        assert_eq!(low.overrides.max_bitrate, Some(screen::BITRATE_HIGH));
        assert!(low.validate().is_ok());

        let quiet = settings_for(7, 2560, 1440, 720, 30, 10).unwrap();
        assert!(quiet.bitrate < low.bitrate, "the slider lowers the rate");
        assert!(quiet.validate().is_ok());
    }

    #[test]
    fn a_rate_the_ladder_does_not_offer_falls_back_to_thirty() {
        let settings = settings_for(7, 1920, 1080, 1080, 24, 75).unwrap();
        assert_eq!(settings.fps, 30);
        assert!(settings.validate().is_ok());
    }

    fn game(pid: u32) -> Game {
        Game {
            pid,
            window: 5,
            name: "G".into(),
            application_id: None,
        }
    }

    fn base(game: &Game) -> Situation<'_> {
        Situation {
            enabled: true,
            own_stream: false,
            location_set: true,
            game: Some(game),
            game_age: std::time::Duration::from_secs(60),
            delay: NEW_GAME_DELAY,
            quality: (1080, 60, 75),
            running: None,
            starting: false,
            exclusive_fullscreen: false,
        }
    }

    #[test]
    fn an_exclusive_fullscreen_game_is_not_captured_and_a_running_capture_stops() {
        let game = game(7);
        let mut s = base(&game);
        s.exclusive_fullscreen = true;
        assert_eq!(
            plan(&s),
            Plan {
                stop: None,
                start: false
            }
        );
        s.running = Some((&game, s.quality, None));
        assert_eq!(
            plan(&s),
            Plan {
                stop: Some("the game went exclusive fullscreen".to_owned()),
                start: false
            }
        );
        // Back to a window or borderless: it starts again.
        s.running = None;
        s.exclusive_fullscreen = false;
        assert!(plan(&s).start);
    }

    #[test]
    fn a_visible_game_with_clipping_on_starts_a_capture() {
        let g = game(1);
        assert_eq!(
            plan(&base(&g)),
            Plan {
                stop: None,
                start: true
            }
        );
    }

    #[test]
    fn a_new_game_waits_thirty_seconds_from_its_detection() {
        let g = game(1);
        let mut s = base(&g);
        s.game_age = std::time::Duration::from_secs(29);
        assert!(!plan(&s).start);
        s.game_age = std::time::Duration::from_secs(30);
        assert!(plan(&s).start);
        // The age counts from the first detection, not from becoming the visible game.
        let now = std::time::Instant::now();
        let seen = now - std::time::Duration::from_secs(45);
        assert_eq!(
            game_age(Some(seen), now),
            std::time::Duration::from_secs(45)
        );
        assert_eq!(game_age(None, now), std::time::Duration::ZERO);
    }

    #[test]
    fn nothing_starts_without_clipping_a_game_a_location_or_with_a_stream() {
        let g = game(1);
        for edit in 0..4 {
            let mut s = base(&g);
            match edit {
                0 => s.enabled = false,
                1 => s.game = None,
                2 => s.location_set = false,
                _ => s.own_stream = true,
            }
            assert!(!plan(&s).start, "case {edit}");
        }
    }

    #[test]
    fn the_capture_stops_when_the_game_exits_or_clipping_goes_off() {
        let g = game(1);
        let mut s = base(&g);
        s.running = Some((&g, (1080, 60, 75), None));
        assert_eq!(
            plan(&s),
            Plan {
                stop: None,
                start: false
            }
        );
        s.game = None;
        assert!(plan(&s).stop.is_some() && !plan(&s).start);
        let mut s = base(&g);
        s.enabled = false;
        s.running = Some((&g, (1080, 60, 75), None));
        assert!(plan(&s).stop.is_some());
    }

    #[test]
    fn a_stream_takes_the_buffer_and_one_capture_feeds_both() {
        let g = game(1);
        let mut s = base(&g);
        s.own_stream = true;
        s.running = Some((&g, (1080, 60, 75), None));
        let p = plan(&s);
        assert!(
            p.stop.is_some() && !p.start,
            "the stream sender feeds the clips"
        );
    }

    #[test]
    fn a_changed_quality_or_game_restarts_and_an_ended_capture_is_replaced() {
        let g = game(1);
        let other = game(2);
        let mut s = base(&g);
        s.quality = (720, 30, 75);
        s.running = Some((&g, (1080, 60, 75), None));
        assert_eq!(plan(&s).stop.as_deref(), Some("the quality changed"));
        assert!(plan(&s).start, "the new quality starts at once");
        let mut s = base(&other);
        s.running = Some((&g, (1080, 60, 75), None));
        assert_eq!(plan(&s).stop.as_deref(), Some("the game changed"));
        let mut s = base(&g);
        s.running = Some((&g, (1080, 60, 75), Some("window closed".into())));
        let p = plan(&s);
        assert_eq!(p.stop.as_deref(), Some("window closed"));
        assert!(p.start);
        s.starting = true;
        assert!(!plan(&s).start);
    }

    #[test]
    fn clip_keyframes_are_requested_only_while_recording_and_at_most_every_two_seconds() {
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        // Not recording: never request keyframes.
        assert!(!clip_keyframe_due(false, Some(s(30)), None));
        assert!(!clip_keyframe_due(false, None, None));
        // Recording: request after 2 seconds since last keyframe (or when none seen yet), never before.
        assert!(clip_keyframe_due(true, Some(s(2)), None));
        assert!(!clip_keyframe_due(true, Some(ms(1999)), None));
        assert!(clip_keyframe_due(true, None, None));
        // Already requested: throttle retries until another 2 seconds elapse.
        assert!(!clip_keyframe_due(true, Some(ms(2100)), Some(ms(100))));
        assert!(!clip_keyframe_due(true, Some(s(4)), Some(ms(1999))));
        assert!(clip_keyframe_due(true, Some(s(4)), Some(s(2))));

        // Encoded atomic timestamp round-trip (`0` means no keyframe yet).
        let origin = Instant::now();
        assert_eq!(since_keyframe(origin, 0, origin + s(5)), None);
        let raw_at_origin = encode_keyframe_ms(origin, origin);
        assert_eq!(raw_at_origin, 1);
        assert_eq!(since_keyframe(origin, raw_at_origin, origin + s(2)), Some(s(2)));
        let raw_later = encode_keyframe_ms(origin, origin + ms(1250));
        assert_eq!(
            since_keyframe(origin, raw_later, origin + ms(3250)),
            Some(s(2))
        );
    }

    #[test]
    fn game_change_debounce_absorbs_short_flaps_and_commits_sustained_switches() {
        let cod_a = Game {
            pid: 100,
            window: 0x1001,
            name: "Call of Duty".into(),
            application_id: Some("cod".into()),
        };
        let cod_b = Game {
            window: 0x2002,
            ..cod_a.clone()
        };
        let other = game(200);
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut debounce = GameChangeDebounce::default();

        // Short HWND/game flap (< 3 s) keeps running game with zero stop.
        let eff = debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0);
        assert_eq!(eff, Some(&cod_a));
        let mut s = base(eff.unwrap());
        s.running = Some((&cod_a, s.quality, None));
        assert_eq!(plan(&s).stop, None);

        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0 + ms(200)),
            Some(&cod_a)
        );
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0 + ms(2999)),
            Some(&cod_a)
        );

        // Original game returning before 3 s cancels the pending switch.
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&cod_a), t0 + ms(2999)),
            Some(&cod_a)
        );
        // A later flap starts a fresh 3 s grace window.
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0 + ms(3000)),
            Some(&cod_a)
        );
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0 + ms(5999)),
            Some(&cod_a)
        );
        // Persisting for >= GAME_CHANGE_GRACE commits the switch and triggers "the game changed".
        let switched = debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0 + ms(6000));
        assert_eq!(switched, Some(&cod_b));
        let mut s = base(switched.unwrap());
        s.running = Some((&cod_a, s.quality, None));
        assert_eq!(plan(&s).stop.as_deref(), Some("the game changed"));

        // Switching candidate mid-grace resets the 3 s timer to the new candidate.
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&cod_b), t0 + ms(10_000)),
            Some(&cod_a)
        );
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&other), t0 + ms(12_000)),
            Some(&cod_a)
        );
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&other), t0 + ms(14_999)),
            Some(&cod_a)
        );
        assert_eq!(
            debounce.resolve(Some(&cod_a), false, Some(&other), t0 + ms(15_000)),
            Some(&other)
        );
    }

    #[test]
    fn game_change_debounce_never_delays_immediate_stop_reasons() {
        let g = game(1);
        let other = game(2);
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut debounce = GameChangeDebounce::default();

        // Start a pending switch at t0.
        assert_eq!(debounce.resolve(Some(&g), false, Some(&other), t0), Some(&g));

        // Capture ended (`ended.is_some()`): passes `other` through immediately and stops with ended reason.
        let eff = debounce.resolve(Some(&g), true, Some(&other), t0 + ms(100));
        assert_eq!(eff, Some(&other));
        let mut s = base(eff.unwrap());
        s.running = Some((&g, s.quality, Some("window closed".into())));
        assert_eq!(plan(&s).stop.as_deref(), Some("window closed"));

        // Visible game becomes `None`: stops immediately.
        assert_eq!(debounce.resolve(Some(&g), false, Some(&other), t0), Some(&g));
        let none_eff = debounce.resolve(Some(&g), false, None, t0 + ms(100));
        assert_eq!(none_eff, None);
        let mut s = base(&g);
        s.game = none_eff;
        s.running = Some((&g, s.quality, None));
        assert!(plan(&s).stop.is_some());

        // Mid-grace, `own_stream`, `enabled=false`, `location_set=false`, quality change, and
        // `exclusive_fullscreen` still stop immediately.
        let eff = debounce.resolve(Some(&g), false, Some(&other), t0 + ms(200));
        assert_eq!(eff, Some(&g));
        for case in 0..5 {
            let mut s = base(eff.unwrap());
            s.running = Some((&g, s.quality, None));
            match case {
                0 => s.own_stream = true,
                1 => s.enabled = false,
                2 => s.location_set = false,
                3 => s.quality = (720, 30, 75),
                _ => s.exclusive_fullscreen = true,
            }
            assert!(plan(&s).stop.is_some(), "immediate stop case {case}");
        }
    }

    #[test]
    fn metadata_refresh_on_same_pid_and_window_preserves_recording() {
        let initial = Game {
            pid: 4242,
            window: 0xDEAD_BEEF,
            name: "GameClient".into(),
            application_id: None,
        };
        let refreshed = Game {
            pid: 4242,
            window: 0xDEAD_BEEF,
            name: "Game Client (Deluxe)".into(),
            application_id: Some("9876543210".into()),
        };
        assert!(initial.same_target(&refreshed));
        assert_eq!(initial.identity(), refreshed.identity());

        let t0 = Instant::now();
        let mut debounce = GameChangeDebounce::default();
        // Returns the fresh metadata immediately without starting a pending switch timer.
        let resolved = debounce.resolve(Some(&initial), false, Some(&refreshed), t0);
        assert_eq!(resolved, Some(&refreshed));
        let resolved_later = debounce.resolve(
            Some(&initial),
            false,
            Some(&refreshed),
            t0 + GAME_CHANGE_GRACE + Duration::from_secs(10),
        );
        assert_eq!(resolved_later, Some(&refreshed));

        // `plan` must NOT report "the game changed" when `(pid, window)` matches.
        let mut s = base(&refreshed);
        s.running = Some((&initial, s.quality, None));
        assert_eq!(
            plan(&s),
            Plan {
                stop: None,
                start: false,
            }
        );

        // Changing either `pid` or `window` still counts as a different game target.
        let diff_hwnd = Game {
            window: 0xCAFE_BABE,
            ..refreshed.clone()
        };
        let diff_pid = Game {
            pid: 9999,
            ..refreshed
        };
        assert!(!initial.same_target(&diff_hwnd));
        assert!(!initial.same_target(&diff_pid));
    }
}
