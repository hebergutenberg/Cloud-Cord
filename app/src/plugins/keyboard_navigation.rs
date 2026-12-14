//! KeyboardNavigation persistent hotkey storage and command palette filtering
//! (Equicord `src/equicordplugins/keyboardNavigation`, GPL-3.0-or-later).

use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex};

pub const ID: &str = "KeyboardNavigation";
const STORE_KEY: &str = "plugin-keyboard-navigation";
pub const VISIBLE_WINDOW: usize = 20;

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
struct Store {
    hotkey: Vec<String>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
        }
    }
}

static CACHE: LazyLock<Mutex<Store>> = LazyLock::new(|| {
    let loaded = crate::storage::get(STORE_KEY)
        .and_then(|v| serde_json::from_value::<Store>(v).ok())
        .filter(|s| !s.hotkey.is_empty())
        .unwrap_or_default();
    Mutex::new(loaded)
});

pub fn hotkey() -> Vec<String> {
    CACHE
        .lock()
        .map(|s| s.hotkey.clone())
        .unwrap_or_else(|_| default_hotkey())
}

pub fn set_hotkey(combo: Vec<String>) {
    if combo.is_empty() {
        return;
    }
    if let Ok(mut guard) = CACHE.lock() {
        guard.hotkey = combo;
        if let Ok(val) = serde_json::to_value(&*guard) {
            crate::storage::set(STORE_KEY, val);
        }
    }
}

pub fn reset_hotkey() {
    set_hotkey(default_hotkey());
}

pub fn hotkey_label(combo: &[String]) -> String {
    if combo.is_empty() {
        return "Unbound".to_owned();
    }
    combo
        .iter()
        .map(|part| match part.as_str() {
            "ctrl" | "control" => "Ctrl".to_owned(),
            "shift" => "Shift".to_owned(),
            "alt" => "Alt".to_owned(),
            "meta" | "win" | "cmd" => {
                if cfg!(target_os = "macos") {
                    "Cmd".to_owned()
                } else {
                    "Win".to_owned()
                }
            }
            other => other.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn matches_hotkey(
    combo: &[String],
    key: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> bool {
    if combo.is_empty() {
        return false;
    }
    let need_ctrl = combo.iter().any(|k| k == "ctrl" || k == "control");
    let need_shift = combo.iter().any(|k| k == "shift");
    let need_alt = combo.iter().any(|k| k == "alt");
    let need_meta = combo
        .iter()
        .any(|k| k == "meta" || k == "win" || k == "cmd");
    if ctrl != need_ctrl || shift != need_shift || alt != need_alt || meta != need_meta {
        return false;
    }
    let Some(trigger) = combo.iter().rfind(|k| {
        !matches!(
            k.as_str(),
            "ctrl" | "control" | "shift" | "alt" | "meta" | "win" | "cmd"
        )
    }) else {
        return false;
    };
    key.eq_ignore_ascii_case(trigger)
}

pub fn clamp_scroll_window(total: usize, current_start: usize, next_focus: usize) -> usize {
    if total <= VISIBLE_WINDOW {
        return 0;
    }
    let max_start = total - VISIBLE_WINDOW;
    if next_focus < current_start {
        next_focus
    } else if next_focus >= current_start + VISIBLE_WINDOW {
        (next_focus + 1 - VISIBLE_WINDOW).min(max_start)
    } else {
        current_start.min(max_start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_configured_hotkey_cleanly() {
        let combo = vec!["ctrl".to_owned(), "shift".to_owned(), "p".to_owned()];
        assert!(matches_hotkey(&combo, "P", true, true, false, false));
        assert!(!matches_hotkey(&combo, "p", true, false, false, false));
        assert!(!matches_hotkey(&combo, "k", true, true, false, false));
        assert_eq!(hotkey_label(&combo), "Ctrl+Shift+P");
    }

    #[test]
    fn clamps_20_row_window() {
        assert_eq!(clamp_scroll_window(10, 2, 5), 0);
        assert_eq!(clamp_scroll_window(35, 0, 22), 3);
        assert_eq!(clamp_scroll_window(35, 5, 2), 2);
    }
}
