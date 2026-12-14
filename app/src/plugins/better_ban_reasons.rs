//! BetterBanReasons (`src/equicordplugins/betterBanReasons`, GPL-3.0-or-later):
//! stores custom ban reason presets with optional message auto-delete durations.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BanReasonEntry {
    pub text: String,
    pub delete_seconds: Option<i64>,
}

pub(crate) fn parse_reasons(value: &Value) -> Vec<BanReasonEntry> {
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            if let Some(s) = item.as_str() {
                let text = s.trim();
                return (!text.is_empty()).then(|| BanReasonEntry {
                    text: text.to_owned(),
                    delete_seconds: None,
                });
            }
            let obj = item.as_object()?;
            let text = obj.get("text")?.as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            let delete_seconds = obj.get("deleteSeconds").and_then(|v| {
                if v.is_null() {
                    None
                } else if let Some(n) = v.as_i64() {
                    (n >= 0).then_some(n)
                } else if let Some(s) = v.as_str() {
                    let s = s.trim();
                    if s.is_empty() || s.eq_ignore_ascii_case("default") {
                        None
                    } else {
                        s.parse::<i64>().ok().filter(|n| *n >= 0)
                    }
                } else {
                    None
                }
            });
            Some(BanReasonEntry {
                text: text.to_owned(),
                delete_seconds,
            })
        })
        .collect()
}

/// Maps `deleteSeconds` to CloudCord's `DELETE_HISTORY` option index.
pub(crate) fn delete_history_index(delete_seconds: i64, options: &[(i64, &str)]) -> Option<usize> {
    options.iter().position(|(secs, _)| *secs == delete_seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_object_and_legacy_string_ban_reasons() {
        let val = json!([
            "Legacy spammer",
            { "text": "Alt evasion", "deleteSeconds": 86400 },
            { "text": "Keep default", "deleteSeconds": null },
            { "text": "From list", "deleteSeconds": "3600" },
            { "text": "   " }
        ]);
        let parsed = parse_reasons(&val);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].text, "Legacy spammer");
        assert_eq!(parsed[0].delete_seconds, None);
        assert_eq!(parsed[1].delete_seconds, Some(86400));
        assert_eq!(parsed[2].delete_seconds, None);
        assert_eq!(parsed[3].delete_seconds, Some(3600));
    }
}
