//! ReactionTimestamps (`src/equicordplugins/reactionTimestamps`, GPL-3.0-or-later):
//! records reaction addition times seen over the gateway and displays them in the reactions modal.

use crate::plugins::State;
use crate::plugins::reaction_timestamps::{TimestampCache, emoji_key, format_timestamp_ms};
use dc_state::Id;
use serde_json::Value;
use std::sync::{Mutex, OnceLock};

const ID: &str = "ReactionTimestamps";

static CACHE: OnceLock<Mutex<TimestampCache>> = OnceLock::new();

fn cache() -> &'static Mutex<TimestampCache> {
    CACHE.get_or_init(|| Mutex::new(TimestampCache::default()))
}

pub(super) fn is_enabled_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(is_enabled_in)
}

pub(in crate::ui) fn observe_dispatch(name: &str, data: &Value) {
    if !is_enabled() {
        return;
    }
    if name != "MESSAGE_REACTION_ADD" && name != "MESSAGE_REACTION_REMOVE" {
        return;
    }
    let Some(channel_id) = data["channel_id"]
        .as_str()
        .and_then(|s| s.parse::<Id>().ok())
    else {
        return;
    };
    let Some(message_id) = data["message_id"]
        .as_str()
        .and_then(|s| s.parse::<Id>().ok())
    else {
        return;
    };
    let Some(user_id) = data["user_id"].as_str().and_then(|s| s.parse::<Id>().ok()) else {
        return;
    };
    let emoji_name = data["emoji"]["name"].as_str().unwrap_or("");
    let emoji_id = data["emoji"]["id"]
        .as_str()
        .and_then(|s| s.parse::<Id>().ok());
    let key = emoji_key(emoji_name, emoji_id);
    if let Ok(mut guard) = cache().lock() {
        if name == "MESSAGE_REACTION_ADD" {
            let now_ms = chrono::Utc::now().timestamp_millis();
            guard.remember(channel_id, message_id, user_id, &key, now_ms);
        } else {
            guard.remove(channel_id, message_id, user_id, &key);
        }
    }
}

pub(in crate::ui) fn timestamp_label(
    channel_id: Id,
    message_id: Id,
    user_id: Id,
    emoji_name: &str,
    emoji_id: Option<Id>,
) -> Option<String> {
    if !is_enabled() {
        return None;
    }
    let key = emoji_key(emoji_name, emoji_id);
    let ts_ms = cache()
        .lock()
        .ok()?
        .get(channel_id, message_id, user_id, &key)?;
    format_timestamp_ms(ts_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_reaction_timestamps() {
        let mut state = State::default();
        assert!(!is_enabled_in(&state));
        state.set_enabled(ID, true);
        assert!(is_enabled_in(&state));
    }
}
