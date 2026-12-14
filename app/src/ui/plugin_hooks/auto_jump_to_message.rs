//! AutoJumpToMessage (`src/equicordplugins/autoJumpToMessage`, GPL-3.0-or-later):
//! opens the source channel when an incoming desktop notification arrives for an unmuted channel.

use super::super::Root;
use crate::plugins::State;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "AutoJumpToMessage";

fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "onlyWhenUnfocused") != Value::Bool(false))
}

pub(super) fn should_auto_jump_in(
    state: &State,
    window_focused: bool,
    channel_muted: bool,
    is_open_channel: bool,
    from_me: bool,
) -> bool {
    let Some(only_when_unfocused) = read_in(state) else {
        return false;
    };
    if from_me || channel_muted || is_open_channel {
        return false;
    }
    !only_when_unfocused || !window_focused
}

impl Root {
    /// Opens `channel` automatically if AutoJumpToMessage allows jumping for this notification event.
    pub(in crate::ui) fn auto_jump_on_notification(
        &mut self,
        channel: Id,
        author: Id,
        cx: &mut Context<Self>,
    ) {
        if crate::plugins::bypassed() {
            return;
        }
        let from_me = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == author);
        let is_open_channel = self.channel == Some(channel);
        let channel_muted = self.is_channel_or_parent_muted(channel);
        let focused = self.notification_focused;
        if crate::plugins::with(|state| {
            should_auto_jump_in(state, focused, channel_muted, is_open_channel, from_me)
        }) {
            self.open_notification_channel(channel, cx);
        }
    }

    fn is_channel_or_parent_muted(&self, channel: Id) -> bool {
        let Some(guild) = self.guild_of_channel(channel) else {
            return self.stores.guild_settings.channel(0, channel).muted;
        };
        let gs = &self.stores.guild_settings;
        if gs.guilds.get(&guild).is_some_and(|cfg| cfg.muted) || gs.channel(guild, channel).muted {
            return true;
        }
        self.stores
            .guild(guild)
            .and_then(|known| known.channels.iter().find(|c| c.id == channel))
            .and_then(|ch| ch.parent_id)
            .is_some_and(|parent| gs.channel(guild, parent).muted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_focus_settings_govern_auto_jump() {
        let mut state = State::default();
        assert!(!should_auto_jump_in(&state, false, false, false, false));

        state.set_enabled(ID, true);
        assert!(should_auto_jump_in(&state, false, false, false, false));
        assert!(!should_auto_jump_in(&state, true, false, false, false));
        assert!(!should_auto_jump_in(&state, false, true, false, false));
        assert!(!should_auto_jump_in(&state, false, false, true, false));
        assert!(!should_auto_jump_in(&state, false, false, false, true));

        state.set_value(ID, "onlyWhenUnfocused", &json!(false));
        assert!(should_auto_jump_in(&state, true, false, false, false));
    }
}
