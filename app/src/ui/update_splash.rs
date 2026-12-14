//! The official host's update splash (bootstrap `splash/index.html` and `index.css`, its markup and words from
//! `splashScreenPreload.js`, the window from `splashScreen.initSplash`): a 300 x 350 frameless window, centred, not
//! resizable, shown without taking focus (`showInactive`) and not at all when started minimized. The whole window
//! drags it (`-webkit-app-region: drag`). cloudcord shows it while an update found at launch downloads and installs
//! (`updater::launch`); when the main window opens instead, the splash closes 100 ms after it, as `pageReady` does.
//!
//! Once a setup is started (one just downloaded, or one an earlier session staged: "Installing updates…") the splash
//! stays until the setup closes it (`winsys::ask_to_close` posts `WM_CLOSE` to the app's windows once the setup has
//! checked itself), at most [`HOLD_FOR_SETUP`]; the copy itself happens after the app has quit, with nothing on screen.
//!
//! Not as the official one: the 200 x 200 picture is `videos/connecting.webp`, a file of the official host that is not
//! bundled here. The slot shows the connecting screen's spinner (`crate::spinner`, the web client's `AppSpinner`, kept
//! from the CDN by an earlier session) when it is on disk, and stays empty otherwise. There is no `update-failure`
//! state with its retry countdown: a failed launch update opens the main window and leaves the update to the hourly
//! check. The status line has no `update-manually` layout (Linux only in the official host).

use super::SANS;
use crate::parity::Parity;
use crate::spinner::{self, Clip};
use crate::updater::launch::{Phase, Progress};
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, FontWeight, IntoElement, MouseButton,
    Render, RenderImage, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowHandle,
    WindowOptions, div, img, prelude::*, px, rgb, rgba, size, svg,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `windowConfig.width`.
pub const WIDTH: f32 = 300.;
/// `LOADING_WINDOW_HEIGHT` off macOS.
pub const HEIGHT: f32 = 350.;
/// `pageReady`: the splash closes this long after the main window is shown.
const CLOSE_AFTER_MAIN: Duration = Duration::from_millis(100);
/// How often the splash reads the launch's progress.
const POLL: Duration = Duration::from_millis(50);
/// How long the splash stays after the setup was started, unless the setup closes it first (`dc-setup` waits up to
/// 10 s after opening its own splash). Long enough to cover Windows Defender scanning a fresh setup exe on first run.
pub const HOLD_FOR_SETUP: Duration = Duration::from_secs(8);
/// Seconds with no incoming download bytes before offering an explicit "Open anyway" escape hatch.
const STALL_AFTER: Duration = Duration::from_secs(6);
const SUBTLE_TEXT: u32 = 0xb5bac1;
const BRAND_RING: u32 = 0x5865f22e;

/// `--account-grey`, the window and `#splash`.
const ACCOUNT_GREY: u32 = 0x282b30;
/// `--white`, `.splash-status`.
const WHITE: u32 = 0xffffff;
/// `--grey-3`, `.progress-bar .complete`.
const GREY_3: u32 = 0x737f8d;
/// `.progress-bar { background-color: rgba(255, 255, 255, 0.1) }`.
const BAR_TRACK: u32 = 0xffffff1a;

/// Status line height (`gg sans` 16px, `line-height: normal`: 21px) and breathing room below the
/// 200 x 200 gravestone animation so the status text never collides with the soil mound at the
/// bottom of the artwork (matching `crates/dc-setup/src/update_ui.rs`).
const IMAGE_STATUS_GAP: f32 = 10.;
const STATUS_LINE: f32 = 21.;
/// `.splash-inner`'s width: the picture's, which every line of it is centred in.
const INNER_WIDTH: f32 = 200.;

/// `SPLASH_UPDATE_STATE`'s status with its numbers, as the host sends them for one download and one install.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    /// `checking-for-updates`.
    Checking,
    /// `downloading-updates`: update `current` of `total`, and the percent done when known.
    Downloading {
        current: u32,
        total: u32,
        progress: Option<f32>,
    },
    /// `installing-updates`.
    Installing { current: u32, total: u32 },
    /// `launching`.
    Launching,
}

