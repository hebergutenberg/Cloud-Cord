//! HomeTyping (`src/equicordplugins/homeTyping`, GPL-3.0-or-later):
//! replaces the Home rail button glyph with a typing indicator while a DM participant is typing.

use super::super::Root;
use crate::plugins::State;
use dc_state::Id;

const ID: &str = "HomeTyping";

pub(super) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn dm_is_typing(stores: &dc_state::Stores, me: Option<Id>) -> bool {
    let now = std::time::Instant::now();
    stores.private_channels.iter().any(|dm| {
        stores
            .typing_users(dm.id, now)
            .into_iter()
            .any(|user_id| Some(user_id) != me)
    })
}

impl Root {
    pub(in crate::ui) fn home_typing_active(&self) -> bool {
        if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
            return false;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        dm_is_typing(&self.stores, me)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_home_typing_indicator() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
