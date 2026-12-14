//! CommandPalette persistent hotkey, pinned commands, and frecency ranking
//! (Equicord `src/equicordplugins/commandPalette`, GPL-3.0-or-later).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex};

const STORE_KEY: &str = "plugin-command-palette";

pub fn default_hotkey() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        vec!["meta".into(), "shift".into(), "p".into()]
    }
    #[cfg(not(target_os = "macos"))]
    {
        vec!["ctrl".into(), "shift".into(), "p".into()]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PaletteStore {
    pub hotkey: Vec<String>,
    pub pinned: BTreeSet<String>,
    pub frecency: BTreeMap<String, u64>,
}

impl Default for PaletteStore {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
            pinned: BTreeSet::new(),
            frecency: BTreeMap::new(),
        }
    }
}

fn cache() -> &'static Mutex<PaletteStore> {
    static CACHE: LazyLock<Mutex<PaletteStore>> = LazyLock::new(|| {
        let loaded = crate::storage::get(STORE_KEY)
            .and_then(|v| serde_json::from_value::<PaletteStore>(v).ok())
            .filter(|s| !s.hotkey.is_empty())
            .unwrap_or_default();
        Mutex::new(loaded)
    });
    &CACHE
}

fn persist(store: &PaletteStore) {
    if let Ok(value) = serde_json::to_value(store) {
        crate::storage::set(STORE_KEY, value);
    }
}

pub fn hotkey() -> Vec<String> {
    cache()
        .lock()
        .map(|s| s.hotkey.clone())
        .unwrap_or_else(|_| default_hotkey())
}

pub fn set_hotkey(combo: Vec<String>) {
    if combo.is_empty() {
        return;
    }
    if let Ok(mut guard) = cache().lock() {
        guard.hotkey = combo;
        persist(&guard);
    }
}

pub fn is_pinned(id: &str) -> bool {
    cache()
        .lock()
        .map(|s| s.pinned.contains(id))
        .unwrap_or(false)
}

pub fn toggle_pin(id: &str) {
    if let Ok(mut guard) = cache().lock() {
        if !guard.pinned.remove(id) {
            guard.pinned.insert(id.to_owned());
        }
        persist(&guard);
    }
}

pub fn record_use(id: &str) {
    if let Ok(mut guard) = cache().lock() {
        let count = guard.frecency.entry(id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        persist(&guard);
    }
}

pub fn use_count(id: &str) -> u64 {
    cache()
        .lock()
        .map(|s| s.frecency.get(id).copied().unwrap_or(0))
        .unwrap_or(0)
}

pub fn format_combo(combo: &[String]) -> String {
    combo
        .iter()
        .map(|part| match part.as_str() {
            "ctrl" => "Ctrl".to_owned(),
            "shift" => "Shift".to_owned(),
            "alt" => "Alt".to_owned(),
            "meta" => "Cmd".to_owned(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Converts a gpui keystroke into a normalized combo when a non-modifier trigger key is pressed.
pub fn combo_from_keystroke(
    key: &str,
    control: bool,
    shift: bool,
    alt: bool,
    platform: bool,
) -> Option<Vec<String>> {
    let k = key.trim().to_ascii_lowercase();
    if k.is_empty()
        || matches!(
            k.as_str(),
            "control" | "shift" | "alt" | "meta" | "super" | "escape" | "enter"
        )
    {
        return None;
    }
    let mut combo = Vec::new();
    if control {
        combo.push("ctrl".into());
    }
    if alt {
        combo.push("alt".into());
    }
    if shift {
        combo.push("shift".into());
    }
    if platform {
        combo.push("meta".into());
    }
    if combo.is_empty() {
        return None;
    }
    combo.push(k);
    Some(combo)
}

/// Subsequence + word-prefix score for filtering palette actions.
pub fn match_score(query: &str, label: &str, category: &str, keywords: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let label_l = label.to_ascii_lowercase();
    let cat_l = category.to_ascii_lowercase();
    let kw_l = keywords.to_ascii_lowercase();
    if label_l.starts_with(&q) {
        return Some(300);
    }
    if label_l.contains(&q) {
        return Some(200);
    }
    if cat_l.contains(&q) || kw_l.contains(&q) {
        return Some(100);
    }
    let haystack = format!("{label_l} {cat_l} {kw_l}");
    let mut iter = haystack.chars();
    for qc in q.chars() {
        if !iter.any(|c| c == qc) {
            return None;
        }
    }
    Some(50)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combo_formatting_and_capture() {
        let combo = combo_from_keystroke("P", true, true, false, false).unwrap();
        assert_eq!(combo, vec!["ctrl", "shift", "p"]);
        assert_eq!(format_combo(&combo), "Ctrl+Shift+P");
        assert!(combo_from_keystroke("control", true, false, false, false).is_none());
        assert!(combo_from_keystroke("k", false, false, false, false).is_none());
    }

    #[test]
    fn scoring_ranks_exact_prefixes_highest() {
        assert_eq!(match_score("", "Open Settings", "Settings", ""), Some(0));
        let prefix = match_score("open", "Open Settings", "Settings", "").unwrap();
        let sub = match_score("set", "Open Settings", "Settings", "").unwrap();
        let kw = match_score("theme", "Appearance", "Settings", "dark light theme").unwrap();
        assert!(prefix > sub);
        assert!(sub > kw);
        assert!(match_score("zzzz", "Appearance", "Settings", "").is_none());
    }
}