impl Status {
    /// The splash's status for where the launch stands: one update, downloaded then installed.
    pub fn from_phase(phase: Phase) -> Self {
        match phase {
            Phase::Checking => Self::Checking,
            Phase::Downloading { done, total } => Self::Downloading {
                current: 1,
                total: 1,
                progress: Some(if total == 0 {
                    0.
                } else {
                    (done.min(total) as f64 * 100. / total as f64) as f32
                }),
            },
            Phase::Installing | Phase::Quit => Self::Installing {
                current: 1,
                total: 1,
            },
            // The host's `installing-updates` with no count of its own.
            Phase::Handover => Self::Installing {
                current: 0,
                total: 1,
            },
            Phase::Start => Self::Launching,
        }
    }

    /// `getStatusText`.
    pub fn text(&self) -> String {
        match *self {
            Self::Installing { current: 0, .. } => "Installing updates\u{2026}".to_owned(),
            Self::Installing { current, total } => {
                format!("Installing update {current} of {total}\u{2026}")
            }
            Self::Downloading { current: 0, .. } => "Downloading updates\u{2026}".to_owned(),
            Self::Downloading { current, total, .. } => {
                format!("Downloading update {current} of {total}\u{2026}")
            }
            Self::Launching => "Starting\u{2026}".to_owned(),
            Self::Checking => "Checking for updates\u{2026}".to_owned(),
        }
    }

    /// `getProgressRows` for a single update: one bar while a download reports its percent, else none (the
    /// `progress-placeholder` keeps its place).
    pub fn progress(&self) -> Option<f32> {
        match *self {
            Self::Downloading { progress, .. } => progress.map(|value| value.clamp(0., 100.)),
            _ => None,
        }
    }

    /// The states the capture preview names (`--update-splash <state>`).
    #[cfg_attr(not(feature = "capture"), allow(dead_code))]
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "checking" => Self::Checking,
            "downloading" => Self::Downloading {
                current: 1,
                total: 1,
                progress: Some(42.),
            },
            "installing" => Self::Installing {
                current: 1,
                total: 1,
            },
            "launching" => Self::Launching,
            _ => return None,
        })
    }
}

pub struct UpdateSplash {
    status: Status,
    bytes: Option<(u64, u64)>,
    speed_anchor: Option<(Instant, u64)>,
    speed_bps: Option<f64>,
    last_byte_change: Instant,
    stalled: bool,
    progress_handle: Option<Arc<Progress>>,
    clip: Option<Arc<Clip>>,
    shown: Option<(usize, Arc<RenderImage>)>,
    started: Instant,
}

impl UpdateSplash {
    fn new(status: Status, progress_handle: Option<Arc<Progress>>) -> Self {
        let now = Instant::now();
        Self {
            status,
            bytes: None,
            speed_anchor: None,
            speed_bps: None,
            last_byte_change: now,
            stalled: false,
            progress_handle,
            clip: None,
            shown: None,
            started: now,
        }
    }

    fn sync_phase(&mut self, phase: Phase, now: Instant, cx: &mut Context<Self>) {
        let next_status = Status::from_phase(phase);
        let next_bytes = match phase {
            Phase::Downloading { done, total } if total > 0 => Some((done.min(total), total)),
            _ => None,
        };
        let mut dirty = self.status != next_status || self.bytes != next_bytes;
        if let Some((done, _)) = next_bytes {
            match self.speed_anchor {
                Some((at, start_bytes)) if done >= start_bytes => {
                    let elapsed = now.saturating_duration_since(at).as_secs_f64();
                    if elapsed >= 0.5 && done > start_bytes {
                        let instant = (done - start_bytes) as f64 / elapsed;
                        self.speed_bps = Some(match self.speed_bps {
                            Some(prev) => prev * 0.5 + instant * 0.5,
                            None => instant,
                        });
                        if elapsed >= 1.0 {
                            self.speed_anchor = Some((now, done));
                        }
                        dirty = true;
                    }
                }
                _ => {
                    self.speed_anchor = Some((now, done));
                    self.speed_bps = None;
                }
            }
            if self.bytes.map(|(prev, _)| prev) != Some(done) {
                self.last_byte_change = now;
                if self.stalled {
                    self.stalled = false;
                    dirty = true;
                }
            } else if !self.stalled
                && now.saturating_duration_since(self.last_byte_change) >= STALL_AFTER
            {
                self.stalled = true;
                self.speed_bps = None;
                dirty = true;
            }
        } else if matches!(phase, Phase::Checking) {
            self.speed_anchor = None;
            self.speed_bps = None;
            if !matches!(self.status, Status::Checking) {
                self.last_byte_change = now;
                self.stalled = false;
            } else if !self.stalled
                && now.saturating_duration_since(self.last_byte_change) >= STALL_AFTER
            {
                self.stalled = true;
                dirty = true;
            }
        } else {
            self.speed_anchor = None;
            self.speed_bps = None;
            self.last_byte_change = now;
            if self.stalled {
                self.stalled = false;
                dirty = true;
            }
        }
        self.status = next_status;
        self.bytes = next_bytes;
        if dirty {
            cx.notify();
        }
    }

