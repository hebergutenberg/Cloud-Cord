//! NoProfileThemes (Vencord `src/plugins/noProfileThemes`, GPL-3.0-or-later):
//! strips custom Nitro profile themes on other users' profiles while keeping your own.

use crate::plugins::State;
use dc_state::Id;

const ID: &str = "NoProfileThemes";

fn blocks_in(state: &State, user: Id, me: Option<Id>) -> bool {
    state.is_on(ID) && Some(user) != me
}

/// Whether Nitro profile themes should be suppressed for `user` (`me` is the logged-in user ID).
pub(in crate::ui) fn blocks(user: Id, me: Option<Id>) -> bool {
    if crate::plugins::bypassed() {
        return false;
    }
    crate::plugins::with(|state| blocks_in(state, user, me))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_other_users_only_when_enabled() {
        let mut state = State::default();
        assert!(!blocks_in(&state, 2, Some(1)));
        state.set_enabled(ID, true);
        assert!(blocks_in(&state, 2, Some(1)));
        assert!(!blocks_in(&state, 1, Some(1)));
    }
}
