//! HideServers (Equicord `src/equicordplugins/hideServers`, GPL-3.0-or-later):
//! local store of hidden guild IDs and `folder-<id>` entries.

use dc_state::Id;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;

const STORAGE_KEY: &str = "plugin-hide-servers";

thread_local! {
    static HIDDEN: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
}

fn key_guild(id: Id) -> String {
    id.to_string()
}

fn key_folder(id: u64) -> String {
    format!("folder-{id}")
}

fn parse_hidden(value: &Value) -> BTreeSet<String> {
    let entries = value["hidden"]
        .as_array()
        .or_else(|| value.as_array())
        .into_iter()
        .flatten();
    entries
        .filter_map(|item| item.as_str().map(str::trim))
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

fn load_entries() -> BTreeSet<String> {
    if cfg!(test) {
        return BTreeSet::new();
    }
    crate::storage::get(STORAGE_KEY)
        .as_ref()
        .map(parse_hidden)
        .unwrap_or_default()
}

fn save_entries(entries: &BTreeSet<String>) {
    if cfg!(test) {
        return;
    }
    let array: Vec<Value> = entries.iter().cloned().map(Value::String).collect();
    crate::storage::set(STORAGE_KEY, json!({ "hidden": array }));
}

fn with_entries<R>(f: impl FnOnce(&BTreeSet<String>) -> R) -> R {
    HIDDEN.with(|cell| {
        let mut guard = cell.borrow_mut();
        let set = guard.get_or_insert_with(load_entries);
        f(set)
    })
}

fn edit_entries(f: impl FnOnce(&mut BTreeSet<String>)) {
    HIDDEN.with(|cell| {
        let mut guard = cell.borrow_mut();
        let set = guard.get_or_insert_with(load_entries);
        f(set);
        save_entries(set);
    });
}

/// Returns a sorted snapshot of all stored keys (`<guild_id>` and `folder-<id>`).
#[cfg(test)]
pub(crate) fn entries_snapshot() -> BTreeSet<String> {
    with_entries(Clone::clone)
}

/// Returns whether a guild (optionally belonging to `folder_id`) is hidden.
pub(crate) fn is_guild_hidden(guild: Id, folder_id: Option<u64>) -> bool {
    with_entries(|entries| {
        entries.contains(&key_guild(guild))
            || folder_id.is_some_and(|folder| entries.contains(&key_folder(folder)))
    })
}

/// Returns whether a folder header itself is hidden or every guild inside it is hidden.
pub(crate) fn is_folder_hidden(folder: u64, guilds: &[Id]) -> bool {
    with_entries(|entries| {
        entries.contains(&key_folder(folder))
            || (!guilds.is_empty() && guilds.iter().all(|id| entries.contains(&key_guild(*id))))
    })
}

/// Hides a single guild.
pub(crate) fn add_guild(guild: Id) {
    edit_entries(|entries| {
        entries.insert(key_guild(guild));
    });
}

/// Unhides a guild and removes any parent `folder-<id>` lock that kept it hidden.
pub(crate) fn remove_guild(guild: Id, folder_id: Option<u64>) {
    edit_entries(|entries| {
        entries.remove(&key_guild(guild));
        if let Some(folder) = folder_id {
            entries.remove(&key_folder(folder));
        }
    });
}

/// Hides a folder along with all of its member guilds.
pub(crate) fn add_folder(folder: u64, guilds: &[Id]) {
    edit_entries(|entries| {
        entries.insert(key_folder(folder));
        for guild in guilds {
            entries.insert(key_guild(*guild));
        }
    });
}

/// Clears all hidden servers and folders.
pub(crate) fn clear_all() {
    edit_entries(|entries| {
        entries.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_and_restores_guilds_and_folders() {
        clear_all();
        assert!(!is_guild_hidden(10, None));
        add_guild(10);
        assert!(is_guild_hidden(10, None));
        assert!(is_folder_hidden(99, &[10]));

        add_folder(7, &[20, 30]);
        assert!(is_folder_hidden(7, &[20, 30]));
        assert!(is_guild_hidden(20, Some(7)));
        assert!(is_guild_hidden(30, Some(7)));

        remove_guild(20, Some(7));
        assert!(!is_guild_hidden(20, Some(7)));
        assert!(is_guild_hidden(30, Some(7)));
        assert!(!is_folder_hidden(7, &[20, 30]));

        clear_all();
        assert!(entries_snapshot().is_empty());
    }
}