    fn detail_line(&self) -> Option<String> {
        if self.stalled {
            return Some("Connection slow \u{2014} waiting\u{2026}".to_owned());
        }
        if let Some((done, total)) = self.bytes {
            let pct = done.saturating_mul(100) / total.max(1);
            let base = format!(
                "{pct}% \u{2022} {:.1} / {:.1} MB",
                done as f64 / 1_000_000.,
                total as f64 / 1_000_000.,
            );
            return Some(match self.speed_bps {
                Some(bps) if bps >= 1_000_000. => {
                    format!("{base} \u{2022} {:.1} MB/s", bps / 1_000_000.)
                }
                Some(bps) if bps >= 1_000. => {
                    format!("{base} \u{2022} {:.0} KB/s", bps / 1_000.)
                }
                _ => base,
            });
        }
        if matches!(self.status, Status::Installing { .. }) {
            return Some("Preparing installer\u{2026}".to_owned());
        }
        None
    }

    /// The spinner's frame for now, made into a picture when it changes; the one before is released.
    fn frame(&mut self, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
        let clip = self.clip.clone()?;
        let at = (self.started.elapsed().as_secs_f32() * spinner::FPS) as usize
            % clip.frames.len().max(1);
        if let Some((shown, image)) = &self.shown
            && *shown == at
        {
            return Some(image.clone());
        }
        let buffer = image::RgbaImage::from_raw(clip.width, clip.height, clip.bgra(at))?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        if let Some((_, old)) = self.shown.replace((at, image.clone())) {
            cx.drop_image(old, Some(window));
        }
        Some(image)
    }
}

