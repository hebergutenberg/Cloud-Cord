//! BetterBackreading pure logic (Equicord `src/equicordplugins/betterBackreading`, GPL-3.0-or-later).

use dc_state::Id;
use dc_state::message_window;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub(crate) const ID: &str = "BetterBackreading";

/// Maximum history retention age (90 days in ms, `MAX_AGE` in `history.ts`).
pub(crate) const MAX_HISTORY_AGE_MS: i64 = 90 * 24 * 60 * 60 * 1000;
/// Maximum channels kept per account (`MAX_CHANNELS` in `history.ts`).
pub(crate) const MAX_HISTORY_CHANNELS: usize = 1000;
/// Number of messages from the latest within which a saved viewport anchor is cleared.
pub(crate) const PROXIMITY_MESSAGES: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChannelOpenScrollMode {
    SavedLatest,
    #[default]
    Saved,
    Unread,
    Bottom,
    Default,
}

impl ChannelOpenScrollMode {
    pub(crate) const ALL: [Self; 5] = [
        Self::SavedLatest,
        Self::Saved,
        Self::Unread,
        Self::Bottom,
        Self::Default,
    ];

    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "savedLatest" => Self::SavedLatest,
            "saved" => Self::Saved,
            "unread" => Self::Unread,
            "bottom" => Self::Bottom,
            "default" => Self::Default,
            _ => Self::Saved,
        }
    }

    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::SavedLatest => "savedLatest",
            Self::Saved => "saved",
            Self::Unread => "unread",
            Self::Bottom => "bottom",
            Self::Default => "default",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::SavedLatest => "Saved Position > Latest Message",
            Self::Saved => "Saved Position > Oldest Unread > Latest Message",
            Self::Unread => "Oldest Unread > Latest Message",
            Self::Bottom => "Latest Message",
            Self::Default => "Discord Default",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub image_scroll_margin: u32,
    pub message_load_buffer: u32,
    pub use_discord_message_count: bool,
    pub message_count: u32,
    pub channel_open_scroll_mode: ChannelOpenScrollMode,
    pub maximum_last_read_age: u32,
    pub show_jump_to_present_sooner: bool,
    pub add_chatbar_button: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            image_scroll_margin: 1500,
            message_load_buffer: 1500,
            use_discord_message_count: true,
            message_count: 50,
            channel_open_scroll_mode: ChannelOpenScrollMode::Saved,
            maximum_last_read_age: 10_080,
            show_jump_to_present_sooner: true,
            add_chatbar_button: false,
        }
    }
}

pub(crate) fn parse_bounded_u32(raw: &str, min: u32, max: u32, fallback: u32) -> u32 {
    let parsed = raw
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.round())
        .unwrap_or(fallback as f64);
    parsed.clamp(min as f64, max as f64) as u32
}

impl Settings {
    /// Effective image preload distance (`Math.min(imageScrollMargin, messageLoadBuffer)`).
    pub(crate) fn effective_image_preload_px(&self) -> f32 {
        self.image_scroll_margin.min(self.message_load_buffer) as f32
    }

    /// Effective per-request message count (`getMessageCount`).
    pub(crate) fn effective_message_count(&self, native: u32) -> u32 {
        if self.use_discord_message_count {
            native
        } else {
            self.message_count
        }
    }

    /// Effective truncation threshold (`getWindowThreshold`).
    pub(crate) fn window_truncate_threshold(&self, native: usize) -> usize {
        if self.use_discord_message_count {
            native
        } else {
            native.max(4 * self.message_count as usize)
        }
    }

    /// Effective retained message count after truncation (`getWindowTarget`).
    pub(crate) fn window_truncate_target(&self, native: usize, len: usize) -> usize {
        let minimum = if self.use_discord_message_count {
            native
        } else {
            native.max(2 * self.message_count as usize)
        };
        minimum.max(len.div_ceil(2))
    }

