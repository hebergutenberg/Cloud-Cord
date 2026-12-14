//! HopOn (`src/equicordplugins/hopOn`, GPL-3.0-or-later):
//! opens the configured URL when a message in the active channel matches the trigger regex.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::hop_on::message_matches;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "HopOn";

pub(super) fn match_incoming_in(
    state: &State,
    content: &str,
    selected_channel: Option<Id>,
    message_channel: Option<Id>,
    blocked: bool,
    sending: bool,
) -> Option<String> {
    if !state.is_on(ID) || blocked || sending {
        return None;
    }
    let selected = selected_channel?;
    let msg_channel = message_channel?;
    if selected != msg_channel {
        return None;
    }
    let regex = match state.value(ID, "regex") {
        Value::String(s) => s,
        _ => "hop on (?:fortnite|fn)".to_owned(),
    };
    let url = match state.value(ID, "url") {
        Value::String(s) => s,
        _ => "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true".to_owned(),
    };
    let trimmed_url = url.trim();
    if trimmed_url.is_empty() || !message_matches(content, &regex) {
        return None;
    }
    Some(trimmed_url.to_owned())
}

impl Root {
    /// Evaluates incoming `MESSAGE_CREATE` payloads in the open channel against HopOn's trigger.
    pub(in crate::ui) fn hop_on_dispatch(&self, name: &str, data: &Value, cx: &mut Context<Self>) {
        if name != "MESSAGE_CREATE" || crate::plugins::bypassed() {
            return;
        }
        let msg_channel = data["channel_id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok());
        let author = data["author"]["id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok());
        let blocked = author.is_some_and(|id| {
            self.stores.relationships.get(&id) == Some(&super::super::blocked::RELATIONSHIP_BLOCKED)
        });
        let sending = data["state"].as_str() == Some("SENDING");
        let content = data["content"].as_str().unwrap_or("");
        let selected = self.channel;
        let url = crate::plugins::with(|state| {
            match_incoming_in(state, content, selected, msg_channel, blocked, sending)
        });
        if let Some(url) = url
            && !crate::storage::is_capture_run()
        {
            cx.open_url(&url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_regex_matching_follow_settings() {
        let mut state = State::default();
        assert_eq!(
            match_incoming_in(&state, "hop on fn", Some(1), Some(1), false, false),
            None
        );

        state.set_enabled(ID, true);
        assert!(match_incoming_in(&state, "HOP ON FN", Some(1), Some(1), false, false).is_some());
        assert_eq!(
            match_incoming_in(&state, "hop on fn", Some(1), Some(2), false, false),
            None
        );
        assert_eq!(
            match_incoming_in(&state, "hop on fn", Some(1), Some(1), true, false),
            None
        );

        state.set_value(ID, "regex", &json!("play rust"));
        state.set_value(ID, "url", &json!("steam://rungameid/252490"));
        assert_eq!(
            match_incoming_in(&state, "lets play rust now", Some(1), Some(1), false, false)
                .as_deref(),
            Some("steam://rungameid/252490")
        );
    }
}