impl Render for UpdateSplash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = self.frame(window, cx);
        if frame.is_some() {
            window.request_animation_frame();
        }
        let progress: AnyElement = match self.status.progress() {
            // `.progress`: the 180 x 8 bar, centred, 10px below the status.
            Some(percent) => div()
                .parity("update-splash-progress")
                .w_full()
                .mt(px(10.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .parity("update-splash-progress-bar")
                        .w(px(180.))
                        .h(px(8.))
                        .rounded(px(4.))
                        .bg(rgba(BAR_TRACK))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(percent / 100.))
                                .rounded(px(4.))
                                .bg(rgb(GREY_3))
                                .shadow(vec![
                                    gpui::BoxShadow {
                                        color: gpui::rgba(0x0000001a).into(),
                                        offset: gpui::point(px(0.), px(2.)),
                                        blur_radius: px(4.),
                                        spread_radius: px(0.),
                                        inset: false,
                                    },
                                    gpui::BoxShadow {
                                        color: gpui::rgba(0xffffff1a).into(),
                                        offset: gpui::point(px(0.), px(1.)),
                                        blur_radius: px(0.),
                                        spread_radius: px(0.),
                                        inset: true,
                                    },
                                ]),
                        ),
                )
                .into_any_element(),
            // `.progress-placeholder`: 8px tall, 10px below the status.
            None => div()
                .parity("update-splash-placeholder")
                .w_full()
                .mt(px(10.))
                .h(px(8.))
                .into_any_element(),
        };
        let artwork: AnyElement = match frame {
            Some(frame) => img(frame).size(px(200.)).into_any_element(),
            None => div()
                .size(px(200.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(96.))
                        .rounded_full()
                        .bg(rgba(BRAND_RING))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            svg()
                                .path("icons/gravecord_mark.svg")
                                .size(px(52.))
                                .text_color(rgb(WHITE)),
                        ),
                )
                .into_any_element(),
        };
        let detail = self.detail_line();
        let skip_button = (self.stalled && self.progress_handle.is_some()).then(|| {
            let handle = self.progress_handle.clone();
            div()
                .id("update-splash-skip")
                .occlude()
                .mt(px(8.))
                .px(px(12.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(rgba(BAR_TRACK))
                .hover(|s| s.bg(rgba(0xffffff2e)))
                .cursor_pointer()
                .font_family(SANS)
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight(500.))
                .text_color(rgb(WHITE))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, _| {
                    if let Some(progress) = &handle {
                        progress.skip();
                    }
                })
                .child("Open anyway")
        });
        div()
            .parity("update-splash")
            .size_full()
            .bg(rgb(ACCOUNT_GREY))
            .flex()
            .items_center()
            .justify_center()
            .pb(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(
                div()
                    .parity("update-splash-inner")
                    .w(px(INNER_WIDTH))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .parity("update-splash-image")
                            .size(px(200.))
                            .flex_none()
                            .child(artwork),
                    )
                    .child(
                        div()
                            .mt(px(IMAGE_STATUS_GAP))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(
                                div()
                                    .parity("update-splash-status")
                                    .w(px(260.))
                                    .h(px(STATUS_LINE))
                                    .font_family(SANS)
                                    .text_size(px(16.))
                                    .line_height(px(STATUS_LINE))
                                    .font_weight(FontWeight(500.))
                                    .font_features(super::voice_message::tnum())
                                    .text_color(rgb(WHITE))
                                    .text_center()
                                    .whitespace_nowrap()
                                    .child(self.status.text()),
                            )
                            .child(progress)
                            .children(detail.map(|text| {
                                div()
                                    .mt(px(8.))
                                    .w(px(260.))
                                    .font_family(SANS)
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .font_features(super::voice_message::tnum())
                                    .text_color(rgb(SUBTLE_TEXT))
                                    .text_center()
                                    .whitespace_nowrap()
                                    .child(text)
                            }))
                            .children(skip_button),
                    ),
            )
    }
}

/// Opens the splash in `status`. Fonts join before its first paint.
fn open(
    cx: &mut App,
    status: Status,
    progress_handle: Option<Arc<Progress>>,
    show: bool,
    focus: bool,
    fonts: &RefCell<Option<std::thread::JoinHandle<anyhow::Result<()>>>>,
    spinner_clip: bool,
) -> Option<WindowHandle<UpdateSplash>> {
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                // `<title>Discord Updater</title>`, with the app's name.
                title: Some("cloudcord Updater".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus,
            show,
            is_resizable: false,
            app_id: Some("cloudcord".into()),
            ..Default::default()
        },
        |_, cx| {
            crate::join_fonts(fonts);
            cx.new(|_| UpdateSplash::new(status, progress_handle))
        },
    );
    let window = match opened {
        Ok(window) => window,
        Err(error) => {
            tracing::warn!(%error, "the update splash did not open");
            return None;
        }
    };
    if spinner_clip {
        let task = cx
            .background_executor()
            .spawn(async { spinner::load_cached() });
        cx.spawn(async move |cx| {
            if let Some(clip) = task.await {
                let clip = Arc::new(clip);
                let _ = window.update(cx, |view, _, cx| {
                    view.clip = Some(clip);
                    cx.notify();
                });
            }
        })
        .detach();
    }
    Some(window)
}

/// What the splash does at a reading of the launch's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Wait,
    /// Nothing to install after all: the main window opens and the splash closes after it.
    OpenMain,
    /// The setup was started: the app quits.
    Quit,
}