    /// Resolves where a channel should open given saved history and read-state metadata.
    pub(crate) fn resolve_opening_target(
        &self,
        history: Option<&ChannelHistory>,
        tracked_ack: Option<Id>,
        latest_id: Option<Id>,
        has_unread: bool,
        now_ms: i64,
    ) -> OpeningTarget {
        match self.channel_open_scroll_mode {
            ChannelOpenScrollMode::Default => OpeningTarget::Default,
            ChannelOpenScrollMode::Bottom => OpeningTarget::Bottom,
            ChannelOpenScrollMode::SavedLatest => {
                if let Some(saved) = history.and_then(|h| h.view) {
                    OpeningTarget::Saved(saved)
                } else {
                    OpeningTarget::Bottom
                }
            }
            ChannelOpenScrollMode::Saved => {
                if let Some(saved) = history.and_then(|h| h.view) {
                    OpeningTarget::Saved(saved)
                } else if let Some(msg_id) =
                    self.resolve_unread_message(history, tracked_ack, latest_id, has_unread, now_ms)
                {
                    OpeningTarget::Unread(msg_id)
                } else {
                    OpeningTarget::Bottom
                }
            }
            ChannelOpenScrollMode::Unread => {
                if let Some(msg_id) =
                    self.resolve_unread_message(history, tracked_ack, latest_id, has_unread, now_ms)
                {
                    OpeningTarget::Unread(msg_id)
                } else {
                    OpeningTarget::Bottom
                }
            }
        }
    }

