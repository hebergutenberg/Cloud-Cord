//! SystemTrayManager state (596339) and the Windows menu from desktop-core 1275; on Linux a StatusNotifierItem with the
//! same menu (`linux.rs`).
use crate::{branding::IconSet, net::Update};
use tokio::sync::mpsc::UnboundedSender;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::hides_on_close;

/// Whether this platform has a tray icon. Without one the window is never hidden to it: closing the main window quits
/// and `--start-minimized` opens the window as usual. On Linux the icon also needs a tray to show it
/// (`hides_on_close`).
pub const AVAILABLE: bool = cfg!(any(windows, target_os = "linux"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Voice {
    pub connected: bool,
    pub camera: bool,
    pub speaking: bool,
    pub self_mute: bool,
    pub server_mute: bool,
    pub suppressed: bool,
    pub self_deaf: bool,
    pub server_deaf: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub voice: Voice,
    pub unread: bool,
    pub icons: IconSet,
    pub close_to_tray: bool,
    /// The icon never changes from the plain one (the NoSystemBadge plugin's `setSystemTrayIcon(){}`).
    pub still_icon: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            voice: Voice::default(),
            unread: false,
            icons: IconSet::default(),
            close_to_tray: true,
            still_icon: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Default,
    Unread,
    Connected,
    Speaking,
    Muted,
    Deafened,
}
impl Icon {
    pub fn file(self) -> &'static str {
        match self {
            Self::Default => "tray",
            Self::Unread => "tray-unread",
            Self::Connected => "tray-connected",
            Self::Speaking => "tray-speaking",
            Self::Muted => "tray-muted",
            Self::Deafened => "tray-deafened",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Action {
    Mute = 1,
    Deafen = 2,
    VoiceSettings = 3,
    Acknowledgements = 4,
    Quit = 5,
    CheckUpdates = 6,
    Camera = 7,
    Disconnect = 8,
    /// Brings the window back (the Linux icon's click and its "Open cloudcord").
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Show = 9,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub label: &'static str,
    pub action: Option<Action>,
    pub checked: bool,
    pub enabled: bool,
}
impl MenuItem {
    fn action(label: &'static str, action: Action) -> Self {
        Self {
            label,
            action: Some(action),
            checked: false,
            enabled: true,
        }
    }
    fn disabled(label: &'static str) -> Self {
        Self {
            label,
            action: None,
            checked: false,
            enabled: false,
        }
    }
}

impl State {
    pub fn icon(self) -> Icon {
        if self.still_icon {
            return Icon::Default;
        }
        let v = self.voice;
        if !v.connected {
            return if self.unread {
                Icon::Unread
            } else {
                Icon::Default
            };
        }
        if v.self_deaf || v.server_deaf {
            Icon::Deafened
        } else if v.self_mute || v.server_mute || v.suppressed {
            Icon::Muted
        } else if v.speaking {
            Icon::Speaking
        } else {
            Icon::Connected
        }
    }

    pub fn hide_on_close(self, available: bool) -> bool {
        self.close_to_tray && available
    }

    /// None is a separator (desktop-core 1275).
    pub fn menu(self) -> Vec<Option<MenuItem>> {
        let mut items = vec![Some(MenuItem::disabled("cloudcord"))];
        let v = self.voice;
        if v.connected {
            let mut mute = MenuItem::action("Mute", Action::Mute);
            mute.checked = v.self_mute || v.server_mute || v.suppressed;
            if v.suppressed || v.server_mute {
                mute.label = if v.suppressed {
                    "Suppressed"
                } else {
                    "Server Muted"
                };
                mute.enabled = false;
            }
            let mut deaf = MenuItem::action("Deafen", Action::Deafen);
            deaf.checked = v.self_deaf || v.server_deaf;
            if v.server_deaf {
                deaf.label = "Server Deafened";
                deaf.enabled = false;
            }
            items.extend([
                None,
                Some(mute),
                Some(deaf),
                Some(MenuItem::action(
                    "Open Voice && Video Settings",
                    Action::VoiceSettings,
                )),
            ]);
        }
        items.push(None);
        // On Linux only the AppImage updates itself; the package manager updates the others.
        if has_updater() {
            items.push(Some(MenuItem::action(
                "Check For Updates...",
                Action::CheckUpdates,
            )));
        }
        items.extend([
            Some(MenuItem::action(
                "Acknowledgements",
                Action::Acknowledgements,
            )),
            None,
            Some(MenuItem::action("Quit cloudcord", Action::Quit)),
        ]);
        items
    }

    pub fn allows(self, action: Action) -> bool {
        if matches!(action, Action::Camera | Action::Disconnect) {
            return self.voice.connected;
        }
        self.menu()
            .into_iter()
            .flatten()
            .any(|item| item.enabled && item.action == Some(action))
    }
}

/// Whether this copy updates itself: on Windows, and on Linux when it runs from the AppImage.
fn has_updater() -> bool {
    #[cfg(target_os = "linux")]
    {
        static APPIMAGE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *APPIMAGE.get_or_init(|| crate::updater::appimage_path().is_some())
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(windows)
    }
}

/// Wait before attaching again after the window could not be hooked.
#[cfg(windows)]
const ATTACH_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

pub struct Runtime {
    capture: bool,
    state: State,
    observed: Option<State>,
    #[cfg(windows)]
    binding: Option<windows::Binding>,
    #[cfg(target_os = "linux")]
    binding: Option<linux::Binding>,
    /// When a failed attach may be tried again; `attach` is called from render and must not retry every frame.
    #[cfg(windows)]
    attach_after: Option<std::time::Instant>,
    #[cfg(any(windows, target_os = "linux"))]
    sender: UnboundedSender<Update>,
}
impl Runtime {
    pub fn new(sender: UnboundedSender<Update>) -> Self {
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = sender;
        Self {
            capture: crate::storage::is_capture_run(),
            state: State::default(),
            observed: None,
            #[cfg(any(windows, target_os = "linux"))]
            binding: None,
            #[cfg(windows)]
            attach_after: None,
            #[cfg(any(windows, target_os = "linux"))]
            sender,
        }
    }
    pub fn attach(&mut self, window: &gpui::Window) {
        if self.capture {
            return;
        }
        #[cfg(windows)]
        if self.binding.is_none()
            && self
                .attach_after
                .is_none_or(|after| std::time::Instant::now() >= after)
        {
            self.binding = windows::Binding::new(window, self.sender.clone(), self.state);
            self.attach_after = self
                .binding
                .is_none()
                .then(|| std::time::Instant::now() + ATTACH_RETRY);
        }
        #[cfg(target_os = "linux")]
        if self.binding.is_none() {
            self.binding = linux::Binding::new(self.sender.clone(), self.state);
        }
        #[cfg(not(windows))]
        let _ = window;
    }
    #[cfg_attr(not(windows), allow(clippy::needless_return))]
    pub fn refresh(&mut self, state: State) {
        self.state = state;
        if self.capture {
            if self.observed != Some(state) {
                tracing::info!(icon=?state.icon(), set=state.icons.name(), "tray state (capture no-op)");
                self.observed = Some(state);
            }
            return;
        }
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(binding) = &self.binding {
            binding.refresh(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connected_voice_overrides_unread_with_deaf_mute_speaking_priority() {
        let mut state = State {
            unread: true,
            ..State::default()
        };
        assert_eq!(state.icon(), Icon::Unread);
        state.voice.connected = true;
        assert_eq!(state.icon(), Icon::Connected);
        state.voice.speaking = true;
        assert_eq!(state.icon(), Icon::Speaking);
        state.voice.suppressed = true;
        assert_eq!(state.icon(), Icon::Muted);
        state.voice.server_deaf = true;
        assert_eq!(state.icon(), Icon::Deafened);
        state.still_icon = true;
        assert_eq!(state.icon(), Icon::Default);
        state.still_icon = false;
        state.voice.connected = false;
        assert_eq!(state.icon(), Icon::Unread);
        state.unread = false;
        assert_eq!(state.icon(), Icon::Default);
    }
    #[test]
    fn update_check_is_enabled_in_idle_and_voice_menus() {
        for connected in [false, true] {
            let state = State {
                voice: Voice {
                    connected,
                    ..Voice::default()
                },
                ..State::default()
            };
            if !has_updater() {
                assert!(!state.allows(Action::CheckUpdates), "no updater here");
                continue;
            }
            assert!(state.allows(Action::CheckUpdates));
            let items: Vec<_> = state.menu().into_iter().flatten().collect();
            let update = items
                .iter()
                .position(|item| item.action == Some(Action::CheckUpdates))
                .unwrap();
            assert_eq!(items[update].label, "Check For Updates...");
            assert_eq!(items[update + 1].action, Some(Action::Acknowledgements));
            assert_eq!(items.last().unwrap().action, Some(Action::Quit));
        }
    }

    #[test]
    fn server_voice_restrictions_disable_menu_actions_and_disconnect_removes_them() {
        let mut state = State::default();
        assert!(!state.allows(Action::Mute));
        assert!(!state.allows(Action::Camera));
        assert!(!state.allows(Action::Disconnect));
        state.voice.connected = true;
        assert!(state.allows(Action::Camera));
        assert!(state.allows(Action::Disconnect));
        assert!(state.allows(Action::Mute));
        assert!(state.allows(Action::Deafen));
        state.voice.server_mute = true;
        state.voice.server_deaf = true;
        assert!(!state.allows(Action::Mute));
        assert!(!state.allows(Action::Deafen));
        let items: Vec<_> = state.menu().into_iter().flatten().collect();
        assert!(
            items
                .iter()
                .any(|item| item.label == "Server Muted" && item.checked)
        );
        assert!(
            items
                .iter()
                .any(|item| item.label == "Server Deafened" && item.checked)
        );
        state.voice.suppressed = true;
        assert!(
            state
                .menu()
                .into_iter()
                .flatten()
                .any(|item| item.label == "Suppressed")
        );
        assert!(state.allows(Action::Quit));
        assert!(!state.hide_on_close(false));
        assert!(state.hide_on_close(true));
        state.close_to_tray = false;
        assert!(!state.hide_on_close(true));
    }
}
