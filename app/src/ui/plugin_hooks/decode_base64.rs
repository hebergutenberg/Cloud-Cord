//! DecodeBase64 UI hook (`app/src/plugins/decode_base64.rs`):
//! opens a modal displaying Base64 strings decoded from a message, with per-item and Copy All buttons.

use super::super::modal::{self, Tone};
use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::decode_base64::{DecodedMatch, find_base64_strings};
use dc_state::Message;
use gpui::{AnyElement, ClipboardItem, Context, FontWeight, SharedString, div, prelude::*, px};
use std::cell::RefCell;

const ID: &str = "DecodeBase64";

struct OpenDialog {
    matches: Vec<DecodedMatch>,
}

thread_local! {
    static OPEN: RefCell<Option<OpenDialog>> = const { RefCell::new(None) };
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn right_click_primary_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "clickMethod").as_str() == Some("Right")
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn right_click_primary() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(right_click_primary_in)
}

pub(in crate::ui) fn close() -> bool {
    OPEN.with(|cell| cell.borrow_mut().take().is_some())
}

impl Root {
    /// Scans `message.content` for Base64 text and opens the decode modal (or shows a toast when none is found).
    pub(in crate::ui) fn open_decode_base64(&mut self, message: &Message, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let matches = find_base64_strings(&message.content);
        if matches.is_empty() {
            self.put_app_toast(
                "No Base64 encoded text found in this message.".to_owned(),
                false,
                cx,
            );
            return;
        }
        OPEN.with(|cell| {
            *cell.borrow_mut() = Some(OpenDialog { matches });
        });
        cx.notify();
    }

    /// Copies all decoded Base64 strings in `message.content` to the clipboard.
    pub(in crate::ui) fn copy_decode_base64(&mut self, message: &Message, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let matches = find_base64_strings(&message.content);
        if matches.is_empty() {
            self.put_app_toast(
                "No Base64 encoded text found in this message.".to_owned(),
                false,
                cx,
            );
            return;
        }
        let joined: String = matches
            .iter()
            .map(|m| m.decoded.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(joined));
        self.put_app_toast(
            format!("Copied {} decoded Base64 string(s).", matches.len()),
            true,
            cx,
        );
    }

    pub(in crate::ui) fn decode_base64_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !on() {
            OPEN.with(|cell| *cell.borrow_mut() = None);
            return None;
        }
        let matches = OPEN.with(|cell| cell.borrow().as_ref().map(|d| d.matches.clone()))?;
        let mut list = div()
            .id("decode-base64-scroll")
            .max_h(px(360.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.));
        for (idx, item) in matches.iter().enumerate() {
            let decoded = item.decoded.clone();
            list = list.child(
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(color("--text-muted"))
                                    .child(item.encoded.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("decode-b64-copy-{idx}")))
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(color("--control-secondary-border-default"))
                                    .bg(color("--control-secondary-background-default"))
                                    .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .child("Copy")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            decoded.clone(),
                                        ));
                                        this.put_app_toast(
                                            "Copied decoded Base64 text.".to_owned(),
                                            true,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(color("--text-strong"))
                            .child(item.decoded.clone()),
                    ),
            );
        }

        let joined: String = matches
            .iter()
            .map(|m| m.decoded.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let subtitle = format!("{} decoded Base64 string(s)", matches.len());
        Some(modal::render(
            modal::Spec {
                id: "decode-base64-modal",
                title: "Decoded Base64".into(),
                subtitle: Some(div().child(subtitle).into_any_element()),
                body: Some(list.into_any_element()),
                buttons: vec![
                    modal::button(
                        "decode-base64-copy-all",
                        "Copy All",
                        Tone::Secondary,
                        move |this, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(joined.clone()));
                            this.put_app_toast(
                                "Copied all decoded Base64 strings.".to_owned(),
                                true,
                                cx,
                            );
                        },
                    ),
                    modal::button("decode-base64-close", "Close", Tone::Primary, |_, _, cx| {
                        close();
                        cx.notify();
                    }),
                ],
                close: Box::new(|_, _, cx| {
                    close();
                    cx.notify();
                }),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_plugin_never_activates() {
        let mut state = State::default();
        assert!(!on_in(&state));
        assert!(!right_click_primary_in(&state));
        state.set_enabled(ID, true);
        assert!(!right_click_primary_in(&state));
        state.set_value(ID, "clickMethod", &serde_json::Value::from("Right"));
        assert!(right_click_primary_in(&state));
    }
}