/// The step for `phase`. `shown` is whether a splash is on screen; `held` is how long it has shown a started setup.
pub(crate) fn step(phase: Phase, shown: bool, held: Option<Duration>) -> Step {
    match phase {
        Phase::Start => Step::OpenMain,
        Phase::Quit | Phase::Handover => {
            if shown && held.is_none_or(|held| held < HOLD_FOR_SETUP) {
                Step::Wait
            } else {
                Step::Quit
            }
        }
        Phase::Checking | Phase::Downloading { .. } | Phase::Installing => Step::Wait,
    }
}

/// Whether closing the splash ends the app: always before the main window opened, as the official `closed` handler
/// does (also how the setup's `WM_CLOSE` ends a held splash); never after.
pub(crate) fn closing_quits(main_opened: bool) -> bool {
    !main_opened
}

/// How the splash ends the app; the start passes one that also stops the session it kept.
pub(crate) type Quit = Rc<dyn Fn(&mut App)>;

/// Shows the splash while the launch update runs: quits once the setup is started (and has closed the splash, or
/// [`HOLD_FOR_SETUP`] passed), or opens the main window (`open_main`) when there is nothing to install after all,
/// closing the splash after it.
#[cfg(all(test, feature = "capture"))]
pub(crate) fn run(
    cx: &mut App,
    progress: Arc<Progress>,
    show: bool,
    fonts: &RefCell<Option<std::thread::JoinHandle<anyhow::Result<()>>>>,
    restore: crate::RestoreTarget,
    open_main: Box<dyn FnOnce(&mut App)>,
    quit: Quit,
) {
    run_with_focus(cx, progress, show, show, fonts, restore, open_main, quit);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_with_focus(
    cx: &mut App,
    progress: Arc<Progress>,
    show: bool,
    focus: bool,
    fonts: &RefCell<Option<std::thread::JoinHandle<anyhow::Result<()>>>>,
    restore: crate::RestoreTarget,
    open_main: Box<dyn FnOnce(&mut App)>,
    quit: Quit,
) {
    let Some(window) = open(
        cx,
        Status::from_phase(progress.phase()),
        Some(progress.clone()),
        show,
        focus && show,
        fonts,
        true,
    ) else {
        // No splash: the update goes on without one.
        wait_without_window(cx, progress, open_main, quit);
        return;
    };
    if show && focus {
        cx.activate(true);
    }
    *restore.borrow_mut() = Some((window.into(), None));
    let launched = Rc::new(Cell::new(false));
    let quit_called = Rc::new(Cell::new(false));
    let quit_once: Quit = {
        let quit_called = quit_called.clone();
        Rc::new(move |cx: &mut App| {
            if !quit_called.replace(true) {
                quit(cx);
            }
        })
    };
    let closed_before = launched.clone();
    let splash_id = window.window_id();
    let closed_quit = quit_once.clone();
    cx.on_window_closed(move |cx, closed| {
        if closed == splash_id && closing_quits(closed_before.get()) {
            closed_quit(cx);
        }
    })
    .detach();
    let mut open_main = Some(open_main);
    cx.spawn(async move |cx| {
        let mut held_since: Option<Instant> = None;
        loop {
            cx.background_executor().timer(POLL).await;
            let phase = progress.phase();
            // The executor's clock (a test's fake one), not the wall clock.
            let now = cx.background_executor().now();
            if window
                .update(cx, |view, _, cx| view.sync_phase(phase, now, cx))
                .is_err()
            {
                // The splash is gone (closed, or by the setup): guarantee exit if main never opened.
                if !launched.get() {
                    cx.update(|cx| quit_once(cx));
                }
                break;
            }
            if matches!(phase, Phase::Quit | Phase::Handover) && held_since.is_none() {
                held_since = Some(now);
            }
            match step(
                phase,
                show,
                held_since.map(|since| now.duration_since(since)),
            ) {
                Step::Wait => {}
                Step::OpenMain => {
                    launched.set(true);
                    if let Some(open_main) = open_main.take() {
                        cx.update(open_main);
                    }
                    cx.background_executor().timer(CLOSE_AFTER_MAIN).await;
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                    break;
                }
                Step::Quit => {
                    if held_since.is_some() {
                        tracing::info!(
                            "launch update: the setup did not close the splash in time; quitting"
                        );
                    }
                    cx.update(|cx| quit_once(cx));
                    break;
                }
            }
        }
    })
    .detach();
}

/// The launch update without a splash on screen (started minimized, or it could not open): the same ending, with no
/// wait for the setup.
fn wait_without_window(
    cx: &mut App,
    progress: Arc<Progress>,
    open_main: Box<dyn FnOnce(&mut App)>,
    quit: Quit,
) {
    let mut open_main = Some(open_main);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL).await;
            match step(progress.phase(), false, None) {
                Step::Wait => {}
                Step::OpenMain => {
                    if let Some(open_main) = open_main.take() {
                        cx.update(open_main);
                    }
                    break;
                }
                Step::Quit => {
                    cx.update(|cx| quit(cx));
                    break;
                }
            }
        }
    })
    .detach();
}

