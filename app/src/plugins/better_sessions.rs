//! BetterSessions (`src/plugins/betterSessions/index.tsx`, GPL-3.0-or-later):
//! session label formatting, custom session names cache serialization, and unseen detection.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedSession {
    pub name: String,
    pub is_new: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionStoreData {
    #[serde(default)]
    pub by_account: BTreeMap<String, BTreeMap<String, SavedSession>>,
}

/// `getDefaultName` from `betterSessions/utils.ts`: `"<os> · <platform>"`.
pub(crate) fn default_session_name(os: &str, platform: &str) -> String {
    let os = os.trim();
    let platform = platform.trim();
    match (os.is_empty(), platform.is_empty()) {
        (true, true) => "Unknown Device".to_owned(),
        (false, true) => os.to_owned(),
        (true, false) => platform.to_owned(),
        (false, false) => format!("{os} \u{b7} {platform}"),
    }
}

pub(crate) fn display_session_name(custom_name: Option<&str>, os: &str, platform: &str) -> String {
    if let Some(custom) = custom_name.map(str::trim).filter(|s| !s.is_empty()) {
        format!("{custom}*")
    } else {
        default_session_name(os, platform)
    }
}

/// Platform badge color matching `GetOsColor`.
pub(crate) fn os_accent_rgb(os: &str) -> Option<u32> {
    match os {
        "Windows Mobile" | "Windows" => Some(0x0055_a6ef),
        "Linux" => Some(0x00cd_cd31),
        "Android" => Some(0x007b_c958),
        "Mac OS X" | "iOS" => None,
        "Horizon OS" => Some(0x0000_81fb),
        _ => Some(0x00f3_799a),
    }
}

/// Syncs incoming session hashes against `account_map`, returning newly discovered display names.
pub(crate) fn reconcile_sessions(
    account_map: &mut BTreeMap<String, SavedSession>,
    fetched: &[(String, String, String)],
) -> Vec<String> {
    let first_seed = account_map.is_empty();
    let mut newly_detected = Vec::new();
    for (hash, os, platform) in fetched {
        if hash.is_empty() {
            continue;
        }
        if let Some(existing) = account_map.get_mut(hash) {
            existing.is_new = false;
        } else {
            let mark_new = !first_seed;
            account_map.insert(
                hash.clone(),
                SavedSession {
                    name: String::new(),
                    is_new: mark_new,
                },
            );
            if mark_new {
                newly_detected.push(default_session_name(os, platform));
            }
        }
    }
    newly_detected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_name_gets_asterisk_and_new_sessions_trigger_only_after_seed() {
        assert_eq!(
            display_session_name(Some("Work Laptop"), "Windows", "Discord Client"),
            "Work Laptop*"
        );
        assert_eq!(
            display_session_name(None, "Linux", "Chrome"),
            "Linux \u{b7} Chrome"
        );
        let mut map = BTreeMap::new();
        let first = reconcile_sessions(
            &mut map,
            &[("h1".into(), "Windows".into(), "Discord Client".into())],
        );
        assert!(first.is_empty());
        let second = reconcile_sessions(
            &mut map,
            &[
                ("h1".into(), "Windows".into(), "Discord Client".into()),
                ("h2".into(), "iOS".into(), "Discord iOS".into()),
            ],
        );
        assert_eq!(second, ["iOS \u{b7} Discord iOS"]);
        assert!(map["h2"].is_new);
    }
}
