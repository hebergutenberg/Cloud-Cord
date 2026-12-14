//! TalkInReverse UI hook (`app/src/plugins/talk_in_reverse.rs`):
//! composer toggle state and outgoing send hook reversing message text when toggled active.

use crate::plugins::State;
use crate::plugins::talk_in_reverse::reverse_message;
use std::cell::Cell;

const ID: &str = "TalkInReverse";

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

/// Returns `Some(is_active)` when `TalkInReverse` is enabled, else `None` (hides button).
pub(in crate::ui) fn button_state() -> Option<bool> {
    if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
        return None;
    }
    Some(ACTIVE.with(Cell::get))
}

pub(in crate::ui) fn toggle() {
    crate::plugins::note(ID);
    ACTIVE.with(|cell| cell.set(!cell.get()));
}

/// Applies `TalkInReverse` to outgoing messages when plugin is enabled and composer toggle is active.
pub(crate) fn talk_in_reverse_send(content: &str) -> String {
    if content.is_empty()
        || crate::plugins::bypassed()
        || !crate::plugins::with(on_in)
        || !ACTIVE.with(Cell::get)
    {
        return content.to_owned();
    }
    crate::plugins::note(ID);
    reverse_message(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_leaves_content_untouched() {
        let mut state = State::default();
        assert!(!on_in(&state));
        state.set_enabled(ID, true);
        assert!(on_in(&state));
        assert_eq!(reverse_message("abc"), "cba");
    }
}
