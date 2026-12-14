//! StickerBlocker UI hook (`app/src/plugins/sticker_blocker.rs`):
//! hides blocked stickers in messages with optional placeholder badge, ID info text, and Unblock button.

use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::sticker_blocker::{is_blocked_in, toggle_in};
use dc_state::Id;
use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use serde_json::Value;

const ID: &str = "StickerBlocker";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    enabled: bool,
    show_gif: bool,
    show_message: bool,
    show_button: bool,
    blocked_raw: String,
}

fn options_in(state: &State) -> Options {
    if !state.is_on(ID) {
        return Options::default();
    }
    let show_gif = state.value(ID, "showGif");
    let show_message = state.value(ID, "showMessage");
    let show_button = state.value(ID, "showButton");
    let blocked = state.value(ID, "blockedStickers");
    Options {
        enabled: true,
        show_gif: show_gif.as_bool().unwrap_or(true),
        show_message: show_message.as_bool().unwrap_or(false),
        show_button: show_button.as_bool().unwrap_or(true),
        blocked_raw: blocked.as_str().unwrap_or("").to_owned(),
    }
}

fn options() -> Options {
    if crate::plugins::bypassed() {
        return Options::default();
    }
    crate::plugins::with(options_in)
}

pub(in crate::ui) fn is_enabled() -> bool {
    options().enabled
}

pub(in crate::ui) fn is_sticker_blocked(sticker_id: Id) -> bool {
    let opts = options();
    opts.enabled && is_blocked_in(&opts.blocked_raw, sticker_id)
}

pub(in crate::ui) fn toggle_sticker_block(sticker_id: Id) {
    crate::plugins::note(ID);
    crate::plugins::update(|state| {
        let cur = state
            .value(ID, "blockedStickers")
            .as_str()
            .unwrap_or("")
            .to_owned();
        let next = toggle_in(&cur, sticker_id);
        state.set_value(ID, "blockedStickers", &Value::String(next));
    });
}

impl Root {
    pub(in crate::ui) fn blocked_sticker_card(
        &self,
        sticker_id: Id,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let opts = options();
        if !opts.enabled || !is_blocked_in(&opts.blocked_raw, sticker_id) {
            return None;
        }
        let mut card = div()
            .id(SharedString::from(format!("blocked-sticker-{sticker_id}")))
            .max_w(px(220.))
            .p(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-base-lower"))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.));
        if opts.show_gif {
            card = card.child(
                div()
                    .w(px(160.))
                    .h(px(72.))
                    .rounded(px(12.))
                    .bg(color("--background-surface-high"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(icon("circle_warning", 20., "--text-muted"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-muted"))
                            .child("Blocked Sticker"),
                    ),
            );
        }
        if opts.show_message {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(color("--text-default"))
                    .child(format!("Blocked Sticker. ID: {sticker_id}, NAME: {name}")),
            );
        }
        if opts.show_button {
            let label = if opts.show_message || name.is_empty() {
                "Unblock".to_owned()
            } else {
                format!("Unblock {name}")
            };
            card = card.child(
                div()
                    .id(SharedString::from(format!("unblock-sticker-{sticker_id}")))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(color("--control-critical-primary-background-default"))
                    .hover(|s| s.bg(color("--control-critical-primary-background-hover")))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--white"))
                    .child(label)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        toggle_sticker_block(sticker_id);
                        cx.notify();
                    })),
            );
        }
        Some(card.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_blocks_nothing() {
        let mut state = State::default();
        state.set_value(ID, "blockedStickers", &Value::from("55"));
        assert!(!options_in(&state).enabled);

        state.set_enabled(ID, true);
        let opts = options_in(&state);
        assert!(opts.enabled);
        assert!(is_blocked_in(&opts.blocked_raw, 55));
    }
}
