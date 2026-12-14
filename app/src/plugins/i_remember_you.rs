//! IRememberYou (`src/equicordplugins/iRememberYou/index.tsx`, GPL-3.0-or-later):
//! persistent local contact & server backup state with capped member storage and search.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const GUILD_MEMBER_LIMIT: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedUser {
    pub id: String,
    pub username: String,
    pub tag: String,
    #[serde(default)]
    pub avatar: String,
    #[serde(default)]
    pub extra: String,
    #[serde(default)]
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedGuild {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub owner_id: String,
    #[serde(default)]
    pub owner_tag: String,
    #[serde(default)]
    pub member_count: usize,
    #[serde(default)]
    pub members: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BackupData {
    #[serde(default)]
    pub users: BTreeMap<String, SavedUser>,
    #[serde(default)]
    pub guilds: BTreeMap<String, SavedGuild>,
}

impl BackupData {
    pub(crate) fn upsert_user(&mut self, user: SavedUser) {
        if user.id.is_empty() {
            return;
        }
        self.users
            .entry(user.id.clone())
            .and_modify(|existing| {
                if !user.username.is_empty() {
                    existing.username.clone_from(&user.username);
                }
                if !user.tag.is_empty() {
                    existing.tag.clone_from(&user.tag);
                }
                if !user.avatar.is_empty() {
                    existing.avatar.clone_from(&user.avatar);
                }
                if !user.extra.is_empty() {
                    existing.extra.clone_from(&user.extra);
                }
                existing.updated_at_ms = existing.updated_at_ms.max(user.updated_at_ms);
            })
            .or_insert(user);
    }

    pub(crate) fn upsert_guild(
        &mut self,
        id: String,
        name: String,
        owner_id: String,
        owner_tag: String,
        member_ids: impl IntoIterator<Item = String>,
    ) {
        if id.is_empty() {
            return;
        }
        let members: Vec<String> = member_ids
            .into_iter()
            .filter(|m| !m.is_empty())
            .take(GUILD_MEMBER_LIMIT)
            .collect();
        let entry = self.guilds.entry(id.clone()).or_insert_with(|| SavedGuild {
            id,
            name: name.clone(),
            owner_id: owner_id.clone(),
            owner_tag: owner_tag.clone(),
            member_count: members.len(),
            members: Vec::new(),
        });
        entry.name = name;
        if !owner_id.is_empty() {
            entry.owner_id = owner_id;
        }
        if !owner_tag.is_empty() {
            entry.owner_tag = owner_tag;
        }
        if !members.is_empty() {
            entry.member_count = members.len();
            entry.members = members;
        }
    }

    pub(crate) fn matching_users(&self, query: &str) -> Vec<&SavedUser> {
        let q = query.trim().to_ascii_lowercase();
        let mut list: Vec<&SavedUser> = self
            .users
            .values()
            .filter(|u| {
                q.is_empty()
                    || u.id.contains(&q)
                    || u.username.to_ascii_lowercase().contains(&q)
                    || u.tag.to_ascii_lowercase().contains(&q)
                    || u.extra.to_ascii_lowercase().contains(&q)
            })
            .collect();
        list.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.username.cmp(&b.username))
        });
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_users_caps_guild_members_and_searches() {
        let mut data = BackupData::default();
        data.upsert_user(SavedUser {
            id: "10".into(),
            username: "alice".into(),
            tag: "Alice#0".into(),
            avatar: "av1".into(),
            extra: "DM".into(),
            updated_at_ms: 100,
        });
        data.upsert_user(SavedUser {
            id: "10".into(),
            username: "alice_new".into(),
            tag: "Alice".into(),
            avatar: String::new(),
            extra: "Reply".into(),
            updated_at_ms: 200,
        });
        assert_eq!(data.users["10"].avatar, "av1");
        assert_eq!(data.users["10"].username, "alice_new");

        let many = (0..1500).map(|i| i.to_string());
        data.upsert_guild(
            "5".into(),
            "Guild".into(),
            "10".into(),
            "Alice".into(),
            many,
        );
        assert_eq!(data.guilds["5"].members.len(), GUILD_MEMBER_LIMIT);
        assert_eq!(data.matching_users("reply").len(), 1);
    }
}
