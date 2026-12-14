//! MessageNotifier (`src/equicordplugins/messageNotifier`, GPL-3.0-or-later):
//! shows a clickable notification toast whenever a tracked user ID posts a message outside the open channel.

use super::super::Root;
use super::plugin_notifications::{Action, Notification};
use crate::plugins::State;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "MessageNotifier";

pub(super) fn parse_user_ids(raw: &str) -> Vec<Id> {
    raw.split(',')
        .filter_map(|part| part.trim().parse::<Id>().ok())
        .collect()
}

pub(super) fn tracked_users_in(state: &State) -> Option<Vec<Id>> {
    if !state.is_on(ID) {
        return None;
    }
    let raw = match state.value(ID, "users") {
        Value::String(s) => s,
        _ => String::new(),
    };
    Some(parse_user_ids(&raw))
}

impl Root {
    /// Inspects incoming `MESSAGE_CREATE` payloads for tracked user IDs and dispatches a jumpable notification.
    pub(in crate::ui) fn message_notifier_dispatch(
        &mut self,
        name: &str,
        data: &Value,
        cx: &mut Context<Self>,
    ) {
        if name != "MESSAGE_CREATE" || crate::plugins::bypassed() {
            return;
        }
        // Only default messages outside the open channel trigger MessageNotifier, matching Equicord.
        if data["type"].as_u64() != Some(0) {
            return;
        }
        let Some(channel_id) = data["channel_id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok())
        else {
            return;
        };
        if self.channel == Some(channel_id) {
            return;
        }
        let Some(author_id) = data["author"]["id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok())
        else {
            return;
        };
        let Some(tracked) = crate::plugins::with(tracked_users_in) else {
            return;
        };
        if !tracked.contains(&author_id) {
            return;
        }
        let Some(author) = dc_state::User::from_value(&data["author"]) else {
            return;
        };
        let guild_id = data["guild_id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok())
            .or_else(|| self.guild_of_channel(channel_id));
        let nick = self
            .nickname_for(author.id)
            .map(str::to_owned)
            .or_else(|| author.global_name.clone().filter(|n| !n.is_empty()))
            .unwrap_or_else(|| author.username.clone());
        let location = if let Some(guild) = guild_id.and_then(|gid| self.stores.guild(gid)) {
            let ch_name = guild
                .channels
                .iter()
                .find(|c| c.id == channel_id)
                .map_or("channel", |c| c.name.as_str());
            format!("{}#{ch_name}", guild.name)
        } else {
            self.stores
                .private_channels
                .iter()
                .find(|dm| dm.id == channel_id)
                .and_then(|dm| dm.name.clone())
                .unwrap_or_else(|| "their dms".to_owned())
        };
        let icon = Some(super::super::avatar_source(&author).1);
        self.plugin_notify(
            Notification {
                title: format!("{nick} sent a message"),
                body: format!("Click to jump to {location}"),
                icon,
                action: Action::JumpTo(
                    channel_id,
                    data["id"]
                        .as_str()
                        .and_then(|s| s.parse::<Id>().ok())
                        .unwrap_or(0),
                ),
            },
            self.notification_focused,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_user_id_list_matching() {
        let mut state = State::default();
        assert_eq!(tracked_users_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(tracked_users_in(&state), Some(Vec::new()));
        state.set_value(ID, "users", &json!("111, bad, 222 , 333"));
        assert_eq!(tracked_users_in(&state), Some(vec![111, 222, 333]));
    }
}
