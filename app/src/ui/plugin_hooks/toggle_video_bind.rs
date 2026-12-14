//! ToggleVideoBind (`src/equicordplugins/toggleVideoBind`, GPL-3.0-or-later):
//! toggles your call camera when the configured keybind and modifiers are pressed.

use crate::plugins::State;
use crate::plugins::toggle_video_bind::matches_keybind;
use gpui::Keystroke;
use serde_json::Value;

const ID: &str = "ToggleVideoBind";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BindConfig {
    key_bind: String,
    req_ctrl: bool,
    req_shift: bool,
    req_alt: bool,
}

pub(super) fn read_in(state: &State) -> Option<BindConfig> {
    if !state.is_on(ID) {
        return None;
    }
    let key_bind = match state.value(ID, "keyBind") {
        Value::String(s) => s,
        _ => "KeyX".to_owned(),
    };
    let req_ctrl = state.value(ID, "reqCtrl") != Value::Bool(false);
    let req_shift = state.value(ID, "reqShift") != Value::Bool(false);
    let req_alt = state.value(ID, "reqAlt") == Value::Bool(true);
    Some(BindConfig {
        key_bind,
        req_ctrl,
        req_shift,
        req_alt,
    })
}

pub(in crate::ui) fn should_toggle_camera(keystroke: &Keystroke) -> bool {
    if crate::plugins::bypassed() {
        return false;
    }
    let Some(cfg) = crate::plugins::with(read_in) else {
        return false;
    };
    matches_keybind(
        keystroke,
        &cfg.key_bind,
        cfg.req_ctrl,
        cfg.req_shift,
        cfg.req_alt,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_keybind_settings_follow_toggle_video_bind() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert_eq!(cfg.key_bind, "KeyX");
        assert!(cfg.req_ctrl);
        assert!(cfg.req_shift);
        assert!(!cfg.req_alt);

        state.set_value(ID, "keyBind", &json!("KeyV"));
        state.set_value(ID, "reqAlt", &json!(true));
        let mut ks = Keystroke::parse("ctrl-shift-alt-v").unwrap();
        ks.modifiers.control = true;
        ks.modifiers.shift = true;
        ks.modifiers.alt = true;
        let updated = read_in(&state).unwrap();
        assert!(matches_keybind(
            &ks,
            &updated.key_bind,
            updated.req_ctrl,
            updated.req_shift,
            updated.req_alt,
        ));
    }
}
