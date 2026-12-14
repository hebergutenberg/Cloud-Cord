//! StatusPresets (Equicord `src/equicordplugins/statusPresets`, GPL-3.0-or-later):
//! persistent saved custom status presets (`plugin-status-presets`).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cell::RefCell;

const STORE_KEY: &str = "plugin-status-presets";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StatusPreset {
    pub id: String,
    pub text: String,
    #[serde(default, rename = "clearAfter")]
    pub clear_after_ms: Option<u64>,
    #[serde(default, rename = "emojiName")]
    pub emoji_name: String,
    #[serde(default, rename = "emojiId")]
    pub emoji_id: u64,
}

thread_local! {
    static CACHE: RefCell<Option<Vec<StatusPreset>>> = const { RefCell::new(None) };
}

fn parse_clear_after(value: &Value) -> Option<u64> {
    if value.is_null() {
        return None;
    }
    if let Some(ms) = value.as_u64() {
        return (ms > 0).then_some(ms);
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("never") || raw.eq_ignore_ascii_case("today") {
        return None;
    }
    raw.parse::<u64>().ok().filter(|ms| *ms > 0)
}

/// Parses either CloudCord's array format or Equicord's keyed map backup format.
pub(crate) fn parse_presets_value(value: &Value) -> Vec<StatusPreset> {
    let mut out = Vec::new();
    match value {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                if let Ok(preset) = serde_json::from_value::<StatusPreset>(item.clone())
                    && !preset.text.trim().is_empty()
                {
                    let mut preset = preset;
                    if preset.id.trim().is_empty() {
                        preset.id = format!("preset-{idx}");
                    }
                    out.push(preset);
                }
            }
        }
        Value::Object(map) => {
            for (idx, (key, item)) in map.iter().enumerate() {
                let text = item["text"]
                    .as_str()
                    .or_else(|| item["statusText"].as_str())
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if text.is_empty() {
                    continue;
                }
                let clear_after_ms = parse_clear_after(&item["clearAfter"]);
                let emoji_name = item["emojiName"]
                    .as_str()
                    .or_else(|| item["emojiInfo"]["name"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                let emoji_id = item["emojiId"]
                    .as_u64()
                    .or_else(|| {
                        item["emojiInfo"]["id"]
                            .as_str()
                            .and_then(|s| s.parse::<u64>().ok())
                    })
                    .unwrap_or(0);
                out.push(StatusPreset {
                    id: if key.is_empty() {
                        format!("preset-{idx}")
                    } else {
                        key.clone()
                    },
                    text,
                    clear_after_ms,
                    emoji_name,
                    emoji_id,
                });
            }
        }
        _ => {}
    }
    out
}

fn load() -> Vec<StatusPreset> {
    crate::storage::get(STORE_KEY)
        .as_ref()
        .map(parse_presets_value)
        .unwrap_or_default()
}

fn save(list: &[StatusPreset]) {
    let val = serde_json::to_value(list).unwrap_or_else(|_| Value::Array(Vec::new()));
    crate::storage::set(STORE_KEY, val);
}

fn with_list<T>(f: impl FnOnce(&Vec<StatusPreset>) -> T) -> T {
    CACHE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let list = guard.get_or_insert_with(load);
        f(list)
    })
}

fn edit_list(f: impl FnOnce(&mut Vec<StatusPreset>)) {
    CACHE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let list = guard.get_or_insert_with(load);
        f(list);
        save(list);
    });
}

/// Returns all saved status presets cleanly.
pub(crate) fn presets() -> Vec<StatusPreset> {
    with_list(Clone::clone)
}

/// Keeps a custom status preset (`text` + optional duration in ms), updating an existing match if present.
pub(crate) fn keep_preset(
    text: &str,
    clear_after_ms: Option<u64>,
    emoji_name: &str,
    emoji_id: u64,
) -> Option<StatusPreset> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut created = None;
    edit_list(|list| {
        if let Some(existing) = list.iter_mut().find(|p| {
            p.text == text
                && p.clear_after_ms == clear_after_ms
                && p.emoji_name == emoji_name
                && p.emoji_id == emoji_id
        }) {
            created = Some(existing.clone());
            return;
        }
        let next_num = list.len() + 1;
        let mut id = format!("preset-{next_num}");
        while list.iter().any(|p| p.id == id) {
            id.push('x');
        }
        let preset = StatusPreset {
            id,
            text: text.to_owned(),
            clear_after_ms,
            emoji_name: emoji_name.to_owned(),
            emoji_id,
        };
        created = Some(preset.clone());
        list.push(preset);
    });
    created
}

/// Removes a saved preset by `id`.
pub(crate) fn remove_preset(id: &str) {
    edit_list(|list| list.retain(|p| p.id != id));
}

/// Human-readable expiry badge label for a saved preset duration.
pub(crate) fn duration_label(clear_after_ms: Option<u64>) -> &'static str {
    match clear_after_ms {
        None => "Don't clear",
        Some(ms) if ms <= 30 * 60 * 1000 => "30 minutes",
        Some(ms) if ms <= 60 * 60 * 1000 => "1 hour",
        Some(ms) if ms <= 4 * 60 * 60 * 1000 => "4 hours",
        Some(_) => "Today",
    }
}

/// Serializes presets into an Equicord-compatible keyed object if needed by exporters.
#[allow(dead_code)]
pub(crate) fn to_equicord_map(list: &[StatusPreset]) -> Value {
    let mut map = Map::new();
    for preset in list {
        map.insert(
            preset.id.clone(),
            serde_json::json!({
                "text": preset.text,
                "clearAfter": preset.clear_after_ms,
                "emojiName": preset.emoji_name,
                "emojiId": preset.emoji_id,
            }),
        );
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_equicord_map_and_deduplicates_kept_presets() {
        let legacy = serde_json::json!({
            "work": {
                "text": "Deep focus",
                "clearAfter": 3_600_000u64,
                "emojiInfo": { "name": "💻", "id": "0" }
            },
            "empty": { "text": "   " }
        });
        let imported = parse_presets_value(&legacy);
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].id, "work");
        assert_eq!(imported[0].text, "Deep focus");
        assert_eq!(imported[0].clear_after_ms, Some(3_600_000));
        assert_eq!(imported[0].emoji_name, "💻");

        let first = keep_preset("In a meeting", Some(1_800_000), "", 0).unwrap();
        let dup = keep_preset("In a meeting", Some(1_800_000), "", 0).unwrap();
        assert_eq!(first.id, dup.id);
        remove_preset(&first.id);
        assert!(!presets().iter().any(|p| p.id == first.id));
    }
}
