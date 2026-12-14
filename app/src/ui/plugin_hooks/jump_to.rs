//! JumpTo (`src/equicordplugins/jumpTo`, GPL-3.0-or-later):
//! adds Jump To First / Last Message actions for channels, DMs, threads, and message authors.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::net::Request;
use crate::plugins::State;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "JumpTo";
pub(in crate::ui) const USER_JUMP_PREFIX: &str = "plugin-jump-to-user:";
pub(in crate::ui) const LAST_JUMP_PREFIX: &str = "plugin-jump-to-last:";

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

impl Root {
    pub(in crate::ui) fn with_jump_to_rows(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !is_enabled() {
            return items;
        }
        let supported = matches!(
            target,
            Target::Channel(_) | Target::Thread(_) | Target::Dm(_)
        );
        if !supported {
            return items;
        }
        items.push(Entry::Separator);
        items.push(Entry::Row(Row::new(
            Act::PluginJumpToFirst,
            "Jump To First Message",
        )));
        items.push(Entry::Row(Row::new(
            Act::PluginJumpToLast,
            "Jump To Last Message",
        )));
        items
    }

    pub(in crate::ui) fn jump_to_select_and_jump(
        &mut self,
        channel: Id,
        guild: Option<Id>,
        message: Id,
        cx: &mut Context<Self>,
    ) {
        if let Some(gid) = guild {
            self.select(gid, Some(channel));
        } else {
            self.select_home(Some(channel));
        }
        self.jump_to_message_id(channel, message, true, None);
        cx.notify();
    }

    pub(in crate::ui) fn jump_to_channel_edge(
        &mut self,
        channel: Id,
        first: bool,
        cx: &mut Context<Self>,
    ) {
        let guild = self.guild_of_channel(channel);
        if let Some(gid) = guild {
            self.select(gid, Some(channel));
        } else {
            self.select_home(Some(channel));
        }
        if first {
            self.jump_to_top(channel);
            cx.notify();
        } else {
            let _ = self.requests.send(Request::Fetch {
                key: format!("{LAST_JUMP_PREFIX}{channel}"),
                route: format!("/channels/{channel}/messages?limit=1"),
            });
            self.jump_to_present_with(50);
            cx.notify();
        }
    }

    pub(in crate::ui) fn jump_to_author_edge(
        &mut self,
        guild: Id,
        channel: Id,
        author: Id,
        first: bool,
        cx: &mut Context<Self>,
    ) {
        let order = if first { "asc" } else { "desc" };
        let _ = self.requests.send(Request::Fetch {
            key: format!("{USER_JUMP_PREFIX}{guild}:{channel}"),
            route: format!(
                "/guilds/{guild}/messages/search?author_id={author}&channel_id={channel}&sort_by=timestamp&sort_order={order}"
            ),
        });
        cx.notify();
    }

    pub(in crate::ui) fn jump_to_handle_fetch(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(rest) = key.strip_prefix(USER_JUMP_PREFIX) {
            let Some((guild_s, ch_s)) = rest.split_once(':') else {
                return true;
            };
            let (Ok(guild), Ok(channel)) = (guild_s.parse::<Id>(), ch_s.parse::<Id>()) else {
                return true;
            };
            let msg_id = body["messages"]
                .as_array()
                .and_then(|groups| groups.first())
                .and_then(|group| group.as_array())
                .and_then(|group| group.first())
                .and_then(|msg| msg["id"].as_str())
                .and_then(|s| s.parse::<Id>().ok());
            if let Some(msg_id) = msg_id {
                self.jump_to_select_and_jump(channel, Some(guild), msg_id, cx);
            }
            return true;
        }
        if let Some(ch_s) = key.strip_prefix(LAST_JUMP_PREFIX) {
            if let Ok(channel) = ch_s.parse::<Id>()
                && let Some(msg_id) = body
                    .as_array()
                    .and_then(|arr| arr.first())
                    .and_then(|msg| msg["id"].as_str())
                    .and_then(|s| s.parse::<Id>().ok())
            {
                let guild = self.guild_of_channel(channel);
                self.jump_to_select_and_jump(channel, guild, msg_id, cx);
            }
            return true;
        }
        false
    }
}

pub(super) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_jump_to() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
