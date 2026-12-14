//! IgnoreCalls (Equicord `src/equicordplugins/ignoreCalls`, GPL-3.0-or-later):
//! adds Ignore Calls to user/DM menus and suppresses incoming call cards and ring audio.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::plugins::State;
use dc_state::Id;
use serde_json::Value;
use std::collections::HashSet;

const ID: &str = "IgnoreCalls";

/// Parses comma/whitespace-separated user or DM channel IDs.
pub(super) fn parse_ids(raw: &str) -> HashSet<Id> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|part| {
            let trimmed = part.trim();
            (!trimmed.is_empty())
                .then(|| trimmed.parse().ok())
                .flatten()
        })
        .collect()
}

/// Formats ignored IDs in Equicord's comma-space list order.
fn format_ids(ids: &[Id]) -> String {
    ids.iter().map(Id::to_string).collect::<Vec<_>>().join(", ")
}

pub(super) fn read_in(state: &State) -> Option<HashSet<Id>> {
    state.is_on(ID).then(|| {
        parse_ids(
            state
                .value(ID, "permanentlyIgnoredUsers")
                .as_str()
                .unwrap_or_default(),
        )
    })
}

fn current() -> Option<HashSet<Id>> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

impl Root {
    /// Returns `true` when an incoming call on `channel` (from optional `sender`) should be ignored.
    pub(in crate::ui) fn call_ignored(&self, channel: Id, sender: Option<Id>) -> bool {
        let Some(ignored) = current() else {
            return false;
        };
        crate::plugins::note(ID);
        if ignored.contains(&channel) {
            return true;
        }
        if sender.is_some_and(|user| ignored.contains(&user)) {
            return true;
        }
        self.dm_user(channel)
            .is_some_and(|user| ignored.contains(&user))
    }

    fn ignore_calls_key(&self, target: Target) -> Option<(Id, Option<Id>)> {
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        match target {
            Target::Dm(channel) | Target::OverlayDm(channel) => {
                let dm = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|dm| dm.id == channel)?;
                if dm.kind == 1 {
                    let user = self
                        .stores
                        .dm_recipient(dm)
                        .map(|u| u.id)
                        .unwrap_or(channel);
                    (Some(user) != me).then_some((user, Some(channel)))
                } else {
                    Some((channel, Some(channel)))
                }
            }
            Target::User { user, .. } | Target::OverlayUser { user, .. } => {
                let bot = self.stores.users.get(&user).is_some_and(|u| u.bot);
                if Some(user) == me || bot {
                    return None;
                }
                let dm = self.dm_channel_for_user(user);
                Some((user, dm))
            }
            _ => None,
        }
    }

    /// Inserts "Ignore Calls" / "Unignore Calls" onto user and DM context menus when enabled.
    pub(in crate::ui) fn with_ignore_calls_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        let (Some(ignored), Some((key, channel))) = (current(), self.ignore_calls_key(target))
        else {
            return items;
        };
        crate::plugins::note(ID);
        let is_ignored = ignored.contains(&key) || channel.is_some_and(|ch| ignored.contains(&ch));
        let mut row = Row::new(
            Act::PluginIgnoreCalls,
            if is_ignored {
                "Unignore Calls"
            } else {
                "Ignore Calls"
            },
        );
        row.check = Some(is_ignored);
        let insert_at = items
            .iter()
            .position(|entry| matches!(entry, Entry::Row(row) if matches!(row.act, Act::Mute | Act::CloseDm)))
            .unwrap_or(items.len());
        items.insert(insert_at, Entry::Row(row));
        items
    }

    /// Toggles `target`'s user or DM channel in `permanentlyIgnoredUsers` and stops any active ring.
    pub(in crate::ui) fn ignore_calls_toggle(
        &mut self,
        target: Target,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some((key, channel)) = self.ignore_calls_key(target) else {
            return;
        };
        let mut now_ignored = false;
        crate::plugins::update(|state| {
            let mut list: Vec<Id> = state
                .value(ID, "permanentlyIgnoredUsers")
                .as_str()
                .unwrap_or_default()
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(|part| {
                    let t = part.trim();
                    (!t.is_empty()).then(|| t.parse::<Id>().ok()).flatten()
                })
                .collect();
            let was_ignored = list.contains(&key) || channel.is_some_and(|ch| list.contains(&ch));
            if was_ignored {
                list.retain(|&id| id != key && channel != Some(id));
            } else {
                list.push(key);
                now_ignored = true;
            }
            state.set_value(
                ID,
                "permanentlyIgnoredUsers",
                &Value::from(format_ids(&list)),
            );
        });
        if now_ignored
            && let Some(ch) = channel
            && self.stores.calls.is_incoming_call(ch)
        {
            self.stop_ringing(ch, None);
        }
        self.ring_reconcile(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_id_parsing() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        state.set_value(ID, "permanentlyIgnoredUsers", &Value::from("123, 456"));
        let ids = read_in(&state).unwrap();
        assert!(ids.contains(&123));
        assert!(ids.contains(&456));
    }
}
