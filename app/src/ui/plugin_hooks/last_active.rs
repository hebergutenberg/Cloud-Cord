//! LastActive (`src/equicordplugins/lastActive`, GPL-3.0-or-later):
//! adds channel, thread, and user context menu actions to jump to your own or another user's most recent message.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::net::Request;
use crate::plugins::State;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "LastActive";
const FETCH_PREFIX: &str = "plugin-last-active:";

pub(super) fn is_enabled_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(is_enabled_in)
}

/// Extracts the most recent matching `message_id` authored by `author_id` from search API results.
pub(in crate::ui) fn extract_last_message_id(body: &Value, author_id: Id) -> Option<Id> {
    let target_str = author_id.to_string();
    let groups = body["messages"].as_array()?;
    for group in groups {
        let Some(msgs) = group.as_array() else {
            continue;
        };
        for msg in msgs {
            if msg["author"]["id"].as_str() == Some(target_str.as_str())
                && let Some(id) = msg["id"].as_str().and_then(|s| s.parse::<Id>().ok())
            {
                return Some(id);
            }
        }
    }
    None
}

impl Root {
    /// Adds "Your Last Message" or "User's Last Message" to channel, thread, and user menus.
    pub(in crate::ui) fn with_last_active_rows(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !is_enabled() {
            return items;
        }
        match target {
            Target::Channel(_) | Target::Thread(_) => {
                items.push(Entry::Separator);
                items.push(Entry::Row(
                    Row::new(Act::PluginLastActiveSelf, "Your Last Message").icon("plugin_history"),
                ));
            }
            Target::Dm(_) => {
                items.push(Entry::Separator);
                items.push(Entry::Row(
                    Row::new(Act::PluginLastActiveSelf, "Your Last Message").icon("plugin_history"),
                ));
                if self.channel.is_some() {
                    items.push(Entry::Row(
                        Row::new(Act::PluginLastActiveUser, "User's Last Message")
                            .icon("plugin_history"),
                    ));
                }
            }
            Target::User { .. } | Target::OverlayUser { .. } if self.channel.is_some() => {
                items.push(Entry::Separator);
                items.push(Entry::Row(
                    Row::new(Act::PluginLastActiveUser, "User's Last Message")
                        .icon("plugin_history"),
                ));
            }
            _ => {}
        }
        items
    }

    pub(in crate::ui) fn jump_to_last_active(
        &mut self,
        channel_id: Id,
        target_user: Option<Id>,
        cx: &mut Context<Self>,
    ) {
        if !is_enabled() {
            return;
        }
        let Some(user_id) = target_user.or_else(|| self.stores.current_user.as_ref().map(|u| u.id))
        else {
            return;
        };
        let guild_id = self.guild_of_channel(channel_id);
        let route = match guild_id {
            Some(guild) => format!(
                "/guilds/{guild}/messages/search?author_id={user_id}&channel_id={channel_id}&sort_by=timestamp&sort_order=desc&offset=0"
            ),
            None => format!(
                "/channels/{channel_id}/messages/search?author_id={user_id}&sort_by=timestamp&sort_order=desc&offset=0"
            ),
        };
        let _ = self.requests.send(Request::Fetch {
            key: format!("{FETCH_PREFIX}{channel_id}:{user_id}"),
            route,
        });
        let _ = cx;
    }

    pub(in crate::ui) fn last_active_answered(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = key.strip_prefix(FETCH_PREFIX) else {
            return false;
        };
        let Some((channel_str, user_str)) = rest.split_once(':') else {
            return true;
        };
        let (Ok(channel_id), Ok(user_id)) = (channel_str.parse::<Id>(), user_str.parse::<Id>())
        else {
            return true;
        };
        let ok = body["ok"].as_bool().unwrap_or(false);
        if !ok {
            self.plugin_notice("Failed to find messages.".to_owned(), "OK".to_owned(), cx);
            return true;
        }
        if let Some(message_id) = extract_last_message_id(&body["body"], user_id) {
            self.open_notification_channel(channel_id, cx);
            self.jump_to_message_id(channel_id, message_id, true, None);
            cx.notify();
        } else {
            self.plugin_notice(
                "Couldn't find any recent messages from this user.".to_owned(),
                "OK".to_owned(),
                cx,
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_last_message_extraction_match_upstream() {
        let mut state = State::default();
        assert!(!is_enabled_in(&state));
        state.set_enabled(ID, true);
        assert!(is_enabled_in(&state));

        let payload = json!({
            "messages": [
                [
                    { "id": "999", "author": { "id": "42" } },
                    { "id": "888", "author": { "id": "77" } }
                ]
            ]
        });
        assert_eq!(extract_last_message_id(&payload, 77), Some(888));
        assert_eq!(extract_last_message_id(&payload, 100), None);
    }
}
