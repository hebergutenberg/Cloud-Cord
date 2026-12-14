//! RepeatMessages (Equicord `src/equicordplugins/repeatMessages`, GPL-3.0-or-later):
//! repeats a message via hover button or context menu (Shift+click repeats as a reply).

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use dc_state::Message;
use gpui::Context;
use serde_json::{Value, json};

const ID: &str = "RepeatMessages";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn repeat_body(message: &Message, reply: bool) -> Value {
    let content = if !message.content.trim().is_empty() {
        message.content.clone()
    } else {
        message
            .attachments
            .iter()
            .map(|att| att.url.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut body = json!({
        "content": content,
        "tts": false,
        "flags": 0,
        "allowed_mentions": {
            "parse": [],
            "replied_user": reply,
        },
    });
    if reply {
        body["message_reference"] = json!({
            "channel_id": message.channel_id.to_string(),
            "message_id": message.id.to_string(),
        });
    }
    body
}

impl Root {
    /// Resends `message` to its channel (`reply = true` when Shift was held).
    pub(in crate::ui) fn repeat_message(
        &mut self,
        message: &Message,
        reply: bool,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let body = repeat_body(message, reply);
        if body["content"].as_str().is_none_or(|c| c.trim().is_empty()) {
            return;
        }
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::POST,
            route: format!("/channels/{}/messages", message.channel_id),
            body: Some(body),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_allowed_mentions_and_optional_reply_reference() {
        let mut state = State::default();
        assert!(!on_in(&state));
        state.set_enabled(ID, true);
        assert!(on_in(&state));

        let payload = json!({
            "id": "55",
            "channel_id": "77",
            "content": "ping <@1>",
            "timestamp": "2025-01-01T00:00:00Z",
            "author": {"id": "9", "username": "bob"},
            "attachments": [],
            "embeds": [],
            "mentions": [],
            "mention_roles": []
        });
        let message = Message::from_value(&payload).expect("message");
        let quiet = repeat_body(&message, true);
        assert_eq!(quiet["allowed_mentions"]["parse"], json!([]));
        assert_eq!(quiet["message_reference"]["message_id"], "55");
    }
}
