//! FastDeleteChannels (`src/equicordplugins/fastDeleteChannels/index.tsx`, GPL-3.0-or-later):
//! validates keybind matching for showing the inline channel-delete trash button.

pub(crate) const VALID_KEYCODES: &[&str] = &[
    "KeyA",
    "KeyB",
    "KeyC",
    "KeyD",
    "KeyE",
    "KeyF",
    "KeyG",
    "KeyH",
    "KeyI",
    "KeyJ",
    "KeyK",
    "KeyL",
    "KeyM",
    "KeyN",
    "KeyO",
    "KeyP",
    "KeyQ",
    "KeyR",
    "KeyS",
    "KeyT",
    "KeyU",
    "KeyV",
    "KeyW",
    "KeyX",
    "KeyY",
    "KeyZ",
    "Digit0",
    "Digit1",
    "Digit2",
    "Digit3",
    "Digit4",
    "Digit5",
    "Digit6",
    "Digit7",
    "Digit8",
    "Digit9",
    "Space",
    "Backspace",
    "Delete",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

/// Converts a web `KeyboardEvent.code` name (e.g. `KeyZ`, `Digit1`, `Space`) into a normalized key token.
pub(crate) fn normalize_keycode(code: &str) -> String {
    let trimmed = code.trim();
    if let Some(letter) = trimmed.strip_prefix("Key") {
        return letter.to_ascii_lowercase();
    }
    if let Some(digit) = trimmed.strip_prefix("Digit") {
        return digit.to_ascii_lowercase();
    }
    if let Some(digit) = trimmed.strip_prefix("Numpad") {
        return digit.to_ascii_lowercase();
    }
    trimmed.to_ascii_lowercase()
}

pub(crate) struct HeldKeyState<'a> {
    pub key: Option<&'a str>,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

pub(crate) struct HotkeyRule<'a> {
    pub bind: &'a str,
    pub req_ctrl: bool,
    pub req_shift: bool,
    pub req_alt: bool,
}

pub(crate) fn is_valid_keycode(code: &str) -> bool {
    let trimmed = code.trim();
    VALID_KEYCODES
        .iter()
        .any(|valid| valid.eq_ignore_ascii_case(trimmed))
        || (trimmed.len() == 1 && trimmed.chars().all(|c| c.is_ascii_alphanumeric()))
}

pub(crate) fn hotkey_active(held: HeldKeyState<'_>, rule: HotkeyRule<'_>) -> bool {
    let Some(pressed) = held.key else {
        return false;
    };
    if !is_valid_keycode(rule.bind) {
        return false;
    }
    if (rule.req_ctrl && !held.ctrl)
        || (rule.req_shift && !held.shift)
        || (rule.req_alt && !held.alt)
    {
        return false;
    }
    normalize_keycode(pressed) == normalize_keycode(rule.bind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_configured_keycode_with_required_modifiers() {
        let rule = HotkeyRule {
            bind: "KeyZ",
            req_ctrl: true,
            req_shift: true,
            req_alt: false,
        };
        assert!(hotkey_active(
            HeldKeyState {
                key: Some("z"),
                ctrl: true,
                shift: true,
                alt: false,
            },
            HotkeyRule { ..rule },
        ));
        assert!(!hotkey_active(
            HeldKeyState {
                key: Some("z"),
                ctrl: true,
                shift: false,
                alt: false,
            },
            HotkeyRule { ..rule },
        ));
        assert!(!hotkey_active(
            HeldKeyState {
                key: None,
                ctrl: true,
                shift: true,
                alt: false,
            },
            rule,
        ));
    }
}
