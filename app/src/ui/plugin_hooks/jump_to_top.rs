//! JumpToTop (Vencord `src/plugins/jumpToTop`, GPL-3.0-or-later):
//! adds a "Jump to Top" button in channel header toolbars (excluding forum posts).

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use dc_state::Id;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};

const ID: &str = "JumpToTop";

pub(super) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

impl Root {
    /// Header toolbar button for active DM or guild text/thread channels (hidden for forum posts).
    pub(in crate::ui) fn jump_to_top_toolbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.open_post_forum().is_some()
            || self
                .current_channel()
                .is_some_and(dc_state::Channel::is_forum)
        {
            return None;
        }
        let channel = self.channel?;
        self.jump_to_top_button(channel, cx)
    }

    /// Header toolbar button scrolling to the first message of `channel`, or `None` while off.
    pub(in crate::ui) fn jump_to_top_button(
        &self,
        channel: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
            return None;
        }
        crate::plugins::note(ID);
        let group = gpui::SharedString::from("header-jump-to-top");
        let button = div()
            .group(group.clone())
            .relative()
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_color(color("--text-muted"))
                    .group_hover(group, |style| {
                        style.text_color(color("--interactive-text-default"))
                    })
                    .child(icon("plugin_sort_up", 20., "--text-muted")),
            );
        Some(
            self.header_stop(
                self.with_tip(
                    "jump-to-top",
                    Tip::text("Jump to Top", Side::Bottom),
                    button,
                    cx,
                ),
                "jump-to-top",
                cx,
            )
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tip = None;
                this.jump_to_top(channel);
                cx.notify();
            }))
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_adds_no_jump_to_top_button() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
