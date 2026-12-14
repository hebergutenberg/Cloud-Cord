//! When the overlay is drawn over a game.
//!
//! Ported from the pinned build:
//! - `eY` of `RunningGameStore` (module 397369): whether the overlay is enabled for one game, from the user's switch
//!   (`enableOverlay` / `enableOverlayV3`, keyed by `exePath:name`), the game database, and the global switches.
//! - `Q` of `OverlayRenderStore` (module 861862): the overlay method for a tracked game from the global switches, the
//!   game's enablement and its fullscreen type.
//! - The overlay window's own floor (module 427830): nothing is drawn in a window under 640 by 360.
//!
//! No voice call is needed: the overlay follows the focused game alone. What it then draws (the voice widget only in
//! a call, unless unlocked) is the widgets' business ([`crate::voice`]).

/// How the game's window is shown (`l.aI` of module 861862's import, reported by the native module).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullscreenType {
    Unknown,
    Windowed,
    Maximized,
    BorderlessFullscreen,
    /// Exclusive fullscreen: only the injected overlay can draw over it.
    Fullscreen,
    Minimized,
}

/// A screen rectangle in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The foreground window as the watcher reports it: its handle, its process, its client area on screen and how it is
/// shown, and what the native focus handler makes of its class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Foreground {
    pub hwnd: isize,
    pub pid: u32,
    pub client: Rect,
    pub fullscreen: FullscreenType,
    pub kind: WindowKind,
    /// `GetAncestor(hwnd, GA_ROOT)`: the overlay's own window is recognised by it.
    pub root: isize,
}

/// The window classes `HandleFocusChanged` of `discord_desktop_overlay.node` sets apart (`isExcludedWindowClass`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WindowKind {
    #[default]
    Normal,
    /// The Alt+Tab switcher (`GetAltTabInfoW` answers for it), the taskbars, tooltips and the shell's switcher and
    /// staging windows: a focus change to one of them changes nothing.
    Ignored,
    /// A standard dialog (`#32770`): never the window the overlay is drawn over, even of the game's own process.
    Dialog,
}

/// The classes of [`WindowKind::Ignored`], as the native module compares them.
pub const IGNORED_CLASSES: [&str; 7] = [
    "tooltips_class32",
    "XamlExplorerHostIslandWindow",
    "TaskSwitcherWnd",
    "TaskSwitcherOverlayWnd",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "ForegroundStaging",
];

/// The class name of a window, sorted into a [`WindowKind`]. `alt_tab` is whether `GetAltTabInfoW` answered for it.
pub fn window_kind(class: &str, alt_tab: bool) -> WindowKind {
    if alt_tab || IGNORED_CLASSES.contains(&class) {
        WindowKind::Ignored
    } else if class == "#32770" {
        WindowKind::Dialog
    } else {
        WindowKind::Normal
    }
}

/// The overlay's hold on a game, as `discord_desktop_overlay.node` keeps it: the game window it is drawn over
/// (`lastGameFocusedWindow` with its pid), the window that has the focus now (`focusedWindow`), and whether the
/// game's window is being moved or resized by the user (the overlay is hidden meanwhile).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tracker {
    pub target: Option<Foreground>,
    /// The focused window's handle, `None` when nothing has the focus.
    pub focused: Option<isize>,
    pub moving: bool,
}

/// What the foreground watcher reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watch {
    /// The foreground window, or its state or bounds, changed (none: no window has the focus for a moment).
    Front(Option<Foreground>),
    /// A window of process `pid` started (`start`) or ended a move or resize by the user.
    MoveSize { pid: u32, start: bool },
}

/// What a focus change did to the [`Tracker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusChange {
    /// An ignored window (Alt+Tab, the taskbar, a tooltip): nothing changes.
    Ignored,
    /// The overlay's own window has the focus (unlocked): the game it covers stays the target.
    Own,
    /// A window of a tracked game: the overlay is drawn over it.
    Target,
    /// Any other window: the game lost the focus and the overlay hides.
    Lost,
}

