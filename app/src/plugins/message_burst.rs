//! MessageBurst (`src/equicordplugins/messageBurst`, GPL-3.0-or-later):
//! merges consecutive messages from yourself within a time window via edit.

#[derive(Clone, Debug)]
pub(crate) struct LastMessage<'a> {
    pub id: dc_state::Id,
    pub author_id: dc_state::Id,
    pub content: &'a str,
    pub timestamp_ms: i64,
    pub has_attachments: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub time_period_secs: i64,
    pub should_merge_with_attachment: bool,
    pub use_space: bool,
}

pub(crate) fn should_merge(
    last: &LastMessage<'_>,
    me: dc_state::Id,
    is_group_dm: bool,
    group_name: Option<&str>,
    has_reply: bool,
    now_ms: i64,
    cfg: Settings,
) -> Option<(dc_state::Id, String)> {
    if last.author_id != me || has_reply {
        return None;
    }
    if is_group_dm && group_name.is_some_and(|name| name == last.content) {
        return None;
    }
    if last.has_attachments && !cfg.should_merge_with_attachment {
        return None;
    }
    if now_ms.saturating_sub(last.timestamp_ms) > cfg.time_period_secs.max(0).saturating_mul(1000) {
        return None;
    }
    if last.content.is_empty() {
        return None;
    }
    Some((last.id, last.content.to_owned()))
}

pub(crate) fn merged_content(old: &str, addition: &str, use_space: bool) -> String {
    let sep = if use_space { ' ' } else { '\n' };
    format!("{old}{sep}{addition}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_only_own_recent_non_reply_messages() {
        let last = LastMessage {
            id: 42,
            author_id: 7,
            content: "hello",
            timestamp_ms: 10_000,
            has_attachments: false,
        };
        let cfg = Settings {
            time_period_secs: 3,
            should_merge_with_attachment: false,
            use_space: false,
        };
        let hit = should_merge(&last, 7, false, None, false, 12_500, cfg).unwrap();
        assert_eq!(
            merged_content(&hit.1, "world", cfg.use_space),
            "hello\nworld"
        );
        assert!(should_merge(&last, 7, false, None, true, 12_500, cfg).is_none());
        assert!(should_merge(&last, 7, false, None, false, 14_000, cfg).is_none());
        assert!(should_merge(&last, 8, false, None, false, 12_500, cfg).is_none());
    }
}
