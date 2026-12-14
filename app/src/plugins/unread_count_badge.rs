//! UnreadCountBadge (`src/equicordplugins/unreadBadgeCount`, GPL-3.0-or-later):
//! tracks per-channel unread message counts and formats optional 99+ cap labels.

use dc_state::Id;
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub(crate) struct UnreadTracker {
    unread_ids: HashMap<Id, BTreeSet<Id>>,
}

impl UnreadTracker {
    pub(crate) fn on_message_create(
        &mut self,
        channel: Id,
        message: Id,
        acked: Id,
        from_self: bool,
    ) {
        if !from_self && message > acked {
            self.unread_ids.entry(channel).or_default().insert(message);
        }
    }

    pub(crate) fn on_message_delete(&mut self, channel: Id, message: Id) {
        if let Some(set) = self.unread_ids.get_mut(&channel) {
            set.remove(&message);
            if set.is_empty() {
                self.unread_ids.remove(&channel);
            }
        }
    }

    pub(crate) fn on_message_delete_bulk(&mut self, channel: Id, messages: &[Id]) {
        if let Some(set) = self.unread_ids.get_mut(&channel) {
            for id in messages {
                set.remove(id);
            }
            if set.is_empty() {
                self.unread_ids.remove(&channel);
            }
        }
    }

    pub(crate) fn on_ack(&mut self, channel: Id, acked: Id) {
        if let Some(set) = self.unread_ids.get_mut(&channel) {
            set.retain(|&id| id > acked);
            if set.is_empty() {
                self.unread_ids.remove(&channel);
            }
        }
    }

    /// Computes total known unread messages in `channel` greater than `acked`.
    /// When `is_unread` is true but individual message IDs were not seen yet, returns at least `1`.
    pub(crate) fn count(
        &self,
        channel: Id,
        acked: Id,
        is_unread: bool,
        cached_message_ids: impl Iterator<Item = Id>,
    ) -> u64 {
        if !is_unread {
            return 0;
        }
        let mut seen: BTreeSet<Id> = self
            .unread_ids
            .get(&channel)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&id| id > acked)
            .collect();
        for id in cached_message_ids {
            if id > acked {
                seen.insert(id);
            }
        }
        if seen.is_empty() {
            1
        } else {
            seen.len() as u64
        }
    }
}

/// Formats an unread count, enforcing a 99+ display cap when `limit_enabled` is true.
pub(crate) fn format_unread_badge(count: u64, limit_enabled: bool) -> Option<String> {
    if count == 0 {
        return None;
    }
    if limit_enabled && count > 99 {
        Some("99+".to_owned())
    } else if count >= 1000 {
        Some(format!("{}K+", (count / 1000).min(9)))
    } else {
        Some(count.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_unreads_across_creates_deletes_and_acks() {
        let mut tracker = UnreadTracker::default();
        assert_eq!(tracker.count(10, 100, false, std::iter::empty()), 0);
        assert_eq!(tracker.count(10, 100, true, std::iter::empty()), 1);

        tracker.on_message_create(10, 105, 100, false);
        tracker.on_message_create(10, 110, 100, false);
        tracker.on_message_create(10, 115, 100, true);
        assert_eq!(tracker.count(10, 100, true, [102, 105].into_iter()), 3);

        tracker.on_message_delete(10, 105);
        tracker.on_ack(10, 105);
        assert_eq!(tracker.count(10, 105, true, std::iter::empty()), 1);
    }

    #[test]
    fn formats_unread_badge_with_optional_limit() {
        assert_eq!(format_unread_badge(0, false), None);
        assert_eq!(format_unread_badge(5, false).as_deref(), Some("5"));
        assert_eq!(format_unread_badge(150, false).as_deref(), Some("150"));
        assert_eq!(format_unread_badge(150, true).as_deref(), Some("99+"));
    }
}
