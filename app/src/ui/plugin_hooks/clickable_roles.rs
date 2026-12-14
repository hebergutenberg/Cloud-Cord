//! ClickableRoles (`src/equicordplugins/clickableRoles`, GPL-3.0-or-later):
//! opens the role members popout when clicking role pills in profiles or role group headers in the member list.

use super::super::Root;
use crate::plugins::State;
use dc_state::Id;
use gpui::Context;

const ID: &str = "ClickableRoles";

pub(super) fn is_enabled_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(is_enabled_in)
}

impl Root {
    /// Opens the role members popout anchored to a recorded `tip_anchors` key if ClickableRoles is enabled.
    pub(in crate::ui) fn clickable_role_open(
        &mut self,
        role: Id,
        anchor_key: &str,
        cx: &mut Context<Self>,
    ) {
        if !is_enabled() {
            return;
        }
        let anchor = self
            .tip_anchors
            .borrow()
            .get(&gpui::SharedString::from(anchor_key.to_owned()))
            .copied();
        if let Some(anchor) = anchor {
            self.better_role_members(role, anchor, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_clickable_roles() {
        let mut state = State::default();
        assert!(!is_enabled_in(&state));
        state.set_enabled(ID, true);
        assert!(is_enabled_in(&state));
    }
}
