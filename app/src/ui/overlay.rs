//! The game overlay window (Overlay v3, the pinned build's out-of-process overlay; `dc_overlay` holds the rules).
//!
//! One process, one state: the window is a second gpui window whose view reads the app's `Root`, as the popped-out
//! call does (`call_popout.rs`). No second gateway or voice connection exists for it.
//!
//! - Shown while a running game this client tracks is the foreground window, the overlay is on globally and for that
//!   game, and its window is shown windowed, maximized or borderless (`dc_overlay::decision`). No call is needed:
//!   locked with nobody to list, the voice widget draws nothing (module 502812). It follows the focus as
//!   `discord_desktop_overlay.node` does (`dc_overlay::decision::Tracker`): hidden while another window has the focus,
//!   while the game's window is moved or resized, and while another application's window lies over the game; the
//!   foreground is read again every 100 ms, whatever the hooks said.
//! - Placed over the game's client area, topmost, click-through and never activated while locked; unlocked (the
//!   `TOGGLE_OVERLAY_INPUT_LOCK` keybind, Shift+` by default) it takes input, dims the game with `--background-scrim`
//!   and shows the toolbar and each widget's frame (`overlay_widgets.rs`). Escape locks it again (module 427830).
//! - Locked, the clickable regions (module 302614) take clicks: the cursor is followed and the window is made
//!   click-through everywhere else (`dc_overlay::platform::set_click_through`).
//! - The widgets come from `LayoutStore`'s `overlay_v3_default` layout, created at version 4 when the window opens
//!   (module 237984 `Vz`); moved while unlocked and stored as fractions of the window (`dc_overlay::drag`).
//! - The notifications widget lists `OverlayNotificationsStore`'s queue (`dc_overlay::notify`): the welcome nudge a
//!   second after the overlay is mounted, text messages a desktop notification would announce, and calls that ring.
//! - Screenshots and screen captures see it, as they see the official overlay, except while this account streams a
//!   window or a game, or Streamer Mode hides Discord from captures (`dc_overlay::decision::capture_excluded`).
//!   Out of the taskbar and Alt+Tab (`WS_EX_TOOLWINDOW`).
//!
//! A harness run never starts the foreground watcher, the cursor follower or the keybind (`kb_sync_hooks`); it opens
//! the window only on the harness's hidden desktop, and `overlay shot` renders it to a picture.

use super::motion::{Spring, SpringConfig};
use super::{Root, avatar_source, color, kerning};
use dc_overlay::decision::{self, Foreground, OverlayMethod, Rect};
use dc_overlay::layout::{self, Layout};
use dc_overlay::notify::{self, Kind, Options, Priority, Queue};
use dc_overlay::store::{self, AvatarSize, DisplayNameMode, OverlaySettings};
use dc_overlay::{nudge, voice, zones};
use dc_state::Id;
use dc_state::running_games::Game;
use dc_tokens::Theme;
use gpui::{
    AnyElement, Bounds, Context, Entity, FontWeight, IntoElement, Pixels, Render, Rgba, WeakEntity,
    Window, WindowHandle, canvas, div, img, prelude::*, px, rgba, svg,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

/// `eR` of module 911024: the crash notice stays ten seconds.
const CRASH_NOTICE_MS: f64 = 10_000.;
/// The id the crash notice's toast answers to.
const CRASH_TOAST: u64 = u64::MAX;

/// The harness's hidden desktop (`DESKTOP` of `xtask/src/headless.rs`).
const HIDDEN_DESKTOP: &str = "cloudcord-headless";

/// `username_ieJ4Sq` and `hiddenVoiceStatesText_ieJ4Sq`: `rgba(19,19,24,.8)`.
const PILL: u32 = 0x131318cc;
/// `connectedAnimationContainer_ieJ4Sq`: `#131318`.
const JOINED: u32 = 0x131318ff;

/// The overlay is forced to the Onyx theme (`themeOverride: ONYX`, drawn with the `theme-midnight` class).
pub(super) fn onyx(name: &str) -> Rgba {
    rgba(Theme::Midnight.color(name))
}

/// Whether the overlay window may open here: always in a normal run; in a harness run only on its hidden desktop.
pub(super) fn window_allowed_on(capture: bool, desktop: Option<&str>) -> bool {
    !capture || desktop == Some(HIDDEN_DESKTOP)
}

/// Whether this run does any overlay work at all: a harness run, or any normal non-test desktop run unless
/// disabled with `CLOUDCORD_OVERLAY=0` (for games whose anticheat objects to an overlay).
pub(super) fn gate_on(capture: bool, inert_or_test: bool, env: Option<&str>) -> bool {
    capture || (!inert_or_test && env != Some("0"))
}

/// [`gate_on`] for this run, read once.
pub(super) fn gate() -> bool {
    static GATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GATE.get_or_init(|| {
        let env = std::env::var("CLOUDCORD_OVERLAY").ok();
        let inert_or_test = cfg!(test) || crate::inert::on();
        gate_on(
            crate::storage::is_capture_run(),
            inert_or_test,
            env.as_deref(),
        )
    })
}

fn window_allowed() -> bool {
    if !gate() {
        return false;
    }
    #[cfg(windows)]
    let desktop = dc_overlay::platform::desktop_name();
    #[cfg(not(windows))]
    let desktop: Option<String> = None;
    window_allowed_on(crate::storage::is_capture_run(), desktop.as_deref())
}

/// Runs `build`, giving `None` when it panicked (logged at error level, no content).
pub(super) fn guarded<T>(build: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(build)) {
        Ok(value) => Some(value),
        Err(_) => {
            tracing::error!(
                "overlay: drawing the overlay failed; its window is closed for this session"
            );
            None
        }
    }
}

/// The window's root view: the overlay of the app's `Root`, at this window's size.
pub(crate) struct OverlayView {
    root: WeakEntity<Root>,
}

impl Render for OverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = window.viewport_size();
        let (width, height) = (f32::from(area.width), f32::from(area.height));
        // A panic while the overlay's elements are built closes the overlay window for the rest of the session; the
        // app goes on. It is caught inside the update so the app's state is handed back.
        let mut failed = false;
        let id = window.window_handle().window_id();
        let body = self.root.upgrade().and_then(|root| {
            super::image_cache::start(cx);
            root.update(cx, |root, cx| {
                if root.overlay.failed {
                    // Module 911024 `eM`: the crash notice stays ten seconds, then the window goes.
                    if let Some(notice) = root.overlay_crash_notice(cx) {
                        return Some((notice, false));
                    }
                    failed = true;
                    return None;
                }
                root.overlay.scale = window.scale_factor();
                #[cfg(feature = "capture")]
                {
                    root.overlay.probe.0 += 1;
                }
                root.overlay_capture_apply();
                let built = guarded(|| root.overlay_body(width, height, window, cx));
                // The pictures this frame drew without having them are asked for here: the main window may not be
                // drawing while a game is in front, and its frames are where the misses are otherwise sent.
                root.flush_image_demands(cx);
                match built {
                    // The widgets' button tooltips (module 968898) are drawn in this window.
                    Some(body) => Some((
                        div()
                            .size_full()
                            .child(body)
                            .children(root.tip_layer_in(Some(id)))
                            .into_any_element(),
                        root.overlay.animating,
                    )),
                    None => {
                        root.overlay_failed();
                        let notice = root.overlay_crash_notice(cx);
                        failed = notice.is_none();
                        notice.map(|notice| (notice, false))
                    }
                }
            })
        });
        if failed {
            window.remove_window();
        }
        let animating = body.as_ref().is_some_and(|(_, animating)| *animating);
        if animating {
            window.request_animation_frame();
        }
        div()
            .id("overlay-root")
            .size_full()
            .font_family(super::SANS)
            .font_features(kerning())
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let _ = this.root.update(cx, |root, cx| {
                    // The Chat widget's composer is the app's own: its keys first (Enter sends).
                    if root.composer_key(&event.keystroke, event.is_held, window, cx) {
                        cx.notify();
                        return;
                    }
                    // `td` of module 427830: Escape locks (a menu or the dialog closes first).
                    if event.keystroke.key == "escape" && !root.overlay.locked {
                        if root.overlay.menu.is_some() || root.overlay.report.is_some() {
                            root.overlay.menu = None;
                            root.overlay.report = None;
                            cx.notify();
                        } else {
                            root.overlay_toggle_lock(cx);
                        }
                    }
                });
            }))
            // `td`: Alt held hides the widgets' extras while unlocked (`OVERLAY_V3_SHOW_WIDGETS {show: false}`), its
            // release shows them again. gpui reports a modifier alone as a modifiers change.
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, _, cx| {
                    let alt = event.modifiers.alt;
                    let _ = this.root.update(cx, |root, cx| {
                        if !root.overlay.locked || !alt {
                            root.overlay_show_widgets(!alt, cx);
                        }
                    });
                },
            ))
            .children(body.map(|(body, _)| body))
    }
}

/// A made-up game in the foreground, for the harness.
#[derive(Clone)]
struct Demo {
    foreground: Foreground,
    game: Game,
}

/// A widget held by the pointer.
pub(super) struct WidgetDrag {
    pub id: String,
    pub drag: dc_overlay::drag::Drag,
    pub min_size: (f32, f32),
}

/// What a toast's click or buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToastAction {
    /// The toast itself: unlocks a locked overlay, or opens the message's channel.
    Click,
    Confirm,
    Cancel,
    Dismiss,
}

/// The kinds of toast this client raises (module 348639).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ToastKind {
    /// `OVERLAY_MOUNTED`'s welcome nudge.
    Welcome,
    /// `MESSAGE_CREATE`.
    #[default]
    Text,
    /// `CALL_CREATE` / `CALL_UPDATE` ringing this account.
    Call,
    /// `MESSAGE_CREATE` with a Join, Ask to Join or Request to Stream activity (`eT`).
    Activity,
    /// `ev`: a friend started playing.
    NowPlaying,
}

/// A toast's text in runs, each with the tag around it as `dc_intl::format_runs` gives them: `$b` is bold,
/// `keybindHook` a keybind drawn as keycaps, `gameIcon` the game's icon.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Rich(pub Vec<(String, Option<Box<str>>)>);

impl From<String> for Rich {
    fn from(text: String) -> Self {
        Self(vec![(text, None)])
    }
}

impl From<&str> for Rich {
    fn from(text: &str) -> Self {
        Self(vec![(text.to_owned(), None)])
    }
}

impl Rich {
    /// A message whose placeholders print nothing (`username: ""`): the runs without the blank start.
    pub fn trimmed(mut self) -> Self {
        if let Some((first, _)) = self.0.first_mut() {
            *first = first.trim_start().to_owned();
        }
        self.0.retain(|(text, _)| !text.is_empty());
        self
    }

    /// The text as one string, the tags dropped.
    #[cfg(test)]
    pub fn plain(&self) -> String {
        self.0.iter().map(|(text, _)| text.as_str()).collect()
    }

    pub fn has_hook(&self) -> bool {
        self.0
            .iter()
            .any(|(_, tag)| tag.as_deref().is_some_and(|tag| !tag.starts_with('$')))
    }
}

/// What a toast's buttons and click act on (the closures module 348639 gives each toast).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Payload {
    #[default]
    None,
    /// The welcome nudge: Go Live (`tx.H`), and Invite with this account's joinable activity.
    Welcome {
        go_live: bool,
        invite: Option<Value>,
    },
    /// Join (`F.A.join`): the sender's session and application.
    Join {
        user: Id,
        session: String,
        application: Id,
        channel: Id,
    },
    /// Yeah (`sendActivityInvite` of a JOIN to the channel) and Nope (`ACK_DECLINE_REQUEST_TO_JOIN`).
    JoinRequest {
        channel: Id,
        message: Id,
        activity: Value,
    },
    /// Stream (the Go Live flow, source picked) and Nope (`ACK_DECLINE_REQUEST_TO_STREAM`).
    StreamRequest { channel: Id, message: Id },
    /// A click opens the DM with the friend, while the chat experiment is on.
    NowPlaying { user: Id, chat: bool },
}

/// What a toast draws under its details (`renderFooter`, in `footer_yoCgi_`).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Footer {
    /// Module 907357 `ru`: the friends playing the game, at most five (the welcome nudge's `CONTENT_INVENTORY`).
    FriendsPlaying { gaming_id: String },
    /// Module 847181 `t3`: a text toast's inline reply, while it is expanded and unlocked and the overlay has no
    /// chat widget (`renderFooter(expanded, id, locked)`).
    Reply { channel: Id, message: Id },
}

/// One toast's content (the props of module 376113's `x`).
#[derive(Clone, Debug, Default)]
pub(super) struct Toast {
    pub kind: ToastKind,
    /// The image key of a 40 px picture.
    pub icon: Option<String>,
    pub title: Option<Rich>,
    pub body: Option<Rich>,
    pub hint: Option<Rich>,
    /// The text toast's hint is drawn only while locked and not expanded (`hint(t, e)` of `MESSAGE_CREATE`).
    pub hint_locked_only: bool,
    /// `maxBodyLines`; a text toast's doubles while it is expanded.
    pub max_lines: Option<usize>,
    pub confirm: Option<String>,
    pub cancel: Option<String>,
    pub click: Option<ToastAction>,
    pub channel: Option<Id>,
    /// `disableClickableRegions` of the toast itself.
    pub no_zone: bool,
    pub payload: Payload,
    pub footer: Option<Footer>,
    /// The Now Playing pill (`nowPlayingNotification*_LCQ2_0`): as wide as its line, fully rounded.
    pub pill: bool,
}

/// What the overlay holds between frames.
pub(super) struct Overlay {
    /// The foreground window the watcher last reported (none while unknown).
    foreground: Option<Foreground>,
    /// The game window the overlay is drawn over, the focused window and the move state (`discord_desktop_overlay`).
    tracker: decision::Tracker,
    /// The game the overlay follows (`tracker.target`): kept while the overlay itself has the focus.
    pub(super) focused: Option<Foreground>,
    /// Another application's window lies over the game (`dc_overlay::platform::covered`).
    covered: bool,
    /// `OverlayStore.isLocked(pid)`: locked unless unlocked by the keybind.
    pub(super) locked: bool,
    pub(super) sync_dirty: bool,
    window: Option<WindowHandle<OverlayView>>,
    hwnd: Option<isize>,
    /// The capture affinity last set on the window (`None`: not set since it was made).
    capture_excluded: Option<bool>,
    opening: bool,
    /// Where the window is shown now, and with which lock state its styles were set.
    pub(super) shown: Option<(Rect, bool)>,
    #[cfg(windows)]
    watcher: Option<dc_overlay::platform::Watcher>,
    demo: Option<Demo>,
    /// Capture runs only: voice rows drawn in place of the call's (`overlay rows`).
    demo_rows: Option<Vec<Row>>,
    /// The overlay's own clock (ms), for its transitions, springs and notification timers.
    clock: Instant,
    /// When the lock last changed (ms on the clock).
    lock_changed: f64,
    /// The window's size at its last draw (logical px) and its scale.
    pub(super) size: (f32, f32),
    scale: f32,
    pub(super) drag: Option<WidgetDrag>,
    /// Bounds of the widgets and toasts at their last paint, in the overlay window.
    pub(super) bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// The click zones painted in the last frame.
    zone_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Live video sources painted in the overlay window's last frame.
    pub(super) video_keys: RefCell<Vec<super::video_tiles::Key>>,
    pub(super) notices: Queue<Toast>,
    tick_at: Option<f64>,
    /// The game the overlay was mounted for, and when (the welcome nudge's clock).
    mounted: Option<u32>,
    /// When each member of the call was first seen (`connectedOn` of `SortedVoiceStateStore`), per channel.
    connected: (Option<Id>, HashMap<Id, f64>),
    /// When each row appeared (the `eS` hook's mount).
    rows_mounted: HashMap<Id, f64>,
    pub(super) springs: HashMap<(u64, u8), Spring>,
    /// The ringing channels toasts were raised for.
    calls: Vec<Id>,
    /// Click-through as last set while locked (the cursor follower).
    through: Option<bool>,
    follower: bool,
    pub(super) widgets_panel: bool,
    /// Something is still moving: the window asks for another frame.
    pub(super) animating: bool,
    /// A widget's Settings menu (modules 51444, 320490).
    pub(super) menu: Option<super::overlay_panel::OverlayMenu>,
    /// The Report a Problem dialog (module 967055).
    pub(super) report: Option<super::overlay_panel::ReportDialog>,
    /// `lockExtras` of every drag container: false while Alt is held (`OVERLAY_V3_SHOW_WIDGETS`).
    pub(super) show_widgets: bool,
    /// `Overlay-v3-Text-Chat-Store`.
    pub(super) text_chat: dc_overlay::text_chat::Store,
    /// The Chat widget's own list of the open channel's rows (the main window keeps its own), and what it was built
    /// for.
    pub(super) chat_list: gpui::ListState,
    pub(super) chat_rows: (Option<Id>, usize),
    /// Toasts drawn in the last frame, and the dismissed ones still leaving with when they left.
    pub(super) toasts_drawn: Vec<super::overlay_widgets::DrawnToast>,
    pub(super) leaving: Vec<(super::overlay_widgets::DrawnToast, f64)>,
    /// `disableClickableRegions` as last read: the cursor follower reads no storage.
    pub(super) clickable_disabled: bool,
    /// When the follower last looked at the game's window (ms on the clock).
    last_check: f64,
    /// Drawing the overlay panicked: the window is closed and not opened again this session.
    pub(super) failed: bool,
    /// The chat experiment's variation as the harness sets it (`overlay chat <n>`).
    pub(super) chat_variant: Option<Option<i64>>,
    /// The pointer in the window (logical px) at its last move: where a Settings menu opens.
    pub(super) pointer: (f32, f32),
    /// When drawing the overlay panicked (ms on the clock): the crash notice is up for ten seconds.
    pub(super) crashed: Option<f64>,
    /// The crash notice's end timer is running.
    pub(super) crash_timer: bool,
    /// The soundboard wheel (`SoundboardOverlayStore`, module 528772).
    pub(super) wheel: Option<super::overlay_wheel::Wheel>,
    /// A harness run: the sound the wheel would have played.
    pub(super) wheel_played: Option<String>,
    /// Overlay-specific Favorites (`OverlayFavoritesStore`, modules 406595 / 708653): separate from the app's
    /// Favorites server (`FRIENDS` tab user IDs and `MESSAGES` tab channel IDs).
    pub(super) favorite_users: std::collections::HashSet<Id>,
    pub(super) favorite_channels: std::collections::HashSet<Id>,
    /// Module 911024 (`eM`): Shift+click crash notice toggles the monospace stack trace box.
    pub(super) crash_show_trace: bool,
    pub(super) crash_trace: Option<String>,
    /// Module 907357 (`ts` invite button): timestamp (ms) when a play invite was sent to a user.
    pub(super) activity_invite_sent: HashMap<Id, f64>,
    /// `ey` of module 348639: when each friend's Now Playing toast was last sent or held back, per game.
    pub(super) now_playing_sent: HashMap<(String, Id), f64>,
    pub(super) now_playing_checked: f64,
    /// The Go Live and activity invite modals opened from a toast are drawn in the overlay while it is unlocked.
    pub(super) modals: bool,
    /// The toast under the pointer (`onMouseOver` of module 376113): it is expanded.
    pub(super) toast_hovered: Option<u64>,
    /// The inline reply box of the toast it belongs to; it lives while its footer is drawn.
    pub(super) reply: Option<(u64, Entity<crate::editor::Editor>)>,
    /// Capture runs only: how many times the overlay window built its content, and who its voice widget last drew
    /// as speaking.
    #[cfg(feature = "capture")]
    pub(super) probe: (u64, Vec<u64>),
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            foreground: None,
            tracker: decision::Tracker::default(),
            focused: None,
            covered: false,
            locked: true,
            sync_dirty: false,
            window: None,
            hwnd: None,
            capture_excluded: None,
            opening: false,
            shown: None,
            #[cfg(windows)]
            watcher: None,
            demo: None,
            demo_rows: None,
            clock: Instant::now(),
            lock_changed: f64::NEG_INFINITY,
            size: (decision::MIN_WIDTH as f32, decision::MIN_HEIGHT as f32),
            scale: 1.,
            drag: None,
            bounds: Rc::default(),
            zone_bounds: Rc::default(),
            notices: Queue::default(),
            tick_at: None,
            mounted: None,
            connected: (None, HashMap::new()),
            rows_mounted: HashMap::new(),
            springs: HashMap::new(),
            calls: Vec::new(),
            through: None,
            follower: false,
            widgets_panel: false,
            animating: false,
            menu: None,
            report: None,
            show_widgets: true,
            text_chat: dc_overlay::text_chat::Store::default(),
            chat_list: gpui::ListState::new(0, gpui::ListAlignment::Bottom, px(1000.)),
            chat_rows: (None, 0),
            toasts_drawn: Vec::new(),
            leaving: Vec::new(),
            clickable_disabled: false,
            last_check: 0.,
            failed: false,
            chat_variant: None,
            pointer: (0., 0.),
            wheel: None,
            wheel_played: None,
            crashed: None,
            crash_timer: false,
            favorite_users: std::collections::HashSet::new(),
            favorite_channels: std::collections::HashSet::new(),
            crash_show_trace: false,
            crash_trace: None,
            activity_invite_sent: HashMap::new(),
            now_playing_sent: HashMap::new(),
            now_playing_checked: f64::NEG_INFINITY,
            modals: false,
            toast_hovered: None,
            reply: None,
            video_keys: RefCell::new(Vec::new()),
            #[cfg(feature = "capture")]
            probe: (0, Vec::new()),
        }
    }
}

/// The "joined voice" pill of a row as drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Joined {
    pub opacity: f32,
    pub width: f32,
    /// `justConnected_ieJ4Sq`.
    pub just_connected: bool,
}

