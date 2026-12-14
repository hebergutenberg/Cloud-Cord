//! WhitelistedEmojis (`src/equicordplugins/whitelistedEmojis/index.tsx`, GPL-3.0-or-later):
//! filters picker/autocomplete emojis down to a persisted whitelist when category switches are off.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WhitelistEntry {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rules {
    pub default_emojis: bool,
    pub server_emojis: bool,
}

/// Returns true if a built-in Unicode emoji (`surrogates` or `primary_name`) is permitted.
pub(crate) fn allows_unicode(
    rules: Rules,
    whitelist: &[WhitelistEntry],
    surrogates: &str,
    primary_name: &str,
) -> bool {
    if rules.default_emojis {
        return true;
    }
    whitelist.iter().any(|entry| {
        entry.id == surrogates
            || entry.name.eq_ignore_ascii_case(primary_name)
            || entry.id == primary_name
    })
}

/// Returns true if a custom server emoji (`id`) is permitted.
pub(crate) fn allows_custom(rules: Rules, whitelist: &[WhitelistEntry], emoji_id: u64) -> bool {
    if rules.server_emojis {
        return true;
    }
    let id_str = emoji_id.to_string();
    whitelist.iter().any(|entry| entry.id == id_str)
}

pub(crate) fn parse_import(json: &str) -> Result<Vec<WhitelistEntry>, String> {
    let val: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
    let Some(arr) = val.as_array() else {
        return Err("Expected JSON array of { id, name } entries".to_owned());
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let id = obj
            .get("id")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_default();
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&id)
            .to_owned();
        if !id.is_empty() && !out.iter().any(|e: &WhitelistEntry| e.id == id) {
            out.push(WhitelistEntry { id, name });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_unicode_and_custom_emojis_and_parses_imports() {
        let wl =
            parse_import(r#"[{"id":"12345","name":"cat"},{"id":"🔥","name":"fire"}]"#).unwrap();
        assert_eq!(wl.len(), 2);

        let strict = Rules {
            default_emojis: false,
            server_emojis: false,
        };
        assert!(allows_unicode(strict, &wl, "🔥", "fire"));
        assert!(!allows_unicode(strict, &wl, "💧", "droplet"));
        assert!(allows_custom(strict, &wl, 12345));
        assert!(!allows_custom(strict, &wl, 99999));

        let open = Rules {
            default_emojis: true,
            server_emojis: true,
        };
        assert!(allows_unicode(open, &wl, "💧", "droplet"));
        assert!(allows_custom(open, &wl, 99999));
    }
}