impl Tracker {
    /// `HandleFocusChanged` (`discord_desktop_overlay.node`): a window came to the front. `tracked` says whether a
    /// process is a game the overlay tracks; `overlay` is the overlay's own window.
    pub fn focus(
        &mut self,
        front: Option<Foreground>,
        tracked: impl Fn(u32) -> bool,
        overlay: Option<isize>,
    ) -> FocusChange {
        // No foreground window (a moment during a switch) is passed over as the native module passes over a handle
        // that is not a window; the switch's own event follows.
        let Some(front) = front else {
            return FocusChange::Ignored;
        };
        if front.kind == WindowKind::Ignored {
            return FocusChange::Ignored;
        }
        self.focused = Some(front.hwnd);
        if overlay.is_some_and(|own| own == front.root || own == front.hwnd) {
            return FocusChange::Own;
        }
        if front.kind != WindowKind::Dialog && tracked(front.pid) {
            if self.target.is_none_or(|target| target.hwnd != front.hwnd) {
                self.moving = false;
            }
            self.target = Some(front);
            return FocusChange::Target;
        }
        FocusChange::Lost
    }

    /// `EVENT_SYSTEM_MOVESIZESTART` / `MOVESIZEEND` of a window of the game's process: hidden while it moves.
    pub fn move_size(&mut self, pid: u32, start: bool) {
        if self.target.is_some_and(|target| target.pid == pid) {
            self.moving = start;
        }
    }

    /// The game's window is gone (`EVENT_OBJECT_DESTROY`, or no longer a window): no target until another comes.
    pub fn gone(&mut self) {
        self.target = None;
        self.moving = false;
    }

    /// The target is the window that has the focus, or the overlay itself does (`OnVisibilityChanged`).
    pub fn in_front(&self, overlay: Option<isize>) -> bool {
        match (self.target, self.focused) {
            (Some(target), Some(focused)) => {
                focused == target.hwnd || overlay.is_some_and(|own| own == focused)
            }
            _ => false,
        }
    }
}

/// `T.Ue` (module 861862): how the overlay reaches the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayMethod {
    Disabled,
    /// The out-of-process window over the game.
    OutOfProcess,
    /// The same window with Compatibility Mode (`limitedInteractionOverride`): it never takes the focus.
    OutOfProcessLimitedInteraction,
    /// The injected legacy overlay.
    Hook,
}

impl OverlayMethod {
    /// The method is the out-of-process window, the only one gravecord draws.
    pub fn is_out_of_process(self) -> bool {
        matches!(
            self,
            Self::OutOfProcess | Self::OutOfProcessLimitedInteraction
        )
    }
}

/// `enabledOOP` and `enabledLegacy` of one game (`eY`'s result).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct GameEnablement {
    pub oop: bool,
    pub legacy: bool,
}

/// What `eY` reads about one game.
#[derive(Clone, Copy, Debug, Default)]
pub struct GameFacts {
    /// `isLauncher`: launchers never get the overlay.
    pub is_launcher: bool,
    /// `enableOverlay[key]`: the user's legacy switch for this game.
    pub user_legacy: Option<bool>,
    /// `enableOverlayV3[key]`: the user's switch for this game.
    pub user_oop: Option<bool>,
    /// The game is in the detectable games database (`eH` found a record): its `overlay` field, when known.
    pub database_overlay: Option<bool>,
    pub in_database: bool,
    /// `eV`: the game is on the out-of-process exclusion list. The list itself is not in the snapshot.
    pub excluded: bool,
}

/// `eY` (module 397369) for a game this process may draw over. `oop_supported` is `T6()` (the out-of-process module
/// is loaded and supported); `legacy_global` is `OverlayStore6.legacyEnabled`.
pub fn game_enablement(
    facts: &GameFacts,
    oop_supported: bool,
    legacy_global: bool,
) -> GameEnablement {
    if facts.is_launcher {
        return GameEnablement::default();
    }
    let usable = oop_supported && !facts.excluded;
    if facts.user_legacy.is_some() || facts.user_oop.is_some() {
        return GameEnablement {
            oop: facts.user_oop.unwrap_or(usable),
            legacy: facts.user_legacy.unwrap_or(legacy_global),
        };
    }
    if facts.in_database {
        // `eH`: `enabled: r.overlay ?? false`, `enabledOOP: T6() && !excluded || false`.
        return GameEnablement {
            oop: usable,
            legacy: facts.database_overlay.unwrap_or(false),
        };
    }
    GameEnablement {
        oop: usable,
        legacy: false,
    }
}

