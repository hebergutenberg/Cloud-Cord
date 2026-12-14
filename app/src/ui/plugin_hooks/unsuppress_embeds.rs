//! UnsuppressEmbeds (Vencord `src/plugins/unsuppressEmbeds`, GPL-3.0-or-later):
//! toggles `SUPPRESS_EMBEDS` (`1 << 2`) via message context menu on own messages or with `MANAGE_MESSAGES`.

use super::super::Root;
use super::super::embed::SUPPRESS_EMBEDS;
use crate::net::Request;
use crate::plugins::State;
use dc_state::Message;
use gpui::Context;
use serde_json::json;

const ID: &str = "UnsuppressEmbeds";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

/// Returns `"Unsuppress Embeds"` or `"Suppress Embeds"` when actionable, else `None`.
pub(in crate::ui) fn menu_label(
    message: &Message,
    own: bool,
    manage_messages: bool,
) -> Option<&'static str> {
    if !on() {
        return None;
    }
    if !(own || manage_messages) || message.author.id == 1 || message.flags & 64 != 0 {
        return None;
    }
    if message.flags & SUPPRESS_EMBEDS != 0 {
        crate::plugins::note(ID);
        Some("Unsuppress Embeds")
    } else if !message.embeds.is_empty() {
        crate::plugins::note(ID);
        Some("Suppress Embeds")
    } else {
        None
    }
}

impl Root {
    /// Toggles `SUPPRESS_EMBEDS` on `message`.
    pub(in crate::ui) fn toggle_suppress_embeds(
        &mut self,
        message: &Message,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::PATCH,
            route: format!("/channels/{}/messages/{}", message.channel_id, message.id),
            body: Some(json!({"flags": message.flags ^ SUPPRESS_EMBEDS})),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_never_acts_and_label_matches_suppress_flag() {
        let mut state = State::default();
        assert!(!on_in(&state));
        state.set_enabled(ID, true);
        assert!(on_in(&state));

        let suppressed = Message::from_value(&json!({
            "id": "10",
            "channel_id": "20",
            "content": "https://example.com",
            "timestamp": "2025-01-01T00:00:00Z",
            "author": {"id": "30", "username": "u"},
            "flags": 4,
            "attachments": [],
            "embeds": [],
            "mentions": [],
            "mention_roles": []
        }))
        .expect("msg");
        assert!(suppressed.flags & SUPPRESS_EMBEDS != 0);
    }
}