/// `--update-splash <state>`: the state a capture preview shows.
#[cfg(feature = "capture")]
pub(crate) fn preview_status(args: impl Iterator<Item = String>) -> Option<Status> {
    let args: Vec<String> = args.collect();
    let at = args.iter().position(|arg| arg == "--update-splash")?;
    Status::named(args.get(at + 1)?)
}

/// Shows the splash in `status` with no updater behind it, and with `--capture <png>` saves it and quits.
#[cfg(feature = "capture")]
pub(crate) fn preview(
    cx: &mut App,
    status: Status,
    capture: Option<(std::path::PathBuf, u64)>,
    fonts: &RefCell<Option<std::thread::JoinHandle<anyhow::Result<()>>>>,
) {
    let Some(window) = open(cx, status, None, true, false, fonts, false) else {
        cx.quit();
        return;
    };
    let Some((path, settle_ms)) = capture else {
        return;
    };
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(settle_ms))
            .await;
        cx.update(|cx| {
            crate::write_capture(cx, window.into(), &path);
            cx.quit();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_line_uses_the_hosts_words() {
        assert_eq!(Status::Checking.text(), "Checking for updates\u{2026}");
        assert_eq!(Status::Launching.text(), "Starting\u{2026}");
        let downloading = Status::Downloading {
            current: 1,
            total: 1,
            progress: None,
        };
        assert_eq!(downloading.text(), "Downloading update 1 of 1\u{2026}");
        let first = Status::Downloading {
            current: 0,
            total: 2,
            progress: None,
        };
        assert_eq!(first.text(), "Downloading updates\u{2026}");
        assert_eq!(
            Status::Installing {
                current: 1,
                total: 1
            }
            .text(),
            "Installing update 1 of 1\u{2026}"
        );
        assert_eq!(
            Status::Installing {
                current: 0,
                total: 1
            }
            .text(),
            "Installing updates\u{2026}"
        );
    }

    #[test]
    fn the_launchs_phases_map_to_the_splash_states_with_a_bar_only_while_downloading() {
        assert_eq!(Status::from_phase(Phase::Checking), Status::Checking);
        let half = Status::from_phase(Phase::Downloading {
            done: 50,
            total: 200,
        });
        assert_eq!(half.progress(), Some(25.));
        assert_eq!(half.text(), "Downloading update 1 of 1\u{2026}");
        assert_eq!(
            Status::from_phase(Phase::Downloading { done: 9, total: 0 }).progress(),
            Some(0.)
        );
        for phase in [Phase::Installing, Phase::Quit] {
            let status = Status::from_phase(phase);
            assert_eq!(status.text(), "Installing update 1 of 1\u{2026}");
            assert_eq!(status.progress(), None);
        }
        // A staged setup: the host's count-less words.
        assert_eq!(
            Status::from_phase(Phase::Handover).text(),
            "Installing updates\u{2026}"
        );
        assert_eq!(Status::from_phase(Phase::Start), Status::Launching);
        assert_eq!(Status::Checking.progress(), None);
    }

    #[test]
    fn a_started_setup_holds_a_shown_splash_until_it_closes_it_or_the_hold_ends() {
        let just = Some(Duration::ZERO);
        let almost = Some(HOLD_FOR_SETUP - Duration::from_millis(1));
        for phase in [Phase::Quit, Phase::Handover] {
            assert_eq!(step(phase, true, None), Step::Wait);
            assert_eq!(step(phase, true, just), Step::Wait);
            assert_eq!(step(phase, true, almost), Step::Wait);
            assert_eq!(step(phase, true, Some(HOLD_FOR_SETUP)), Step::Quit);
            // Started minimized: nothing on screen to hold, the app quits at once.
            assert_eq!(step(phase, false, None), Step::Quit);
        }
        for shown in [true, false] {
            assert_eq!(step(Phase::Start, shown, None), Step::OpenMain);
            for phase in [
                Phase::Checking,
                Phase::Downloading { done: 1, total: 2 },
                Phase::Installing,
            ] {
                assert_eq!(step(phase, shown, None), Step::Wait);
            }
        }
        assert!(closing_quits(false));
        assert!(!closing_quits(true));
    }
}

/// The splash's run against gpui's test platform: windows, the clock and the quit are the test's.
#[cfg(all(test, feature = "capture"))]
mod run_tests {
    use super::*;
    use gpui::{AnyWindowHandle, TestAppContext};

    struct Main;
    impl Render for Main {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[derive(Default)]
    struct Seen {
        quit_at: Cell<Option<Duration>>,
        main: RefCell<Option<AnyWindowHandle>>,
    }

    struct Run {
        progress: Arc<Progress>,
        seen: Rc<Seen>,
        restore: crate::RestoreTarget,
        started: Instant,
    }

    fn start(cx: &mut TestAppContext, phase: Phase, show: bool) -> Run {
        let progress = Arc::new(Progress::default());
        progress.set(phase);
        let seen = Rc::new(Seen::default());
        let restore: crate::RestoreTarget = Rc::default();
        let started = cx.executor().now();
        let executor = cx.executor();
        let (on_quit, on_main, target) = (seen.clone(), seen.clone(), restore.clone());
        cx.update(|cx| {
            let quit: Quit = Rc::new(move |_| {
                on_quit
                    .quit_at
                    .set(Some(executor.now().duration_since(started)))
            });
            let open_main = Box::new(move |cx: &mut App| {
                let window = cx
                    .open_window(WindowOptions::default(), |_, cx| cx.new(|_| Main))
                    .unwrap();
                *on_main.main.borrow_mut() = Some(window.into());
                *target.borrow_mut() = Some((window.into(), None));
            });
            run(
                cx,
                progress.clone(),
                show,
                &RefCell::new(None),
                restore.clone(),
                open_main,
                quit,
            );
        });
        Run {
            progress,
            seen,
            restore,
            started,
        }
    }

    /// Moves the clock on by `time`, a poll at a time, running what each poll wakes.
    fn pass(cx: &mut TestAppContext, time: Duration) {
        let mut passed = Duration::ZERO;
        while passed < time {
            cx.executor().advance_clock(POLL);
            cx.run_until_parked();
            passed += POLL;
        }
    }

    fn splash(run: &Run) -> AnyWindowHandle {
        run.restore
            .borrow()
            .as_ref()
            .expect("a window to restore")
            .0
    }

    fn open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
        cx.update(|cx| cx.windows().contains(&window))
    }

    #[gpui::test]
    fn closing_the_splash_before_the_main_window_quits_and_never_opens_it(cx: &mut TestAppContext) {
        let run = start(cx, Phase::Downloading { done: 1, total: 4 }, true);
        pass(cx, POLL * 2);
        let window = splash(&run);
        assert_eq!(run.seen.quit_at.get(), None);
        cx.update(|cx| window.update(cx, |_, window, _| window.remove_window()))
            .unwrap();
        pass(cx, POLL * 4);
        assert!(run.seen.quit_at.get().is_some());
        // The download finishing later opens nothing.
        run.progress.set(Phase::Start);
        pass(cx, POLL * 4);
        assert!(run.seen.main.borrow().is_none());
    }

    #[gpui::test]
    fn started_minimized_an_update_never_holds_and_a_fallback_opens_the_main_window(
        cx: &mut TestAppContext,
    ) {
        // A staged setup handed over with no splash on screen: the app quits at the first reading.
        let staged = start(cx, Phase::Handover, false);
        pass(cx, POLL);
        assert_eq!(staged.seen.quit_at.get(), Some(POLL));
        assert!(staged.seen.main.borrow().is_none());
        // A download that ends with nothing to install opens the main window, minimized or not.
        let fallback = start(cx, Phase::Downloading { done: 0, total: 4 }, false);
        pass(cx, POLL * 2);
        fallback.progress.set(Phase::Start);
        pass(cx, POLL * 2);
        assert!(fallback.seen.main.borrow().is_some());
        assert_eq!(fallback.seen.quit_at.get(), None);
    }

    #[gpui::test]
    fn a_shown_splash_waits_for_the_setup_to_close_it_at_most_the_hold(cx: &mut TestAppContext) {
        let unanswered = start(cx, Phase::Handover, true);
        pass(cx, HOLD_FOR_SETUP - POLL * 2);
        assert_eq!(unanswered.seen.quit_at.get(), None);
        pass(cx, POLL * 4);
        let quit_at = unanswered.seen.quit_at.get().expect("the hold ended");
        assert!(quit_at >= HOLD_FOR_SETUP && quit_at <= HOLD_FOR_SETUP + POLL * 3);
        assert!(unanswered.started <= cx.executor().now());
        // The setup closes the splash a second in: the app quits then.
        let answered = start(cx, Phase::Quit, true);
        pass(cx, Duration::from_secs(1));
        let window = splash(&answered);
        cx.update(|cx| window.update(cx, |_, window, _| window.remove_window()))
            .unwrap();
        cx.run_until_parked();
        let quit_at = answered.seen.quit_at.get().expect("closed by the setup");
        assert!(quit_at < Duration::from_secs(2));
        assert!(answered.seen.main.borrow().is_none());
    }

    #[gpui::test]
    fn a_second_launch_while_the_splash_shows_brings_the_splash_then_the_main_window(
        cx: &mut TestAppContext,
    ) {
        let run = start(cx, Phase::Downloading { done: 1, total: 4 }, true);
        pass(cx, POLL);
        let window = splash(&run);
        assert!(run.restore.borrow().as_ref().unwrap().1.is_none());
        // Another window has the focus, as the window the user was in when launching again.
        let other = cx
            .update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Main)))
            .unwrap();
        cx.update(|cx| other.update(cx, |_, window, _| window.activate_window()))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.active_window()), Some(other.into()));
        let (requests, received) = tokio::sync::mpsc::channel(4);
        let target = run.restore.clone();
        cx.update(|cx| crate::serve_restore_requests(received, target, None, cx));
        requests.try_send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.active_window()), Some(window));
        // Nothing to install after all: the main window opens, becomes the window a later launch restores, and the
        // splash closes after it.
        run.progress.set(Phase::Start);
        pass(cx, POLL);
        let main = run.seen.main.borrow().expect("the main window opened");
        assert_eq!(run.restore.borrow().as_ref().unwrap().0, main);
        assert!(open(cx, window));
        pass(cx, CLOSE_AFTER_MAIN + POLL);
        assert!(!open(cx, window));
        assert!(open(cx, main));
        assert_eq!(run.seen.quit_at.get(), None);
    }

    #[test]
    fn detail_line_formats_live_download_speed() {
        let mut splash = UpdateSplash::new(
            Status::Downloading {
                current: 1,
                total: 1,
                progress: Some(42.),
            },
            None,
        );
        splash.bytes = Some((18_900_000, 44_600_000));
        splash.speed_bps = Some(95_000.);
        assert_eq!(
            splash.detail_line().as_deref(),
            Some("42% \u{2022} 18.9 / 44.6 MB \u{2022} 95 KB/s")
        );
        splash.speed_bps = Some(2_400_000.);
        assert_eq!(
            splash.detail_line().as_deref(),
            Some("42% \u{2022} 18.9 / 44.6 MB \u{2022} 2.4 MB/s")
        );
    }
}