/// One row of the voice widget.
#[derive(Clone)]
pub(super) struct Row {
    pub id: u64,
    pub name: String,
    pub avatar: Option<std::sync::Arc<gpui::Image>>,
    pub speaking: bool,
    pub mute: bool,
    pub server_mute: bool,
    pub deaf: bool,
    pub server_deaf: bool,
    pub video: bool,
    /// Muted for this client only (`isLocalMute`); never for this account.
    pub local_mute: bool,
    /// Video turned off for this client only (`isLocalVideoDisabled`); never for this account.
    pub video_disabled: bool,
    /// Watching this account's stream (`isWatching`: a viewer of `getCurrentUserActiveStream`, not its owner).
    pub watching: bool,
    /// Streaming in this guild (`isStreaming`: `getStreamForUser`).
    pub streaming: bool,
    /// This account (`M`): it never shows the joined pill.
    pub current: bool,
}

#[cfg(windows)]
fn hwnd_of(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn hwnd_of(_: &Window) -> Option<isize> {
    None
}

// ----- the stores -----

impl Root {
    fn overlay_user(&self) -> Option<String> {
        self.stores
            .current_user
            .as_ref()
            .map(|user| user.id.to_string())
    }

    /// `OverlayStoreV2` for the signed-in account (the defaults when it holds nothing).
    pub(in crate::ui) fn overlay_settings(&self) -> OverlaySettings {
        let stored = crate::storage::get(store::OVERLAY_STORE).unwrap_or(Value::Null);
        self.overlay_user()
            .map(|user| store::settings_for(&stored, &user))
            .unwrap_or_default()
    }

    pub(in crate::ui) fn set_overlay_settings(&mut self, settings: &OverlaySettings) {
        let Some(user) = self.overlay_user() else {
            return;
        };
        let stored = crate::storage::get(store::OVERLAY_STORE).unwrap_or(Value::Null);
        crate::storage::set(
            store::OVERLAY_STORE,
            store::with_settings(&stored, &user, settings),
        );
    }

    /// `OverlayStore6`.
    pub(in crate::ui) fn overlay_global(&self) -> decision::Global {
        store::enabled(&crate::storage::get(store::ENABLED_STORE).unwrap_or(Value::Null))
    }

    pub(in crate::ui) fn overlay_layout(&self) -> Layout {
        Layout::from_json(&crate::storage::get(layout::STORE).unwrap_or(Value::Null))
    }

    pub(in crate::ui) fn save_overlay_layout(&mut self, layout: &Layout) {
        crate::storage::set(layout::STORE, layout.to_json());
    }

    /// A `LayoutStore` action on the overlay's layout, stored when it changed something.
    pub(super) fn overlay_change_layout(&mut self, change: impl FnOnce(&mut Layout) -> bool) {
        let mut layout = self.overlay_layout();
        if change(&mut layout) {
            self.save_overlay_layout(&layout);
        }
    }

    pub(in crate::ui) fn overlay_notification_disabled(&self, setting: &str) -> bool {
        store::notification_disabled(
            &crate::storage::get(store::SETTINGS_STORE).unwrap_or(Value::Null),
            setting,
        )
    }

    pub(in crate::ui) fn set_overlay_notification_disabled(
        &mut self,
        setting: &str,
        disabled: bool,
    ) {
        let stored = crate::storage::get(store::SETTINGS_STORE).unwrap_or(Value::Null);
        crate::storage::set(
            store::SETTINGS_STORE,
            store::set_notification_disabled(&stored, setting, disabled),
        );
    }

    /// A menu opened in the overlay window goes with the overlay's lock or the overlay itself.
    pub(super) fn overlay_close_context_menu(&mut self) {
        if std::mem::take(&mut self.context.in_overlay) {
            self.context.open = None;
        }
    }

    /// The overlay's clock in ms.
    pub(super) fn overlay_now(&self) -> f64 {
        self.overlay.clock.elapsed().as_secs_f64() * 1000.
    }

    /// Whether the separate overlay window is open, visible over a game, and currently displaying at least one live
    /// video tile.
    pub(super) fn overlay_showing_video(&self) -> bool {
        self.call.is_some()
            && !self.overlay.failed
            && self.overlay.window.is_some()
            && self.overlay.shown.is_some()
            && !self.overlay.video_keys.borrow().is_empty()
    }

    /// Snapshot of live video sources currently displayed by the separate overlay window (empty when hidden).
    pub(super) fn overlay_video_keys(&self) -> Vec<super::video_tiles::Key> {
        if self.overlay_showing_video() {
            self.overlay.video_keys.borrow().clone()
        } else {
            Vec::new()
        }
    }
}

/// The 40 px icon of a game's application (module 744700's `getApplicationIconURL` with `size: 40`) from the
/// `/applications/public` answer.
pub(super) fn game_icon_url(id: &str, body: &Value) -> Option<String> {
    let app = body
        .as_array()?
        .iter()
        .find(|app| app["id"].as_str() == Some(id))?;
    let icon = app["icon"].as_str()?;
    Some(format!(
        "https://cdn.discordapp.com/app-icons/{id}/{icon}.png?size=40"
    ))
}

/// Hiding an unlocked overlay locks its notifications store too (`OVERLAY_SET_INPUT_LOCKED {locked: true}`): the
/// focused toast gets its timer back and the held ones are let in. Returns whether it was unlocked.
pub(super) fn relock_on_hide<T: Clone>(notices: &mut Queue<T>, locked: bool, now: f64) -> bool {
    if locked {
        return false;
    }
    notices.set_locked(true, now);
    true
}

/// A fresh widget id (`LayoutStore` uses random UUIDs).
pub(super) fn new_widget_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

// ----- the decision and the window -----

impl Root {
    /// The game the focused window belongs to, when it is a running game this client tracks.
    fn overlay_focused_game(&self) -> Option<(Foreground, Game)> {
        let focused = self.overlay.focused?;
        if let Some(demo) = &self.overlay.demo
            && demo.foreground.pid == focused.pid
        {
            return Some((focused, demo.game.clone()));
        }
        let game = self
            .detect
            .store
            .running_games()
            .iter()
            .find(|game| game.pid == Some(focused.pid))?
            .clone();
        Some((focused, game))
    }

    /// The running game shown on the Game Overlay page's Current Game row: the focused one, else the first running
    /// one (`i8` of module 158935 reads the store's current game).
    pub(in crate::ui) fn overlay_current_game(&self) -> Option<Game> {
        if let Some((_, game)) = self.overlay_focused_game() {
            return Some(game);
        }
        if let Some(demo) = &self.overlay.demo {
            return Some(demo.game.clone());
        }
        self.detect
            .store
            .running_games()
            .iter()
            .find(|game| !game.is_launcher)
            .cloned()
    }

    /// The game's application icon (`getApplicationIconURL`, 40 px), once `/applications/public` and the picture
    /// have arrived. Also checks cached `app-icon:{id}` fetched by activity/profile views.
    pub(in crate::ui) fn overlay_game_icon(
        &self,
        id: Option<&str>,
    ) -> Option<std::sync::Arc<gpui::Image>> {
        let id = id?;
        if let Some(body) = self.fetched.get(&format!("presence-app:{id}"))
            && let Some(url) = game_icon_url(id, body)
            && let Some(image) = self.images.get(&url)
        {
            return Some(image.clone());
        }
        self.images.get(&format!("app-icon:{id}")).cloned()
    }

    /// Asks for what [`Self::overlay_game_icon`] reads (the application, then its picture), each once.
    pub(in crate::ui) fn overlay_request_game_icon(&mut self, id: &str) {
        if id.parse::<u64>().is_err() {
            return;
        }
        let key = format!("presence-app:{id}");
        if !self.fetched.contains_key(&key) {
            self.request_presence_apps_batch(&[id.to_owned()]);
            return;
        }
        if let Some(url) = self
            .fetched
            .get(&key)
            .and_then(|body| game_icon_url(id, body))
            && !self.images.contains_key(&url)
        {
            self.request_image(url.clone(), url);
        }
    }

    /// The welcome nudge's game icon ([`welcome_icon_url`]), asked for from the frame that misses it once the
    /// application has arrived.
    pub(in crate::ui) fn overlay_welcome_icon(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::Image>> {
        let url = self
            .fetched
            .get(&format!("presence-app:{id}"))
            .and_then(|body| welcome_icon_url(id, body, self.overlay.scale))?;
        if let Some(image) = self.images.get(&url) {
            return Some(image.clone());
        }
        self.want_image(url.clone(), url, cx);
        None
    }

    /// Asks for a game's application (`/applications/public`) once, for the welcome nudge's icon.
    fn overlay_fetch_application(&mut self, id: &str) {
        if id.parse::<u64>().is_ok() && !self.fetched.contains_key(&format!("presence-app:{id}")) {
            self.request_presence_apps_batch(&[id.to_owned()]);
        }
    }

    /// `eY` for a game as the overlay reads it.
    pub(in crate::ui) fn overlay_game_enablement(&self, game: &Game) -> decision::GameEnablement {
        let global = self.overlay_global();
        let (user_legacy, user_oop) = self.detect.store.overlay_override(game);
        let facts = decision::GameFacts {
            is_launcher: game.is_launcher,
            user_legacy,
            user_oop,
            database_overlay: None,
            in_database: game.id.is_some(),
            excluded: false,
        };
        decision::game_enablement(&facts, true, global.legacy)
    }

    /// Where the window is shown now and how, or none: `dc_overlay::decision::visible`.
    pub(super) fn overlay_target(&self) -> Option<(OverlayMethod, Rect)> {
        let (inputs, rect) = self.overlay_inputs();
        let method = decision::visible(&inputs)?;
        Some((method, rect?))
    }

    /// Why the overlay is not shown now, for the log.
    pub(super) fn overlay_hidden_reason(&self) -> &'static str {
        decision::hidden_reason(&self.overlay_inputs().0).unwrap_or("shown")
    }

    /// Drawing panicked (the error boundary `eP` of module 911024): the overlay locks (`OVERLAY_CRASHED`,
    /// `OVERLAY_SET_INPUT_LOCKED`) and shows "Discord Overlay has crashed!" with Reload Overlay for ten seconds
    /// (`eR`); dismissed or timed out, the window is let go and not opened again this session.
    pub(super) fn overlay_failed(&mut self) {
        self.overlay.failed = true;
        self.overlay.crashed = Some(self.overlay_now());
        self.overlay.crash_timer = false;
        self.overlay.locked = true;
        self.overlay.drag = None;
        self.overlay.menu = None;
        self.overlay.report = None;
        self.overlay.wheel = None;
        self.overlay_close_context_menu();
    }

    /// The crash notice while it is up, else `None` (and the window's handles are let go).
    fn overlay_crash_notice(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let since = self.overlay.crashed.map(|at| self.overlay_now() - at);
        if since.is_none_or(|since| since >= CRASH_NOTICE_MS) {
            self.overlay.crashed = None;
            super::memory_release::set_overlay_window(None);
            self.overlay.window = None;
            self.overlay.hwnd = None;
            self.overlay.capture_excluded = None;
            self.overlay.shown = None;
            self.overlay.video_keys.borrow_mut().clear();
            return None;
        }
        // One timer for the notice's end, armed on its first draw (not one per redraw).
        if !std::mem::replace(&mut self.overlay.crash_timer, true) {
            let wait = CRASH_NOTICE_MS - since.unwrap_or(0.);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(wait.ceil() as u64))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let toast = Toast {
            kind: ToastKind::Welcome,
            // `X.A` of module 144400 at 40 by 40.
            icon: Some("icon:overlay_crashed".to_owned()),
            title: Some(dc_intl::t("U38qZj").into()),
            confirm: Some(dc_intl::t("TzAl1a").to_owned()),
            ..Toast::default()
        };
        let (width, height) = self.overlay.size;
        let anchor = layout::anchor_pixels(
            layout::default_of(layout::NOTIFICATIONS)
                .map(|widget| widget.anchor)
                .unwrap_or_default(),
            width,
            height,
        );
        let show_trace = self.overlay.crash_show_trace;
        let trace_text = self
            .overlay
            .crash_trace
            .clone()
            .unwrap_or_else(|| "OverlayView::render panic (captured by boundary)".to_owned());
        Some(
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("overlay-crash-notice")
                        .absolute()
                        .left(px(anchor.left.unwrap_or(0.) + 10.))
                        .top(px(anchor.top.unwrap_or(0.) + 10.))
                        .w(px(300.))
                        // Module 911024 (`eM`): Shift+click toggles crash stack trace panel.
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                if event.modifiers.shift {
                                    this.overlay.crash_show_trace = !this.overlay.crash_show_trace;
                                    cx.notify();
                                }
                            }),
                        )
                        .child(self.overlay_toast(CRASH_TOAST, &toast, cx))
                        .child(self.overlay_zone_probe()),
                )
                .when(show_trace, |root| {
                    root.child(
                        div()
                            .id("overlay-crash-trace")
                            .absolute()
                            .left(px(anchor.left.unwrap_or(0.) + 10.))
                            .top(px(anchor.top.unwrap_or(0.) + 140.))
                            .w(px(420.))
                            .p(px(12.))
                            .rounded(px(8.))
                            .bg(rgba(0x131318f2))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .font_family("Consolas")
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-default"))
                            .child(trace_text),
                    )
                })
                .into_any_element(),
        )
    }

    /// Reload Overlay (`location.reload`): the overlay is drawn again from scratch.
    fn overlay_reload(&mut self, cx: &mut Context<Self>) {
        tracing::info!("overlay: reloaded after a crash");
        self.overlay.failed = false;
        self.overlay.crashed = None;
        self.overlay.springs.clear();
        self.overlay.toasts_drawn.clear();
        self.overlay.leaving.clear();
        cx.notify();
    }

    /// `OVERLAY_V3_SHOW_WIDGETS` (Alt held and released while unlocked).
    pub(super) fn overlay_show_widgets(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.overlay.show_widgets != show {
            self.overlay.show_widgets = show;
            tracing::debug!(
                "overlay extras {}",
                if show { "shown" } else { "hidden (Alt)" }
            );
            cx.notify();
        }
    }

    /// `WidgetRenderConfig` (`2025-11-overlay-chat`) for this account, or what the harness set.
    pub(super) fn overlay_chat_config(&self) -> dc_overlay::widgets::ChatConfig {
        let variant = self.overlay.chat_variant.unwrap_or_else(|| {
            self.stores
                .experiments
                .variant(dc_overlay::widgets::CHAT_EXPERIMENT)
        });
        dc_overlay::widgets::ChatConfig::of(variant)
    }

    fn overlay_inputs(&self) -> (decision::Inputs, Option<Rect>) {
        let global = self.overlay_global();
        // `OnVisibilityChanged`: the game window, or the overlay over it, has the focus.
        let in_front = self.overlay.tracker.in_front(self.overlay.hwnd);
        let focused = self
            .overlay_focused_game()
            .filter(|_| in_front)
            .map(|(foreground, game)| {
                let enabled = self.overlay_game_enablement(&game);
                let size = foreground.client;
                (
                    decision::Focused {
                        pid: foreground.pid,
                        fullscreen: foreground.fullscreen,
                        width: size.width.max(0) as u32,
                        height: size.height.max(0) as u32,
                    },
                    enabled,
                    size,
                )
            });
        let inputs = decision::Inputs {
            authenticated: self.stores.current_user.is_some(),
            global,
            oop_supported: true,
            focused: focused.map(|(focused, enabled, _)| (focused, enabled)),
            limited_interaction: false,
            moving: self.overlay.tracker.moving,
            covered: self.overlay.covered,
        };
        (inputs, focused.map(|(_, _, rect)| rect))
    }

    /// The method the Current Game row reports for the focused game (`getTrackedGameByPid(pid).overlayMethod`).
    pub(in crate::ui) fn overlay_current_method(&self) -> Option<OverlayMethod> {
        self.overlay_target().map(|(method, _)| method)
    }

    /// A process is a game the overlay tracks: a running game this client detected (or the harness's).
    fn overlay_tracks(&self, pid: u32) -> bool {
        self.overlay
            .demo
            .as_ref()
            .is_some_and(|demo| demo.foreground.pid == pid)
            || self
                .detect
                .store
                .running_games()
                .iter()
                .any(|game| game.pid == Some(pid))
    }

    /// The foreground watcher reported a change (`HandleFocusChanged` and the move hooks of the native module): the
    /// overlay's own window keeps the game it covers, an ignored window (Alt+Tab, the taskbar) changes nothing, a
    /// window of a tracked game becomes the one the overlay is drawn over, and any other window, the app's main window
    /// included, hides it.
    pub(super) fn overlay_watch_event(&mut self, event: decision::Watch, cx: &mut Context<Self>) {
        // A report the watcher queued just before it was stopped.
        #[cfg(windows)]
        if self.overlay.watcher.is_none() && !crate::storage::is_capture_run() {
            return;
        }
        match event {
            decision::Watch::Front(front) => {
                self.overlay.foreground = front;
                let tracked = front.is_some_and(|front| self.overlay_tracks(front.pid));
                let before = self.overlay.tracker.target.map(|target| target.hwnd);
                self.overlay
                    .tracker
                    .focus(front, |_| tracked, self.overlay.hwnd);
                let after = self.overlay.tracker.target.map(|target| target.hwnd);
                // Another game window: whether something covers it is looked at now, then by the follower.
                if after != before {
                    #[cfg(windows)]
                    {
                        self.overlay.covered = after.is_some_and(|hwnd| {
                            !crate::storage::is_capture_run() && dc_overlay::platform::covered(hwnd)
                        });
                    }
                    #[cfg(not(windows))]
                    {
                        self.overlay.covered = false;
                    }
                }
            }
            decision::Watch::MoveSize { pid, start } => {
                self.overlay.tracker.move_size(pid, start);
            }
        }
        self.overlay.focused = self.overlay.tracker.target;
        self.overlay_sync(cx);
    }

    /// [`Self::overlay_watch_event`] for one foreground window (the harness).
    pub(super) fn overlay_focus_changed(
        &mut self,
        foreground: Option<Foreground>,
        cx: &mut Context<Self>,
    ) {
        match foreground {
            Some(front) => self.overlay_watch_event(decision::Watch::Front(Some(front)), cx),
            None => {
                self.overlay.tracker.gone();
                self.overlay.focused = None;
                self.overlay_sync(cx);
            }
        }
    }

    /// The watcher runs while signed in, outside harness runs.
    fn overlay_watch(&mut self) {
        #[cfg(windows)]
        if gate()
            && self.overlay.watcher.is_none()
            && !crate::storage::is_capture_run()
            && self.stores.current_user.is_some()
        {
            let updates = self.updates.clone();
            match dc_overlay::platform::watch(move |event| {
                let _ = updates.send(crate::net::Update::OverlayFocus(event));
            }) {
                Ok(watcher) => self.overlay.watcher = Some(watcher),
                Err(error) => tracing::warn!("overlay foreground watcher not started: {error}"),
            }
        }
    }

    /// The overlay is switched off: the foreground hooks and their poll go (dropping the watcher removes them), the
    /// game it followed is forgotten so the cursor follower stops, and the window is closed rather than kept hidden.
    fn overlay_stand_down(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if self.overlay.watcher.take().is_some() {
            self.overlay.tracker = decision::Tracker::default();
            self.overlay.foreground = None;
            self.overlay.focused = None;
            self.overlay.covered = false;
            tracing::info!("overlay switched off: the foreground watcher stopped");
        }
        if let Some(handle) = self.overlay.window.take() {
            super::memory_release::set_overlay_window(None);
            self.overlay.hwnd = None;
            self.overlay.capture_excluded = None;
            self.overlay.shown = None;
            self.overlay.through = None;
            self.overlay.video_keys.borrow_mut().clear();
            // Deferred: this may run while the overlay window itself is being updated.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
            tracing::info!("overlay switched off: its window is closed");
        }
    }

    /// Whether the overlay window should be left out of captures now (`dc_overlay::decision::capture_excluded`): our
    /// own stream of a window, or Streamer Mode's content protection. A harness run never changes the real window.
    fn overlay_capture_wanted(&self) -> bool {
        if crate::storage::is_capture_run() {
            return false;
        }
        let window_stream = self.own_started().is_some_and(|started| {
            matches!(started.info.id, dc_media::screen::SourceId::Window(_))
        });
        decision::capture_excluded(window_stream, self.streamer_content_protection())
    }

    /// Sets the window's capture affinity when it differs from what was last set.
    fn overlay_capture_apply(&mut self) {
        let Some(_hwnd) = self.overlay.hwnd else {
            return;
        };
        let wanted = self.overlay_capture_wanted();
        if self.overlay.capture_excluded == Some(wanted) {
            return;
        }
        #[cfg(windows)]
        if !dc_overlay::platform::exclude_from_capture(_hwnd, wanted) {
            // Left unset, so the next frame or sync tries again.
            tracing::warn!("overlay: the capture affinity was not taken (excluded={wanted})");
            return;
        }
        self.overlay.capture_excluded = Some(wanted);
        tracing::info!("overlay: excluded from captures={wanted}");
    }

    /// Runs a change to the overlay window (placement, styles, visibility, focus) once the current update is over.
    /// Windows answers these calls with messages sent straight to the window (`WM_SIZE`, `WM_MOVE`, `WM_ACTIVATE`,
    /// mouse moves), and gpui drops the ones that arrive while the app is borrowed: a resize lost there leaves the
    /// window laid out, and drawn, at the size it had before. A spawned task runs from the event loop, outside any
    /// update (`cx.defer` would not: it runs while the effects of the same update are flushed), and tasks run in the
    /// order they were spawned, so a show followed by a hide still ends hidden.
    #[cfg(windows)]
    fn overlay_window_op(cx: &mut Context<Self>, op: impl FnOnce() + 'static) {
        cx.spawn(async move |_, _| op()).detach();
    }

    /// Brings the window in line with the decision: opened, placed and styled, or hidden (and locked again).
    pub(super) fn overlay_sync(&mut self, cx: &mut Context<Self>) {
        if !gate() || self.overlay.failed {
            return;
        }
        let possible = decision::window_possible(self.overlay_global());
        if possible {
            self.overlay_watch();
            self.overlay_capture_apply();
            // While the game is in front the follower runs, shown or not: a window that covered it may go, a move
            // ends.
            if self.overlay.tracker.in_front(self.overlay.hwnd) {
                self.overlay_follow_cursor(cx);
            }
        }
        let target = possible.then(|| self.overlay_target()).flatten();
        match target {
            Some((_, rect)) => {
                if self.overlay.window.is_none() {
                    self.overlay_open_window(cx);
                    return;
                }
                let locked = self.overlay.locked;
                if self.overlay.shown == Some((rect, locked)) {
                    return;
                }
                let first = self.overlay.shown.is_none();
                self.overlay.shown = Some((rect, locked));
                self.overlay.through = None;
                #[cfg(windows)]
                if let Some(hwnd) = self.overlay.hwnd {
                    Self::overlay_window_op(cx, move || {
                        dc_overlay::platform::style(hwnd, locked);
                        if !dc_overlay::platform::place_checked(hwnd, rect) {
                            tracing::warn!(
                                "overlay: the window does not cover the game after three placements"
                            );
                        }
                        let frame = dc_overlay::platform::frame_of_window(hwnd);
                        if frame != (0, 0, 0, 0) {
                            tracing::warn!("overlay: the window still has a frame {frame:?}");
                        }
                    });
                }
                tracing::info!(
                    "overlay shown {}x{} at {},{} locked={locked} first={first}",
                    rect.width,
                    rect.height,
                    rect.x,
                    rect.y
                );
                if first {
                    self.overlay_mounted(cx);
                }
                cx.notify();
            }
            None => {
                // A hidden overlay comes back locked (the window resets to locked when it is made again), and so does
                // its notifications store: a focused toast gets its timer back and held ones are released.
                let now = self.overlay_now();
                if relock_on_hide(&mut self.overlay.notices, self.overlay.locked, now) {
                    self.overlay.lock_changed = now;
                }
                self.overlay.locked = true;
                self.overlay.drag = None;
                self.overlay.menu = None;
                self.overlay.report = None;
                self.overlay.widgets_panel = false;
                self.overlay.wheel = None;
                self.overlay_close_context_menu();
                if self.overlay.shown.take().is_some() {
                    self.overlay.video_keys.borrow_mut().clear();
                    #[cfg(windows)]
                    if let Some(hwnd) = self.overlay.hwnd {
                        Self::overlay_window_op(cx, move || dc_overlay::platform::hide(hwnd));
                    }
                    tracing::info!("overlay hidden: {}", self.overlay_hidden_reason());
                    self.overlay_schedule_tick(cx);
                    cx.notify();
                }
                if !possible {
                    self.overlay_stand_down(cx);
                }
            }
        }
    }

    /// The overlay came up over a game (module 427830 `tf`): the layout exists at version 4 (module 237984), the
    /// cursor follower starts, and a second later the welcome nudge (`overlayMounted`, `OVERLAY_MOUNTED`).
    fn overlay_mounted(&mut self, cx: &mut Context<Self>) {
        let mut layout = self.overlay_layout();
        let before = layout.to_json();
        layout.ensure(&mut new_widget_id);
        if layout.to_json() != before {
            self.save_overlay_layout(&layout);
        }
        self.overlay_follow_cursor(cx);
        self.overlay_text_chat_mount();
        let pid = self.overlay.focused.map(|focused| focused.pid);
        if pid.is_none() || pid == self.overlay.mounted {
            return;
        }
        self.overlay.mounted = pid;
        // The welcome nudge's icon: the application and its picture are asked for during the mount delay.
        if let Some(id) = self.overlay_focused_game().and_then(|(_, game)| game.id) {
            self.overlay_fetch_application(&id);
        }
        let now = self.overlay_now();
        self.overlay.notices.tidy_text(0, now);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(notify::MOUNT_DELAY as u64))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.overlay.shown.is_some() {
                    this.overlay_welcome(cx);
                }
            });
        })
        .detach();
    }

    /// Each frame of the main view while a game has the focus: a setting changed on the page shows at once, and the
    /// calls that ring us are matched with their toasts.
    pub(super) fn overlay_frame(&mut self, cx: &mut Context<Self>) {
        if !gate() {
            return;
        }
        if std::mem::take(&mut self.overlay.sync_dirty)
            || self.overlay.focused.is_some()
            || self.overlay.shown.is_some()
        {
            self.overlay_sync(cx);
        }
        if self.overlay.shown.is_some() {
            self.overlay_calls(cx);
            // `syncWith([C.A], ev)`: the playing users are looked at again, at most once a second here.
            let now = self.overlay_now();
            if now - self.overlay.now_playing_checked >= 1000. {
                self.overlay.now_playing_checked = now;
                self.overlay_now_playing(cx);
            }
        }
    }

    fn overlay_open_window(&mut self, cx: &mut Context<Self>) {
        if self.overlay.opening || self.overlay.failed || !window_allowed() {
            return;
        }
        self.overlay.opening = true;
        let root = cx.entity().downgrade();
        // The window draws its first frame as it opens, and that frame reads this view.
        cx.defer(move |cx| {
            let bounds = gpui::Bounds::new(
                gpui::point(px(0.), px(0.)),
                gpui::size(
                    px(decision::MIN_WIDTH as f32),
                    px(decision::MIN_HEIGHT as f32),
                ),
            );
            let view = root.clone();
            let opened = cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    focus: false,
                    show: false,
                    kind: gpui::WindowKind::PopUp,
                    is_movable: false,
                    is_resizable: false,
                    is_minimizable: false,
                    window_background: gpui::WindowBackgroundAppearance::Transparent,
                    ..Default::default()
                },
                move |_, cx| {
                    cx.new(|cx| {
                        if let Some(entity) = view.upgrade() {
                            // Whatever changes the call or the settings redraws this window too.
                            cx.observe(&entity, |_, _, cx| cx.notify()).detach();
                        }
                        OverlayView { root: view }
                    })
                },
            );
            let hwnd = opened
                .as_ref()
                .ok()
                .and_then(|handle| handle.update(cx, |_, window, _| hwnd_of(window)).ok())
                .flatten();
            let _ = root.update(cx, |root, cx| {
                root.overlay.opening = false;
                match opened {
                    Ok(handle) => {
                        super::memory_release::set_overlay_window(Some(
                            handle.window_id().as_u64(),
                        ));
                        root.overlay.window = Some(handle);
                        root.overlay.hwnd = hwnd;
                        root.overlay.capture_excluded = None;
                        root.overlay.shown = None;
                        root.overlay_sync(cx);
                    }
                    Err(error) => tracing::warn!("overlay window not opened: {error}"),
                }
            });
        });
    }

    /// `TOGGLE_OVERLAY_INPUT_LOCK` (module 596339): `setInputLocked(!isLocked(pid), pid)` for the focused game. With
    /// no overlay over a game it does nothing.
    pub(in crate::ui) fn overlay_toggle_lock(&mut self, cx: &mut Context<Self>) {
        if self.overlay_target().is_none() {
            tracing::debug!("overlay lock ignored: {}", self.overlay_hidden_reason());
            return;
        }
        self.overlay.locked = !self.overlay.locked;
        self.overlay.drag = None;
        self.overlay.menu = None;
        self.overlay_close_context_menu();
        self.overlay.show_widgets = true;
        self.overlay.lock_changed = self.overlay_now();
        tracing::info!(
            "overlay {} (lock keybind, Escape, a close button or a click)",
            if self.overlay.locked {
                "locked"
            } else {
                "unlocked"
            }
        );
        // `OVERLAY_SET_INPUT_LOCKED` in the notifications store.
        let now = self.overlay_now();
        let locked = self.overlay.locked;
        self.overlay.notices.set_locked(locked, now);
        self.overlay_schedule_tick(cx);
        self.overlay_sync(cx);
        // Unlocked, the overlay takes the keyboard; locked, the game gets it back.
        #[cfg(windows)]
        if !crate::storage::is_capture_run() {
            let to = if self.overlay.locked {
                self.overlay.focused.map(|focused| focused.hwnd)
            } else {
                self.overlay.hwnd
            };
            if let Some(hwnd) = to {
                Self::overlay_window_op(cx, move || dc_overlay::platform::focus(hwnd));
            }
        }
    }

    /// The clickable regions of the last frame, as zones of the window.
    fn overlay_zones(&self) -> Vec<zones::Zone> {
        if self.overlay.clickable_disabled {
            return Vec::new();
        }
        let (width, height) = self.overlay.size;
        self.overlay
            .zone_bounds
            .borrow()
            .iter()
            .map(|bounds| {
                zones::zone_of(
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.origin.x + bounds.size.width),
                    f32::from(bounds.origin.y + bounds.size.height),
                    width,
                    height,
                )
            })
            .collect()
    }

    /// Who takes a click at a point of the window (logical px).
    pub(super) fn overlay_hit(&self, x: f32, y: f32) -> zones::Hit {
        let disabled = self.overlay.clickable_disabled;
        zones::hit(
            self.overlay.locked,
            disabled,
            &self.overlay_zones(),
            (x, y),
            self.overlay.size,
        )
    }

    /// While the game is in front, the cursor is followed every 16 ms: locked and shown, the window takes clicks only
    /// over a zone. Never in a harness run.
    fn overlay_follow_cursor(&mut self, cx: &mut Context<Self>) {
        if self.overlay.follower || crate::storage::is_capture_run() {
            return;
        }
        self.overlay.follower = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let going = this.update(cx, |this, cx| this.overlay_follow_step(cx));
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// One look at the cursor; false once the game is no longer in front. Every [`dc_overlay::platform::POLL_MS`]
    /// (the native module's timer) the game's window is looked at too: gone (the game quit), resized by itself (a
    /// resolution change), or covered by another application's window, the decision is taken again; the overlay's own
    /// window is put back on top, and placed again when something (a DPI change) moved it off the game.
    fn overlay_follow_step(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.overlay.tracker.in_front(self.overlay.hwnd) || self.overlay.failed {
            self.overlay.follower = false;
            return false;
        }
        let now = self.overlay_now();
        #[cfg(windows)]
        let poll = f64::from(dc_overlay::platform::POLL_MS);
        #[cfg(not(windows))]
        let poll = 100.;
        if now - self.overlay.last_check >= poll {
            self.overlay.last_check = now;
            #[cfg(windows)]
            if let Some(focused) = self.overlay.focused {
                if !dc_overlay::platform::window_alive(focused.hwnd) {
                    tracing::info!("overlay: the game's window is gone");
                    self.overlay_focus_changed(None, cx);
                } else {
                    if let Some(client) = dc_overlay::platform::client_rect_of(focused.hwnd)
                        && client != focused.client
                    {
                        let moved = Foreground { client, ..focused };
                        self.overlay.focused = Some(moved);
                        self.overlay.tracker.target = Some(moved);
                        tracing::info!("overlay: the game's window moved or changed size");
                    }
                    let covered = dc_overlay::platform::covered(focused.hwnd);
                    if covered != self.overlay.covered {
                        self.overlay.covered = covered;
                        tracing::info!(
                            "overlay: another application's window {} the game",
                            if covered { "is over" } else { "left" }
                        );
                    }
                }
                if let (Some(hwnd), Some((rect, _))) = (self.overlay.hwnd, self.overlay.shown) {
                    if dc_overlay::platform::client_rect_of(hwnd) != Some(rect) {
                        tracing::info!("overlay: the window was moved off the game, placed again");
                        self.overlay.shown = None;
                    } else {
                        Self::overlay_window_op(cx, move || dc_overlay::platform::raise(hwnd));
                    }
                }
            }
            self.overlay_sync(cx);
            if !self.overlay.tracker.in_front(self.overlay.hwnd) {
                self.overlay.follower = false;
                return false;
            }
        }
        #[cfg(windows)]
        if self.overlay.locked
            && self.overlay.shown.is_some()
            && let Some(hwnd) = self.overlay.hwnd
            && let Some(((x, y), (width, height))) = dc_overlay::platform::cursor(hwnd)
            && width > 0.
            && height > 0.
        {
            let (logical_w, logical_h) = self.overlay.size;
            let point = (x / width * logical_w, y / height * logical_h);
            let through = self.overlay_hit(point.0, point.1) == zones::Hit::Through;
            if self.overlay.through != Some(through) {
                self.overlay.through = Some(through);
                dc_overlay::platform::set_click_through(hwnd, through);
            }
        }
        true
    }

    /// Records the bounds of a click zone (`data-click-zone`) of this frame.
    pub(super) fn overlay_zone_probe(&self) -> impl IntoElement {
        let zones = self.overlay.zone_bounds.clone();
        canvas(
            move |bounds, _, _| zones.borrow_mut().push(bounds),
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

// ----- springs -----

impl Root {
    /// A spring keyed by `key`, created at `from` the first time, moving to `to`.
    fn overlay_spring(
        &mut self,
        key: (u64, u8),
        from: f32,
        to: f32,
        config: SpringConfig,
        now: f64,
    ) -> f32 {
        let spring = self
            .overlay
            .springs
            .entry(key)
            .or_insert_with(|| Spring::new(config, f64::from(from), now));
        spring.config = config;
        spring.retarget(f64::from(to), now);
        spring.step_to(now);
        if !spring.is_done() {
            self.overlay.animating = true;
        }
        spring.position() as f32
    }

    /// A toast's pose from its springs (`Ru` of module 57019): it comes in from `start` and rests at `rest`.
    pub(super) fn overlay_toast_pose(
        &mut self,
        id: u64,
        rest: notify::Pose,
        start: notify::Pose,
        now: f64,
    ) -> notify::Pose {
        let (tension, friction, mass) = notify::SPRING;
        let config = SpringConfig::new(tension, friction).mass(mass);
        // Not measured yet: drawn at rest, unseen, until its height is known.
        if rest.height == 0. && !self.overlay.springs.contains_key(&(id, 0)) {
            self.overlay.animating = true;
            return notify::Pose {
                opacity: 0.,
                ..rest
            };
        }
        notify::Pose {
            opacity: self.overlay_spring((id, 0), start.opacity, rest.opacity, config, now),
            scale: self.overlay_spring((id, 1), start.scale, rest.scale, config, now),
            offset: self.overlay_spring((id, 2), start.offset, rest.offset, config, now),
            content_opacity: self.overlay_spring(
                (id, 3),
                start.content_opacity,
                rest.content_opacity,
                config,
                now,
            ),
            height: self.overlay_spring((id, 4), start.height, rest.height, config, now),
        }
    }

    /// The joined pill of a row (`eI` and `eS` of module 502812).
    fn overlay_joined(&mut self, row: &Row, now: f64) -> Option<Joined> {
        if row.current {
            return None;
        }
        let connected = self
            .overlay
            .connected
            .1
            .get(&row.id)
            .copied()
            .unwrap_or(f64::NEG_INFINITY);
        let mounted = *self.overlay.rows_mounted.entry(row.id).or_insert(now);
        let (shown, entering) = voice::connected_animation(connected, mounted, now, false);
        if connected == f64::NEG_INFINITY || now - mounted > voice::CONNECTED_ANIMATION_MS + 1000. {
            return None;
        }
        if now - mounted < voice::CONNECTED_ANIMATION_MS + voice::CONNECTED_STEP_MS {
            self.overlay.animating = true;
        }
        let inner = self
            .overlay
            .bounds
            .borrow()
            .get(&format!("joined-{}", row.id))
            .map_or(0., |bounds| f32::from(bounds.size.width));
        let pill = self
            .overlay
            .bounds
            .borrow()
            .get(&format!("pill-{}", row.id))
            .map_or(0., |bounds| f32::from(bounds.size.width));
        let (width_config, opacity_config) = if entering {
            (voice::WIDTH_ENTER, voice::OPACITY_ENTER)
        } else {
            (voice::WIDTH_EXIT, voice::OPACITY_EXIT)
        };
        let spring = |(tension, friction, mass): (f64, f64, f64), clamp: bool| {
            SpringConfig::new(tension, friction).mass(mass).clamp(clamp)
        };
        let width = self.overlay_spring(
            (row.id, 8),
            pill,
            if shown { inner } else { pill },
            spring(width_config, !entering),
            now,
        );
        // The opacity leaves 300 ms after the pill closes.
        let leave_at = mounted
            + voice::CONNECTED_ANIMATION_MS
            + voice::CONNECTED_STEP_MS
            + voice::OPACITY_EXIT_DELAY_MS;
        let target = if shown || now < leave_at { 1. } else { 0. };
        let opacity = self.overlay_spring(
            (row.id, 9),
            0.,
            if shown || !entering { target } else { 0. },
            spring(opacity_config, !entering),
            now,
        );
        Some(Joined {
            opacity,
            width,
            just_connected: shown,
        })
    }
}

// ----- notifications -----

impl Root {
    /// Adds a toast and arms the timers.
    fn overlay_push(&mut self, toast: Toast, options: Options, cx: &mut Context<Self>) -> u64 {
        let now = self.overlay_now();
        let id = self.overlay.notices.push(toast, options, now);
        self.overlay_schedule_tick(cx);
        cx.notify();
        id
    }

    /// The next notification timer fires on time.
    fn overlay_schedule_tick(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.overlay.notices.next_deadline() else {
            return;
        };
        if self.overlay.tick_at.is_some_and(|at| at <= deadline) {
            return;
        }
        self.overlay.tick_at = Some(deadline);
        let wait = (deadline - self.overlay_now()).max(0.);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait.ceil() as u64))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.overlay.tick_at = None;
                let now = this.overlay_now();
                if this.overlay.notices.tick(now) {
                    cx.notify();
                }
                this.overlay_schedule_tick(cx);
            });
        })
        .detach();
    }

    /// The nudges `OVERLAY_MOUNTED` carries (module 427830): Go Live while the engine can capture, this account is not
    /// streaming and the game is known; in a server's voice channel it is the voice one.
    fn overlay_nudges(&self) -> Vec<nudge::Nudge> {
        let in_guild_voice = self.call.as_ref().is_some_and(|call| call.guild != 0);
        // Module 880144: video and desktop capture in the app, which the Windows build has.
        let capture = cfg!(windows);
        nudge::nudges(nudge::NudgeInputs {
            welcome_off: self.overlay_notification_disabled(store::WELCOME_GENERAL),
            go_live_off: self.overlay_notification_disabled(store::GO_LIVE_NUDGE),
            activity_off: self.overlay_notification_disabled(store::GAME_ACTIVITY),
            can_go_live: capture,
            streaming: self.own_stream_active(),
            game: self.overlay_focused_game().is_some(),
            in_guild_voice,
            supports_video: capture,
        })
    }

    /// This account's activities (`SelfPresenceStore.getActivities`).
    fn overlay_own_activities(&self) -> Vec<Value> {
        self.stores
            .current_user
            .as_ref()
            .and_then(|me| self.stores.presence.get(me.id, None))
            .map(|presence| presence.activities.clone())
            .unwrap_or_default()
    }

    /// `OVERLAY_MOUNTED`'s welcome nudge (module 348639): the game's icon, "Use Discord from the overlay while
    /// playing", "Press {keybind} to show" with the keybind as keycaps, eight seconds, urgent. Its Invite button
    /// (`6F9ivu`) when this account has a joinable activity, Go Live (`U76Ft2`) from a Go Live nudge, and the friends
    /// playing the game under it from `CONTENT_INVENTORY`.
    fn overlay_welcome(&mut self, cx: &mut Context<Self>) {
        let nudges = self.overlay_nudges();
        if nudges.is_empty() {
            return;
        }
        let game = self.overlay_focused_game().map(|(_, game)| game);
        let game_id = game.as_ref().and_then(|game| game.id.clone());
        if let Some(id) = &game_id {
            self.overlay_fetch_application(id);
        }
        let activities = self.overlay_own_activities();
        let joinable = nudge::joinable_activity(&activities, game_id.as_deref()).cloned();
        let parts = nudge::welcome(&nudges, joinable.is_some());
        let gaming_id = game_id.clone();
        let toast = Toast {
            kind: ToastKind::Welcome,
            icon: welcome_icon(game_id.as_deref()),
            title: Some(dc_intl::t("KWDIrh").into()),
            hint: Some(self.overlay_keybind_hint("z8/sgJ")),
            confirm: parts.go_live.then(|| dc_intl::t("U76Ft2").to_owned()),
            cancel: parts.invite.then(|| dc_intl::t("6F9ivu").to_owned()),
            click: Some(ToastAction::Click),
            payload: Payload::Welcome {
                go_live: parts.go_live,
                invite: joinable.filter(|_| parts.invite),
            },
            footer: gaming_id
                .filter(|_| parts.friends_footer)
                .map(|gaming_id| Footer::FriendsPlaying { gaming_id }),
            ..Toast::default()
        };
        self.overlay_push(
            toast,
            Options {
                priority: Priority::Urgent,
                kind: Kind::Nudge,
                duration: notify::NUDGE_DURATION,
                ..Options::default()
            },
            cx,
        );
    }

    /// `MESSAGE_CREATE` with a Join, Ask to Join or Request to Stream activity (module 348639): the toast for it, urgent,
    /// 30 seconds and then kept as timed out, one per activity, sender, channel and application. Returns whether the
    /// message was answered this way (otherwise it goes on as a text message).
    pub(super) fn overlay_activity_notice(
        &mut self,
        message: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlay.shown.is_none() {
            return false;
        }
        let Some(kind) = nudge::activity_kind(message) else {
            return false;
        };
        let (Some(channel), Some(message_id)) = (
            message["channel_id"]
                .as_str()
                .and_then(|id| id.parse::<Id>().ok()),
            message["id"].as_str().and_then(|id| id.parse::<Id>().ok()),
        ) else {
            return false;
        };
        let Some(sender) = dc_state::User::from_value(&message["author"]) else {
            return false;
        };
        if self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == sender.id)
        {
            return false;
        }
        let guild = self.stores.guild_of_channel(channel).map(|guild| guild.id);
        let (key, url) = avatar_source(&sender);
        if !self.images.contains_key(&key) {
            self.request_image(key.clone(), url);
        }
        // A Request to Stream without an application: the generic text, behind the guild experiment.
        if kind == nudge::STREAM_REQUEST && message["application"].is_null() {
            let on = guild.is_some_and(|guild| {
                self.guild_experiment_on("2026-10-request-to-stream-non-games", guild)
            });
            if !on {
                return false;
            }
            let Some(toast) =
                self.overlay_stream_request_toast(&sender, key, None, channel, message_id)
            else {
                return false;
            };
            self.overlay_push_activity(toast, kind, sender.id, channel, None, cx);
            return true;
        }
        let Some((_, game)) = self.overlay_focused_game() else {
            return false;
        };
        let Some(game_id) = game.id.clone() else {
            return false;
        };
        let party = message["activity"]["party_id"].as_str();
        let own = self.overlay_own_activities();
        let theirs = self
            .stores
            .presence
            .get(sender.id, None)
            .map(|presence| presence.activities.clone())
            .unwrap_or_default();
        let candidates = nudge::candidate_applications(&game_id, None, &[]);
        let found = candidates.iter().find_map(|application| {
            let pool = if kind == nudge::JOIN { &theirs } else { &own };
            pool.iter()
                .filter(|activity| {
                    activity["application_id"].as_str() == Some(application.as_str())
                })
                .find(|activity| nudge::matches_activity(kind, party, activity, application))
                .map(|activity| (application.clone(), activity.clone()))
        });
        let Some((application, activity)) = found else {
            return false;
        };
        let game_name = activity["name"]
            .as_str()
            .map(str::to_owned)
            .or(game.name.clone())
            .unwrap_or_default();
        let toast = match kind {
            nudge::JOIN => {
                if self.overlay_notification_disabled(store::GAME_ACTIVITY) {
                    return false;
                }
                let Some(session) = activity["session_id"].as_str().map(str::to_owned) else {
                    return false;
                };
                // `TB` of module 411238: the same icon, title and body as the message's desktop notification.
                let title = self.dm_display_name(&sender);
                let body = self.notification_body(message);
                Toast {
                    kind: ToastKind::Activity,
                    icon: Some(key),
                    title: Some(title.into()),
                    body: Some(body.into()),
                    confirm: Some(dc_intl::t("VJlc0S").to_owned()),
                    payload: Payload::Join {
                        user: sender.id,
                        session,
                        application: application.parse().unwrap_or(0),
                        channel,
                    },
                    ..Toast::default()
                }
            }
            nudge::JOIN_REQUEST => {
                if self.overlay_notification_disabled(store::GAME_ACTIVITY) {
                    return false;
                }
                let body = Rich(dc_intl::format_runs(
                    "VDODnv",
                    &[("username", "".into()), ("game", game_name.as_str().into())],
                ))
                .trimmed();
                Toast {
                    kind: ToastKind::Activity,
                    icon: Some(key),
                    title: Some(sender.username.as_str().into()),
                    body: Some(body),
                    confirm: Some(dc_intl::t("fgP/wX").to_owned()),
                    cancel: Some(dc_intl::t("tpXzJ+").to_owned()),
                    payload: Payload::JoinRequest {
                        channel,
                        message: message_id,
                        activity,
                    },
                    ..Toast::default()
                }
            }
            _ => {
                let Some(toast) = self.overlay_stream_request_toast(
                    &sender,
                    key,
                    Some(game_name.as_str()),
                    channel,
                    message_id,
                ) else {
                    return false;
                };
                toast
            }
        };
        self.overlay_push_activity(toast, kind, sender.id, channel, Some(&application), cx);
        true
    }

    /// `tR`: "{username}" over "asked for someone to stream {game}." (or "asked you to stream" without a game), Stream
    /// and Nope. None while the setting is off or this account already streams.
    fn overlay_stream_request_toast(
        &self,
        sender: &dc_state::User,
        icon: String,
        game: Option<&str>,
        channel: Id,
        message: Id,
    ) -> Option<Toast> {
        if self.overlay_notification_disabled(store::REQUEST_TO_STREAM) || self.own_stream_active()
        {
            return None;
        }
        let body = match game {
            Some(game) => {
                dc_intl::format_runs("jTbTAF", &[("username", "".into()), ("game", game.into())])
            }
            None => dc_intl::format_runs("d/qbC0", &[("username", "".into())]),
        };
        Some(Toast {
            kind: ToastKind::Activity,
            icon: Some(icon),
            title: Some(sender.username.as_str().into()),
            body: Some(Rich(body).trimmed()),
            confirm: Some(dc_intl::t("UGbmBp").to_owned()),
            cancel: Some(dc_intl::t("tpXzJ+").to_owned()),
            payload: Payload::StreamRequest { channel, message },
            ..Toast::default()
        })
    }

    /// `eT`: urgent, closed by the app (30 seconds, then timed out), keyed so a newer one replaces the older.
    fn overlay_push_activity(
        &mut self,
        toast: Toast,
        kind: u64,
        user: Id,
        channel: Id,
        application: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.overlay_push(
            toast,
            Options {
                priority: Priority::Urgent,
                externally_managed: true,
                channel: Some(channel),
                duration: notify::ACTIVITY_DURATION,
                unique_key: Some(nudge::activity_key(kind, user, channel, application)),
                ..Options::default()
            },
            cx,
        );
        let now = self.overlay_now();
        self.overlay.notices.dedupe(now);
    }

    /// `ACTIVITY_USER_ACTION` (module 348639): a JOIN for the overlay's game raises the user's name, "is joining your
    /// game via Discord." and "This may take a moment while their game launches.", urgent. Off with Game Activity.
    pub(in crate::ui) fn overlay_user_action(&mut self, data: &Value, cx: &mut Context<Self>) {
        if self.overlay.shown.is_none()
            || data["action_type"].as_u64() != Some(nudge::JOIN)
            || self.overlay_notification_disabled(store::GAME_ACTIVITY)
        {
            return;
        }
        let Some(game) = self.overlay_focused_game().and_then(|(_, game)| game.id) else {
            return;
        };
        let own_application = self
            .overlay_own_activities()
            .into_iter()
            .find_map(|activity| activity["application_id"].as_str().map(str::to_owned));
        let application = data["application_id"].as_str();
        if application != Some(game.as_str()) && application != own_application.as_deref() {
            return;
        }
        let Some(user) = dc_state::User::from_value(&data["user"]) else {
            return;
        };
        let (key, url) = avatar_source(&user);
        if !self.images.contains_key(&key) {
            self.request_image(key.clone(), url);
        }
        let toast = Toast {
            kind: ToastKind::Activity,
            icon: Some(key),
            title: Some(user.username.as_str().into()),
            body: Some(Rich(dc_intl::format_runs("Yk+uYG", &[("username", "".into())])).trimmed()),
            hint: Some(dc_intl::t("WRj1Wn").into()),
            ..Toast::default()
        };
        self.overlay_push(
            toast,
            Options {
                priority: Priority::Urgent,
                ..Options::default()
            },
            cx,
        );
    }

    /// `ev` (module 348639, synced with the playing users): a friend who started the overlay's game in the last two
    /// minutes and is not in this account's voice channel raises "{username} started playing {gameName}", at most
    /// once per 30 minutes for each friend and game.
    pub(in crate::ui) fn overlay_now_playing(&mut self, cx: &mut Context<Self>) {
        if self.overlay.shown.is_none() || self.overlay_notification_disabled(store::NOW_PLAYING) {
            return;
        }
        let Some(current) = self.overlay_focused_game().and_then(|(_, game)| game.id) else {
            return;
        };
        let config = self.overlay_chat_config();
        let different_off = self.overlay_notification_disabled(store::NOW_PLAYING_DIFFERENT_GAMES);
        let voice: Vec<Id> = self
            .call
            .as_ref()
            .map(|call| {
                self.stores
                    .voice_members(call.guild, call.channel)
                    .into_iter()
                    .map(|state| state.user_id)
                    .collect()
            })
            .unwrap_or_default();
        // `isGameSeen` (module 397369); this client keeps no application statistics.
        let seen: Vec<String> = self
            .detect
            .store
            .games_seen(false)
            .into_iter()
            .filter_map(|game| game.id)
            .collect();
        let now = chrono::Utc::now().timestamp_millis() as f64;
        let friends: Vec<Id> = self
            .stores
            .relationships
            .iter()
            .filter(|(_, kind)| **kind == super::friends::RELATIONSHIP_FRIEND)
            .map(|(id, _)| *id)
            .collect();
        for user in friends {
            let Some(activity) = self.stores.presence.get(user, None).and_then(|presence| {
                presence
                    .activities
                    .iter()
                    .find(|activity| activity["type"].as_u64() == Some(0))
                    .cloned()
            }) else {
                continue;
            };
            let Some(game) = activity["application_id"].as_str().map(str::to_owned) else {
                continue;
            };
            let started = activity["timestamps"]["start"]
                .as_f64()
                .or_else(|| activity["created_at"].as_f64());
            let same_voice = voice.contains(&user);
            let known = seen.contains(&game);
            let last_sent = self
                .overlay
                .now_playing_sent
                .get(&(game.clone(), user))
                .copied();
            let decision = nudge::now_playing(nudge::NowPlayingInputs {
                friend: true,
                started,
                same_voice,
                current_game: Some(current.as_str()),
                their_game: game.as_str(),
                show_different: config.show_now_playing_for_different_games,
                different_off,
                known_game: known,
                last_sent,
                now,
            });
            if decision == nudge::NowPlaying::Skip {
                continue;
            }
            self.overlay
                .now_playing_sent
                .insert((game.clone(), user), now);
            if decision == nudge::NowPlaying::Send {
                self.overlay_now_playing_toast(user, &game, &activity, config.has_chat, cx);
            }
        }
    }

    /// The Now Playing pill: the friend's 24 px avatar and "{username} started playing {gameIcon} {gameName}", one line,
    /// normal priority. A click opens the DM with them only while the chat experiment is on.
    fn overlay_now_playing_toast(
        &mut self,
        user: Id,
        game: &str,
        activity: &Value,
        chat: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(friend) = self.stores.users.get(&user).cloned() else {
            return;
        };
        let name = self
            .detect
            .store
            .running_games()
            .iter()
            .find(|running| running.id.as_deref() == Some(game))
            .and_then(|running| running.name.clone())
            .or_else(|| activity["name"].as_str().map(str::to_owned))
            .unwrap_or_default();
        if name.trim().is_empty() {
            return;
        }
        let (key, url) = avatar_source(&friend);
        if !self.images.contains_key(&key) {
            self.request_image(key.clone(), url);
        }
        self.overlay_request_game_icon(game);
        let username = self.dm_display_name(&friend);
        let body = dc_intl::format_runs(
            "q7/rgv",
            &[
                ("username", username.as_str().into()),
                ("gameName", name.as_str().into()),
                ("gameIcon", format!("game:{game}").as_str().into()),
            ],
        );
        let toast = Toast {
            kind: ToastKind::NowPlaying,
            icon: Some(key),
            body: Some(Rich(body)),
            max_lines: Some(1),
            click: chat.then_some(ToastAction::Click),
            no_zone: !chat,
            payload: Payload::NowPlaying { user, chat },
            pill: true,
            ..Toast::default()
        };
        self.overlay_push(toast, Options::default(), cx);
    }

    /// `STREAM_START` (module 348639): the clips reminder, "Press {keybind} to save a clip", while the Clips
    /// notifications are on, a `SAVE_CLIP` keybind is set and clipping is enabled.
    pub(in crate::ui) fn overlay_stream_started(&mut self, cx: &mut Context<Self>) {
        if self.overlay.shown.is_none() {
            return;
        }
        let Some(title) = clips_reminder_title(
            self.overlay_notification_disabled(store::CLIPS),
            self.clips.keybind_label(),
            self.clips_enabled(),
        ) else {
            return;
        };
        self.overlay_push(clips_toast(title), Options::default(), cx);
        self.overlay_schedule_tick(cx);
        cx.notify();
    }

    /// `tm` of module 907357 (`container_DKsPd0`): unlocked, the own activity of the focused game (`xl(altId ?? id)`)
    /// as the profile's activity card with Invite Friends (`6Qgrev`) when it is joinable, then the friends playing it
    /// without the header, at most 12. Without content inventory entries the widget needs the own activity.
    fn overlay_activity_content(&self, locked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if locked {
            return None;
        }
        let gaming_id = self.overlay_focused_game().and_then(|(_, game)| game.id)?;
        let me = self.stores.current_user.as_ref()?.id;
        let own = self.overlay_own_activities();
        let index = own
            .iter()
            .position(|activity| activity["application_id"].as_str() == Some(gaming_id.as_str()))?;
        let joinable = nudge::joinable_activity(&own, Some(&gaming_id)).cloned();
        // `activityCard_DKsPd0`: transparent, no padding, filling the row.
        let card = self
            .live_activity_cards_picked(
                me,
                super::live_activity::Surface::Popout,
                onyx("--text-strong").into(),
                onyx("--text-muted").into(),
                Some(&[(index, false)]),
                cx,
            )
            .into_iter()
            .next();
        // `inviteFriendsButton_DKsPd0`: 12 px above, 68 px in; a small secondary button opening the invite popout.
        let invite = joinable.map(|activity| {
            div()
                .id("overlay-activity-invite")
                .mt(px(12.))
                .ml(px(68.))
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .self_start()
                .rounded(px(8.))
                .border_1()
                .border_color(onyx("--control-secondary-border-default"))
                .bg(onyx("--control-secondary-background-default"))
                .text_color(onyx("--control-secondary-text-default"))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.overlay_open_invite_popout(&activity, cx);
                    cx.notify();
                }))
                .child(dc_intl::t("6Qgrev"))
        });
        let list = self.overlay_friends_playing(&gaming_id, 12, false, cx);
        Some(
            div()
                .id("overlay-activity-widget")
                .flex_1()
                .size_full()
                .max_w(px(300.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(rgba(0x131318f2))
                .border_1()
                .border_color(onyx("--border-subtle"))
                .flex()
                .flex_col()
                .children(card.map(|card| div().flex_1().child(card)))
                .children(invite)
                // `contentInventoryContainer_DKsPd0`: a line above, 12 px either side.
                .children(list.map(|list| {
                    div()
                        .mt(px(12.))
                        .pt(px(12.))
                        .border_t_1()
                        .border_color(onyx("--background-mod-strong"))
                        .child(list)
                }))
                .into_any_element(),
        )
    }

    /// `qf(activity, false, POPOUT)` from the overlay: unlocked, the activity invite modal drawn in the overlay.
    pub(super) fn overlay_open_invite_popout(&mut self, activity: &Value, cx: &mut Context<Self>) {
        if self.overlay.locked {
            self.overlay_toggle_lock(cx);
        }
        self.overlay.modals = true;
        self.open_activity_invite_modal(
            activity["application_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            activity["name"].as_str().unwrap_or_default().to_owned(),
            activity["party"]["id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            false,
            cx,
        );
    }

    /// A message the desktop notification announces (`MESSAGE_CREATE` with `lx`): a text toast, its expiry externally
    /// managed (it only times out), with "Click here or {keybind} to reply". Off with Text Chat Notifications.
    pub(super) fn overlay_text_notice(
        &mut self,
        channel: Id,
        message: Option<Id>,
        author: &dc_state::User,
        title: String,
        body: String,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.shown.is_none() || self.overlay_notification_disabled(store::TEXT_CHAT) {
            return;
        }
        // `renderFooter`: no inline reply with the chat widget or in Limited Interaction (module 366032 `$`).
        let footer = message
            .filter(|_| {
                !self.overlay_chat_config().has_chat
                    && self.overlay_current_method()
                        != Some(OverlayMethod::OutOfProcessLimitedInteraction)
            })
            .map(|message| Footer::Reply { channel, message });
        let (key, url) = avatar_source(author);
        if !self.images.contains_key(&key) {
            self.request_image(key.clone(), url);
        }
        // `hint(t, e)`: "Click here or {keybind} to reply" (`VMcw8s` with the chat experiment), locked and not
        // expanded only.
        let hint_key = if self.overlay_chat_config().has_chat {
            "VMcw8s"
        } else {
            "ykjOAJ"
        };
        let hint = self.overlay_keybind_hint(hint_key);
        let toast = Toast {
            kind: ToastKind::Text,
            icon: Some(key),
            title: Some(title.into()),
            body: Some(body.into()),
            hint: Some(hint),
            hint_locked_only: true,
            max_lines: Some(2),
            click: Some(ToastAction::Click),
            channel: Some(channel),
            footer,
            ..Toast::default()
        };
        self.overlay_push(
            toast,
            Options {
                kind: Kind::Text,
                externally_managed: true,
                channel: Some(channel),
                ..Options::default()
            },
            cx,
        );
        let now = self.overlay_now();
        self.overlay.notices.tidy_text(3, now);
    }

    /// Module 847181 `t3`: the reply box is mounted with the footer of the expanded, unlocked text toast and dropped
    /// with it. Mounting acks the channel up to the message (`ACK_INLINE_REPLY`); Enter sends to the channel (no
    /// reference), locks the overlay and dismisses the toast; Escape sets the toast back to active.
    pub(super) fn overlay_sync_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = reply_target(
            self.overlay.locked,
            self.overlay.toast_hovered,
            self.overlay
                .notices
                .visible(false)
                .into_iter()
                .map(|(_, entry)| entry),
        );
        let Some((id, channel, message, status)) = wanted else {
            self.overlay.reply = None;
            return;
        };
        if self.overlay.reply.as_ref().is_some_and(|(at, _)| *at == id) {
            return;
        }
        self.ack_channel(channel, message);
        let placeholder = self.overlay_reply_placeholder(channel);
        let editor = cx.new(|cx| {
            let mut editor = crate::editor::Editor::new(super::editor_style(), cx);
            editor.set_single_line(true);
            editor.set_markdown_preview(true);
            editor.set_placeholder(placeholder);
            editor
        });
        cx.subscribe(&editor, move |this, _, event, cx| {
            let now = this.overlay_now();
            match event {
                crate::editor::EditorEvent::Submit(text) => {
                    if text.trim().is_empty() || text.chars().count() > this.max_message_length() {
                        return;
                    }
                    this.start_local_send(
                        channel,
                        crate::plugins::outgoing(text),
                        Vec::new(),
                        None,
                        Vec::new(),
                    );
                    if !this.overlay.locked {
                        this.overlay_toggle_lock(cx);
                    }
                    this.overlay
                        .notices
                        .update_status(id, notify::Status::Dismissed, now);
                    this.overlay.reply = None;
                }
                crate::editor::EditorEvent::Cancel => {
                    this.overlay
                        .notices
                        .update_status(id, notify::Status::Active, now);
                }
                crate::editor::EditorEvent::Edited => {}
            }
            cx.notify();
        })
        .detach();
        // The focused toast is the one being replied to: its box takes the keyboard.
        if status == notify::Status::Focused {
            window.focus(&gpui::Focusable::focus_handle(editor.read(cx), cx), cx);
        }
        self.overlay.reply = Some((id, editor));
    }

    /// Module 480870 with module 47167's channel name: "Message @name" for a DM (`4c+CAx`), "Message #name",
    /// "Message \"thread\"" or a group's name for the rest (`8lzR/R`).
    fn overlay_reply_placeholder(&self, channel: Id) -> String {
        for guild in &self.stores.guilds {
            if let Some(found) = guild.channels.iter().find(|known| known.id == channel) {
                let name = format!("#{}", self.clean_channel_display_name(found));
                return dc_intl::t!("8lzR/R", channel = name);
            }
            if let Some(thread) = guild.threads.iter().find(|known| known.id == channel) {
                let name = format!("\"{}\"", thread.name);
                return dc_intl::t!("8lzR/R", channel = name);
            }
        }
        match self
            .stores
            .private_channels
            .iter()
            .find(|known| known.id == channel)
        {
            Some(dm) if dm.kind == 1 => {
                let name = format!("@{}", self.private_channel_name(dm));
                dc_intl::t!("4c+CAx", channel = name)
            }
            Some(group) => dc_intl::t!("8lzR/R", channel = self.private_channel_name(group)),
            None => dc_intl::t("MKDeyL").to_owned(),
        }
    }

    /// `CLIPS_SAVE_CLIP_START` and `CLIPS_SAVE_CLIP_ERROR` of a manual clip (module 348639 `ts`): "Saving clip"
    /// (`NBMK9m`) or "Unable to save clip" (`1ZbZuh`), the clips icon, the store's default options.
    pub(in crate::ui) fn overlay_clip_notice(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.overlay.shown.is_none() {
            return;
        }
        self.overlay_push(
            clips_toast(dc_intl::t(key).to_owned()),
            Options::default(),
            cx,
        );
        self.overlay_schedule_tick(cx);
        cx.notify();
    }

    /// `eO` and `CALL_DELETE`: a call that rings us gets its toast (Join Call / Decline), gone when it stops. None in
    /// Do Not Disturb or quiet mode.
    fn overlay_calls(&mut self, cx: &mut Context<Self>) {
        let dnd = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| self.stores.status(me.id) == "dnd");
        let ringing: Vec<Id> = self
            .stores
            .calls
            .get_incoming_calls(dnd || self.stores.notification_quiet_mode())
            .iter()
            .map(|call| call.channel)
            .collect();
        if ringing == self.overlay.calls {
            return;
        }
        let now = self.overlay_now();
        for gone in self.overlay.calls.clone() {
            if !ringing.contains(&gone)
                && let Some(id) = self.overlay.notices.call_of(gone)
            {
                self.overlay
                    .notices
                    .update_status(id, notify::Status::Dismissed, now);
            }
        }
        for channel in ringing.clone() {
            if self.overlay.notices.call_of(channel).is_some() {
                continue;
            }
            let toast = self.overlay_call_toast(channel);
            self.overlay_push(
                toast,
                Options {
                    priority: Priority::High,
                    kind: Kind::IncomingCall,
                    externally_managed: true,
                    channel: Some(channel),
                    ..Options::default()
                },
                cx,
            );
        }
        self.overlay.calls = ringing;
        cx.notify();
    }

    /// The call toast of a channel: its name and picture (`m1`, `Y`), "Incoming call...".
    fn overlay_call_toast(&mut self, channel: Id) -> Toast {
        let known = self
            .stores
            .private_channels
            .iter()
            .find(|known| known.id == channel)
            .cloned();
        let other = known
            .as_ref()
            .and_then(|known| known.recipients.first())
            .and_then(|id| self.stores.users.get(id))
            .cloned();
        let title = match (&known, &other) {
            (Some(known), _) if known.kind == 3 => known.name.clone().unwrap_or_else(|| {
                known
                    .recipients
                    .iter()
                    .filter_map(|id| self.stores.users.get(id))
                    .map(|user| user.display_name().to_owned())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            (_, Some(user)) => self.dm_display_name(user),
            _ => String::new(),
        };
        let icon = other.map(|user| {
            let (key, url) = avatar_source(&user);
            if !self.images.contains_key(&key) {
                self.request_image(key.clone(), url);
            }
            key
        });
        Toast {
            kind: ToastKind::Call,
            icon,
            title: Some(title.into()),
            body: Some(dc_intl::t("ssrVzG").into()),
            confirm: Some(dc_intl::t("0D/6Rz").to_owned()),
            cancel: Some(dc_intl::t("BVN4pL").to_owned()),
            channel: Some(channel),
            ..Toast::default()
        }
    }

    /// A toast was clicked, confirmed, declined or dismissed.
    pub(super) fn overlay_toast_action(
        &mut self,
        id: u64,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        // The crash notice: Reload Overlay reloads; its X (`hideNotification`) lets the window go.
        if id == CRASH_TOAST {
            match action {
                ToastAction::Confirm => self.overlay_reload(cx),
                ToastAction::Dismiss => {
                    self.overlay.crashed = None;
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        let now = self.overlay_now();
        let Some(toast) = self
            .overlay
            .notices
            .entries()
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.content.clone())
        else {
            return;
        };
        let dismiss = |this: &mut Self| {
            this.overlay
                .notices
                .update_status(id, notify::Status::Dismissed, now);
        };
        match (action, toast.kind) {
            (ToastAction::Dismiss, _) => dismiss(self),
            // Join Call (`call` / `selectVoiceChannel`) and Decline (`stopRinging`).
            (ToastAction::Confirm, ToastKind::Call) => {
                if let Some(channel) = toast.channel {
                    self.join_dm_call(channel, false, cx);
                }
                dismiss(self);
            }
            (ToastAction::Cancel, ToastKind::Call) => {
                if let Some(channel) = toast.channel {
                    self.stop_ringing(channel, None);
                }
            }
            // A text toast: a locked overlay unlocks, an unlocked one opens the channel in the app.
            (ToastAction::Click, ToastKind::Text) => {
                if self.overlay.locked {
                    self.overlay_toggle_lock(cx);
                } else if let Some(channel) = toast.channel {
                    self.open_notification_channel(channel, cx);
                }
            }
            (action, _) => self.overlay_payload_action(&toast.payload, action, cx, dismiss),
        }
        self.overlay_schedule_tick(cx);
        cx.notify();
    }

    /// The buttons and click of the welcome nudge, the activity toasts and the Now Playing pill (module 348639).
    fn overlay_payload_action(
        &mut self,
        payload: &Payload,
        action: ToastAction,
        cx: &mut Context<Self>,
        dismiss: impl Fn(&mut Self),
    ) {
        match payload_intent(payload, action, self.overlay.locked) {
            Intent::GoLive => {
                dismiss(self);
                self.overlay_go_live(cx);
            }
            Intent::Invite(activity) => {
                dismiss(self);
                self.overlay_open_invite_popout(&activity, cx);
            }
            Intent::Join {
                user,
                session,
                application,
                channel,
            } => {
                self.join_user_activity(user, session, application, Some(channel), cx);
                dismiss(self);
            }
            Intent::AcceptJoinRequest { channel, activity } => {
                let application = activity["application_id"]
                    .as_str()
                    .and_then(|id| id.parse::<Id>().ok());
                let party = activity["party"]["id"].as_str().map(str::to_owned);
                self.send_activity_invite(0, Some(channel), 1, application, party, cx);
                dismiss(self);
            }
            Intent::Decline { channel, message } => {
                self.ack_channel(channel, message);
                dismiss(self);
            }
            Intent::Stream { channel, message } => {
                self.overlay_go_live(cx);
                self.ack_channel(channel, message);
                dismiss(self);
            }
            Intent::OpenDm(user) => {
                self.open_dm_with(user, cx);
                if self.overlay.locked {
                    self.overlay_toggle_lock(cx);
                }
                dismiss(self);
            }
            Intent::Unlock => self.overlay_toggle_lock(cx),
            Intent::Nothing => {}
        }
    }

    /// `ts` of module 907357 without a joinable activity: the DM with the friend opens and "Want to play {gameName}?"
    /// (`UVBA9g`) is sent in it.
    pub(super) fn overlay_send_play_invite(
        &mut self,
        user: Id,
        game: &str,
        cx: &mut Context<Self>,
    ) {
        let content = dc_intl::format("UVBA9g", &[("gameName", game.into())]);
        let dm = self.dm_channel_for_user(user);
        self.open_dm_with(user, cx);
        if let Some(dm) = dm {
            let _ = self.requests.send(crate::net::Request::Rest {
                key: None,
                method: reqwest::Method::POST,
                route: format!("/channels/{dm}/messages"),
                body: Some(serde_json::json!({ "content": content })),
            });
        }
    }

    /// `tx.H` (module 46282) from the overlay: nothing outside a voice channel (`canStream` needs one); in one, the
    /// overlay unlocks and the Go Live modal opens over the game. The one-click start of the game's own window
    /// (module 474834) is not ported: the modal opens instead.
    fn overlay_go_live(&mut self, cx: &mut Context<Self>) {
        if self.call.is_none() || self.own_stream_active() {
            return;
        }
        if self.overlay.locked {
            self.overlay_toggle_lock(cx);
        }
        self.overlay.modals = true;
        self.open_go_live(cx);
    }

    /// The lock keybind as the overlay writes it (`dI(shortcut, true)`), `???` without one.
    pub(super) fn overlay_keybind_text(&self) -> String {
        self.overlay_lock_text()
    }

    /// Module 119191 (`sI`) / `RunningGameStore.canShowAdminWarning`: on Windows, keybinds cannot reach an elevated
    /// game unless our client is elevated too (no Discord input system service is installed).
    pub(super) fn overlay_keybind_admin_warning(&self) -> bool {
        let game_elevated = self
            .detect
            .store
            .visible_game()
            .is_some_and(|game| game.elevated);
        overlay_admin_warning_needed(
            cfg!(windows),
            game_elevated,
            dc_detect::is_current_process_elevated(),
        )
    }

    /// An overlay keybind hint (`z8/sgJ`, `ykjOAJ`, `VMcw8s`) in runs, the keybind as keycaps (`sI` of module 119191
    /// with `Jn()`), or module 119191's elevated-game admin warning (`PIeSHF`).
    pub(super) fn overlay_keybind_hint(&self, key: &str) -> Rich {
        if self.overlay_keybind_admin_warning() {
            return dc_intl::t("PIeSHF").into();
        }
        let keybind = self.overlay_keybind_text();
        Rich(dc_intl::format_runs(
            key,
            &[
                ("keybind", keybind.as_str().into()),
                ("keybindHook", keybind.as_str().into()),
            ],
        ))
    }

    /// Module 119191 `sI`: elevated-game admin warning line (`12/16` semibold, `--text-feedback-warning` when
    /// `highlight` else `--text-muted`). When `can_open_settings` is true, renders clickable `MVS9pV` opening Game
    /// Overlay settings and locking the overlay; otherwise renders `PIeSHF`.
    pub(super) fn overlay_keybind_admin_banner(
        &self,
        highlight: bool,
        can_open_settings: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.overlay_keybind_admin_warning() {
            return None;
        }
        let tint = onyx(if highlight {
            "--text-feedback-warning"
        } else {
            "--text-muted"
        });
        let text = if can_open_settings {
            dc_intl::t("MVS9pV")
                .replace("$[", "")
                .replace("](onSettingsClick)", "")
        } else {
            dc_intl::t("PIeSHF").to_owned()
        };
        let row = div()
            .id("overlay-keybind-admin-warning")
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(onyx("--background-surface-higher"))
            .border_1()
            .border_color(onyx("--border-subtle"))
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight(600.))
            .text_color(tint)
            .when(can_open_settings, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.overlay.locked {
                            this.overlay_toggle_lock(cx);
                        }
                        this.open_settings_section(dc_intl::tr("Game Overlay"), cx);
                    }))
            })
            .child(text);
        Some(row.into_any_element())
    }
}

