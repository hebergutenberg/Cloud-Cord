//! No system-wide keybinds here: [`start`] refuses, and the caller keeps its in-window keybinds.

use crate::Part;

/// Never made on this platform; [`start`] refuses first.
pub struct Hook(());

/// Refuses: this platform has no system-wide keyboard hook yet.
pub fn start(
    shortcut: Vec<Part>,
    on_change: impl Fn(bool) + Send + Sync + 'static,
) -> Result<Hook, &'static str> {
    let _ = (shortcut, on_change);
    Err("System-wide keybinds are not available on this platform")
}

/// Refuses, as [`start`] does.
pub fn start_named(
    name: &str,
    description: &str,
    shortcut: Vec<Part>,
    on_change: impl Fn(bool) + Send + Sync + 'static,
) -> Result<Hook, &'static str> {
    let _ = (name, description);
    start(shortcut, on_change)
}

impl Hook {
    /// The keybind changed on the settings page.
    pub fn set_shortcut(&self, shortcut: Vec<Part>) {
        let _ = shortcut;
    }

    pub fn set_hide_mouse_button(&self, hide: bool) {
        let _ = hide;
    }

    pub fn set_trigger_on_main(&self, enabled: bool) {
        let _ = enabled;
    }

    pub fn trigger_description(&self) -> Option<String> {
        None
    }

    /// Lets go of the keybind.
    pub fn stop(self) {}
}

/// Never made on this platform; [`watch_mouse`] refuses first.
pub struct MouseTap(());

/// Refuses: this platform has no global raw mouse listener yet.
pub fn watch_mouse(
    on_button: impl Fn(u32, bool) + Send + Sync + 'static,
) -> Result<MouseTap, &'static str> {
    let _ = on_button;
    Err("System-wide keybinds are not available on this platform")
}

impl MouseTap {
    pub fn stop(self) {}
}

/// Never made on this platform; [`watch_modifiers`] refuses first.
pub struct ModifierTap(());

/// Refuses: this platform has no global modifier listener yet.
pub fn watch_modifiers(
    on_modifier: impl Fn(u32, bool) + Send + Sync + 'static,
) -> Result<ModifierTap, &'static str> {
    let _ = on_modifier;
    Err("System-wide keybinds are not available on this platform")
}

impl ModifierTap {
    pub fn stop(self) {}
}

/// Side-specific modifier query; `None` lets callers fall back to window modifier booleans.
pub fn active_modifier_codes(
    control: bool,
    shift: bool,
    alt: bool,
    platform: bool,
) -> Option<Vec<u32>> {
    let _ = (control, shift, alt, platform);
    None
}

pub fn raw_mouse_active() -> bool {
    false
}
