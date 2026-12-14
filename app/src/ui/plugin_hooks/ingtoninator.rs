//! Ingtoninator (`src/equicordplugins/ingtoninator`, GPL-3.0-or-later):
//! suffixes `-ington` to one random eligible word on send and provides a composer toggle button.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::ingtoninator::transform_with;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;

const ID: &str = "Ingtoninator";

pub(super) fn read_in(state: &State) -> Option<(bool, bool)> {
    if !state.is_on(ID) {
        return None;
    }
    let show_icon = state.value(ID, "showIcon") != Value::Bool(false);
    let enabled = state.value(ID, "isEnabled") != Value::Bool(false);
    Some((show_icon, enabled))
}

pub(in crate::ui) fn button_state() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in).and_then(|(show, active)| show.then_some(active))
}

pub(in crate::ui) fn toggle() {
    crate::plugins::update(|state| {
        let next = state.value(ID, "isEnabled") == Value::Bool(false);
        state.set_value(ID, "isEnabled", &Value::Bool(next));
    });
}

impl Root {
    /// Chat bar toggle button for Ingtoninator, while enabled and `showIcon` is true.
    pub(in crate::ui) fn ingtoninator_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let active = button_state()?;
        let button = div()
            .id("ingtoninator-button")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(8.))
            .text_color(color(if active {
                "--status-positive"
            } else {
                "--interactive-text-default"
            }))
            .hover(|style| {
                style
                    .text_color(color("--interactive-text-active"))
                    .bg(color("--interactive-background-selected"))
            })
            .child(icon(
                "plugin_text",
                20.,
                if active {
                    "--status-positive"
                } else {
                    "--interactive-text-default"
                },
            ))
            .on_click(cx.listener(|_, _, _, cx| {
                toggle();
                cx.notify();
            }));
        Some(
            self.with_tip(
                "ingtoninator-toggle",
                Tip::text(
                    if active {
                        "Disable Ingtoninator"
                    } else {
                        "Enable Ingtoninator"
                    },
                    Side::Top,
                ),
                button,
                cx,
            )
            .into_any_element(),
        )
    }
}

pub(crate) fn ingtoninator_send(content: &str) -> String {
    if crate::plugins::bypassed() {
        return content.to_owned();
    }
    let active = crate::plugins::with(read_in).is_some_and(|(_, enabled)| enabled);
    if !active {
        return content.to_owned();
    }
    transform_with(content, |len| rand::random_range(0..len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_toggle_follow_ingtoninator() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some((true, true)));
        state.set_value(ID, "showIcon", &json!(false));
        state.set_value(ID, "isEnabled", &json!(false));
        assert_eq!(read_in(&state), Some((false, false)));
    }
}