/// Pure predicate for module 119191 (`showAdminWarning`).
pub(super) fn overlay_admin_warning_needed(
    is_windows: bool,
    visible_game_elevated: bool,
    self_elevated: bool,
) -> bool {
    is_windows && visible_game_elevated && !self_elevated
}

/// `getIconURL(LARGE)` of an application record (module 327891 through module 486020's `getGameAssetURL`): 160 px
/// at the screen's ratio (`kr`), PNG, `keep_aspect_ratio=false`, read from the `/applications/public` answer.
pub(super) fn welcome_icon_url(id: &str, body: &serde_json::Value, scale: f32) -> Option<String> {
    let app = body
        .as_array()?
        .iter()
        .find(|app| app["id"].as_str() == Some(id))?;
    let icon = app["icon"].as_str()?;
    Some(format!(
        "https://cdn.discordapp.com/app-icons/{id}/{icon}.png?size={}&keep_aspect_ratio=false",
        super::cdn::side_for(160., scale)
    ))
}

/// Module 348639 `ts` and the clips reminder: a title and `ClipsIcon` at `lg` (24 px), nothing to click.
pub(super) fn clips_toast(title: impl Into<Rich>) -> Toast {
    Toast {
        kind: ToastKind::Text,
        icon: Some("icon:overlay_clips".to_owned()),
        title: Some(title.into()),
        ..Toast::default()
    }
}

