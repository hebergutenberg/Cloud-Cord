//! SilenceUsers UI hook (`app/src/plugins/silence_users.rs`):
//! reads `mutedUserIds` and provides `Stores::silenced_author` check for unread mentions & notifications.

use crate::plugins::State;
use crate::plugins::silence_users::{is_user_silenced_in, toggle_muted_id_in};
use dc_state::Id;
use serde_json::Value;

const ID: &str = "SilenceUsers";

fn is_silenced_in(state: &State, author: Id) -> bool {
    if !state.is_on(ID) {
        return false;
    }
    let raw = state.value(ID, "mutedUserIds");
    is_user_silenced_in(raw.as_str().unwrap_or(""), author)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| state.is_on(ID))
}

/// Callback registered on `dc_state::Stores::silenced_author`.
pub(in crate::ui) fn is_silenced(author: Id) -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| is_silenced_in(state, author))
}

pub(in crate::ui) fn toggle_silenced(author: Id) {
    crate::plugins::note(ID);
    crate::plugins::update(|state| {
        let cur = state
            .value(ID, "mutedUserIds")
            .as_str()
            .unwrap_or("")
            .to_owned();
        let next = toggle_muted_id_in(&cur, author);
        state.set_value(ID, "mutedUserIds", &Value::String(next));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_muted_user_ids_only_when_enabled() {
        let mut state = State::default();
        state.set_value(ID, "mutedUserIds", &json!("10, 20"));
        assert!(!is_silenced_in(&state, 10));

        state.set_enabled(ID, true);
        assert!(is_silenced_in(&state, 10));
        assert!(is_silenced_in(&state, 20));
        assert!(!is_silenced_in(&state, 30));
    }
}
