//! ServerSearch (Equicord `src/equicordplugins/serverSearch`, GPL-3.0-or-later):
//! renders a Quick Switcher search tile above the server list separator.

use super::super::motion::Transitions as _;
use super::super::tooltip::{Body, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};

const ID: &str = "ServerSearch";

pub(super) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

impl Root {
    /// Rail button opening the Quick Switcher when `ServerSearch` is enabled.
    pub(in crate::ui) fn server_search_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
            return None;
        }
        crate::plugins::note(ID);
        let tile = div()
            .id("server-search-tile")
            .flex_none()
            .size(px(40.))
            .rounded(px(12.))
            .bg(color("--background-mod-subtle"))
            .hover(|style| style.bg(color("--background-brand")))
            .rule(super::super::motion::Rule::CircleIconButton)
            .flex()
            .items_center()
            .justify_center()
            .child(icon("search", 20., "--text-default"));
        Some(
            self.with_tip(
                "server-search",
                Tip::rail(Body::Heading("Search".into())),
                tile,
                cx,
            )
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_quick_switcher(window, cx);
            }))
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_shows_no_server_search_button() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