/// The clips reminder's title (`S5uhCN` with the `SAVE_CLIP` keybind), when `STREAM_START` raises it: the Clips
/// notifications on, a keybind set and clipping enabled (`T()`).
pub(super) fn clips_reminder_title(
    disabled: bool,
    keybind: Option<String>,
    clips_enabled: bool,
) -> Option<Rich> {
    if disabled || !clips_enabled {
        return None;
    }
    let keybind = keybind?;
    // `keybindHook`: the keybind as keycaps (module 22802 `b`).
    Some(Rich(dc_intl::format_runs(
        "S5uhCN",
        &[
            ("keybind", keybind.as_str().into()),
            ("keybindHook", keybind.as_str().into()),
        ],
    )))
}

/// What a toast's button or click asks for (module 348639's closures), before it is carried out.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Intent {
    /// The toast goes and the Go Live flow starts (`tx.H`).
    GoLive,
    /// The toast goes, the overlay unlocks and the invite modal opens on this activity (`ACTIVITY_INVITE_MODAL_OPEN`).
    Invite(Value),
    /// `F.A.join`.
    Join {
        user: Id,
        session: String,
        application: Id,
        channel: Id,
    },
    /// `sendActivityInvite` of a JOIN to the channel.
    AcceptJoinRequest {
        channel: Id,
        activity: Value,
    },
    /// The request is acknowledged and the toast goes.
    Decline {
        channel: Id,
        message: Id,
    },
    /// The Go Live flow with the source picked, the request acknowledged.
    Stream {
        channel: Id,
        message: Id,
    },
    /// The DM with the friend opens; a locked overlay unlocks.
    OpenDm(Id),
    Unlock,
    Nothing,
}

