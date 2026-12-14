//! OverrideForumDefaults UI hook (`src/plugins/overrideForumDefaults`):
//! overrides forum layout (List / Gallery) and sort order when opening a forum channel.

use crate::plugins::State;

const ID: &str = "OverrideForumDefaults";

fn defaults_in(state: &State) -> Option<(bool, u64)> {
    if !state.is_on(ID) {
        return None;
    }
    let layout = state.value(ID, "defaultLayout");
    let sort = state.value(ID, "defaultSortOrder");
    let gallery = layout.as_i64().unwrap_or(1) == 2;
    let sort_order = sort.as_i64().unwrap_or(0).max(0) as u64;
    Some((gallery, sort_order))
}

/// Returns `(gallery, sort_order)` when `OverrideForumDefaults` is enabled, else `None`.
pub(in crate::ui) fn forum_defaults() -> Option<(bool, u64)> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(defaults_in)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overrides_layout_and_sort_only_when_enabled() {
        let mut state = State::default();
        assert!(defaults_in(&state).is_none());

        state.set_enabled(ID, true);
        assert_eq!(defaults_in(&state), Some((false, 0)));

        state.set_value(ID, "defaultLayout", &json!(2));
        state.set_value(ID, "defaultSortOrder", &json!(1));
        assert_eq!(defaults_in(&state), Some((true, 1)));
    }
}
