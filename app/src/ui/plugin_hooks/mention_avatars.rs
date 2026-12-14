//! MentionAvatars (`src/plugins/mentionAvatars`, GPL-3.0-or-later):
//! renders user avatars and role icons inside chat mentions and optionally hides the leading `@`.

use crate::plugins::State;
use serde_json::Value;

const ID: &str = "MentionAvatars";

pub(super) fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "showAtSymbol") != Value::Bool(false))
}

/// `Some(show_at_symbol)` when MentionAvatars is enabled, `None` when disabled.
pub(in crate::ui) fn setting() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_at_symbol_setting() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(true));
        state.set_value(ID, "showAtSymbol", &json!(false));
        assert_eq!(read_in(&state), Some(false));
    }
}