/// The toast whose inline reply is mounted: `renderFooter(expanded, id, locked)` draws it for the first listed text
/// toast that is expanded (hovered or focused) while unlocked.
pub(super) fn reply_target<'a>(
    locked: bool,
    hovered: Option<u64>,
    listed: impl IntoIterator<Item = &'a notify::Entry<Toast>>,
) -> Option<(u64, Id, Id, notify::Status)> {
    if locked {
        return None;
    }
    listed.into_iter().find_map(|entry| {
        let Some(Footer::Reply { channel, message }) = &entry.content.footer else {
            return None;
        };
        let expanded = entry.status == notify::Status::Focused || hovered == Some(entry.id);
        expanded.then_some((entry.id, *channel, *message, entry.status))
    })
}

pub(super) fn payload_intent(payload: &Payload, action: ToastAction, locked: bool) -> Intent {
    match (payload, action) {
        (Payload::Welcome { go_live: true, .. }, ToastAction::Confirm) => Intent::GoLive,
        (
            Payload::Welcome {
                invite: Some(activity),
                ..
            },
            ToastAction::Cancel,
        ) => Intent::Invite(activity.clone()),
        (
            Payload::Join {
                user,
                session,
                application,
                channel,
            },
            ToastAction::Confirm,
        ) => Intent::Join {
            user: *user,
            session: session.clone(),
            application: *application,
            channel: *channel,
        },
        (
            Payload::JoinRequest {
                channel, activity, ..
            },
            ToastAction::Confirm,
        ) => Intent::AcceptJoinRequest {
            channel: *channel,
            activity: activity.clone(),
        },
        (
            Payload::JoinRequest {
                channel, message, ..
            }
            | Payload::StreamRequest { channel, message },
            ToastAction::Cancel,
        ) => Intent::Decline {
            channel: *channel,
            message: *message,
        },
        (Payload::StreamRequest { channel, message }, ToastAction::Confirm) => Intent::Stream {
            channel: *channel,
            message: *message,
        },
        (Payload::NowPlaying { user, chat: true }, ToastAction::Click) => Intent::OpenDm(*user),
        (_, ToastAction::Click) if locked => Intent::Unlock,
        _ => Intent::Nothing,
    }
}

/// The keys of a keybind as its keycaps draw them: `Jn` splits the written keybind at " + ", the clips reminder at
/// "+".
pub(super) fn keycaps(keybind: &str) -> Vec<String> {
    let parts: Vec<&str> = if keybind.contains(" + ") {
        keybind.split(" + ").collect()
    } else {
        keybind.split('+').collect()
    };
    parts
        .into_iter()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The welcome nudge's icon key (`icon` of module 348639's `OVERLAY_MOUNTED` nudge): the game's application icon,
/// drawn by `overlay_toast` once the application and its picture have arrived. A game without an application id has
/// none, as `er` draws nothing for an unknown application.
pub(super) fn welcome_icon(application: Option<&str>) -> Option<String> {
    application
        .filter(|id| id.parse::<u64>().is_ok())
        .map(|id| format!("game:{id}"))
}

// ----- drawing the voice widget -----

/// The voice icons of a row (`Kc`, module 293277, as module 502812 passes it): the microphone when muted (a server
/// or local mute shows the deny icon), then the headphones (server deafened: the deny icon), then the camera (turned
/// off for this client: the slashed camera), then the eye of a viewer of this account's stream. The LIVE badge follows
/// them (see [`voice_row`]).
pub(super) fn voice_icons(row: &Row) -> Vec<&'static str> {
    let mut icons = Vec::new();
    if row.mute || row.server_mute {
        icons.push(if row.server_mute || row.local_mute {
            super::voice_marks::MIC_DENY
        } else {
            super::voice_marks::MIC_SLASH
        });
    }
    if row.deaf || row.server_deaf {
        icons.push(if row.server_deaf {
            "overlay_server_deafened"
        } else {
            super::voice_marks::HEADPHONES_SLASH
        });
    }
    if row.video {
        icons.push(if row.video_disabled {
            "overlay_video_slash"
        } else {
            "voice_member_camera"
        });
    }
    if row.watching {
        icons.push("clips_eye");
    }
    icons
}

/// What a row is drawn with besides its person.
#[derive(Clone, Copy)]
pub(super) struct RowLook {
    pub size: AvatarSize,
    pub locked: bool,
    pub preview: bool,
    pub names: DisplayNameMode,
    /// `flipped` (`!anchorLeft`): the row reads from the right, its avatar last.
    pub flipped: bool,
}

/// The avatar (`avatar_ieJ4Sq`) with the stylesheet's speaking outline: 1px `--green-300` 2px out (no volume level is
/// known, see `voice::ring_widths`).
fn voice_avatar(row: &Row, avatar: f32) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .size(px(avatar))
        .rounded_full()
        .children(
            row.avatar
                .clone()
                .map(|picture| img(picture).size(px(avatar)).rounded_full()),
        )
        .when(row.speaking, |this| {
            this.child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .left(px(-3.))
                    .size(px(avatar + 6.))
                    .rounded_full()
                    .border_1()
                    .border_color(onyx("--green-300")),
            )
        })
        .into_any_element()
}

/// One person (`voiceUser_ieJ4Sq`): the avatar, the joined pill over the row, the name pill with the voice icons;
/// mirrored when flipped. The pill's `box-shadow: var(--shadow-border) var(--shadow-high)` is two shadows without a
/// comma, which the browser rejects: none is drawn (the capture's computed `box-shadow` is `none`).
fn voice_row(
    row: &Row,
    look: RowLook,
    joined: Option<Joined>,
    bounds: &Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
) -> AnyElement {
    let avatar = look.size.pixels();
    let just = joined.is_some_and(|joined| joined.just_connected);
    let opacity = voice::row_opacity(look.locked, row.speaking, just);
    let name_shown = voice::name_shown(look.locked || look.preview, look.names, row.speaking);
    let icons = voice_icons(row);
    let live = row.streaming;
    let icon_row = (!icons.is_empty() || live).then(|| {
        div()
            .flex()
            .gap(px(voice::ICON_GAP))
            .when(look.flipped, |this| this.mr(px(4.)))
            .children(icons.into_iter().map(|name| {
                svg()
                    .path(format!("icons/{name}.svg"))
                    .size(px(voice::ICON))
                    .flex_none()
                    .text_color(gpui::white())
                    .opacity(0.5)
            }))
            // `isStreaming`: module 402216's round LIVE badge, without the icons' class.
            .when(live, |this| this.child(super::voice_invite::live_pill()))
    });
    let name = div()
        .whitespace_nowrap()
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight(500.))
        .text_color(onyx("--text-default"))
        .child(row.name.clone());
    let pill = name_shown.then(move || {
        let base = div()
            .relative()
            .h(px(voice::PILL_HEIGHT))
            .when(look.flipped, |this| this.mr(px(4.)).pl(px(4.)).pr(px(8.)))
            .when(!look.flipped, |this| {
                this.ml(px(voice::PILL_MARGIN))
                    .px(px(voice::PILL_PADDING_X))
            })
            .flex()
            .flex_shrink(1.)
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(16.))
            .border_1()
            .border_color(onyx("--border-subtle"))
            .bg(rgba(PILL))
            .opacity(0.8)
            .overflow_hidden();
        let base = if look.flipped {
            base.children(icon_row).child(name)
        } else {
            base.child(name).children(icon_row)
        };
        base.child(super::overlay_widgets::probe(
            bounds,
            format!("pill-{}", row.id),
        ))
    });
    // `connectedAnimationContainer_ieJ4Sq`: 36px from the avatar's side, 4px in from the top and bottom.
    let joined_pill = joined.filter(|joined| joined.opacity > 0.).map(|joined| {
        let text = dc_intl::format("uFcReq", &[("nick", row.name.clone().into())]);
        div()
            .absolute()
            .top(px(4.))
            .bottom(px(4.))
            .when(look.flipped, |this| this.right(px(36.)))
            .when(!look.flipped, |this| this.left(px(36.)))
            .w(px(joined.width.max(0.)))
            .overflow_hidden()
            .rounded(px(16.))
            .border_1()
            .border_color(onyx("--border-subtle"))
            .bg(rgba(JOINED))
            .opacity(joined.opacity)
            .child(
                // `width: fit-content`: the text's own width, whatever the clipping box is now.
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .when(look.flipped, |this| this.right_0())
                    .when(!look.flipped, |this| this.left_0())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .whitespace_nowrap()
                    .when(look.flipped, |this| this.pr(px(4.)))
                    .when(!look.flipped, |this| this.pl(px(8.)))
                    // The lottie (`animation_ieJ4Sq`, 24 px) is kept as its space.
                    .when(look.flipped, |this| {
                        this.child(div().size(px(24.)).flex_none())
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(500.))
                            .text_color(onyx("--text-default"))
                            .child(text),
                    )
                    .when(!look.flipped, |this| {
                        this.child(div().size(px(24.)).flex_none())
                    })
                    .child(super::overlay_widgets::probe(
                        bounds,
                        format!("joined-{}", row.id),
                    )),
            )
    });
    div()
        .relative()
        .flex()
        .items_center()
        .when(look.flipped, |this| this.justify_end())
        .h(px(avatar))
        .opacity(opacity)
        .when(!look.flipped, |this| this.child(voice_avatar(row, avatar)))
        .children(pill)
        .when(look.flipped, |this| this.child(voice_avatar(row, avatar)))
        // `z-index: 100`: the joined pill is drawn over the name pill.
        .children(joined_pill)
        .into_any_element()
}

/// The "+N others in voice" pill (`hiddenVoiceStates_ieJ4Sq`): the first two hidden people's pictures on a diagonal
/// (`DiagonalFacepile`), then the count, its text hard-coded English in the official client.
fn others_pill(
    count: usize,
    pictures: [Option<std::sync::Arc<gpui::Image>>; 2],
    look: RowLook,
) -> AnyElement {
    let size = look.size.pixels();
    let part = size / 1.5;
    let offset = part / 2.;
    let [back, front] = pictures;
    let facepile = div()
        .relative()
        .flex_none()
        .size(px(size))
        .children(back.map(|image| {
            img(image)
                .absolute()
                .left_0()
                .top_0()
                .size(px(part))
                .rounded_full()
        }))
        .children(front.map(|image| {
            img(image)
                .absolute()
                .left(px(offset))
                .top(px(offset))
                .size(px(part))
                .rounded_full()
        }));
    let text = div()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(16.))
        .border_1()
        .border_color(onyx("--border-subtle"))
        .bg(rgba(PILL))
        .opacity(0.8)
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight(500.))
        .text_color(onyx("--text-default"))
        .child(format!("+{count} others in voice"));
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .when(look.flipped, |this| this.flex_row_reverse())
        .when(look.locked, |this| this.opacity(0.4))
        .child(facepile)
        .child(text)
        .into_any_element()
}

