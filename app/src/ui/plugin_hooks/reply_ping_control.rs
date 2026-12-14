//! ReplyPingControl (Equicord `src/equicordplugins/replyPingControl`, GPL-3.0-or-later): whether a reply to one of
//! your messages pings you. Not part of the pinned client.
//!
//! `modifyMentions` runs on a new message (`receiveMessage`) that someone else wrote in reply to a message of yours
//! that the store holds: an author in `replyPingBlacklist` never pings you; one in `replyPingWhitelist`, or anyone with
//! `alwaysPingOnReply`, always does (you join `mentions`); anyone else never does (you leave `mentions`). Here it
//! changes the `MESSAGE_CREATE` before the stores take it, so the mention highlight, the badges and the notification
//! all follow it.

use super::super::Root;
use crate::plugins::State;
use dc_state::Id;
use serde_json::{Value, json};

const ID: &str = "ReplyPingControl";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    always: bool,
    whitelist: String,
    blacklist: String,
}

impl Settings {
    pub(super) fn read(state: &State) -> Option<Self> {
        if !state.is_on(ID) {
            return None;
        }
        let text = |key| state.value(ID, key).as_str().unwrap_or_default().to_owned();
        Some(Self {
            always: state.value(ID, "alwaysPingOnReply") == Value::Bool(true),
            whitelist: text("replyPingWhitelist"),
            blacklist: text("replyPingBlacklist"),
        })
    }

    /// Whether a reply by `author` to your message pings you.
    pub(super) fn pings(&self, author: Id) -> bool {
        let listed = |list: &str| {
            let author = author.to_string();
            !list.is_empty() && list.split(',').any(|id| id.trim() == author)
        };
        if listed(&self.blacklist) {
            return false;
        }
        listed(&self.whitelist) || self.always
    }
}

/// `modifyMentions` on a message's `mentions`: `me` joins or leaves them.
pub(super) fn modify(mentions: &mut Vec<Value>, me: Id, ping: bool) {
    let me_text = me.to_string();
    let is_me = |mention: &Value| mention["id"].as_str() == Some(me_text.as_str());
    if ping {
        if !mentions.iter().any(is_me) {
            mentions.push(json!({ "id": me_text }));
        }
    } else {
        mentions.retain(|mention| !is_me(mention));
    }
}

impl Root {
    /// The interceptor for `MESSAGE_CREATE`: a reply to your message gets its mention of you by the plugin's rules.
    pub(in crate::ui) fn reply_ping_control_dispatch(&self, name: &str, mut data: Value) -> Value {
        if name != "MESSAGE_CREATE" || crate::plugins::bypassed() {
            return data;
        }
        let Some(settings) = crate::plugins::with(Settings::read) else {
            return data;
        };
        let Some(me) = self.stores.current_user.as_ref().map(|user| user.id) else {
            return data;
        };
        let id = |value: &Value| value.as_str().and_then(|text| text.parse::<Id>().ok());
        let Some(author) = id(&data["author"]["id"]) else {
            return data;
        };
        if author == me {
            return data;
        }
        let reference = &data["message_reference"];
        let (Some(channel), Some(message)) =
            (id(&reference["channel_id"]), id(&reference["message_id"]))
        else {
            return data;
        };
        let replied_author = self
            .stores
            .messages
            .get(&channel)
            .and_then(|list| list.iter().find(|known| known.id == message))
            .map(|known| known.author.id);
        if replied_author != Some(me) {
            return data;
        }
        let mut mentions = data["mentions"].as_array().cloned().unwrap_or_default();
        modify(&mut mentions, me, settings.pings(author));
        data["mentions"] = Value::Array(mentions);
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(change: impl FnOnce(&mut State)) -> Settings {
        let mut state = State::default();
        state.set_enabled(ID, true);
        change(&mut state);
        Settings::read(&state).unwrap()
    }

    #[test]
    fn replies_ping_by_the_lists_and_the_switch() {
        assert!(Settings::read(&State::default()).is_none());
        let plain = on(|_| {});
        assert!(!plain.pings(7));
        let always = on(|state| {
            state.set_value(ID, "alwaysPingOnReply", &json!(true));
            state.set_value(ID, "replyPingBlacklist", &json!("8, 9"));
        });
        assert!(always.pings(7));
        assert!(!always.pings(9));
        let white = on(|state| {
            state.set_value(ID, "replyPingWhitelist", &json!("7,10"));
        });
        assert!(white.pings(7) && white.pings(10) && !white.pings(1));
    }

    #[test]
    fn you_join_or_leave_the_mentions_once() {
        let mut mentions = vec![json!({"id": "5"}), json!({"id": "3"})];
        modify(&mut mentions, 5, false);
        assert_eq!(mentions, [json!({"id": "3"})]);
        modify(&mut mentions, 5, true);
        modify(&mut mentions, 5, true);
        assert_eq!(mentions, [json!({"id": "3"}), json!({"id": "5"})]);
    }
}
