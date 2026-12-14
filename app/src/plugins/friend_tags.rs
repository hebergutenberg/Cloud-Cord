//! FriendTags (`src/equicordplugins/friendTags`, GPL-3.0-or-later):
//! parses user-defined friend tag groups and matches `&tag` queries.

use dc_state::Id;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagGroup {
    pub name: String,
    pub user_ids: Vec<Id>,
}

/// Parses either a comma/whitespace-separated string of snowflake IDs or a JSON array of strings.
pub(crate) fn parse_user_ids_str(raw: &str) -> Vec<Id> {
    let mut out = Vec::new();
    for part in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let trimmed = part.trim();
        if let Ok(id) = trimmed.parse::<Id>()
            && id != 0
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

pub(crate) fn format_user_ids(ids: &[Id]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parses `tagConfiguration` records `{tagName, userIds}`.
pub(crate) fn parse_tag_configuration(value: &Value) -> Vec<TagGroup> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(name) = item.get("tagName").and_then(Value::as_str) else {
            continue;
        };
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            continue;
        }
        let user_ids = match item.get("userIds") {
            Some(Value::String(s)) => parse_user_ids_str(s),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().and_then(|s| s.trim().parse::<Id>().ok()))
                .collect(),
            _ => Vec::new(),
        };
        out.push(TagGroup {
            name: trimmed_name.to_owned(),
            user_ids,
        });
    }
    out
}

/// Returns ordered unique user IDs belonging to tags matching `query` (case-insensitive substring or prefix).
pub(crate) fn matching_users(tags: &[TagGroup], query: &str) -> Vec<Id> {
    let q = query.trim().to_lowercase();
    let mut matched = Vec::new();
    for group in tags {
        if !q.is_empty() && !group.name.to_lowercase().contains(&q) {
            continue;
        }
        for &id in &group.user_ids {
            if !matched.contains(&id) {
                matched.push(id);
            }
        }
    }
    matched
}

/// Toggles `user_id` membership in `tag_name` inside the serialized `tagConfiguration` JSON array.
pub(crate) fn toggle_user_in_tag(value: &Value, tag_name: &str, user_id: Id) -> Value {
    let mut items = value.as_array().cloned().unwrap_or_default();
    for item in &mut items {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        if obj.get("tagName").and_then(Value::as_str).map(str::trim) == Some(tag_name.trim()) {
            let mut ids = match obj.get("userIds") {
                Some(Value::String(s)) => parse_user_ids_str(s),
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(|v| v.as_str().and_then(|s| s.trim().parse::<Id>().ok()))
                    .collect(),
                _ => Vec::new(),
            };
            if let Some(pos) = ids.iter().position(|&id| id == user_id) {
                ids.remove(pos);
            } else {
                ids.push(user_id);
            }
            obj.insert("userIds".to_owned(), Value::from(format_user_ids(&ids)));
        }
    }
    Value::Array(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_filters_and_toggles_friend_tag_groups() {
        let raw = json!([
            {"tagName": "Work", "userIds": "101, 102"},
            {"tagName": "Gaming", "userIds": "102, 205"},
            {"tagName": "", "userIds": "999"}
        ]);
        let groups = parse_tag_configuration(&raw);
        assert_eq!(groups.len(), 2);
        assert_eq!(matching_users(&groups, "gam"), vec![102, 205]);
        assert_eq!(matching_users(&groups, ""), vec![101, 102, 205]);

        let updated = toggle_user_in_tag(&raw, "Work", 102);
        assert_eq!(parse_tag_configuration(&updated)[0].user_ids, vec![101]);
        let added = toggle_user_in_tag(&updated, "Work", 303);
        assert_eq!(parse_tag_configuration(&added)[0].user_ids, vec![101, 303]);
    }
}