/// The voice widget's list (`voiceUserContainer_ieJ4Sq`, module 502812 `ew`) for rows already in channel order.
pub(super) fn voice_list(
    rows: &[Row],
    settings: &OverlaySettings,
    max: i64,
    look: RowLook,
    joined: &HashMap<u64, Joined>,
    bounds: &Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
) -> AnyElement {
    let members: Vec<voice::Member> = rows
        .iter()
        .map(|row| voice::Member {
            id: row.id,
            speaking: row.speaking,
            current: row.current,
        })
        .collect();
    let ordered = voice::order(&members, max);
    let split = voice::split(&ordered, max, settings.display_user_mode);
    let find = |id: u64| rows.iter().find(|row| row.id == id);
    let pictures = [
        split
            .others
            .first()
            .and_then(|id| find(*id))
            .and_then(|row| row.avatar.clone()),
        split
            .others
            .get(1)
            .and_then(|id| find(*id))
            .and_then(|row| row.avatar.clone()),
    ];
    div()
        .flex()
        .flex_col()
        .gap(px(voice::ROW_GAP))
        .children(
            split
                .rows
                .iter()
                .filter_map(|id| find(*id))
                .filter(|row| {
                    voice::row_shown(
                        look.locked || look.preview,
                        settings.display_user_mode,
                        row.speaking,
                    )
                })
                .map(|row| voice_row(row, look, joined.get(&row.id).copied(), bounds)),
        )
        .when(split.others.len() > 1, |this| {
            this.child(others_pill(split.others.len(), pictures, look))
        })
        .into_any_element()
}

/// The settings page's preview header (`widgetHeaderContainer_DKMuWq`): the title pill and the pin button, 4px apart.
pub(super) fn widget_header(title: String, pinned: bool) -> AnyElement {
    div()
        .h(px(24.))
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .h(px(22.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(12.))
                .border_1()
                .border_color(rgba(0xffffff14))
                .bg(rgba(0x131318e6))
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight(600.))
                .text_color(onyx("--text-strong"))
                .whitespace_nowrap()
                .child(title),
        )
        .child(
            div()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if pinned {
                    onyx("--background-brand")
                } else {
                    rgba(0xffffff14)
                })
                .bg(rgba(0x131318e6))
                .child(
                    svg()
                        .path("icons/overlay_pin.svg")
                        .size(px(12.))
                        .text_color(if pinned {
                            onyx("--background-brand")
                        } else {
                            onyx("--interactive-text-active")
                        }),
                ),
        )
        .into_any_element()
}

impl Root {
    /// The people of the current call in `SortedVoiceStateStore`'s order (module 607567): streamers first, then by
    /// the shown name in lower case, then by id. Each one's first sighting is their `connectedOn`; whoever was there
    /// when the overlay first looked at the channel counts as long connected.
    fn overlay_call_rows(&mut self) -> Vec<Row> {
        if let Some(rows) = &self.overlay.demo_rows {
            return rows.clone();
        }
        let Some((guild, channel)) = self.call.as_ref().map(|call| (call.guild, call.channel))
        else {
            return Vec::new();
        };
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let states: Vec<dc_state::VoiceState> = self
            .stores
            .voice_members(guild, channel)
            .into_iter()
            .cloned()
            .collect();
        let now = self.overlay_now();
        let first_look = self.overlay.connected.0 != Some(channel);
        if first_look {
            self.overlay.connected = (Some(channel), HashMap::new());
            self.overlay.rows_mounted.clear();
        }
        // `getCurrentUserActiveStream` (module 616356) is this account's own stream: its viewers get the eye.
        let viewers: Vec<Id> = me
            .and_then(|me| self.video_stream_of(me))
            .filter(|info| info.role == dc_voice::streams::Role::Send)
            .map(|info| info.viewer_ids)
            .unwrap_or_default();
        let mut rows = Vec::new();
        for state in &states {
            let current = Some(state.user_id) == me;
            let local_mute = !current
                && self
                    .context
                    .mix
                    .get(&state.user_id)
                    .is_some_and(|mix| mix.1);
            let video_disabled = !current && super::call_menus::video_disabled(state.user_id);
            let watching = !current && viewers.contains(&state.user_id);
            let user = self
                .stores
                .users
                .get(&state.user_id)
                .cloned()
                .or_else(|| {
                    self.stores
                        .current_user
                        .clone()
                        .filter(|user| user.id == state.user_id)
                })
                .unwrap_or_default();
            let nick = self
                .stores
                .members
                .get(guild, state.user_id)
                .and_then(|member| member.nick.clone());
            let name = nick.unwrap_or_else(|| user.display_name().to_owned());
            self.overlay
                .connected
                .1
                .entry(state.user_id)
                .or_insert(if first_look { f64::NEG_INFINITY } else { now });
            let (key, url) = avatar_source(&user);
            if !self.images.contains_key(&key) {
                self.request_image(key.clone(), url);
            }
            rows.push((
                voice::sort_key(state.self_stream, &name, state.user_id),
                Row {
                    id: state.user_id,
                    name,
                    avatar: self.images.get(&key).cloned(),
                    speaking: self.voice_member_speaking(state)
                        || self.voice_member_soundboard_playing(state.user_id),
                    // `isVoiceMuted()` (module 288737): self mute, server mute, suppress, or raised hand.
                    mute: super::voice_marks::Marks::of(state, false).mute,
                    server_mute: state.mute || state.suppress,
                    deaf: state.self_deaf,
                    server_deaf: state.deaf,
                    video: state.self_video,
                    local_mute,
                    video_disabled,
                    watching,
                    streaming: state.self_stream,
                    current,
                },
            ));
        }
        let present: std::collections::HashSet<Id> =
            states.iter().map(|state| state.user_id).collect();
        self.overlay
            .rows_mounted
            .retain(|id, _| present.contains(id));
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows.into_iter().map(|(_, row)| row).collect()
    }

    /// Module 588860: opens the Overlay User context menu on right-clicking a voice row in the overlay.
    pub(super) fn open_overlay_user_menu(
        &mut self,
        user: Id,
        at: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let (guild, channel) = self
            .call
            .as_ref()
            .map(|c| (Some(c.guild), Some(c.channel)))
            .unwrap_or((self.guild, self.channel));
        self.open_context_menu(
            super::context_menu::Target::OverlayUser {
                user,
                guild,
                channel,
            },
            at,
            cx,
        );
        self.context.in_overlay = true;
        cx.notify();
    }

    /// The voice widget's content: the list, or unlocked with nobody to list the empty state (`O.g`: the voice icon at
    /// 24% under "Connect to a voice channel to see a list of users here.").
    fn overlay_voice_content(
        &mut self,
        widget: &layout::Widget,
        locked: bool,
        flipped: bool,
        show_empty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = self.overlay_settings();
        let rows = self.overlay_call_rows();
        #[cfg(feature = "capture")]
        {
            self.overlay.probe.1 = rows
                .iter()
                .filter(|row| row.speaking)
                .map(|row| row.id)
                .collect();
        }
        let in_channel = self.call.is_some() || self.overlay.demo_rows.is_some();
        let drawn = voice::widget_shown(!rows.is_empty(), in_channel, locked, widget.pinned);
        if drawn {
            let now = self.overlay_now();
            let mut joined = HashMap::new();
            for row in &rows {
                if let Some(motion) = self.overlay_joined(row, now) {
                    joined.insert(row.id, motion);
                }
            }
            let max = widget
                .meta("voiceStatesMaxShown")
                .and_then(Value::as_i64)
                .unwrap_or(layout::VOICE_MAX_SHOWN_DEFAULT);
            let look = RowLook {
                size: settings.avatar_size_mode,
                locked,
                preview: false,
                names: settings.display_name_mode,
                flipped,
            };
            let members: Vec<voice::Member> = rows
                .iter()
                .map(|row| voice::Member {
                    id: row.id,
                    speaking: row.speaking,
                    current: row.current,
                })
                .collect();
            let ordered = voice::order(&members, max);
            let split = voice::split(&ordered, max, settings.display_user_mode);
            let find = |id: u64| rows.iter().find(|row| row.id == id);
            let pictures = [
                split
                    .others
                    .first()
                    .and_then(|id| find(*id))
                    .and_then(|row| row.avatar.clone()),
                split
                    .others
                    .get(1)
                    .and_then(|id| find(*id))
                    .and_then(|row| row.avatar.clone()),
            ];
            let bounds = &self.overlay.bounds;
            return div()
                .flex()
                .flex_col()
                .gap(px(voice::ROW_GAP))
                .children(
                    split
                        .rows
                        .iter()
                        .filter_map(|id| find(*id))
                        .filter(|row| {
                            voice::row_shown(
                                look.locked || look.preview,
                                settings.display_user_mode,
                                row.speaking,
                            )
                        })
                        .map(|row| {
                            let uid = row.id;
                            div()
                                .id(gpui::SharedString::from(format!("overlay-voice-row-{uid}")))
                                .on_mouse_down(
                                    gpui::MouseButton::Right,
                                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.open_overlay_user_menu(uid, ev.position, cx);
                                    }),
                                )
                                .child(voice_row(row, look, joined.get(&uid).copied(), bounds))
                        }),
                )
                .when(split.others.len() > 1, |this| {
                    this.child(others_pill(split.others.len(), pictures, look))
                })
                .into_any_element();
        }
        if voice::shows_empty_state(drawn, locked, show_empty) {
            return div()
                .w_full()
                .p(px(16.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path("icons/overlay_voice_normal.svg")
                        .size(px(24.))
                        .text_color(onyx("--white"))
                        .opacity(0.24),
                )
                .into_any_element();
        }
        div().into_any_element()
    }

    /// The overlay window's content at its size: the scrim, the widgets of the layout in z order, the toolbar and
    /// the empty state while unlocked.
    fn overlay_body(
        &mut self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The game's client area the window was placed over is the overlay's size (`windowSize`), whatever the
        // window reported last.
        let scale = self.overlay.scale.max(0.1);
        let (width, height) = self.overlay.shown.map_or((width, height), |(rect, _)| {
            (rect.width as f32 / scale, rect.height as f32 / scale)
        });
        self.overlay.size = (width, height);
        self.overlay.animating = false;
        self.overlay.zone_bounds.borrow_mut().clear();
        self.overlay.video_keys.borrow_mut().clear();
        self.overlay_sync_reply(window, cx);
        let locked = self.overlay.locked;
        let now = self.overlay_now();
        let since = ((now - self.overlay.lock_changed) / super::overlay_widgets::SCRIM.duration_ms)
            .clamp(0., 1.);
        let eased = super::overlay_widgets::SCRIM.ease.apply(since) as f32;
        let scrim = if locked { 1. - eased } else { eased };
        let extras_t =
            ((now - self.overlay.lock_changed) / super::overlay_widgets::EXTRAS_MS).clamp(0., 1.);
        let extras = super::overlay_widgets::EXTRAS.apply(extras_t) as f32;
        let rise = if super::motion::reduced() {
            0.
        } else {
            6. * (1. - super::motion::Ease::EaseOut.apply(extras_t) as f32)
        };
        if since < 1. || extras_t < 1. {
            self.overlay.animating = true;
        }
        let frame = super::overlay_widgets::Frame {
            locked,
            width,
            height,
            unlocked: if locked { 0. } else { extras },
            rise,
        };
        let layout = self.overlay_layout();
        self.overlay.clickable_disabled = self.overlay_settings().disable_clickable_regions;
        let config = self.overlay_chat_config();
        let mut widgets = Vec::new();
        let mut gated_out = 0;
        let mut drawn_count = 0;
        for widget in dc_overlay::widgets::drawn(&layout, config) {
            drawn_count += 1;
            let anchored_left = match self
                .overlay
                .drag
                .as_ref()
                .filter(|held| held.id == widget.id && held.drag.started)
            {
                Some(held) => held.drag.anchor.left.is_some(),
                None => widget.anchor.left.is_some(),
            };
            // `showEmpty` is the container's `lockExtras`: Alt held hides the empty states too.
            let show_empty = self.overlay.show_widgets;
            let (title, content) = match widget.kind.as_str() {
                layout::VOICE => (
                    dc_intl::tr("Voice"),
                    self.overlay_voice_content(&widget, locked, !anchored_left, show_empty, cx),
                ),
                layout::NOTIFICATIONS => (
                    dc_intl::tr("Notifications"),
                    self.overlay_notifications(locked, widget.pinned, show_empty, cx),
                ),
                layout::QUICK_ACTIONS => (
                    dc_intl::tr("Quick Actions"),
                    self.overlay_quick_actions(locked, cx),
                ),
                layout::TEXT_CHAT => {
                    // `containerRenderGate`: only unlocked, with a voice channel or a chat to show.
                    let voice = self.call.as_ref().map(|call| call.channel);
                    let entries = !self.overlay.text_chat.entries().0.is_empty();
                    if !dc_overlay::widgets::chat_container_shown(locked, voice.is_some(), entries)
                    {
                        gated_out += 1;
                        continue;
                    }
                    (
                        dc_intl::tr("Chat"),
                        self.overlay_text_chat(&widget, frame.width, frame.height, cx),
                    )
                }
                // Video and Streams (`iS`, `e2` of module 415173): with nothing to draw the frame stays, empty.
                layout::VIDEO => (
                    dc_intl::tr("Video"),
                    self.overlay_video_content(&widget, locked, show_empty, (width, height), cx)
                        .unwrap_or_else(|| div().into_any_element()),
                ),
                layout::GO_LIVE => (
                    dc_intl::tr("Streams"),
                    self.overlay_go_live_content(&widget, locked, show_empty, (width, height), cx)
                        .unwrap_or_else(|| div().into_any_element()),
                ),
                // Module 907357 (`OverlayActivityWidget` `Ay`): hidden while locked or when empty.
                layout::ACTIVITY => {
                    let Some(content) = self.overlay_activity_content(locked, cx) else {
                        gated_out += 1;
                        continue;
                    };
                    (dc_intl::tr("Activity"), content)
                }
                _ => continue,
            };
            widgets.push(self.overlay_widget_frame(&widget, title, content, &frame, cx));
        }
        let keybind = self.overlay_keybind_text();
        // `e9`: the empty state, panel closed, while every drawn widget's render gate says no (none drawn: all gone).
        let empty = !locked && drawn_count == gated_out && !self.overlay.widgets_panel;
        div()
            .id("overlay-body")
            .relative()
            .w(px(width))
            .h(px(height))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                this.overlay.pointer = (f32::from(event.position.x), f32::from(event.position.y));
                if this.overlay_drag_move(event.position) {
                    cx.notify();
                }
                if this.overlay.menu.as_ref().is_some_and(|menu| menu.sliding) && event.dragging() {
                    this.overlay_menu_slide(f32::from(event.position.x));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.overlay.drag.is_some() {
                        this.overlay_drag_end();
                        cx.notify();
                    }
                    if let Some(menu) = this.overlay.menu.as_mut() {
                        menu.sliding = false;
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.overlay.drag.is_some() {
                        this.overlay_drag_end();
                        cx.notify();
                    }
                }),
            )
            // `.overlayBackground` with `--background-scrim`; a press on it locks the overlay (`tu`).
            .child(
                div()
                    .id("overlay-background")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(onyx("--background-scrim"))
                    .opacity(scrim)
                    .when(!locked, |this| {
                        this.on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if !this.overlay.locked && this.overlay.drag.is_none() {
                                    this.overlay_toggle_lock(cx);
                                }
                            }),
                        )
                        // `onContextMenu` (`tE` of module 192692): the background menu at the pointer.
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                this.overlay.pointer =
                                    (f32::from(event.position.x), f32::from(event.position.y));
                                this.overlay.menu = None;
                                this.overlay_open_menu(dc_overlay::menus::Menu::Background);
                                cx.notify();
                            }),
                        )
                    }),
            )
            .children(widgets)
            .when(empty, |this| this.child(self.overlay_empty_state(cx)))
            .when(!locked, |this| {
                this.child(self.overlay_toolbar(keybind, cx))
            })
            .when(!locked && self.overlay.widgets_panel, |this| {
                this.child(self.overlay_widgets_panel(height, config, cx))
            })
            .children(
                (!locked)
                    .then(|| self.overlay_menu_layer(width, height, cx))
                    .flatten(),
            )
            .children(
                (!locked)
                    .then(|| self.overlay_report_layer(width, height, cx))
                    .flatten(),
            )
            // A rail entry's menu opened in this window (the app's `context_menu_layer`).
            .children(
                (!locked && self.context.in_overlay)
                    .then(|| self.context_menu_layer(window, cx))
                    .flatten(),
            )
            // The Go Live and invite modals a toast opened (`hideModals` while locked).
            .children(
                (!locked && self.overlay.modals)
                    .then(|| self.go_live_layer(window, cx))
                    .flatten(),
            )
            .children(
                (!locked && self.overlay.modals)
                    .then(|| self.activity_invite_modal_layer(cx))
                    .flatten(),
            )
            // `eQ` of module 427830: the soundboard wheel over everything, locked or not.
            .children(self.overlay_wheel_layer(cx))
            .into_any_element()
    }
}

// ----- harness -----

