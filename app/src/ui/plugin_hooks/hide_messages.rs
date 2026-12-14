//! HideMessages (Equicord `src/equicordplugins/hideMessages`, GPL-3.0-or-later):
//! temporarily hides individual messages or DMs until client restart.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::plugins::State;
use crate::plugins::hide_messages as core;
use dc_state::Id;
use serde_json::Value;

const ID: &str = "HideMessages";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn popover_button_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "hidePopoverButton") != Value::Bool(true)
}

pub(in crate::ui) fn hide_messages_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn show_popover_button() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(popover_button_in)
}

pub(in crate::ui) fn is_message_hidden(message_id: Id) -> bool {
    if !hide_messages_on() {
        return false;
    }
    let hidden = core::message_is_hidden(message_id);
    if hidden {
        crate::plugins::note(ID);
    }
    hidden
}

pub(in crate::ui) fn is_channel_hidden(channel_id: Id) -> bool {
    if !hide_messages_on() {
        return false;
    }
    let hidden = core::channel_is_hidden(channel_id);
    if hidden {
        crate::plugins::note(ID);
    }
    hidden
}

pub(in crate::ui) fn hide_message(message_id: Id) {
    if !hide_messages_on() {
        return;
    }
    crate::plugins::note(ID);
    core::hide_message(message_id);
}

pub(in crate::ui) fn hide_dm(channel_id: Id) {
    if !hide_messages_on() {
        return;
    }
    crate::plugins::note(ID);
    core::hide_channel(channel_id);
}

impl Root {
    /// Adds "Hide DM" to DM channel context menus when `HideMessages` is active.
    pub(in crate::ui) fn with_hide_dm_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !hide_messages_on() || !matches!(target, Target::Dm(_)) {
            return items;
        }
        crate::plugins::note(ID);
        let row = Entry::Row(Row::new(Act::PluginHideDm, "Hide DM").icon("eye_slash"));
        let at = items
            .iter()
            .rposition(|entry| matches!(entry, Entry::Separator))
            .unwrap_or(items.len());
        items.insert(at, row);
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_button_respects_hide_popover_setting() {
        let mut state = State::default();
        assert!(!on_in(&state));
        assert!(!popover_button_in(&state));
        state.set_enabled(ID, true);
        assert!(popover_button_in(&state));
        state.set_value(ID, "hidePopoverButton", &Value::Bool(true));
        assert!(!popover_button_in(&state));
    }
}
