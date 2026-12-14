//! CharacterCounter (Vencord `src/plugins/characterCounter`, GPL-3.0-or-later): `count/max` at the bottom right of the
//! message box while it holds text, and `selected/` before it while text is selected in it. Not part of the pinned
//! client. (The original also asks that the box has focus; the box here keeps no selection without it.)
//!
//! `.vc-charCounter-counter`: 12px, 4px from the bottom and 11px from the right; with `colorEffects` the colour is
//! `--text-muted` under half the limit, `--yellow-330` under three quarters, `--orange-330` under nine tenths and
//! `--red-360` beyond, else `--primary-330`; the selected count is `--brand-500`. The limit is the account's.
//!
//! Waiting: the original's second patch removes the Nitro message-length upsell from the box, which belongs to the Nitro
//! surfaces another branch is changing; it is left as the client shows it.

use super::super::{Root, color};
use crate::plugins::State;
use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use serde_json::Value;

const ID: &str = "CharacterCounter";

/// `colorEffects` while the plugin is on.
pub(super) fn effects(state: &State) -> Option<bool> {
    state
        .is_on(ID)
        .then(|| state.value(ID, "colorEffects") == Value::Bool(true))
}

/// `getCounterColor(percentage)`.
pub(super) fn counter_color(percentage: f64, effects: bool) -> &'static str {
    if !effects {
        "--primary-330"
    } else if percentage < 50. {
        "--text-muted"
    } else if percentage < 75. {
        "--yellow-330"
    } else if percentage < 90. {
        "--orange-330"
    } else {
        "--red-360"
    }
}

impl Root {
    /// The counter, or nothing (plugin off, or the box is empty).
    pub(in crate::ui) fn character_counter(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if crate::plugins::bypassed() {
            return None;
        }
        let effects = crate::plugins::with(effects)?;
        let composer = self.composer.read(cx);
        // `text.length`: UTF-16 units, as the original counts.
        let length = composer.text().encode_utf16().count();
        if length == 0 {
            return None;
        }
        let max = self.max_message_length();
        let selected = composer.selected_text().encode_utf16().count();
        let color_name = counter_color(length as f64 / max as f64 * 100., effects);
        Some(
            div()
                .absolute()
                .bottom(px(4.))
                .right(px(11.))
                .flex()
                .text_size(px(12.))
                .text_color(color(color_name))
                .when(selected > 0, |counter| {
                    counter
                        .child(
                            div()
                                .text_color(color("--brand-500"))
                                .child(selected.to_string()),
                        )
                        .child("/")
                })
                .child(length.to_string())
                .child("/")
                .child(max.to_string())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_colour_follows_the_share_of_the_limit() {
        assert_eq!(effects(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(effects(&state), Some(true));
        state.set_value(ID, "colorEffects", &json!(false));
        assert_eq!(effects(&state), Some(false));
        assert_eq!(counter_color(10., true), "--text-muted");
        assert_eq!(counter_color(50., true), "--yellow-330");
        assert_eq!(counter_color(80., true), "--orange-330");
        assert_eq!(counter_color(95., true), "--red-360");
        assert_eq!(counter_color(95., false), "--primary-330");
    }
}
