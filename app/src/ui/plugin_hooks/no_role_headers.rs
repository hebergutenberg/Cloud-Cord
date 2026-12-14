//! NoRoleHeaders UI hook (`src/equicordplugins/noRoleHeaders`):
//! hides section headers in the server member list while preserving row list alignment.

use crate::plugins::State;

const ID: &str = "NoRoleHeaders";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default() {
        let mut state = State::default();
        assert!(!on_in(&state));
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