impl Root {
    /// Capture only: `overlay demo [w h]`, `overlay away`, `overlay toggle`, `overlay game on|off|clear`,
    /// `overlay speak`, `overlay notify welcome|text|call|join|playing`, `overlay max <n>`, `overlay pin <kind>`,
    /// `overlay hide <kind>`, `overlay reset`, `overlay hit <x> <y>`, `overlay layout`, `overlay state`.
    /// `overlay shot <png>` and `overlay drag <x1> <y1> <x2> <y2>` are handled by the harness.
    #[cfg(feature = "capture")]
    pub(crate) fn script_overlay(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        let demo_game = || Game {
            name: Some("Demo Game".to_owned()),
            exe_path: "c:/games/demo/demo.exe".to_owned(),
            pid: Some(4242),
            ..Game::default()
        };
        let kind_of = |word: &str| match word {
            "voice" => Some(layout::VOICE),
            "notifications" => Some(layout::NOTIFICATIONS),
            "quick" => Some(layout::QUICK_ACTIONS),
            "chat" => Some(layout::TEXT_CHAT),
            "video" => Some(layout::VIDEO),
            "golive" => Some(layout::GO_LIVE),
            _ => None,
        };
        match words {
            ["demo", rest @ ..] => {
                let size = |at: usize, default: i32| {
                    rest.get(at).and_then(|value| value.parse().ok()).unwrap_or(default)
                };
                let foreground = Foreground {
                    hwnd: 0,
                    pid: 4242,
                    client: Rect {
                        x: 0,
                        y: 0,
                        width: size(0, 1280),
                        height: size(1, 720),
                    },
                    fullscreen: decision::FullscreenType::BorderlessFullscreen,
                    kind: decision::WindowKind::Normal,
                    root: 0,
                };
                self.overlay.demo = Some(Demo {
                    foreground,
                    game: demo_game(),
                });
                self.overlay_focus_changed(Some(foreground), cx);
                format!("overlay demo: target={:?}", self.overlay_target())
            }
            // `overlay rows <state>...`: one made-up row per word, its states joined by `+` (mute, servermute,
            // localmute, deaf, serverdeaf, video, videooff, watch, live, speak); the first row is this account.
            ["rows", rest @ ..] => {
                let me = self.stores.current_user.as_ref().map_or(1, |user| user.id);
                let rows: Vec<Row> = rest
                    .iter()
                    .enumerate()
                    .map(|(index, word)| {
                        let has = |flag: &str| word.split('+').any(|part| part == flag);
                        Row {
                            id: if index == 0 { me } else { 9000 + index as u64 },
                            name: (*word).to_owned(),
                            avatar: None,
                            speaking: has("speak"),
                            mute: has("mute") || has("localmute"),
                            server_mute: has("servermute"),
                            deaf: has("deaf"),
                            server_deaf: has("serverdeaf"),
                            video: has("video") || has("videooff"),
                            local_mute: index != 0 && has("localmute"),
                            video_disabled: index != 0 && has("videooff"),
                            watching: index != 0 && has("watch"),
                            streaming: has("live"),
                            current: index == 0,
                        }
                    })
                    .collect();
                let count = rows.len();
                self.overlay.demo_rows = (!rows.is_empty()).then_some(rows);
                cx.notify();
                format!("overlay rows: {count}")
            }
            // `overlay avatar <png>`: every made-up row of `overlay rows` shows the picture as its avatar.
            ["avatar", path] => {
                let Ok(bytes) = std::fs::read(path) else {
                    return format!("overlay avatar: cannot read {path}");
                };
                let image =
                    std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
                let count = self.overlay.demo_rows.as_mut().map_or(0, |rows| {
                    for row in rows.iter_mut() {
                        row.avatar = Some(image.clone());
                    }
                    rows.len()
                });
                cx.notify();
                format!("overlay avatar: {count} rows")
            }
            // `overlay avatar-size large|small`: the voice widget's Avatar Size setting.
            ["avatar-size", value @ ("large" | "small")] => {
                let mut settings = self.overlay_settings();
                settings.avatar_size_mode = if *value == "large" {
                    AvatarSize::Large
                } else {
                    AvatarSize::Small
                };
                self.set_overlay_settings(&settings);
                cx.notify();
                format!("overlay avatar-size: {value}")
            }
            // `overlay icon <png>`: the demo game gets application 1 and the picture as its welcome icon.
            ["icon", path] => {
                let Ok(bytes) = std::fs::read(path) else {
                    return format!("overlay icon: cannot read {path}");
                };
                let body = serde_json::json!([{ "id": "1", "icon": "demo" }]);
                let url = welcome_icon_url("1", &body, self.overlay.scale.max(1.)).unwrap_or_default();
                self.fetched.insert("presence-app:1".to_owned(), body);
                let image =
                    std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
                // The smaller pictures (the Now Playing pill's 24 px icon) read the application's icon key.
                self.images.insert("app-icon:1".to_owned(), image.clone());
                self.images.insert(url, image);
                if let Some(demo) = &mut self.overlay.demo {
                    demo.game.id = Some("1".to_owned());
                }
                cx.notify();
                "overlay icon: application 1".to_owned()
            }
            // `overlay voice <user> on|off`: a speaking change of the call's connection, sent through the app's update
            // channel as the voice connection sends it.
            #[cfg(feature = "capture")]
            ["voice", user, value @ ("on" | "off")] => {
                let Some(generation) = self.call.as_ref().map(|call| call.generation) else {
                    return "overlay voice: no call".to_owned();
                };
                // `others`: everyone in the call but this account.
                let users: Vec<u64> = match (*user, self.call.as_ref()) {
                    ("others", Some(call)) => {
                        let me = self.stores.current_user.as_ref().map(|user| user.id);
                        self.stores
                            .voice_members(call.guild, call.channel)
                            .iter()
                            .map(|state| state.user_id)
                            .filter(|id| Some(*id) != me)
                            .collect()
                    }
                    _ => user.parse::<u64>().into_iter().collect(),
                };
                for user_id in &users {
                    let _ = self.updates.send(crate::net::Update::Voice(
                        generation,
                        dc_voice::Event::SpeakingChanged {
                            user_id: *user_id,
                            speaking: *value == "on",
                        },
                    ));
                }
                format!("overlay voice: {users:?} {value}")
            }
            // `overlay occlude on|off`: the main window covered by the game, as the occlusion poll finds it.
            #[cfg(feature = "capture")]
            ["occlude", value @ ("on" | "off")] => {
                super::memory_release::harness_occlude(*value == "on", cx);
                self.update_power_mode(cx);
                format!("overlay occlude: {value}")
            }
            // `overlay probe`: what the overlay window drew last, against the app's state now.
            #[cfg(feature = "capture")]
            ["probe"] => {
                let (renders, drawn) = self.overlay.probe.clone();
                let mut speaking: Vec<u64> = self.speaking.iter().copied().collect();
                speaking.sort_unstable();
                let window = self.overlay.window.and_then(|handle| {
                    handle
                        .update(cx, |_, window, _| {
                            (
                                window.last_draw_at().map(|at| at.elapsed().as_millis()),
                                window.has_pending_frame(),
                            )
                        })
                        .ok()
                });
                // The window's size as gpui lays it out (device pixels), against its client area on screen.
                let viewport = self.overlay.window.and_then(|handle| {
                    handle
                        .update(cx, |_, window, _| {
                            let size = window.viewport_size();
                            let scale = window.scale_factor();
                            (
                                (f32::from(size.width) * scale).round() as i32,
                                (f32::from(size.height) * scale).round() as i32,
                            )
                        })
                        .ok()
                });
                #[cfg(windows)]
                let client = self
                    .overlay
                    .hwnd
                    .and_then(dc_overlay::platform::client_rect_of)
                    .map(|rect| (rect.width, rect.height));
                #[cfg(not(windows))]
                let client: Option<(i32, i32)> = None;
                let main_id = super::memory_release::main_window_id();
                let main = cx
                    .windows()
                    .into_iter()
                    .find(|handle| handle.window_id().as_u64() == main_id)
                    .and_then(|handle| {
                        handle
                            .update(cx, |_, window, _| {
                                (
                                    window.last_draw_at().map(|at| at.elapsed().as_millis()),
                                    window.has_pending_frame(),
                                )
                            })
                            .ok()
                    });
                // The platform's frame counters exist on Windows only (`gpui_platform::render_health`).
                #[cfg(windows)]
                let (draws, presented, failed) = {
                    let health = gpui_platform::render_health();
                    (health.draws, health.frames_presented, health.draw_failures)
                };
                #[cfg(not(windows))]
                let (draws, presented, failed) = (0u64, 0u64, 0u64);
                #[cfg(windows)]
                let cpu = (crate::perf::cpu_ms(), crate::perf::thread_cpu_ms());
                #[cfg(not(windows))]
                let cpu = (0u64, 0u64);
                format!(
                    "overlay probe: renders={renders} drawn_speaking={drawn:?} speaking={speaking:?} window={window:?} \
                     shown={} locked={} animating={} main={main:?} draws={} presented={} failed={} \
                     viewport={viewport:?} client={client:?} cpu_ms={} ui_cpu_ms={}",
                    self.overlay.shown.is_some(),
                    self.overlay.locked,
                    self.overlay.animating,
                    draws,
                    presented,
                    failed,
                    cpu.0,
                    cpu.1,
                )
            }
            ["away"] => {
                self.overlay_focus_changed(None, cx);
                format!("overlay away: target={:?}", self.overlay_target())
            }
            ["toggle"] => {
                self.overlay_toggle_lock(cx);
                format!("overlay toggle: locked={}", self.overlay.locked)
            }
            ["game", value] => {
                let game = demo_game();
                match *value {
                    "on" => self.detect.store.toggle_overlay(&game, false, Some(true)),
                    "off" => self.detect.store.toggle_overlay(&game, false, Some(false)),
                    _ => {}
                }
                self.overlay_sync(cx);
                format!("overlay game {value}: target={:?}", self.overlay_target())
            }
            ["global", value] => {
                // Enable Overlay (and the legacy switch with it), as the settings page sets them.
                let on = *value == "on";
                crate::storage::set(
                    store::ENABLED_STORE,
                    store::enabled_json(decision::Global {
                        oop: on,
                        legacy: on,
                    }),
                );
                self.overlay_sync(cx);
                format!(
                    "overlay global {value}: target={:?} window={} hwnd={}",
                    self.overlay_target(),
                    self.overlay.window.is_some(),
                    self.overlay.hwnd.is_some()
                )
            }
            ["speak"] => {
                let others: Vec<u64> = self
                    .call
                    .as_ref()
                    .map(|call| {
                        self.stores
                            .voice_members(call.guild, call.channel)
                            .iter()
                            .map(|state| state.user_id)
                            .collect()
                    })
                    .unwrap_or_default();
                let me = self.stores.current_user.as_ref().map(|user| user.id);
                for id in others.into_iter().filter(|id| Some(*id) != me) {
                    self.speaking.insert(id);
                }
                cx.notify();
                "overlay speak: the others speak".to_owned()
            }
            // Made-up toasts of each kind, as their stores would raise them.
            ["notify", kind] => {
                let me = self.stores.current_user.clone().unwrap_or_default();
                let made_up = |title: &str, body: Option<String>| Toast {
                    kind: ToastKind::Text,
                    icon: Some(avatar_source(&me).0),
                    title: Some(title.into()),
                    body: body.map(Rich::from),
                    max_lines: Some(2),
                    click: Some(ToastAction::Click),
                    ..Toast::default()
                };
                let me_id = me.id;
                let activity = |toast: Toast| {
                    (
                        toast,
                        Options {
                            priority: Priority::Urgent,
                            externally_managed: true,
                            duration: notify::ACTIVITY_DURATION,
                            unique_key: Some(nudge::activity_key(1, me_id, 3, Some("1"))),
                            channel: Some(3),
                            ..Options::default()
                        },
                    )
                };
                match *kind {
                    "welcome" => self.overlay_welcome(cx),
                    // The welcome nudge with both buttons, as in a voice channel with a joinable game.
                    "welcomeall" => {
                        let game = self.overlay_focused_game().and_then(|(_, game)| game.id);
                        let toast = Toast {
                            kind: ToastKind::Welcome,
                            icon: welcome_icon(game.as_deref()),
                            title: Some(dc_intl::t("KWDIrh").into()),
                            hint: Some(self.overlay_keybind_hint("z8/sgJ")),
                            confirm: Some(dc_intl::t("U76Ft2").to_owned()),
                            cancel: Some(dc_intl::t("6F9ivu").to_owned()),
                            click: Some(ToastAction::Click),
                            payload: Payload::Welcome {
                                go_live: true,
                                invite: None,
                            },
                            ..Toast::default()
                        };
                        self.overlay_push(
                            toast,
                            Options {
                                priority: Priority::Urgent,
                                kind: Kind::Nudge,
                                duration: notify::NUDGE_DURATION,
                                ..Options::default()
                            },
                            cx,
                        );
                    }
                    "clips" => self.overlay_clip_notice("NBMK9m", cx),
                    "cliperror" => self.overlay_clip_notice("1ZbZuh", cx),
                    "clipsreminder" => {
                        let title = clips_reminder_title(false, Some("Ctrl+Shift+C".to_owned()), true)
                            .unwrap_or_default();
                        self.overlay_push(clips_toast(title), Options::default(), cx);
                    }
                    "text" => {
                        let toast = Toast {
                            hint: Some(self.overlay_keybind_hint("ykjOAJ")),
                            hint_locked_only: true,
                            ..made_up(
                                me.display_name(),
                                Some("Ready when you are, the lobby is open.".to_owned()),
                            )
                        };
                        self.overlay_push(
                            toast,
                            Options {
                                kind: Kind::Text,
                                externally_managed: true,
                                channel: Some(1),
                                ..Options::default()
                            },
                            cx,
                        );
                    }
                    // A text toast with its inline reply (module 847181 `t3`), drawn once unlocked.
                    "reply" => {
                        // A text channel of the replay, so the placeholder names it (module 480870).
                        let channel = self
                            .stores
                            .guilds
                            .iter()
                            .flat_map(|guild| guild.channels.iter())
                            .find(|channel| channel.kind == dc_state::ChannelKind::Text)
                            .map_or(1, |channel| channel.id);
                        let toast = Toast {
                            hint: Some(self.overlay_keybind_hint("ykjOAJ")),
                            hint_locked_only: true,
                            channel: Some(channel),
                            footer: Some(Footer::Reply {
                                channel,
                                message: 1,
                            }),
                            ..made_up(
                                me.display_name(),
                                Some("Ready when you are, the lobby is open.".to_owned()),
                            )
                        };
                        self.overlay_push(
                            toast,
                            Options {
                                kind: Kind::Text,
                                externally_managed: true,
                                channel: Some(channel),
                                ..Options::default()
                            },
                            cx,
                        );
                    }
                    "call" => {
                        let toast = Toast {
                            kind: ToastKind::Call,
                            body: Some(dc_intl::t("ssrVzG").into()),
                            confirm: Some(dc_intl::t("0D/6Rz").to_owned()),
                            cancel: Some(dc_intl::t("BVN4pL").to_owned()),
                            click: None,
                            channel: Some(2),
                            ..made_up(me.display_name(), None)
                        };
                        self.overlay_push(
                            toast,
                            Options {
                                priority: Priority::High,
                                kind: Kind::IncomingCall,
                                externally_managed: true,
                                channel: Some(2),
                                ..Options::default()
                            },
                            cx,
                        );
                    }
                    // `ACTIVITY_USER_ACTION` with JOIN: the username, "is joining your game via Discord.", the hint.
                    "join" => {
                        let toast = Toast {
                            body: Some(
                                Rich(dc_intl::format_runs("Yk+uYG", &[("username", "".into())]))
                                    .trimmed(),
                            ),
                            hint: Some(dc_intl::t("WRj1Wn").into()),
                            click: None,
                            ..made_up(me.username.as_str(), None)
                        };
                        self.overlay_push(
                            toast,
                            Options {
                                priority: Priority::Urgent,
                                ..Options::default()
                            },
                            cx,
                        );
                    }
                    // Join (an activity invite): the message's title and body, "Join".
                    "invite" => {
                        let toast = Toast {
                            kind: ToastKind::Activity,
                            confirm: Some(dc_intl::t("VJlc0S").to_owned()),
                            click: None,
                            payload: Payload::Join {
                                user: me.id,
                                session: "replay".to_owned(),
                                application: 1,
                                channel: 3,
                            },
                            ..made_up(me.display_name(), Some(dc_intl::t("aB5xLy").to_owned()))
                        };
                        let (toast, options) = activity(toast);
                        self.overlay_push(toast, options, cx);
                    }
                    // Ask to Join: "{username} wants to join you in {game}.", Yeah and Nope.
                    "joinrequest" => {
                        let toast = Toast {
                            kind: ToastKind::Activity,
                            body: Some(
                                Rich(dc_intl::format_runs(
                                    "VDODnv",
                                    &[("username", "".into()), ("game", "Demo Game".into())],
                                ))
                                .trimmed(),
                            ),
                            confirm: Some(dc_intl::t("fgP/wX").to_owned()),
                            cancel: Some(dc_intl::t("tpXzJ+").to_owned()),
                            click: None,
                            payload: Payload::JoinRequest {
                                channel: 3,
                                message: 4,
                                activity: serde_json::json!({"application_id": "1", "party": {"id": "replay"}}),
                            },
                            ..made_up(me.username.as_str(), None)
                        };
                        let (toast, options) = activity(toast);
                        self.overlay_push(toast, options, cx);
                    }
                    // Request to Stream: "asked for someone to stream {game}.", Stream and Nope.
                    "streamrequest" => {
                        let mut toast = self
                            .overlay_stream_request_toast(
                                &me,
                                avatar_source(&me).0,
                                Some("Demo Game"),
                                3,
                                4,
                            )
                            .unwrap_or_default();
                        toast.title = Some(me.username.as_str().into());
                        let (toast, options) = activity(toast);
                        self.overlay_push(toast, options, cx);
                    }
                    // `ev`: the pill, "{username} started playing {gameIcon} {gameName}".
                    "playing" => {
                        let game = self
                            .overlay_focused_game()
                            .and_then(|(_, game)| game.id)
                            .unwrap_or_else(|| "1".to_owned());
                        let activity = serde_json::json!({"name": "Demo Game", "type": 0});
                        self.stores.users.insert(me.id, me.clone());
                        self.overlay_now_playing_toast(me.id, &game, &activity, false, cx);
                    }
                    _ => {}
                }
                format!("overlay notify {kind}: {} listed", self.overlay.notices.entries().len())
            }
            // The first other member joins again: their `connectedOn` is now, so their row plays the joined pill.
            ["rejoin"] => {
                let me = self.stores.current_user.as_ref().map(|user| user.id);
                let other = self
                    .overlay_call_rows()
                    .into_iter()
                    .map(|row| row.id)
                    .find(|id| Some(*id) != me);
                let now = self.overlay_now();
                if let Some(id) = other {
                    self.overlay.connected.1.insert(id, now);
                    self.overlay.rows_mounted.remove(&id);
                    self.overlay.springs.remove(&(id, 8));
                    self.overlay.springs.remove(&(id, 9));
                }
                cx.notify();
                format!("overlay rejoin: {other:?}")
            }
            ["max", value] => {
                let value: f32 = value.parse().unwrap_or(8.);
                self.overlay_change_layout(|layout| {
                    layout.set_voice_max_shown(value, &mut new_widget_id);
                    true
                });
                cx.notify();
                format!("overlay max: {}", self.overlay_layout().voice_max_shown())
            }
            ["pin", kind] | ["hide", kind] => {
                let Some(kind) = kind_of(kind) else {
                    return "overlay pin|hide voice|notifications".to_owned();
                };
                let Some(widget) = self.overlay_layout().widget(kind) else {
                    return "overlay: no such widget".to_owned();
                };
                let pin = words[0] == "pin";
                self.overlay_change_layout(|layout| {
                    if pin {
                        layout.set_pinned(&widget.id, None)
                    } else {
                        layout.set_hidden(std::slice::from_ref(&widget.id), true)
                    }
                });
                cx.notify();
                let after = self.overlay_layout().widget(kind);
                format!(
                    "overlay {}: pinned={:?} hidden={:?}",
                    words[0],
                    after.as_ref().map(|widget| widget.pinned),
                    after.as_ref().map(|widget| widget.hidden)
                )
            }
            ["reset"] => {
                self.overlay_change_layout(|layout| {
                    layout.reset(&mut new_widget_id);
                    true
                });
                cx.notify();
                "overlay reset".to_owned()
            }
            ["hit", x, y] => {
                let (x, y) = (x.parse().unwrap_or(0.), y.parse().unwrap_or(0.));
                format!(
                    "overlay hit {x},{y}: {:?} zones={:?}",
                    self.overlay_hit(x, y),
                    self.overlay_zones()
                )
            }
            ["layout"] => {
                let layout = self.overlay_layout();
                let lines: Vec<String> = layout
                    .widgets()
                    .iter()
                    .map(|widget| {
                        format!(
                            "{} anchor={:?} size={:?} pinned={} hidden={} z={} opacity={} horizontal={}",
                            widget.kind,
                            widget.anchor,
                            widget.size,
                            widget.pinned,
                            widget.hidden,
                            widget.z_index,
                            widget.opacity,
                            widget.horizontal()
                        )
                    })
                    .collect();
                format!("overlay layout: {}", lines.join(" | "))
            }
            // The Widgets panel, as the toolbar's Widgets button toggles it.
            ["panel"] => {
                self.overlay.widgets_panel = !self.overlay.widgets_panel;
                cx.notify();
                let kinds: Vec<&str> = dc_overlay::widgets::panel(self.overlay_chat_config())
                    .iter()
                    .map(|entry| entry.kind)
                    .collect();
                format!("overlay panel: open={} rows={kinds:?}", self.overlay.widgets_panel)
            }
            // `overlay activity`: a joinable own activity of the focused game and the same game for the first friend, as
            // the activity widget needs them (made up locally; nothing is sent).
            ["activity"] => {
                let game = self
                    .overlay_focused_game()
                    .and_then(|(_, game)| game.id)
                    .unwrap_or_else(|| "1".to_owned());
                let start = chrono::Utc::now().timestamp_millis() - 600_000;
                let activity = |party: &str| {
                    serde_json::json!({
                        "type": 0,
                        "name": "Demo Game",
                        "application_id": game,
                        "flags": nudge::FLAG_JOIN,
                        "party": {"id": party},
                        "timestamps": {"start": start},
                    })
                };
                self.stores
                    .presence
                    .set_own("online", vec![activity("replay-own")]);
                let friend = self
                    .stores
                    .relationships
                    .iter()
                    .find(|(_, kind)| **kind == super::friends::RELATIONSHIP_FRIEND)
                    .map(|(id, _)| *id);
                if let Some(friend) = friend {
                    self.stores.presence.dispatch(
                        "PRESENCE_UPDATE",
                        &serde_json::json!({
                            "user": {"id": friend.to_string()},
                            "status": "online",
                            "activities": [activity("replay-friend")],
                        }),
                    );
                }
                cx.notify();
                format!("overlay activity: game {game}, friend {friend:?}")
            }
            // `overlay menu voice|notifications <x> <y>`: the widget's Settings menu at that point.
            ["menu", kind, x, y] => {
                self.overlay.pointer = (x.parse().unwrap_or(0.), y.parse().unwrap_or(0.));
                let menu = match *kind {
                    "voice" => dc_overlay::menus::Menu::Voice,
                    "video" => dc_overlay::menus::Menu::Video,
                    "golive" => dc_overlay::menus::Menu::GoLive,
                    "notifications" => dc_overlay::menus::Menu::Notifications,
                    "background" => dc_overlay::menus::Menu::Background,
                    _ => {
                        return "overlay menu voice|notifications|video|golive|background <x> <y>"
                            .to_owned();
                    }
                };
                self.overlay.menu = None;
                self.overlay_open_menu(menu);
                cx.notify();
                format!("overlay menu: {:?}", self.overlay.menu.as_ref().map(|menu| menu.kind))
            }
            // The chat experiment's variation: `none` for the default, else 1 to 3.
            ["chat", variant] => {
                self.overlay.chat_variant = Some(variant.parse().ok());
                cx.notify();
                format!("overlay chat: {:?}", self.overlay_chat_config())
            }
            ["chat-select", channel] => {
                if let Ok(channel) = channel.parse() {
                    self.overlay_chat_select(channel, cx);
                }
                cx.notify();
                let (entries, _) = self.overlay.text_chat.entries();
                format!(
                    "overlay chat-select: selected={:?} entries={}",
                    self.overlay.text_chat.selected(),
                    entries.len()
                )
            }
            ["report"] => {
                self.overlay_open_report(cx);
                cx.notify();
                "overlay report: open".to_owned()
            }
            ["wheel", rest @ ..] => self.script_overlay_wheel(rest, cx),
            // What the error boundary does when drawing fails (the crash notice), and its Reload Overlay.
            ["crash"] => {
                self.overlay_failed();
                cx.notify();
                format!("overlay crash: failed={} notice={:?}", self.overlay.failed, self.overlay.crashed.is_some())
            }
            ["reload"] => {
                self.overlay_toast_action(CRASH_TOAST, ToastAction::Confirm, cx);
                format!("overlay reload: failed={}", self.overlay.failed)
            }
            ["alt", value] => {
                self.overlay_show_widgets(*value != "on", cx);
                format!("overlay alt: show_widgets={}", self.overlay.show_widgets)
            }
            ["state"] => {
                let rows = self.overlay_call_rows().len();
                format!(
                    "overlay state: target={:?} window={} hwnd={} locked={} shown={:?} allowed={} rows={} notices={} size={:?} scale={} panel={} menu={:?} report={} chat={:?} leaving={} reason={}",
                    self.overlay_target(),
                    self.overlay.window.is_some(),
                    self.overlay.hwnd.is_some(),
                    self.overlay.locked,
                    self.overlay.shown,
                    window_allowed(),
                    rows,
                    self.overlay.notices.entries().len(),
                    self.overlay.size,
                    self.overlay.scale,
                    self.overlay.widgets_panel,
                    self.overlay.menu.as_ref().map(|menu| menu.kind),
                    self.overlay.report.is_some(),
                    self.overlay.text_chat.selected(),
                    self.overlay.leaving.len(),
                    self.overlay_hidden_reason()
                )
            }
            _ => "usage: overlay demo [w h] | away | toggle | game on|off | global on|off | speak | notify <kind> | max <n> | pin|hide <kind> | reset | hit <x> <y> | layout | state | shot <png> | drag <x1> <y1> <x2> <y2>".to_owned(),
        }
    }