/// The value the Registered Games row's overlay switch shows (`overlay` of `ez`, module 397369): the user's own
/// switch when set, else whether the game is enabled either way.
pub fn row_switch(facts: &GameFacts, oop_supported: bool, legacy_global: bool) -> bool {
    if let Some(on) = facts.user_legacy.or(facts.user_oop) {
        return on;
    }
    let enabled = game_enablement(facts, oop_supported, legacy_global);
    enabled.legacy || enabled.oop
}

/// The global switches (`OverlayStore6`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Global {
    pub oop: bool,
    pub legacy: bool,
}

/// `Q` (module 861862): the method for a running, tracked game.
pub fn method(
    global: Global,
    game: Option<GameEnablement>,
    oop_supported: bool,
    fullscreen: FullscreenType,
    limited_interaction: bool,
) -> OverlayMethod {
    if !(global.oop || global.legacy) {
        return OverlayMethod::Disabled;
    }
    let Some(game) = game else {
        return OverlayMethod::Disabled;
    };
    if !(game.oop || game.legacy) {
        return OverlayMethod::Disabled;
    }
    let legacy_method = |enabled: bool| {
        if enabled {
            OverlayMethod::Hook
        } else {
            OverlayMethod::Disabled
        }
    };
    if !global.oop {
        return legacy_method(game.legacy);
    }
    if !oop_supported {
        return legacy_method(game.legacy && global.legacy);
    }
    if !game.oop && game.legacy {
        return legacy_method(global.legacy);
    }
    match fullscreen {
        FullscreenType::Minimized
        | FullscreenType::Windowed
        | FullscreenType::Maximized
        | FullscreenType::BorderlessFullscreen => {
            if game.oop {
                if limited_interaction {
                    OverlayMethod::OutOfProcessLimitedInteraction
                } else {
                    OverlayMethod::OutOfProcess
                }
            } else {
                legacy_method(game.legacy && global.legacy)
            }
        }
        FullscreenType::Fullscreen => legacy_method(game.legacy && global.legacy),
        FullscreenType::Unknown => OverlayMethod::Disabled,
    }
}

/// Module 427830: the overlay draws nothing in a window under 640 by 360.
pub const MIN_WIDTH: u32 = 640;
pub const MIN_HEIGHT: u32 = 360;

/// The focused window, as the foreground watcher reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focused {
    pub pid: u32,
    pub fullscreen: FullscreenType,
    pub width: u32,
    pub height: u32,
}

/// Everything the window's visibility depends on.
#[derive(Clone, Copy, Debug)]
pub struct Inputs {
    /// Signed in (the store only tracks games for an authenticated user).
    pub authenticated: bool,
    pub global: Global,
    pub oop_supported: bool,
    /// The focused window, when it belongs to a running game this client tracks; with that game's enablement.
    pub focused: Option<(Focused, GameEnablement)>,
    pub limited_interaction: bool,
    /// The game's window is being moved or resized (`EVENT_SYSTEM_MOVESIZESTART` until `MOVESIZEEND`).
    pub moving: bool,
    /// Another application's ordinary window lies over the middle of the game's client area (a browser or a launcher
    /// page opened over it without taking the focus).
    pub covered: bool,
}

/// Whether the overlay window is shown over the focused game, and with which method.
pub fn visible(inputs: &Inputs) -> Option<OverlayMethod> {
    if !inputs.authenticated || inputs.moving || inputs.covered {
        return None;
    }
    let (focused, game) = inputs.focused?;
    if focused.fullscreen == FullscreenType::Minimized {
        return None;
    }
    let method = method(
        inputs.global,
        Some(game),
        inputs.oop_supported,
        focused.fullscreen,
        inputs.limited_interaction,
    );
    (method.is_out_of_process() && focused.width >= MIN_WIDTH && focused.height >= MIN_HEIGHT)
        .then_some(method)
}

/// Why [`visible`] gives nothing, for the log (no ids, no names): `None` when the overlay is shown.
pub fn hidden_reason(inputs: &Inputs) -> Option<&'static str> {
    if !inputs.authenticated {
        return Some("signed out");
    }
    let Some((focused, game)) = inputs.focused else {
        return Some("no tracked game in the foreground");
    };
    if inputs.moving {
        return Some("the game's window is being moved or resized");
    }
    if inputs.covered {
        return Some("another application's window is over the game");
    }
    if focused.fullscreen == FullscreenType::Minimized {
        return Some("the game is minimized");
    }
    let method = method(
        inputs.global,
        Some(game),
        inputs.oop_supported,
        focused.fullscreen,
        inputs.limited_interaction,
    );
    match method {
        OverlayMethod::Disabled => Some("the overlay is off for this game or globally"),
        OverlayMethod::Hook => Some("exclusive fullscreen or the legacy overlay only (not drawn)"),
        _ if focused.width < MIN_WIDTH || focused.height < MIN_HEIGHT => {
            Some("the game window is under 640x360")
        }
        _ => None,
    }
}

