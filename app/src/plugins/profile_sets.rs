//! ProfileSets (`src/equicordplugins/profileSets/index.tsx`, GPL-3.0-or-later):
//! local profile preset serialization for main and per-server profiles.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProfilePreset {
    pub name: String,
    #[serde(default)]
    pub global_name: String,
    #[serde(default)]
    pub pronouns: String,
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub accent_color: Option<u32>,
    #[serde(default)]
    pub theme_colors: Option<[u32; 2]>,
    #[serde(default)]
    pub avatar_uri: Option<String>,
    #[serde(default)]
    pub banner_uri: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProfileSetsStore {
    /// Scope key (`"main:<uid>"` or `"guild:<gid>:<uid>"`) -> ordered list of presets.
    #[serde(default)]
    pub scopes: BTreeMap<String, Vec<ProfilePreset>>,
}

pub(crate) fn scope_key(user_id: u64, guild_id: Option<u64>) -> String {
    match guild_id {
        Some(gid) => format!("guild:{gid}:{user_id}"),
        None => format!("main:{user_id}"),
    }
}

pub(crate) fn upsert_preset(list: &mut Vec<ProfilePreset>, preset: ProfilePreset) {
    if let Some(existing) = list
        .iter_mut()
        .find(|item| item.name.eq_ignore_ascii_case(&preset.name))
    {
        *existing = preset;
    } else {
        list.push(preset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_and_upserts_presets_by_name() {
        assert_eq!(scope_key(42, None), "main:42");
        assert_eq!(scope_key(42, Some(77)), "guild:77:42");
        let mut list = Vec::new();
        upsert_preset(
            &mut list,
            ProfilePreset {
                name: "Gaming".into(),
                pronouns: "he/him".into(),
                ..Default::default()
            },
        );
        upsert_preset(
            &mut list,
            ProfilePreset {
                name: "gaming".into(),
                pronouns: "they/them".into(),
                ..Default::default()
            },
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].pronouns, "they/them");
    }
}
