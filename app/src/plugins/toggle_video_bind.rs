//! ToggleVideoBind (`src/equicordplugins/toggleVideoBind`, GPL-3.0-or-later):
//! matches KeyboardEvent.code names (`KeyX`, `F1`, `Space`, etc.) against GPUI keystrokes.

use gpui::Keystroke;

pub(crate) fn keystroke_to_code(keystroke: &Keystroke) -> Option<String> {
    let k = keystroke.key.as_str();
    if k.len() == 1 {
        let ch = k.chars().next()?;
        if ch.is_ascii_alphabetic() {
            return Some(format!("Key{}", ch.to_ascii_uppercase()));
        }
        if ch.is_ascii_digit() {
            return Some(format!("Digit{ch}"));
        }
    }
    let mapped = match k {
        "backspace" => "Backspace",
        "tab" => "Tab",
        "enter" => "Enter",
        "space" => "Space",
        "escape" => "Escape",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "end" => "End",
        "home" => "Home",
        "left" => "ArrowLeft",
        "up" => "ArrowUp",
        "right" => "ArrowRight",
        "down" => "ArrowDown",
        "insert" => "Insert",
        "delete" => "Delete",
        "f1" => "F1",
        "f2" => "F2",
        "f3" => "F3",
        "f4" => "F4",
        "f5" => "F5",
        "f6" => "F6",
        "f7" => "F7",
        "f8" => "F8",
        "f9" => "F9",
        "f10" => "F10",
        "f11" => "F11",
        "f12" => "F12",
        _ => return None,
    };
    Some(mapped.to_owned())
}

pub(crate) fn matches_keybind(
    keystroke: &Keystroke,
    bind: &str,
    req_ctrl: bool,
    req_shift: bool,
    req_alt: bool,
) -> bool {
    if keystroke.modifiers.control != req_ctrl
        || keystroke.modifiers.shift != req_shift
        || keystroke.modifiers.alt != req_alt
    {
        return false;
    }
    keystroke_to_code(keystroke).is_some_and(|code| code == bind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_web_keycodes_and_modifiers() {
        let mut ks = Keystroke::parse("ctrl-shift-x").unwrap();
        ks.modifiers.control = true;
        ks.modifiers.shift = true;
        assert!(matches_keybind(&ks, "KeyX", true, true, false));
        assert!(!matches_keybind(&ks, "KeyX", false, true, false));
        assert!(!matches_keybind(&ks, "KeyY", true, true, false));
    }
}
