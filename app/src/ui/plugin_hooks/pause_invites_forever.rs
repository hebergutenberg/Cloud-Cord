//! PauseInvitesForever (`src/plugins/pauseInvitesForever`, GPL-3.0-or-later):
//! restores the indefinite Pause Invites action in the Security Actions modal.

use super::super::{Root, color};
use crate::net::Request;
use crate::plugins::State;
use dc_state::Id;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div,
};
use serde_json::json;

const ID: &str = "PauseInvitesForever";

pub(super) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

impl Root {
    pub(in crate::ui) fn pause_invites_forever_link(
        &self,
        guild_id: Id,
        invites_disabled: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if invites_disabled || !is_enabled() {
            return None;
        }
        Some(
            div()
                .id("pause-invites-indefinitely")
                .cursor_pointer()
                .text_color(color("--text-link"))
                .underline()
                .child("Pause Indefinitely.")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.disable_invites_forever(guild_id, cx);
                }))
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn disable_invites_forever(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        let Some(guild) = self.stores.guilds.iter_mut().find(|g| g.id == guild_id) else {
            return;
        };
        if !guild.features.iter().any(|f| f == "INVITES_DISABLED") {
            guild.features.push("INVITES_DISABLED".to_owned());
        }
        let features = guild.features.clone();
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::PATCH,
            route: format!("/guilds/{guild_id}"),
            body: Some(json!({ "features": features })),
        });
        self.security_actions_modal = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_hides_indefinite_invite_pause_link() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