    /// The overlay window, for `overlay shot` and `overlay drag`.
    #[cfg(feature = "capture")]
    pub(crate) fn overlay_window(&self) -> Option<gpui::AnyWindowHandle> {
        self.overlay.window.map(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64) -> Row {
        Row {
            id,
            name: String::new(),
            avatar: None,
            speaking: false,
            mute: false,
            server_mute: false,
            deaf: false,
            server_deaf: false,
            video: false,
            local_mute: false,
            video_disabled: false,
            watching: false,
            streaming: false,
            current: false,
        }
    }

    #[test]
    fn a_harness_run_opens_the_window_only_on_the_hidden_desktop() {
        assert!(window_allowed_on(false, Some("Default")));
        assert!(window_allowed_on(false, None));
        assert!(!window_allowed_on(true, Some("Default")));
        assert!(!window_allowed_on(true, None));
        assert!(window_allowed_on(true, Some(HIDDEN_DESKTOP)));
        // A unit test is not on the hidden desktop: in a capture build it may not open the window.
        if cfg!(feature = "capture") {
            assert!(!window_allowed());
        }
    }

    #[test]
    #[cfg_attr(not(windows), allow(clippy::field_reassign_with_default))]
    fn overlay_gate_runs_capture_and_normal_desktop_unless_disabled() {
        assert!(gate_on(true, false, None));
        assert!(gate_on(true, true, None));
        assert!(gate_on(false, false, None));
        assert!(gate_on(false, false, Some("1")));
        assert!(!gate_on(false, false, Some("0")));
        assert!(!gate_on(false, true, None));
        // Unit tests run with `inert_or_test = true`, so a non-capture test never starts a watcher.
        if !crate::storage::is_capture_run() {
            assert!(!gate());
            let mut overlay = Overlay::default();
            #[cfg(windows)]
            assert!(overlay.watcher.is_none());
            overlay.locked = false;
            assert!(!overlay.locked);
        }
    }

    #[test]
    fn the_game_icon_comes_from_its_application() {
        let body = serde_json::json!([{"id": "9", "icon": "abc"}, {"id": "7", "icon": null}]);
        assert_eq!(
            game_icon_url("9", &body).as_deref(),
            Some("https://cdn.discordapp.com/app-icons/9/abc.png?size=40")
        );
        assert_eq!(game_icon_url("7", &body), None);
        assert_eq!(game_icon_url("8", &body), None);
        assert_eq!(game_icon_url("9", &Value::Null), None);
    }

    #[test]
    fn hiding_while_unlocked_lets_held_toasts_in() {
        let text = || Options {
            kind: Kind::Text,
            externally_managed: true,
            ..Options::default()
        };
        let mut queue: Queue<&str> = Queue::default();
        let first = queue.push("first", text(), 0.);
        queue.set_locked(false, 10.);
        let held = queue.push("held", Options::default(), 20.);
        assert!(queue.entries().iter().all(|entry| entry.id != held));
        // Shown again after an alt-tab while unlocked: nothing stuck.
        assert!(relock_on_hide(&mut queue, false, 30.));
        assert!(queue.entries().iter().any(|entry| entry.id == held));
        assert!(
            queue
                .entries()
                .iter()
                .all(|entry| entry.status != notify::Status::Focused)
        );
        assert!(queue.entries().iter().any(|entry| entry.id == first));
        assert!(queue.next_deadline().is_some(), "the timers run again");
        // Already locked: nothing to do.
        assert!(!relock_on_hide(&mut queue, true, 40.));
    }

    #[test]
    fn a_panic_while_drawing_is_caught() {
        assert_eq!(guarded(|| 4), Some(4));
        let caught: Option<u8> = guarded(|| panic!("drawing failed"));
        assert_eq!(caught, None);
    }

    #[test]
    fn voice_icons_follow_the_official_order() {
        let mut muted = row(1);
        muted.mute = true;
        assert_eq!(voice_icons(&muted), ["voice_member_muted"]);
        muted.server_mute = true;
        assert_eq!(voice_icons(&muted), ["overlay_server_muted"]);
        let mut deaf = row(2);
        deaf.mute = true;
        deaf.deaf = true;
        deaf.video = true;
        assert_eq!(
            voice_icons(&deaf),
            [
                "voice_member_muted",
                "overlay_headphones_slash",
                "voice_member_camera"
            ]
        );
        let mut server_deaf = row(3);
        server_deaf.server_deaf = true;
        assert_eq!(voice_icons(&server_deaf), ["overlay_server_deafened"]);
        assert!(voice_icons(&row(4)).is_empty());
    }

    #[test]
    fn the_clips_reminder_needs_the_setting_a_keybind_and_clipping() {
        // "Create clips with keybind" and the keybind as keycaps.
        let title = clips_reminder_title(false, Some("Ctrl+Shift+C".into()), true).unwrap();
        assert!(title.has_hook());
        assert!(
            title
                .0
                .iter()
                .any(|(text, tag)| text == "Ctrl+Shift+C" && tag.as_deref() == Some("keybindHook"))
        );
        assert_eq!(keycaps("Ctrl+Shift+C"), ["Ctrl", "Shift", "C"]);
        assert_eq!(keycaps("Shift + `"), ["Shift", "`"]);
        assert_eq!(keycaps("Ctrl + +"), ["Ctrl", "+"]);
        assert_eq!(clips_reminder_title(true, Some("Alt+C".into()), true), None);
        assert_eq!(clips_reminder_title(false, None, true), None);
        assert_eq!(
            clips_reminder_title(false, Some("Alt+C".into()), false),
            None
        );
        let toast = clips_toast(dc_intl::t("NBMK9m").to_owned());
        assert_eq!(toast.icon.as_deref(), Some("icon:overlay_clips"));
        assert!(toast.click.is_none() && toast.body.is_none());
    }

    #[test]
    fn the_welcome_nudge_shows_the_game_application_icon() {
        assert_eq!(
            welcome_icon(Some("1402418491272986635")).as_deref(),
            Some("game:1402418491272986635")
        );
        assert_eq!(welcome_icon(Some("minecraft")), None);
        assert_eq!(welcome_icon(None), None);
        let body = serde_json::json!([{ "id": "7", "icon": "abc" }]);
        let url = welcome_icon_url("7", &body, 1.).unwrap();
        assert!(url.starts_with("https://cdn.discordapp.com/app-icons/7/abc.png?size="));
        assert!(url.ends_with(&format!(
            "size={}&keep_aspect_ratio=false",
            crate::ui::cdn::side_for(160., 1.)
        )));
        assert_eq!(welcome_icon_url("8", &body, 1.), None);
    }

    #[test]
    fn local_choices_and_watching_add_the_official_icons() {
        // Muted for me only and not muted: no icon, as `Kc` draws the microphone only for `mute`.
        let mut local = row(1);
        local.local_mute = true;
        assert!(voice_icons(&local).is_empty());
        local.mute = true;
        assert_eq!(voice_icons(&local), ["overlay_server_muted"]);
        let mut camera = row(2);
        camera.video = true;
        camera.video_disabled = true;
        camera.watching = true;
        assert_eq!(voice_icons(&camera), ["overlay_video_slash", "clips_eye"]);
        // The LIVE badge is drawn after the icons, not as one of them.
        let mut live = row(3);
        live.streaming = true;
        assert!(voice_icons(&live).is_empty());
    }

    #[test]
    fn quick_actions_and_text_chat_default_boxes_clear_at_720p_and_1080p() {
        let mut layout = layout::Layout::default();
        layout.ensure(&mut new_widget_id);
        let quick = layout.widget(layout::QUICK_ACTIONS).unwrap();
        let chat = layout.widget(layout::TEXT_CHAT).unwrap();
        let qa_h = crate::ui::overlay_chat::QUICK_ACTIONS_WRAPPER_HEIGHT;
        assert_eq!(qa_h, 84.);
        let extras_h = 10. + 24.;

        let q720 = layout::anchor_pixels(quick.anchor, 1280., 720.);
        let c720 = layout::anchor_pixels(chat.anchor, 1280., 720.);
        let (_, ch720) =
            dc_overlay::drag::requested_size(chat.size.pixels(1280., 720.), chat.min_size);
        let qe720 = dc_overlay::drag::resolve(q720, 1280., 720., 356., qa_h);
        let ce720 = dc_overlay::drag::resolve(c720, 1280., 720., 500., ch720.unwrap());
        assert_eq!((qe720.top, qe720.top + qa_h), (14., 98.));
        assert_eq!((ce720.top, ce720.top + ch720.unwrap()), (100., 472.));
        assert!(qe720.top + qa_h < ce720.top);

        let q1080 = layout::anchor_pixels(quick.anchor, 1920., 1080.);
        let c1080 = layout::anchor_pixels(chat.anchor, 1920., 1080.);
        let (_, ch1080) =
            dc_overlay::drag::requested_size(chat.size.pixels(1920., 1080.), chat.min_size);
        let qe1080 = dc_overlay::drag::resolve(q1080, 1920., 1080., 356., qa_h);
        let ce1080 = dc_overlay::drag::resolve(c1080, 1920., 1080., 500., ch1080.unwrap());
        assert_eq!((qe1080.top, qe1080.top + qa_h), (21., 105.));
        assert_eq!((ce1080.top, ce1080.top + ch1080.unwrap()), (151., 523.));
        assert!(qe1080.top + qa_h + extras_h < ce1080.top);
    }

    #[test]
    fn locked_overlay_hides_quick_actions_and_text_chat() {
        let mut layout = layout::Layout::default();
        layout.ensure(&mut new_widget_id);
        let chat = layout.widget(layout::TEXT_CHAT).unwrap();
        let quick = layout.widget(layout::QUICK_ACTIONS).unwrap();
        assert!(!chat.pinned);
        assert!(!quick.pinned);
        assert!(!dc_overlay::widgets::chat_container_shown(true, true, true));
    }

    #[test]
    fn elevated_game_triggers_admin_keybind_warning_only_when_unprivileged_on_windows() {
        assert!(overlay_admin_warning_needed(true, true, false));
        assert!(!overlay_admin_warning_needed(true, false, false));
        assert!(!overlay_admin_warning_needed(true, true, true));
        assert!(!overlay_admin_warning_needed(false, true, false));
        assert!(!dc_intl::t("PIeSHF").is_empty());
        assert!(!dc_intl::t("MVS9pV").is_empty());
    }

    #[test]
    fn the_toasts_strings_of_modules_348639_and_907357() {
        for key in [
            "3fRySx", "6Qgrev", "DwAcMz", "OKsSCR", "XHxDIV", "y9eo7a", "VJlc0S", "fgP/wX",
            "tpXzJ+", "WRj1Wn", "U76Ft2", "6F9ivu", "UGbmBp", "KWDIrh", "MKDeyL",
        ] {
            assert!(!dc_intl::t(key).is_empty(), "empty key {key}");
        }
        assert!(dc_intl::format("UVBA9g", &[("gameName", "Valorant".into())]).contains("Valorant"));
        // The inline reply's placeholders (module 480870).
        assert!(dc_intl::t!("4c+CAx", channel = "@pal").contains("@pal"));
        assert!(dc_intl::t!("8lzR/R", channel = "#general").contains("#general"));
        // The username is the title: the bodies are formatted without it and start at the verb.
        let join = Rich(dc_intl::format_runs(
            "VDODnv",
            &[("username", "".into()), ("game", "Apex".into())],
        ))
        .trimmed();
        assert_eq!(join.plain(), "wants to join you in Apex.");
        assert!(
            join.0
                .iter()
                .any(|(text, tag)| text == "Apex" && tag.as_deref() == Some("$b"))
        );
        let stream = Rich(dc_intl::format_runs(
            "jTbTAF",
            &[("username", "".into()), ("game", "Apex".into())],
        ))
        .trimmed();
        assert_eq!(stream.plain(), "asked for someone to stream Apex.");
        let generic = Rich(dc_intl::format_runs("d/qbC0", &[("username", "".into())])).trimmed();
        assert_eq!(generic.plain(), "asked you to stream");
        let joining = Rich(dc_intl::format_runs("Yk+uYG", &[("username", "".into())])).trimmed();
        assert_eq!(joining.plain(), "is joining your game via Discord.");
        // Now Playing: the game's icon sits between "started playing" and the game's name.
        let playing = Rich(dc_intl::format_runs(
            "q7/rgv",
            &[
                ("username", "Ada".into()),
                ("gameName", "Apex".into()),
                ("gameIcon", "game:1".into()),
            ],
        ));
        let tags: Vec<Option<&str>> = playing.0.iter().map(|(_, tag)| tag.as_deref()).collect();
        assert_eq!(tags, [Some("$b"), None, Some("gameIcon"), None, Some("$b")]);
        assert!(playing.has_hook());
        let hint = Rich(dc_intl::format_runs(
            "z8/sgJ",
            &[
                ("keybind", "Shift + `".into()),
                ("keybindHook", "Shift + `".into()),
            ],
        ));
        assert_eq!(hint.plain(), "Press Shift + ` to show");
    }

    #[test]
    fn each_toast_button_asks_for_what_its_closure_does() {
        let welcome = Payload::Welcome {
            go_live: true,
            invite: Some(serde_json::json!({"application_id": "1"})),
        };
        assert_eq!(
            payload_intent(&welcome, ToastAction::Confirm, true),
            Intent::GoLive
        );
        assert!(matches!(
            payload_intent(&welcome, ToastAction::Cancel, true),
            Intent::Invite(_)
        ));
        // A click on the nudge unlocks a locked overlay and does nothing unlocked.
        assert_eq!(
            payload_intent(&welcome, ToastAction::Click, true),
            Intent::Unlock
        );
        assert_eq!(
            payload_intent(&welcome, ToastAction::Click, false),
            Intent::Nothing
        );
        // Without Go Live or a joinable activity the buttons are not there to press.
        let bare = Payload::Welcome {
            go_live: false,
            invite: None,
        };
        assert_eq!(
            payload_intent(&bare, ToastAction::Confirm, true),
            Intent::Nothing
        );
        assert_eq!(
            payload_intent(&bare, ToastAction::Cancel, true),
            Intent::Nothing
        );
        let request = Payload::JoinRequest {
            channel: 3,
            message: 4,
            activity: serde_json::json!({}),
        };
        assert!(matches!(
            payload_intent(&request, ToastAction::Confirm, true),
            Intent::AcceptJoinRequest { channel: 3, .. }
        ));
        assert_eq!(
            payload_intent(&request, ToastAction::Cancel, true),
            Intent::Decline {
                channel: 3,
                message: 4
            }
        );
        let stream = Payload::StreamRequest {
            channel: 3,
            message: 4,
        };
        assert_eq!(
            payload_intent(&stream, ToastAction::Confirm, false),
            Intent::Stream {
                channel: 3,
                message: 4
            }
        );
        let join = Payload::Join {
            user: 7,
            session: "s".into(),
            application: 1,
            channel: 3,
        };
        assert!(matches!(
            payload_intent(&join, ToastAction::Confirm, true),
            Intent::Join { user: 7, .. }
        ));
        // Now Playing opens the DM only with chat; without it the pill has no click zone.
        let chat = Payload::NowPlaying {
            user: 7,
            chat: true,
        };
        assert_eq!(
            payload_intent(&chat, ToastAction::Click, false),
            Intent::OpenDm(7)
        );
        let quiet = Payload::NowPlaying {
            user: 7,
            chat: false,
        };
        assert_eq!(
            payload_intent(&quiet, ToastAction::Click, false),
            Intent::Nothing
        );
    }

    #[test]
    fn a_toast_defaults_to_a_plain_text_toast() {
        let toast = Toast::default();
        assert_eq!(toast.kind, ToastKind::Text);
        assert_eq!(toast.payload, Payload::None);
        assert!(toast.footer.is_none() && !toast.pill && !toast.hint_locked_only);
        assert_eq!(Rich::from("a").plain(), "a");
        assert!(!Rich::from("a").has_hook());
    }

    #[test]
    fn the_inline_reply_is_mounted_for_the_expanded_text_toast_while_unlocked() {
        let mut queue: Queue<Toast> = Queue::default();
        let text = Options {
            kind: Kind::Text,
            externally_managed: true,
            ..Options::default()
        };
        let plain = queue.push(Toast::default(), text.clone(), 0.);
        let reply = queue.push(
            Toast {
                footer: Some(Footer::Reply {
                    channel: 7,
                    message: 9,
                }),
                ..Toast::default()
            },
            text,
            1.,
        );
        let target =
            |queue: &Queue<Toast>, locked, hovered| reply_target(locked, hovered, queue.entries());
        // Neither hovered nor focused, or locked: no box.
        assert_eq!(target(&queue, false, None), None);
        assert_eq!(target(&queue, true, Some(reply)), None);
        // A toast without the footer never gets one.
        assert_eq!(target(&queue, false, Some(plain)), None);
        assert_eq!(
            target(&queue, false, Some(reply)),
            Some((reply, 7, 9, notify::Status::Active))
        );
        // Unlocking focuses the newest text toast: its box is mounted without the pointer.
        queue.set_locked(false, 2.);
        assert_eq!(
            target(&queue, false, None),
            Some((reply, 7, 9, notify::Status::Focused))
        );
    }
}

/// The overlay's window for real: a capture build over the made-up game on the hidden desktop.
#[cfg(all(test, windows))]
mod window_tests {
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    /// Renders of the overlay a still call may cost in 30 seconds: nothing changes, so nothing needs drawing.
    const IDLE_RENDERS: u64 = 15;

    /// One `overlay probe` line of the harness log.
    #[derive(Debug)]
    struct Probe {
        renders: u64,
        /// The window's size as gpui lays it out, in device pixels.
        viewport: Option<(i32, i32)>,
        /// The window's client area on screen.
        client: Option<(i32, i32)>,
    }

    fn pair(line: &str, key: &str) -> Option<(i32, i32)> {
        let rest = line.split(&format!("{key}=Some((")).nth(1)?;
        let (inner, _) = rest.split_once("))")?;
        let (width, height) = inner.split_once(", ")?;
        Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
    }

    fn probes(log: &str) -> Vec<Probe> {
        log.lines()
            .filter(|line| line.contains("overlay probe:"))
            .map(|line| Probe {
                renders: line
                    .split("renders=")
                    .nth(1)
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|count| count.parse().ok())
                    .unwrap_or(0),
                viewport: pair(line, "viewport"),
                client: pair(line, "client"),
            })
            .collect()
    }

    fn wait_for_exit(pid: u32, limit: Duration) {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        // SAFETY: a handle to a process this test started, closed after the wait.
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
                return;
            };
            WaitForSingleObject(handle, limit.as_millis() as u32);
            let _ = CloseHandle(handle);
        }
    }

    #[test]
    fn a_probe_line_is_read_back() {
        let line = "overlay probe: renders=80 drawn_speaking=[1, 2] speaking=[] window=Some((Some(47079), false)) \
                    shown=true locked=true animating=false main=Some((Some(200), false)) draws=339 presented=339 \
                    failed=0 viewport=Some((1904, 1015)) client=Some((1920, 1080)) cpu_ms=3500 ui_cpu_ms=2421";
        let read = probes(line);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].renders, 80);
        assert_eq!(read[0].viewport, Some((1904, 1015)));
        assert_eq!(read[0].client, Some((1920, 1080)));
    }

    /// The window is placed over the game when it is shown, when the game changes resolution and when it is unlocked
    /// and locked again; each time gpui must lay it out at the size it has on screen. Then a still call with three
    /// speaking rows is left alone for 30 seconds and must cost next to no renders.
    #[test]
    #[ignore = "runs a capture build on the hidden desktop: CLOUDCORD_OVERLAY_TEST_EXE (the app), \
                CLOUDCORD_HEADLESS_EXE (xtask), and CLOUDCORD_REPLAY with CLOUDCORD_REPLAY_ACCOUNT for the session"]
    fn the_overlay_lays_out_at_its_window_size_and_stays_still() {
        let exe = std::env::var("CLOUDCORD_OVERLAY_TEST_EXE").unwrap();
        let headless = std::env::var("CLOUDCORD_HEADLESS_EXE").unwrap();
        let dir = std::env::temp_dir().join(format!("cloudcord-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("overlay.png");
        let script = "wait 4000; overlay demo; wait 2000; overlay rows speak speak speak+mute; wait 3000; \
                      overlay probe; overlay demo 1920 1080; wait 2000; overlay probe; overlay toggle; wait 1500; \
                      overlay toggle; wait 3000; overlay probe; wait 30000; overlay probe";
        let output = Command::new(headless)
            .arg("headless")
            .arg(&exe)
            .arg("--capture")
            .arg(&png)
            .arg("300")
            .arg("--script")
            .arg(script)
            .env("CLOUDCORD_INERT", "1")
            .env("CLOUDCORD_NO_SETTINGS_WRITE", "1")
            .env("CLOUDCORD_LOG_FILE", dir.join("app.log"))
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
            .output()
            .unwrap();
        let started = String::from_utf8_lossy(&output.stdout);
        let pid: u32 = started
            .split("pid ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|pid| pid.parse().ok())
            .unwrap_or_else(|| panic!("not started: {started}"));
        wait_for_exit(pid, Duration::from_secs(240));
        let log = std::fs::read_to_string(png.with_extension("log")).unwrap();
        let app_log = std::fs::read_to_string(dir.join("app.log")).unwrap_or_default();
        let probes = probes(&log);
        assert_eq!(probes.len(), 4, "{log}");
        for (step, probe) in ["shown", "resized", "unlocked and locked", "left alone"]
            .iter()
            .zip(&probes)
        {
            assert!(probe.client.is_some(), "after {step}: no window: {probe:?}");
            assert_eq!(
                probe.viewport, probe.client,
                "after {step}: laid out at {:?} in a window of {:?}",
                probe.viewport, probe.client
            );
        }
        let dropped: Vec<&str> = app_log
            .lines()
            .filter(|line| {
                line.contains("RefCell already borrowed")
                    && ["handling resize", "handling move", "dispatching input"]
                        .iter()
                        .any(|what| line.contains(what))
            })
            .collect();
        assert!(dropped.is_empty(), "window events dropped: {dropped:#?}");
        let idle = probes[3].renders.saturating_sub(probes[2].renders);
        assert!(
            idle <= IDLE_RENDERS,
            "{idle} renders in 30 s of a still call (at most {IDLE_RENDERS})"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
