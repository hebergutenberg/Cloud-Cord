//! GuildSettingsEmojiStore (693623). Keep only the uploaded file bytes, never
//! a path to a user's file or a decoded full-size image. This cache belongs
//! to a single signed-in view and is discarded when that session ends.

use dc_state::Id;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const LIMIT: usize = 5;
const LIFETIME: Duration = Duration::from_secs(60 * 60);

struct Asset {
    guild: Id,
    emoji: Id,
    bytes: Vec<u8>,
    uploaded: Instant,
}

#[derive(Default)]
pub(in crate::ui) struct RawAssets(VecDeque<Asset>);

impl RawAssets {
    pub(in crate::ui) fn insert(&mut self, guild: Id, emoji: Id, bytes: Vec<u8>) {
        if emoji == 0 || bytes.is_empty() {
            return;
        }
        self.remove(guild, emoji);
        self.0.push_front(Asset {
            guild,
            emoji,
            bytes,
            uploaded: Instant::now(),
        });
        self.0.truncate(LIMIT);
    }

    pub(super) fn remove(&mut self, guild: Id, emoji: Id) {
        self.0.retain(|entry| {
            (entry.guild, entry.emoji) != (guild, emoji) && entry.uploaded.elapsed() < LIFETIME
        });
    }

    pub(super) fn get(&mut self, guild: Id, emoji: Id) -> Option<Vec<u8>> {
        self.0.retain(|entry| entry.uploaded.elapsed() < LIFETIME);
        let index = self
            .0
            .iter()
            .position(|entry| (entry.guild, entry.emoji) == (guild, emoji))?;
        // Reading a recently used image protects it from eviction, but does not
        // extend the hour for which the original file is available.
        let entry = self.0.remove(index)?;
        self.0.push_front(entry);
        Some(self.0[0].bytes.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn originals_are_scoped_recent_and_expire_even_if_used() {
        let mut cache = RawAssets::default();
        for id in 1..=5 {
            cache.insert(7, id, vec![id as u8]);
        }
        assert_eq!(cache.get(8, 1), None);
        assert_eq!(cache.get(7, 1), Some(vec![1]));
        cache.insert(7, 6, vec![6]);
        assert_eq!(cache.get(7, 2), None);
        assert_eq!(cache.get(7, 1), Some(vec![1]));
        cache.0[0].uploaded -= LIFETIME;
        assert_eq!(cache.get(7, 1), None);
        cache.insert(7, 6, vec![12]);
        assert_eq!(cache.get(7, 6), Some(vec![12]));
        cache.remove(7, 6);
        assert_eq!(cache.get(7, 6), None);
        assert_eq!(cache.0.len(), 3);
    }
}
