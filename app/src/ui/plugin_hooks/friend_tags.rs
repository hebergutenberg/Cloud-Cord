//! FriendTags (`src/equicordplugins/friendTags`, GPL-3.0-or-later):
//! exposes custom friend tag groups in user menus and `&tag` queries in Quick Switcher.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, SubRow, Target};
use crate::plugins::State;
use crate::plugins::friend_tags::{
    TagGroup, matching_users, parse_tag_configuration, toggle_user_in_tag,
};
use dc_state::Id;
use serde_json::Value;

const ID: &str = "FriendTags";
pub(in crate::ui) const HEADER_LABEL: &str = "Friend Tags";

fn read_in(state: &State) -> Option<Vec<TagGroup>> {
    state
        .is_on(ID)
        .then(|| parse_tag_configuration(&state.value(ID, "tagConfiguration")))
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| state.is_on(ID))
}

pub(in crate::ui) fn tags() -> Vec<TagGroup> {
    if crate::plugins::bypassed() {
        return Vec::new();
    }
    crate::plugins::with(read_in).unwrap_or_default()
}

pub(in crate::ui) fn query_user_ids(query_after_amp: &str) -> Vec<Id> {
    matching_users(&tags(), query_after_amp)
}

impl Root {
    pub(in crate::ui) fn with_friend_tags_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !is_enabled() {
            return items;
        }
        let user = match target {
            Target::User { user, .. } => Some(user),
            Target::Dm(channel) => self.dm_user(channel),
            _ => None,
        };
        if user.is_none() || tags().is_empty() {
            return items;
        }
        items.push(Entry::Row(Row::new(Act::PluginFriendTags, "Tag").caret()));
        items
    }

    pub(in crate::ui) fn friend_tags_sub_rows(&self, target: Target) -> Vec<SubRow> {
        let user = match target {
            Target::User { user, .. } => Some(user),
            Target::Dm(channel) => self.dm_user(channel),
            _ => None,
        };
        let Some(user) = user else {
            return Vec::new();
        };
        tags()
            .into_iter()
            .map(|group| {
                let tagged = group.user_ids.contains(&user);
                SubRow {
                    label: format!(
                        "{} {}",
                        if tagged { "Remove from" } else { "Add to" },
                        group.name
                    ),
                    on: tagged,
                    ..SubRow::default()
                }
            })
            .collect()
    }

    pub(in crate::ui) fn friend_tags_toggle_index(&self, target: Target, index: usize) {
        let user = match target {
            Target::User { user, .. } => Some(user),
            Target::Dm(channel) => self.dm_user(channel),
            _ => None,
        };
        let Some(user) = user else {
            return;
        };
        let Some(group) = tags().into_iter().nth(index) else {
            return;
        };
        crate::plugins::update(|state| {
            let current = state.value(ID, "tagConfiguration");
            let updated: Value = toggle_user_in_tag(&current, &group.name, user);
            state.set_value(ID, "tagConfiguration", &updated);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_returns_no_friend_tags_and_reads_configuration() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        state.set_value(
            ID,
            "tagConfiguration",
            &json!([{"tagName": "VIP", "userIds": "123"}]),
        );
        let parsed = read_in(&state).expect("parsed tags");
        assert_eq!(parsed.len(), 1);
        assert_eq!(matching_users(&parsed, "vip"), vec![123]);
    }
}
