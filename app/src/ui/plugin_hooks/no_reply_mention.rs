//! NoReplyMention (Vencord `src/plugins/noReplyMention`, GPL-3.0-or-later): the hover bar's Reply button
//! (`source:"message-actions"`) no longer pings the author by default. Not part of the pinned client.
//!
//! `shouldMention(message, isHoldingShift)`: the author is listed when `userList` contains their id or, in a server,
//! `roleList` contains one of their roles (both are plain text searched with `includes`, as the original does, so any
//! separator works). `shouldPingListed` decides whether the list is the only people pinged or the only people not
//! pinged, and `inverseShiftReply` makes Shift add the mention instead of taking it away.

use super::super::Root;
use crate::plugins::State;
use dc_state::{Id, Message};
use serde_json::Value;

const ID: &str = "NoReplyMention";

/// The settings that decide a reply's mention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    users: String,
    roles: String,
    ping_listed: bool,
    inverse_shift: bool,
}

impl Settings {
    pub(super) fn read(state: &State) -> Option<Self> {
        if !state.is_on(ID) {
            return None;
        }
        let text = |value: Value| value.as_str().unwrap_or_default().to_owned();
        Some(Self {
            users: text(state.value(ID, "userList")),
            roles: text(state.value(ID, "roleList")),
            ping_listed: state.value(ID, "shouldPingListed") != Value::Bool(false),
            inverse_shift: state.value(ID, "inverseShiftReply") == Value::Bool(true),
        })
    }

    /// `shouldMention`: whether a reply to `author` (holding `roles` in the message's server) pings them.
    pub(super) fn should_mention(&self, author: Id, roles: &[Id], shift: bool) -> bool {
        let listed = self.users.contains(&author.to_string())
            || roles
                .iter()
                .any(|role| self.roles.contains(&role.to_string()));
        let exempt = if self.ping_listed { listed } else { !listed };
        if self.inverse_shift {
            shift != exempt
        } else {
            !shift && exempt
        }
    }
}

impl Root {
    /// Whether the hover bar's reply to `message` pings its author, or `None` with the plugin off (the pinned
    /// client's rule: a Shift click replies without the mention).
    pub(in crate::ui) fn no_reply_mention(&self, message: &Message, shift: bool) -> Option<bool> {
        if crate::plugins::bypassed() {
            return None;
        }
        let settings = crate::plugins::with(Settings::read)?;
        let roles = self
            .guild_of_channel(message.channel_id)
            .and_then(|guild| self.stores.members.get(guild, message.author.id))
            .map(|member| member.roles.clone())
            .unwrap_or_default();
        Some(settings.should_mention(message.author.id, &roles, shift))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(change: impl FnOnce(&mut State)) -> Settings {
        let mut state = State::default();
        state.set_enabled(ID, true);
        change(&mut state);
        Settings::read(&state).unwrap()
    }

    #[test]
    fn replies_ping_only_the_listed_people_by_default() {
        assert!(Settings::read(&State::default()).is_none());
        let plain = settings(|_| {});
        // The default lists are placeholders, so nobody is listed and nobody is pinged.
        assert!(!plain.should_mention(42, &[], false));
        assert!(!plain.should_mention(42, &[], true));
        let listed = settings(|state| {
            state.set_value(ID, "userList", &json!("42, 43"));
            state.set_value(ID, "roleList", &json!("900"));
        });
        assert!(listed.should_mention(42, &[], false));
        assert!(listed.should_mention(7, &[900], false));
        assert!(!listed.should_mention(7, &[901], false));
        // Shift still takes the mention away.
        assert!(!listed.should_mention(42, &[], true));
    }

    #[test]
    fn the_behaviour_and_shift_follow_their_settings() {
        let exempt = settings(|state| {
            state.set_value(ID, "userList", &json!("42"));
            state.set_value(ID, "shouldPingListed", &json!(false));
        });
        assert!(!exempt.should_mention(42, &[], false));
        assert!(exempt.should_mention(7, &[], false));
        let inverse = settings(|state| {
            state.set_value(ID, "inverseShiftReply", &json!(true));
        });
        assert!(!inverse.should_mention(42, &[], false));
        assert!(inverse.should_mention(42, &[], true));
        let inverse_listed = settings(|state| {
            state.set_value(ID, "userList", &json!("7"));
            state.set_value(ID, "inverseShiftReply", &json!(true));
        });
        assert!(inverse_listed.should_mention(7, &[], false));
        assert!(!inverse_listed.should_mention(7, &[], true));
    }
}
