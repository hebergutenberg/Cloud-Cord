//! ReactionTimestamps (`src/equicordplugins/reactionTimestamps`, GPL-3.0-or-later):
//! tracks reaction addition timestamps up to an LRU cap and formats them for the reactions modal.

use chrono::{DateTime, Local, TimeZone};
use dc_state::Id;
use std::collections::{HashMap, VecDeque};

const MAX_TIMESTAMPS: usize = 2000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    channel_id: Id,
    message_id: Id,
    user_id: Id,
    emoji: String,
}

#[derive(Default)]
pub(crate) struct TimestampCache {
    order: VecDeque<Key>,
    map: HashMap<Key, i64>,
}

pub(crate) fn emoji_key(name: &str, id: Option<Id>) -> String {
    match id {
        Some(id) if id != 0 => format!("{name}:{id}"),
        _ => format!("{name}:"),
    }
}

impl TimestampCache {
    pub(crate) fn remember(
        &mut self,
        channel_id: Id,
        message_id: Id,
        user_id: Id,
        emoji: &str,
        timestamp_ms: i64,
    ) {
        let key = Key {
            channel_id,
            message_id,
            user_id,
            emoji: emoji.to_owned(),
        };
        if self.map.insert(key.clone(), timestamp_ms).is_none() {
            self.order.push_back(key);
            while self.map.len() > MAX_TIMESTAMPS {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                } else {
                    break;
                }
            }
        }
    }

    pub(crate) fn remove(&mut self, channel_id: Id, message_id: Id, user_id: Id, emoji: &str) {
        let key = Key {
            channel_id,
            message_id,
            user_id,
            emoji: emoji.to_owned(),
        };
        self.map.remove(&key);
    }

    pub(crate) fn get(
        &self,
        channel_id: Id,
        message_id: Id,
        user_id: Id,
        emoji: &str,
    ) -> Option<i64> {
        let key = Key {
            channel_id,
            message_id,
            user_id,
            emoji: emoji.to_owned(),
        };
        self.map.get(&key).copied()
    }
}

pub(crate) fn format_timestamp_ms(timestamp_ms: i64) -> Option<String> {
    let dt: DateTime<Local> = Local.timestamp_millis_opt(timestamp_ms).single()?;
    Some(dt.format("%b %-d, %Y, %-I:%M:%S %p").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_removes_and_caps_lru_entries() {
        let mut cache = TimestampCache::default();
        let ek = emoji_key("wave", None);
        cache.remember(1, 2, 3, &ek, 1_700_000_000_000);
        assert_eq!(cache.get(1, 2, 3, &ek), Some(1_700_000_000_000));
        cache.remove(1, 2, 3, &ek);
        assert_eq!(cache.get(1, 2, 3, &ek), None);

        for i in 0..2005 {
            cache.remember(1, 2, i, &ek, i as i64);
        }
        assert!(cache.map.len() <= MAX_TIMESTAMPS);
        assert_eq!(cache.get(1, 2, 0, &ek), None);
        assert_eq!(cache.get(1, 2, 2004, &ek), Some(2004));
    }
}
