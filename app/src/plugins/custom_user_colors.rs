//! CustomUserColors (Equicord `src/equicordplugins/customUserColors`, GPL-3.0-or-later):
//! stores per-user / per-group-DM custom hex colors and resolves valid `#RRGGBB` / `RRGGBB` values.

use dc_state::Id;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

const STORAGE_KEY: &str = "plugin:custom_user_colors";

fn store() -> &'static RwLock<HashMap<Id, String>> {
    static COLORS: OnceLock<RwLock<HashMap<Id, String>>> = OnceLock::new();
    COLORS.get_or_init(|| {
        let mut map = HashMap::new();
        if !cfg!(test)
            && let Some(obj) = crate::storage::get(STORAGE_KEY).and_then(|v| v.as_object().cloned())
        {
            for (k, v) in obj {
                if let (Ok(id), Some(hex)) = (k.parse::<Id>(), v.as_str().and_then(normalize_hex)) {
                    map.insert(id, hex);
                }
            }
        }
        RwLock::new(map)
    })
}

fn persist(map: &HashMap<Id, String>) {
    if cfg!(test) {
        return;
    }
    let mut obj = Map::new();
    for (id, hex) in map {
        obj.insert(id.to_string(), Value::String(hex.clone()));
    }
    crate::storage::set(STORAGE_KEY, Value::Object(obj));
}

/// Normalizes `#RRGGBB`, `RRGGBB`, or `#RGB` hex input into lowercase 6-digit `rrggbb`.
pub(crate) fn normalize_hex(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(hex.to_ascii_lowercase());
    }
    if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = String::with_capacity(6);
        for b in hex.bytes() {
            let c = (b as char).to_ascii_lowercase();
            out.push(c);
            out.push(c);
        }
        return Some(out);
    }
    None
}

/// Parses a `rrggbb` or `#rrggbb` string into a 24-bit `0xRRGGBB` integer.
pub(crate) fn parse_rgb(raw: &str) -> Option<u32> {
    let hex = normalize_hex(raw)?;
    u32::from_str_radix(&hex, 16).ok()
}

pub(crate) fn get_color_hex(id: Id) -> Option<String> {
    store().read().ok()?.get(&id).cloned()
}

pub(crate) fn get_color_rgb(id: Id) -> Option<u32> {
    get_color_hex(id).and_then(|hex| parse_rgb(&hex))
}

pub(crate) fn set_color_hex(id: Id, raw: Option<&str>) -> Option<String> {
    let next = raw.and_then(normalize_hex);
    if let Ok(mut guard) = store().write() {
        match &next {
            Some(hex) => {
                guard.insert(id, hex.clone());
            }
            None => {
                guard.remove(&id);
            }
        }
        persist(&guard);
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_stores_custom_colors() {
        assert_eq!(normalize_hex(" #Af3 "), Some("aaff33".to_owned()));
        assert_eq!(normalize_hex("#123456"), Some("123456".to_owned()));
        assert_eq!(normalize_hex("zzzzzz"), None);

        let target = 998_877_665;
        assert_eq!(
            set_color_hex(target, Some("#FF8800")).as_deref(),
            Some("ff8800")
        );
        assert_eq!(get_color_rgb(target), Some(0xff8800));
        assert_eq!(set_color_hex(target, None), None);
        assert_eq!(get_color_rgb(target), None);
    }
}