    fn resolve_unread_message(
        &self,
        history: Option<&ChannelHistory>,
        tracked_ack: Option<Id>,
        latest_id: Option<Id>,
        has_unread: bool,
        now_ms: i64,
    ) -> Option<Id> {
        let local = history.and_then(|h| h.read_through_message_id);
        let candidate = match (tracked_ack, local) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }?;
        if latest_id.is_some_and(|latest| candidate >= latest) {
            return None;
        }
        if local.is_none() && !has_unread {
            return None;
        }
        let ts_ms = message_window::extract_timestamp(candidate) as i64;
        if self.maximum_last_read_age > 0 {
            let max_age_ms = i64::from(self.maximum_last_read_age) * 60_000;
            if now_ms.saturating_sub(ts_ms) > max_age_ms {
                return None;
            }
        }
        Some(candidate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SavedPosition {
    pub message_id: Id,
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChannelHistory {
    pub view: Option<SavedPosition>,
    pub read_through_message_id: Option<Id>,
    pub updated_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum OpeningTarget {
    Saved(SavedPosition),
    Unread(Id),
    Bottom,
    Default,
}

/// Per-account channel position and read-through history store (`HistoryStorage`).
#[derive(Clone, Debug, Default)]
pub(crate) struct HistoryStore {
    pub channels: HashMap<Id, ChannelHistory>,
}

impl HistoryStore {
    pub(crate) fn from_value(value: &Value, now_ms: i64) -> Self {
        let mut channels = HashMap::new();
        let Some(map) = value["channels"].as_object() else {
            return Self { channels };
        };
        for (key, entry) in map {
            let Ok(channel_id) = key.parse::<Id>() else {
                continue;
            };
            let Some(updated_at) = entry["updatedAt"].as_i64() else {
                continue;
            };
            if updated_at < now_ms - MAX_HISTORY_AGE_MS {
                continue;
            }
            let view = if entry["view"].is_object() {
                let msg = entry["view"]["messageId"]
                    .as_str()
                    .and_then(|s| s.parse::<Id>().ok());
                let off = entry["view"]["offset"]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .map(|v| v as f32);
                match (msg, off) {
                    (Some(message_id), Some(offset)) => Some(SavedPosition { message_id, offset }),
                    _ => continue,
                }
            } else {
                None
            };
            let read_through_message_id = entry["readThroughMessageId"]
                .as_str()
                .and_then(|s| s.parse::<Id>().ok());
            if view.is_none() && read_through_message_id.is_none() {
                continue;
            }
            channels.insert(
                channel_id,
                ChannelHistory {
                    view,
                    read_through_message_id,
                    updated_at: updated_at.min(now_ms),
                },
            );
        }
        let mut store = Self { channels };
        store.prune(now_ms);
        store
    }

    pub(crate) fn to_value(&self, now_ms: i64) -> Value {
        let mut pruned = self.clone();
        pruned.prune(now_ms);
        let mut map = Map::new();
        for (channel_id, record) in pruned.channels {
            let mut obj = Map::new();
            if let Some(view) = record.view {
                obj.insert(
                    "view".to_owned(),
                    json!({
                        "messageId": view.message_id.to_string(),
                        "offset": view.offset,
                    }),
                );
            }
            if let Some(read_id) = record.read_through_message_id {
                obj.insert(
                    "readThroughMessageId".to_owned(),
                    Value::from(read_id.to_string()),
                );
            }
            obj.insert("updatedAt".to_owned(), Value::from(record.updated_at));
            map.insert(channel_id.to_string(), Value::Object(obj));
        }
        json!({
            "version": 1,
            "channels": map,
        })
    }

    pub(crate) fn prune(&mut self, now_ms: i64) {
        self.channels
            .retain(|_, h| h.updated_at >= now_ms - MAX_HISTORY_AGE_MS);
        if self.channels.len() > MAX_HISTORY_CHANNELS {
            let mut entries: Vec<(Id, ChannelHistory)> = self.channels.drain().collect();
            entries.sort_by_key(|a| std::cmp::Reverse(a.1.updated_at));
            entries.truncate(MAX_HISTORY_CHANNELS);
            self.channels = entries.into_iter().collect();
        }
    }

    /// Saves a channel's scroll position, clearing `view` when scrolled within [`PROXIMITY_MESSAGES`] of latest.
    pub(crate) fn save_position(
        &mut self,
        channel_id: Id,
        top_message: Id,
        offset: f32,
        messages_below_bottom: usize,
        has_more_after: bool,
        now_ms: i64,
    ) {
        let near_latest = !has_more_after && messages_below_bottom < PROXIMITY_MESSAGES;
        let existing_read = self
            .channels
            .get(&channel_id)
            .and_then(|h| h.read_through_message_id);
        if near_latest {
            if let Some(read_through) = existing_read {
                self.channels.insert(
                    channel_id,
                    ChannelHistory {
                        view: None,
                        read_through_message_id: Some(read_through),
                        updated_at: now_ms,
                    },
                );
            } else {
                self.channels.remove(&channel_id);
            }
        } else {
            self.channels.insert(
                channel_id,
                ChannelHistory {
                    view: Some(SavedPosition {
                        message_id: top_message,
                        offset,
                    }),
                    read_through_message_id: existing_read,
                    updated_at: now_ms,
                },
            );
        }
        self.prune(now_ms);
    }

    /// Synchronizes an acknowledgement (`MESSAGE_ACK` / `CHANNEL_ACK`) into saved channel history.
    pub(crate) fn sync_ack(
        &mut self,
        channel_id: Id,
        message_id: Option<Id>,
        manual: bool,
        now_ms: i64,
    ) {
        if manual {
            if let Some(message_id) = message_id {
                self.channels.insert(
                    channel_id,
                    ChannelHistory {
                        view: None,
                        read_through_message_id: Some(message_id),
                        updated_at: now_ms,
                    },
                );
            } else {
                self.channels.remove(&channel_id);
            }
        } else if let Some(record) = self.channels.get_mut(&channel_id)
            && let (Some(read_through), Some(acked)) = (record.read_through_message_id, message_id)
            && acked >= read_through
        {
            record.read_through_message_id = None;
            record.updated_at = now_ms;
            if record.view.is_none() {
                self.channels.remove(&channel_id);
            }
        }
    }

    pub(crate) fn delete_channel(&mut self, channel_id: Id) {
        self.channels.remove(&channel_id);
    }

    pub(crate) fn clear(&mut self) {
        self.channels.clear();
    }
}

/// True when the bottom-most visible message is at least 5 messages above the latest message.
pub(crate) fn should_show_jump_sooner(
    messages_len: usize,
    last_visible_msg_index: Option<usize>,
) -> bool {
    last_visible_msg_index
        .is_some_and(|ix| messages_len.saturating_sub(ix + 1) >= PROXIMITY_MESSAGES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snowflake_for_timestamp(ts_ms: u64) -> Id {
        let discord_epoch = 1_420_070_400_000_u64;
        ts_ms.saturating_sub(discord_epoch) << 22
    }

    #[test]
    fn settings_bounds_and_window_math_match_original() {
        assert_eq!(parse_bounded_u32("100", 300, 3000, 1500), 300);
        assert_eq!(parse_bounded_u32("9999", 500, 3000, 1500), 3000);
        assert_eq!(parse_bounded_u32("bad", 30, 100, 50), 50);

        let mut s = Settings::default();
        assert_eq!(s.effective_image_preload_px(), 1500.0);
        s.image_scroll_margin = 2400;
        s.message_load_buffer = 1200;
        assert_eq!(s.effective_image_preload_px(), 1200.0);

        assert_eq!(s.effective_message_count(30), 30);
        assert_eq!(s.window_truncate_threshold(120), 120);
        assert_eq!(s.window_truncate_target(60, 140), 70);

        s.use_discord_message_count = false;
        s.message_count = 75;
        assert_eq!(s.effective_message_count(30), 75);
        assert_eq!(s.window_truncate_threshold(120), 300);
        assert_eq!(s.window_truncate_target(60, 200), 150);
        assert_eq!(s.window_truncate_target(60, 340), 170);
    }

    #[test]
    fn opening_target_follows_mode_fallbacks_and_max_read_age() {
        let now_ms = 1_760_000_000_000_i64;
        let recent_ack = snowflake_for_timestamp((now_ms - 60_000) as u64);
        let old_ack = snowflake_for_timestamp((now_ms - 20_000 * 60_000) as u64);
        let latest = snowflake_for_timestamp(now_ms as u64);
        let saved = SavedPosition {
            message_id: recent_ack,
            offset: 42.0,
        };
        let with_saved = ChannelHistory {
            view: Some(saved),
            read_through_message_id: None,
            updated_at: now_ms,
        };

        let mut s = Settings::default();
        assert_eq!(
            s.resolve_opening_target(
                Some(&with_saved),
                Some(recent_ack),
                Some(latest),
                true,
                now_ms
            ),
            OpeningTarget::Saved(saved)
        );
        // No saved position -> falls back to recent unread
        assert_eq!(
            s.resolve_opening_target(None, Some(recent_ack), Some(latest), true, now_ms),
            OpeningTarget::Unread(recent_ack)
        );
        // Abandoned channel (older than 10080 min) -> falls back to Bottom
        assert_eq!(
            s.resolve_opening_target(None, Some(old_ack), Some(latest), true, now_ms),
            OpeningTarget::Bottom
        );
        // Unlimited age (0) -> uses old unread
        s.maximum_last_read_age = 0;
        assert_eq!(
            s.resolve_opening_target(None, Some(old_ack), Some(latest), true, now_ms),
            OpeningTarget::Unread(old_ack)
        );
        // SavedLatest skips unread fallback
        s.channel_open_scroll_mode = ChannelOpenScrollMode::SavedLatest;
        assert_eq!(
            s.resolve_opening_target(None, Some(recent_ack), Some(latest), true, now_ms),
            OpeningTarget::Bottom
        );
        // Unread ignores saved position
        s.channel_open_scroll_mode = ChannelOpenScrollMode::Unread;
        assert_eq!(
            s.resolve_opening_target(
                Some(&with_saved),
                Some(recent_ack),
                Some(latest),
                true,
                now_ms
            ),
            OpeningTarget::Unread(recent_ack)
        );
        // Default delegates to stock behavior
        s.channel_open_scroll_mode = ChannelOpenScrollMode::Default;
        assert_eq!(
            s.resolve_opening_target(
                Some(&with_saved),
                Some(recent_ack),
                Some(latest),
                true,
                now_ms
            ),
            OpeningTarget::Default
        );
    }

    #[test]
    fn history_store_proximity_pruning_acks_and_roundtrip_work() {
        let now_ms = 1_760_000_000_000_i64;
        let mut store = HistoryStore::default();
        store.save_position(10, 500, 18.5, 8, false, now_ms);
        assert_eq!(
            store.channels.get(&10).and_then(|h| h.view),
            Some(SavedPosition {
                message_id: 500,
                offset: 18.5,
            })
        );
        // Leaving within 5 messages of latest clears the saved anchor
        store.save_position(10, 510, 0.0, 4, false, now_ms + 1000);
        assert!(!store.channels.contains_key(&10));

        // Detached window preserves anchor even with <5 messages below in current slice
        store.save_position(10, 500, 12.0, 2, true, now_ms + 2000);
        assert!(store.channels.contains_key(&10));

        // Manual ack clears saved view and records readThroughMessageId
        store.sync_ack(10, Some(600), true, now_ms + 3000);
        assert_eq!(store.channels[&10].view, None);
        assert_eq!(store.channels[&10].read_through_message_id, Some(600));

        // Non-manual ack catching up removes readThroughMessageId
        store.sync_ack(10, Some(600), false, now_ms + 4000);
        assert!(!store.channels.contains_key(&10));

        // Round-trip JSON + 90-day expiry pruning
        store.save_position(20, 700, 5.0, 10, false, now_ms);
        store.channels.insert(
            30,
            ChannelHistory {
                view: Some(SavedPosition {
                    message_id: 1,
                    offset: 0.0,
                }),
                read_through_message_id: None,
                updated_at: now_ms - MAX_HISTORY_AGE_MS - 1,
            },
        );
        let serialized = store.to_value(now_ms);
        let reloaded = HistoryStore::from_value(&serialized, now_ms);
        assert!(reloaded.channels.contains_key(&20));
        assert!(!reloaded.channels.contains_key(&30));

        assert!(!should_show_jump_sooner(50, Some(45)));
        assert!(should_show_jump_sooner(50, Some(44)));
        assert!(!should_show_jump_sooner(50, None));
    }
}
