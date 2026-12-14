//! RecentDMSwitcher (Equicord `src/equicordplugins/recentDMSwitcher`, GPL-3.0-or-later):
//! persistent MRU direct-message channel list (`plugin-recent-dm-switcher`).

use dc_state::Id;
use serde_json::Value;
use std::cell::RefCell;

const STORE_KEY: &str = "plugin-recent-dm-switcher";

thread_local! {
    static HISTORY: RefCell<Option<Vec<Id>>> = const { RefCell::new(None) };
}

fn load() -> Vec<Id> {
    let Some(Value::Array(items)) = crate::storage::get(STORE_KEY) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<Id>().ok()))
        })
        .collect()
}

fn save(ids: &[Id]) {
    let arr: Vec<Value> = ids.iter().map(|id| Value::String(id.to_string())).collect();
    crate::storage::set(STORE_KEY, Value::Array(arr));
}

fn with_history<T>(f: impl FnOnce(&Vec<Id>) -> T) -> T {
    HISTORY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let list = guard.get_or_insert_with(load);
        f(list)
    })
}

fn edit_history(f: impl FnOnce(&mut Vec<Id>)) {
    HISTORY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let list = guard.get_or_insert_with(load);
        f(list);
        save(list);
    });
}

/// Promotes `channel_id` to the front of recent DM history, trimmed to `limit`.
pub(crate) fn push_front(channel_id: Id, limit: usize) {
    edit_history(|ids| {
        ids.retain(|id| *id != channel_id);
        ids.insert(0, channel_id);
        ids.truncate(limit.max(1));
    });
}

/// Returns stored recent DM channel IDs cleanly.
pub(crate) fn history() -> Vec<Id> {
    with_history(Clone::clone)
}

/// Clears the saved DM switching history.
pub(crate) fn clear() {
    edit_history(Vec::clear);
}

/// Filters and deduplicates a cycle snapshot starting from `current_dm` (if valid) followed by history.
pub(crate) fn sanitize_snapshot(
    current_dm: Option<Id>,
    stored: &[Id],
    limit: usize,
    is_valid_dm: impl Fn(Id) -> bool,
) -> Vec<Id> {
    let mut out = Vec::with_capacity(limit);
    let mut push_if_valid = |id: Id| {
        if out.len() < limit && !out.contains(&id) && is_valid_dm(id) {
            out.push(id);
        }
    };
    if let Some(current) = current_dm {
        push_if_valid(current);
    }
    for &id in stored {
        push_if_valid(id);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotes_deduplicates_and_bounds_dm_history() {
        let snap = sanitize_snapshot(Some(10), &[20, 10, 30, 99, 40], 3, |id| id != 99);
        assert_eq!(snap, vec![10, 20, 30]);

        clear();
        push_front(1, 5);
        push_front(2, 5);
        push_front(1, 5);
        assert_eq!(history(), vec![1, 2]);
        clear();
        assert!(history().is_empty());
    }
}
