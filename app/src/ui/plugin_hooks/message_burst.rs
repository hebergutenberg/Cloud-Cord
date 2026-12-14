//! MessageBurst (`src/equicordplugins/messageBurst`, GPL-3.0-or-later):
//! merges consecutive messages from yourself within the configured time window via message edit.

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::message_burst::{LastMessage, Settings, merged_content, should_merge};
use dc_state::Id;
use serde_json::Value;

const ID: &str = "MessageBurst";

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let time_period_secs = state
        .value(ID, "timePeriod")
        .as_f64()
        .map_or(3, |v| v.round() as i64);
    let should_merge_with_attachment =
        state.value(ID, "shouldMergeWithAttachment") == Value::Bool(true);
    let use_space = state.value(ID, "useSpace") == Value::Bool(true);
    Some(Settings {
        time_period_secs,
        should_merge_with_attachment,
        use_space,
    })
}

pub(in crate::ui) fn settings() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

impl Root {
    /// If the previous message in `channel` qualifies for MessageBurst, edits it instead of sending a new message.
    pub(in crate::ui) fn try_message_burst(
        &mut self,
        channel: Id,
        addition: &str,
        has_reply: bool,
        has_uploads_or_sticker: bool,
    ) -> bool {
        let Some(cfg) = settings() else {
            return false;
        };
        if has_uploads_or_sticker || addition.trim().is_empty() {
            return false;
        }
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return false;
        };
        let Some(last) = self
            .stores
            .messages
            .get(&channel)
            .and_then(|list| list.last())
        else {
            return false;
        };
        let dm_info = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.id == channel);
        let is_group_dm = dm_info.is_some_and(|dm| dm.kind == 3);
        let group_name = dm_info.and_then(|dm| dm.name.as_deref());
        let last_msg = LastMessage {
            id: last.id,
            author_id: last.author.id,
            content: &last.content,
            timestamp_ms: last.timestamp.timestamp_millis(),
            has_attachments: !last.attachments.is_empty(),
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let Some((msg_id, old_content)) = should_merge(
            &last_msg,
            me,
            is_group_dm,
            group_name,
            has_reply,
            now_ms,
            cfg,
        ) else {
            return false;
        };
        let content = merged_content(&old_content, addition, cfg.use_space);
        let _ = self.requests.send(Request::Edit {
            channel,
            message: msg_id,
            content,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_merge_settings() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert_eq!(cfg.time_period_secs, 3);
        assert!(!cfg.should_merge_with_attachment);
        assert!(!cfg.use_space);

        state.set_value(ID, "timePeriod", &json!(8));
        state.set_value(ID, "shouldMergeWithAttachment", &json!(true));
        state.set_value(ID, "useSpace", &json!(true));
        let cfg = read_in(&state).unwrap();
        assert_eq!(cfg.time_period_secs, 8);
        assert!(cfg.should_merge_with_attachment);
        assert!(cfg.use_space);
    }
}