/// What the Game Overlay page's Current Game switch changes (module 158935 `pC`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchScope {
    /// The game's own switches (`RUNNING_GAME_TOGGLE_OVERLAY`, both methods).
    Game,
    /// The global switches (`OVERLAY_SET_ENABLED`, both methods).
    Global,
    Both,
}

/// The scope of the Current Game switch going to `on` from `checked`: turning it on where the game is on but its
/// method is off for all games turns the global switches on, and the game's too when some method is off for it.
pub fn current_game_scope(
    on: bool,
    checked: bool,
    global: Global,
    game: GameEnablement,
) -> SwitchScope {
    let turning_on = on && !checked;
    let game_on_global_off = (!global.oop && game.oop) || (!global.legacy && game.legacy);
    let game_off_global_on = (!game.oop && global.oop) || (!game.legacy && global.legacy);
    match (turning_on, game_on_global_off, game_off_global_on) {
        (true, true, true) => SwitchScope::Both,
        (true, true, false) => SwitchScope::Global,
        _ => SwitchScope::Game,
    }
}

/// Whether the overlay window is left out of screen captures. Module 48345 (`OverlayContentProtectionManagerV3`)
/// turns the overlay's own protection on when this account starts a stream of a game (`pid`) or of a window
/// (`sourceId` starting with "window") and off when no stream is left; module 926935 adds the global one, Streamer
/// Mode's Hide Discord Window from Screen Capture. A display stream alone leaves the overlay capturable.
pub fn capture_excluded(streaming_window_or_game: bool, streamer_protection: bool) -> bool {
    streaming_window_or_game || streamer_protection
}

