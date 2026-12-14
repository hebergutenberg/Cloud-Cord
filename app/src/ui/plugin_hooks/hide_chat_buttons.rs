//! HideChatButtons UI hook (`src/equicordplugins/hideChatButtons`):
//! collapses composer right-side action buttons behind a toggle icon button.

use crate::plugins::State;
use std::cell::Cell;

const ID: &str = "HideChatButtons";

thread_local! {
    static OPEN: Cell<Option<bool>> = const { Cell::new(None) };
    static DEFAULT_SEEN: Cell<Option<bool>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct ButtonBarState {
    pub open: bool,
    pub tint_red: bool,
}

fn bar_state_in(state: &State) -> Option<ButtonBarState> {
    if !state.is_on(ID) {
        return None;
    }
    let color = state.value(ID, "color").as_bool().unwrap_or(false);
    let default_open = state.value(ID, "open").as_bool().unwrap_or(false);
    let open = OPEN.with(|cell| {
        let seen = DEFAULT_SEEN.with(|d| d.get());
        if seen != Some(default_open) {
            DEFAULT_SEEN.with(|d| d.set(Some(default_open)));
            cell.set(Some(default_open));
            default_open
        } else {
            cell.get().unwrap_or(default_open)
        }
    });
    Some(ButtonBarState {
        open,
        tint_red: color && open,
    })
}

/// Returns `Some(state)` when `HideChatButtons` is active, else `None` (buttons stay visible).
pub(in crate::ui) fn bar_state() -> Option<ButtonBarState> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(bar_state_in)
}

pub(in crate::ui) fn toggle() {
    crate::plugins::note(ID);
    let current = bar_state().is_some_and(|s| s.open);
    OPEN.with(|cell| cell.set(Some(!current)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_shows_all_buttons_and_on_respects_defaults() {
        let mut state = State::default();
        assert!(bar_state_in(&state).is_none());

        state.set_enabled(ID, true);
        let initial = bar_state_in(&state).unwrap();
        assert!(!initial.open);
        assert!(!initial.tint_red);
    }
}
