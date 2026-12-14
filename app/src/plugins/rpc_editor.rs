//! RPCEditor (`src/equicordplugins/rpcEditor/index.tsx`, GPL-3.0-or-later):
//! transforms Rich Presence / detected activities by matching `replacedAppIds` rules and templates.

use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReplaceRule {
    pub app_id: String,
    pub enabled: bool,
    /// `-1` keeps the incoming activity type; `0..=5` overrides it.
    pub new_activity_type: i64,
    pub new_name: String,
    pub new_details: String,
    pub new_state: String,
    pub new_large_image_url: String,
    pub new_large_image_text: String,
    pub new_small_image_url: String,
    pub new_small_image_text: String,
    pub new_stream_url: String,
    pub disable_assets: bool,
    pub disable_timestamps: bool,
}

impl ReplaceRule {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let s = |k: &str| {
            obj.get(k)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_default()
        };
        let b = |k: &str, def: bool| obj.get(k).and_then(Value::as_bool).unwrap_or(def);
        let app_id = s("appId");
        if app_id.trim().is_empty() {
            return None;
        }
        Some(Self {
            app_id: app_id.trim().to_owned(),
            enabled: b("enabled", true),
            new_activity_type: obj
                .get("newActivityType")
                .and_then(Value::as_i64)
                .unwrap_or(-1),
            new_name: s("newName"),
            new_details: s("newDetails"),
            new_state: s("newState"),
            new_large_image_url: s("newLargeImageUrl"),
            new_large_image_text: s("newLargeImageText"),
            new_small_image_url: s("newSmallImageUrl"),
            new_small_image_text: s("newSmallImageText"),
            new_stream_url: s("newStreamUrl"),
            disable_assets: b("disableAssets", false),
            disable_timestamps: b("disableTimestamps", false),
        })
    }

    pub(crate) fn matches_activity(&self, activity: &Value) -> bool {
        if !self.enabled || self.app_id.is_empty() {
            return false;
        }
        if self.app_id == "*" {
            return true;
        }
        if activity["application_id"]
            .as_str()
            .is_some_and(|id| id == self.app_id)
        {
            return true;
        }
        activity["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(&self.app_id))
    }
}

pub(crate) fn parse_rules(value: &Value) -> Vec<ReplaceRule> {
    value
        .as_array()
        .map(|arr| arr.iter().filter_map(ReplaceRule::from_value).collect())
        .unwrap_or_default()
}

fn expand_template(template: &str, orig: &Value) -> String {
    fn orig_str(v: &Value) -> &str {
        v.as_str().unwrap_or("")
    }
    let assets = &orig["assets"];
    template
        .replace(":name:", orig_str(&orig["name"]))
        .replace(":details:", orig_str(&orig["details"]))
        .replace(":state:", orig_str(&orig["state"]))
        .replace(":large_image:", orig_str(&assets["large_image"]))
        .replace(":large_text:", orig_str(&assets["large_text"]))
        .replace(":small_image:", orig_str(&assets["small_image"]))
        .replace(":small_text:", orig_str(&assets["small_text"]))
}

fn apply_field(target: &mut serde_json::Map<String, Value>, key: &str, raw: &str, orig: &Value) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.eq_ignore_ascii_case("null") {
        target.remove(key);
        return;
    }
    target.insert(key.to_owned(), Value::String(expand_template(raw, orig)));
}

/// Applies all enabled matching rules to an outgoing activity list (`CustomRPC`, detected games, RPC sockets).
pub(crate) fn transform_activities(
    mut activities: Vec<Value>,
    rules: &[ReplaceRule],
) -> Vec<Value> {
    if rules.is_empty() {
        return activities;
    }
    for activity in &mut activities {
        // Leave custom status (`type == 4`) untouched unless explicitly targeted by `*`?
        // Upstream matches `activity.application_id` (Custom Status has none).
        let matching: Vec<&ReplaceRule> = rules
            .iter()
            .filter(|r| {
                if activity["type"].as_i64() == Some(4) && r.app_id == "*" {
                    return false;
                }
                r.matches_activity(activity)
            })
            .collect();
        for rule in matching {
            let snapshot = activity.clone();
            let Some(obj) = activity.as_object_mut() else {
                continue;
            };
            if rule.new_activity_type >= 0 {
                obj.insert("type".to_owned(), json!(rule.new_activity_type));
            }
            apply_field(obj, "name", &rule.new_name, &snapshot);
            apply_field(obj, "details", &rule.new_details, &snapshot);
            apply_field(obj, "state", &rule.new_state, &snapshot);
            if obj.get("type").and_then(Value::as_i64) == Some(1) {
                apply_field(obj, "url", &rule.new_stream_url, &snapshot);
            }
            if rule.disable_timestamps {
                obj.remove("timestamps");
            }
            if rule.disable_assets {
                obj.remove("assets");
            } else {
                let has_asset_override = [
                    &rule.new_large_image_url,
                    &rule.new_large_image_text,
                    &rule.new_small_image_url,
                    &rule.new_small_image_text,
                ]
                .iter()
                .any(|s| !s.trim().is_empty());
                if has_asset_override {
                    let mut assets_map = obj
                        .get("assets")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    apply_field(
                        &mut assets_map,
                        "large_image",
                        &rule.new_large_image_url,
                        &snapshot,
                    );
                    apply_field(
                        &mut assets_map,
                        "large_text",
                        &rule.new_large_image_text,
                        &snapshot,
                    );
                    apply_field(
                        &mut assets_map,
                        "small_image",
                        &rule.new_small_image_url,
                        &snapshot,
                    );
                    apply_field(
                        &mut assets_map,
                        "small_text",
                        &rule.new_small_image_text,
                        &snapshot,
                    );
                    if assets_map.is_empty() {
                        obj.remove("assets");
                    } else {
                        obj.insert("assets".to_owned(), Value::Object(assets_map));
                    }
                }
            }
        }
    }
    activities
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_matching_activities_expands_templates_and_strips_nulls() {
        let rules = parse_rules(&json!([{
            "appId": "123",
            "enabled": true,
            "newActivityType": 3,
            "newName": "Watching :name:",
            "newDetails": "null",
            "newState": "In :state:",
            "newLargeImageUrl": "https://img.example/a.png",
            "newLargeImageText": ":name: art",
            "disableTimestamps": true,
            "disableAssets": false
        }]));
        let input = vec![json!({
            "application_id": "123",
            "type": 0,
            "name": "Celeste",
            "details": "Chapter 9",
            "state": "Solo",
            "timestamps": {"start": 10},
            "assets": {"large_image": "orig"}
        })];
        let out = transform_activities(input, &rules);
        assert_eq!(out[0]["type"], 3);
        assert_eq!(out[0]["name"], "Watching Celeste");
        assert!(out[0].get("details").is_none());
        assert_eq!(out[0]["state"], "In Solo");
        assert_eq!(out[0]["assets"]["large_image"], "https://img.example/a.png");
        assert_eq!(out[0]["assets"]["large_text"], "Celeste art");
        assert!(out[0].get("timestamps").is_none());
    }
}
