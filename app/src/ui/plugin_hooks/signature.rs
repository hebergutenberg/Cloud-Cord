//! Signature UI hook (`app/src/plugins/signature.rs`):
//! appends signature on send, provides composer toggle button, composer context menu toggle, and `/signature`.

use super::super::context_menu::{Act, Entry, Row, Target};
use crate::plugins::State;
use crate::plugins::signature::append_signature;
use serde_json::Value;

const ID: &str = "Signature";

fn active_signature_in(state: &State) -> Option<(String, String)> {
    (state.is_on(ID) && state.value(ID, "isEnabled") != Value::Bool(false)).then(|| {
        let name = state
            .value(ID, "name")
            .as_str()
            .unwrap_or("a chronic discord user")
            .to_owned();
        let header = state
            .value(ID, "textHeader")
            .as_str()
            .unwrap_or(">")
            .to_owned();
        (name, header)
    })
}

fn show_icon_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "showIcon") != Value::Bool(false)
}

fn context_menu_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "contextMenu") != Value::Bool(false)
}

fn enabled_flag_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "isEnabled") != Value::Bool(false)
}

/// Appends the configured signature to `content` when `Signature` and its `isEnabled` flag are on.
pub(crate) fn signature_send(content: &str) -> String {
    if crate::plugins::bypassed() {
        return content.to_owned();
    }
    let Some((name, header)) = crate::plugins::with(active_signature_in) else {
        return content.to_owned();
    };
    append_signature(content, &name, &header)
}

/// Whether the chat bar signature toggle icon should appear, and whether signature appending is currently enabled.
pub(in crate::ui) fn chat_button_state() -> Option<bool> {
    if crate::plugins::bypassed() || !crate::plugins::with(show_icon_in) {
        return None;
    }
    Some(crate::plugins::with(enabled_flag_in))
}

/// Whether the composer context menu should show a signature toggle entry, and its current state.
pub(in crate::ui) fn context_menu_state() -> Option<bool> {
    if crate::plugins::bypassed() || !crate::plugins::with(context_menu_in) {
        return None;
    }
    Some(crate::plugins::with(enabled_flag_in))
}

pub(in crate::ui) fn toggle_signature() -> bool {
    let next = !crate::plugins::with(enabled_flag_in);
    set_signature_enabled(next);
    next
}

pub(in crate::ui) fn set_signature_enabled(enabled: bool) {
    crate::plugins::note(ID);
    crate::plugins::update(|state| {
        state.set_value(ID, "isEnabled", &Value::Bool(enabled));
    });
}

/// Inserts a "Toggle Signature" checkbox item into the composer context menu when `contextMenu` is enabled.
pub(in crate::ui) fn with_composer_row(mut items: Vec<Entry>, target: Target) -> Vec<Entry> {
    if !matches!(target, Target::Composer) {
        return items;
    }
    let Some(enabled) = context_menu_state() else {
        return items;
    };
    crate::plugins::note(ID);
    items.push(Entry::Separator);
    items.push(Entry::Row(
        Row::new(Act::PluginToggleSignature, "Toggle Signature").check(enabled),
    ));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_enable_and_visibility_settings() {
        let mut state = State::default();
        assert!(active_signature_in(&state).is_none());
        assert!(!show_icon_in(&state));
        state.set_enabled(ID, true);
        assert!(show_icon_in(&state));
        assert!(context_menu_in(&state));
        assert_eq!(
            active_signature_in(&state),
            Some(("a chronic discord user".to_owned(), ">".to_owned()))
        );
        state.set_value(ID, "isEnabled", &Value::Bool(false));
        assert!(active_signature_in(&state).is_none());
    }
}