/// Whether any game can get the overlay's window with these switches. Only the out-of-process overlay draws one, and
/// [`method`] gives it only with `global.oop` on; with it off no foreground hook, poll or cursor follower runs and no
/// window exists, so nothing of this process lies over a game.
pub fn window_possible(global: Global) -> bool {
    global.oop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_switch_combination_draws_a_window_that_window_possible_rules_out() {
        let fullscreen = [
            FullscreenType::Unknown,
            FullscreenType::Windowed,
            FullscreenType::Maximized,
            FullscreenType::BorderlessFullscreen,
            FullscreenType::Fullscreen,
            FullscreenType::Minimized,
        ];
        for bits in 0..16u8 {
            let global = Global {
                oop: bits & 1 != 0,
                legacy: bits & 2 != 0,
            };
            let game = GameEnablement {
                oop: bits & 4 != 0,
                legacy: bits & 8 != 0,
            };
            for kind in fullscreen {
                for (supported, limited) in [(true, false), (true, true), (false, false)] {
                    if method(global, Some(game), supported, kind, limited).is_out_of_process() {
                        assert!(window_possible(global), "{global:?} {game:?} {kind:?}");
                    }
                }
            }
        }
        // "Overlay is disabled for all games": both switches off, and the legacy one alone.
        let off = Global {
            oop: false,
            legacy: false,
        };
        assert!(!window_possible(off));
        assert!(!window_possible(Global {
            legacy: true,
            ..off
        }));
    }

    #[test]
    fn the_overlay_is_capturable_unless_a_window_is_streamed_or_streamer_mode_hides_it() {
        assert!(!capture_excluded(false, false));
        assert!(capture_excluded(true, false));
        assert!(capture_excluded(false, true));
        assert!(capture_excluded(true, true));
    }

    const ON: Global = Global {
        oop: true,
        legacy: true,
    };

    fn focused(fullscreen: FullscreenType) -> Focused {
        Focused {
            pid: 42,
            fullscreen,
            width: 1920,
            height: 1080,
        }
    }

    fn inputs(game: GameEnablement, fullscreen: FullscreenType) -> Inputs {
        Inputs {
            authenticated: true,
            global: ON,
            oop_supported: true,
            focused: Some((focused(fullscreen), game)),
            limited_interaction: false,
            moving: false,
            covered: false,
        }
    }

    #[test]
    fn a_game_is_enabled_by_default_and_never_a_launcher() {
        let plain = GameFacts::default();
        assert_eq!(
            game_enablement(&plain, true, true),
            GameEnablement {
                oop: true,
                legacy: false
            }
        );
        let launcher = GameFacts {
            is_launcher: true,
            user_oop: Some(true),
            ..GameFacts::default()
        };
        assert_eq!(
            game_enablement(&launcher, true, true),
            GameEnablement::default()
        );
        // Excluded from the out-of-process overlay, or no module: off unless the user says otherwise.
        let excluded = GameFacts {
            excluded: true,
            ..GameFacts::default()
        };
        assert!(!game_enablement(&excluded, true, true).oop);
        assert!(!game_enablement(&plain, false, true).oop);
    }

    #[test]
    fn the_users_switch_for_a_game_wins() {
        let off = GameFacts {
            user_oop: Some(false),
            ..GameFacts::default()
        };
        let enabled = game_enablement(&off, true, true);
        assert!(!enabled.oop);
        // The legacy half follows the global legacy switch when only the v3 switch was set.
        assert!(enabled.legacy);
        assert!(!row_switch(&off, true, true));
        let database = GameFacts {
            in_database: true,
            database_overlay: Some(true),
            ..GameFacts::default()
        };
        assert_eq!(
            game_enablement(&database, true, false),
            GameEnablement {
                oop: true,
                legacy: true
            }
        );
        assert!(row_switch(&GameFacts::default(), true, true));
    }

    #[test]
    fn the_method_follows_the_fullscreen_type() {
        let oop = GameEnablement {
            oop: true,
            legacy: false,
        };
        for kind in [
            FullscreenType::Windowed,
            FullscreenType::Maximized,
            FullscreenType::BorderlessFullscreen,
            FullscreenType::Minimized,
        ] {
            assert_eq!(
                method(ON, Some(oop), true, kind, false),
                OverlayMethod::OutOfProcess
            );
        }
        assert_eq!(
            method(
                ON,
                Some(oop),
                true,
                FullscreenType::BorderlessFullscreen,
                true
            ),
            OverlayMethod::OutOfProcessLimitedInteraction
        );
        // Exclusive fullscreen is the injected overlay's, which this game does not have.
        assert_eq!(
            method(ON, Some(oop), true, FullscreenType::Fullscreen, false),
            OverlayMethod::Disabled
        );
        let both = GameEnablement {
            oop: true,
            legacy: true,
        };
        assert_eq!(
            method(ON, Some(both), true, FullscreenType::Fullscreen, false),
            OverlayMethod::Hook
        );
        assert_eq!(
            method(ON, Some(both), true, FullscreenType::Unknown, false),
            OverlayMethod::Disabled
        );
        // Globally off, or no game.
        let off = Global {
            oop: false,
            legacy: false,
        };
        assert_eq!(
            method(off, Some(both), true, FullscreenType::Windowed, false),
            OverlayMethod::Disabled
        );
        assert_eq!(
            method(ON, None, true, FullscreenType::Windowed, false),
            OverlayMethod::Disabled
        );
        // Only the legacy switch on: the hook, never the window.
        let legacy_only = Global {
            oop: false,
            legacy: true,
        };
        assert_eq!(
            method(
                legacy_only,
                Some(both),
                true,
                FullscreenType::Windowed,
                false
            ),
            OverlayMethod::Hook
        );
    }

    #[test]
    fn the_window_shows_for_a_focused_enabled_game_only() {
        let oop = GameEnablement {
            oop: true,
            legacy: false,
        };
        assert_eq!(
            visible(&inputs(oop, FullscreenType::BorderlessFullscreen)),
            Some(OverlayMethod::OutOfProcess)
        );
        // Not focused (another window in front), signed out, minimized, disabled for the game, or too small.
        let mut nothing = inputs(oop, FullscreenType::Windowed);
        nothing.focused = None;
        assert_eq!(visible(&nothing), None);
        let mut signed_out = inputs(oop, FullscreenType::Windowed);
        signed_out.authenticated = false;
        assert_eq!(visible(&signed_out), None);
        assert_eq!(visible(&inputs(oop, FullscreenType::Minimized)), None);
        assert_eq!(
            visible(&inputs(GameEnablement::default(), FullscreenType::Windowed)),
            None
        );
        let mut small = inputs(oop, FullscreenType::Windowed);
        if let Some((focused, _)) = small.focused.as_mut() {
            focused.width = 639;
        }
        assert_eq!(visible(&small), None);
        let mut global_off = inputs(oop, FullscreenType::Windowed);
        global_off.global.oop = false;
        assert_eq!(visible(&global_off), None);
    }

    #[test]
    fn the_current_game_switch_reaches_the_global_switches_when_needed() {
        let on_off = GameEnablement {
            oop: true,
            legacy: false,
        };
        let global_off = Global {
            oop: false,
            legacy: false,
        };
        // Game on, OOP off for all games, legacy off for the game and for all: only the global switches.
        assert_eq!(
            current_game_scope(true, false, global_off, on_off),
            SwitchScope::Global
        );
        // Legacy on for all but off for the game: both.
        let legacy_on = Global {
            oop: false,
            legacy: true,
        };
        assert_eq!(
            current_game_scope(true, false, legacy_on, on_off),
            SwitchScope::Both
        );
        // Turning off, or the game alone off: the game.
        assert_eq!(
            current_game_scope(false, true, ON, on_off),
            SwitchScope::Game
        );
        assert_eq!(
            current_game_scope(true, false, ON, GameEnablement::default()),
            SwitchScope::Game
        );
    }

    fn front(hwnd: isize, pid: u32, kind: WindowKind) -> Option<Foreground> {
        Some(Foreground {
            hwnd,
            pid,
            client: Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            fullscreen: FullscreenType::Windowed,
            kind,
            root: hwnd,
        })
    }

    const GAME: u32 = 42;
    const OVERLAY: Option<isize> = Some(5);

    fn tracked(pid: u32) -> bool {
        pid == GAME
    }

    fn on_game() -> Tracker {
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.focus(front(100, GAME, WindowKind::Normal), tracked, OVERLAY),
            FocusChange::Target
        );
        assert!(tracker.in_front(OVERLAY));
        tracker
    }

    #[test]
    fn window_classes_sort_as_the_native_module_does() {
        assert_eq!(window_kind("Shell_TrayWnd", false), WindowKind::Ignored);
        assert_eq!(
            window_kind("XamlExplorerHostIslandWindow", false),
            WindowKind::Ignored
        );
        assert_eq!(window_kind("Chrome_WidgetWin_1", true), WindowKind::Ignored);
        assert_eq!(window_kind("#32770", false), WindowKind::Dialog);
        assert_eq!(window_kind("Chrome_WidgetWin_1", false), WindowKind::Normal);
    }

    #[test]
    fn another_application_in_front_hides_the_overlay() {
        // A browser opened from the game's launcher takes the focus: the overlay is no longer in front.
        let mut tracker = on_game();
        assert_eq!(
            tracker.focus(front(200, 77, WindowKind::Normal), tracked, OVERLAY),
            FocusChange::Lost
        );
        assert!(!tracker.in_front(OVERLAY));
        // Back to the game.
        tracker.focus(front(100, GAME, WindowKind::Normal), tracked, OVERLAY);
        assert!(tracker.in_front(OVERLAY));
    }

    #[test]
    fn the_taskbar_and_alt_tab_change_nothing() {
        let mut tracker = on_game();
        let before = tracker;
        assert_eq!(
            tracker.focus(front(300, 9, WindowKind::Ignored), tracked, OVERLAY),
            FocusChange::Ignored
        );
        assert_eq!(tracker, before);
        assert_eq!(tracker.focus(None, tracked, OVERLAY), FocusChange::Ignored);
        assert!(tracker.in_front(OVERLAY));
    }

    #[test]
    fn the_overlay_itself_keeps_the_game_and_the_app_window_does_not() {
        let mut tracker = on_game();
        assert_eq!(
            tracker.focus(front(5, 7, WindowKind::Normal), tracked, OVERLAY),
            FocusChange::Own
        );
        assert!(tracker.in_front(OVERLAY));
        assert_eq!(tracker.target.map(|target| target.hwnd), Some(100));
        // The app's main window, same process as the overlay, another window.
        assert_eq!(
            tracker.focus(front(6, 7, WindowKind::Normal), tracked, OVERLAY),
            FocusChange::Lost
        );
        assert!(!tracker.in_front(OVERLAY));
    }

    #[test]
    fn a_dialog_of_the_game_is_not_drawn_over_and_another_window_of_it_is() {
        let mut tracker = on_game();
        assert_eq!(
            tracker.focus(front(101, GAME, WindowKind::Dialog), tracked, OVERLAY),
            FocusChange::Lost
        );
        assert!(!tracker.in_front(OVERLAY));
        // A second ordinary window of the tracked process becomes the target, at its own bounds.
        let mut second = front(102, GAME, WindowKind::Normal);
        if let Some(second) = second.as_mut() {
            second.client.x = 1920;
        }
        assert_eq!(tracker.focus(second, tracked, OVERLAY), FocusChange::Target);
        assert_eq!(tracker.target.map(|target| target.client.x), Some(1920));
        assert!(tracker.in_front(OVERLAY));
    }

    #[test]
    fn the_game_moved_to_another_monitor_takes_the_overlay_with_it() {
        let mut tracker = on_game();
        // The watcher reports the same window again with its new bounds (another monitor, another DPI).
        let mut moved = front(100, GAME, WindowKind::Normal);
        if let Some(moved) = moved.as_mut() {
            moved.client = Rect {
                x: -2560,
                y: 0,
                width: 2560,
                height: 1440,
            };
        }
        assert_eq!(tracker.focus(moved, tracked, OVERLAY), FocusChange::Target);
        assert_eq!(
            tracker.target.map(|target| target.client),
            moved.map(|moved| moved.client)
        );
        assert!(tracker.in_front(OVERLAY));
    }

    #[test]
    fn a_launcher_that_opens_a_browser_page_loses_the_overlay() {
        // The launcher is the tracked process (the detectable list may name it as the game); the page it opens
        // belongs to the browser, another process, which takes the focus.
        let mut tracker = on_game();
        assert_eq!(
            tracker.focus(front(400, 1234, WindowKind::Normal), tracked, OVERLAY),
            FocusChange::Lost
        );
        assert!(!tracker.in_front(OVERLAY));
        // A page the browser opens without the focus lies over the launcher instead: covered hides it.
        let oop = GameEnablement {
            oop: true,
            legacy: false,
        };
        let mut covered = inputs(oop, FullscreenType::Windowed);
        covered.covered = true;
        assert_eq!(visible(&covered), None);
    }

    #[test]
    fn moving_the_game_hides_until_the_move_ends_and_a_closed_game_is_dropped() {
        let mut tracker = on_game();
        tracker.move_size(77, true);
        assert!(!tracker.moving);
        tracker.move_size(GAME, true);
        assert!(tracker.moving);
        tracker.move_size(GAME, false);
        assert!(!tracker.moving);
        tracker.gone();
        assert!(!tracker.in_front(OVERLAY));
        assert_eq!(tracker.target, None);
    }

    #[test]
    fn moving_or_covered_hides_with_a_reason() {
        let oop = GameEnablement {
            oop: true,
            legacy: false,
        };
        let mut moving = inputs(oop, FullscreenType::Windowed);
        moving.moving = true;
        assert_eq!(visible(&moving), None);
        assert_eq!(
            hidden_reason(&moving),
            Some("the game's window is being moved or resized")
        );
        let mut covered = inputs(oop, FullscreenType::Windowed);
        covered.covered = true;
        assert_eq!(visible(&covered), None);
        assert!(hidden_reason(&covered).is_some());
    }

    #[test]
    fn a_hidden_overlay_says_why() {
        let shown = inputs(
            GameEnablement {
                oop: true,
                legacy: false,
            },
            FullscreenType::BorderlessFullscreen,
        );
        assert_eq!(hidden_reason(&shown), None);
        assert!(visible(&shown).is_some());
        let mut out = shown;
        out.authenticated = false;
        assert_eq!(hidden_reason(&out), Some("signed out"));
        let mut none = shown;
        none.focused = None;
        assert_eq!(
            hidden_reason(&none),
            Some("no tracked game in the foreground")
        );
        let exclusive = inputs(
            GameEnablement {
                oop: true,
                legacy: true,
            },
            FullscreenType::Fullscreen,
        );
        assert!(hidden_reason(&exclusive).is_some_and(|why| why.starts_with("exclusive")));
        let mut small = shown;
        if let Some((focused, _)) = small.focused.as_mut() {
            focused.width = 600;
        }
        assert_eq!(
            hidden_reason(&small),
            Some("the game window is under 640x360")
        );
        let off = inputs(GameEnablement::default(), FullscreenType::Windowed);
        assert!(hidden_reason(&off).is_some());
        assert!(visible(&off).is_none());
    }
}
