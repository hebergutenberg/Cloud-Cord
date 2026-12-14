//! NewPluginsManager (`src/equicordplugins/newPluginsManager/index.tsx`, GPL-3.0-or-later):
//! diffs current registry plugin IDs and setting keys against previously seen baselines.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KnownPluginsState {
    #[serde(default)]
    pub plugins: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NewPluginsDiff {
    pub new_plugins: BTreeSet<String>,
    pub new_settings: BTreeMap<String, Vec<String>>,
}

impl NewPluginsDiff {
    pub(crate) fn is_empty(&self) -> bool {
        self.new_plugins.is_empty() && self.new_settings.is_empty()
    }

    pub(crate) fn total_items(&self) -> usize {
        self.new_plugins.len()
            + self
                .new_settings
                .keys()
                .filter(|k| !self.new_plugins.contains(*k))
                .count()
    }
}

pub(crate) fn current_snapshot(defs: &[crate::plugins::Def]) -> KnownPluginsState {
    let mut map = BTreeMap::new();
    for def in defs {
        let keys: Vec<String> = def
            .settings
            .iter()
            .filter(|s| s.key != "enabled")
            .map(|s| s.key.to_owned())
            .collect();
        map.insert(def.id.to_owned(), keys);
    }
    KnownPluginsState { plugins: map }
}

pub(crate) fn compute_diff(
    current: &KnownPluginsState,
    known: &KnownPluginsState,
) -> NewPluginsDiff {
    let mut diff = NewPluginsDiff::default();
    for (id, keys) in &current.plugins {
        let Some(prev_keys) = known.plugins.get(id) else {
            diff.new_plugins.insert(id.clone());
            continue;
        };
        let added: Vec<String> = keys
            .iter()
            .filter(|k| !prev_keys.iter().any(|p| p == *k))
            .cloned()
            .collect();
        if !added.is_empty() {
            diff.new_settings.insert(id.clone(), added);
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_newly_added_plugins_and_settings() {
        let mut known = KnownPluginsState::default();
        known.plugins.insert("Alpha".into(), vec!["a".into()]);
        let mut current = KnownPluginsState::default();
        current
            .plugins
            .insert("Alpha".into(), vec!["a".into(), "b".into()]);
        current.plugins.insert("Beta".into(), vec!["x".into()]);

        let diff = compute_diff(&current, &known);
        assert!(diff.new_plugins.contains("Beta"));
        assert!(!diff.new_plugins.contains("Alpha"));
        assert_eq!(diff.new_settings["Alpha"], ["b"]);
        assert_eq!(diff.total_items(), 2);
    }
}
