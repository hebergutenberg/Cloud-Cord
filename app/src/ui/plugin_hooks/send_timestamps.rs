//! SendTimestamps' chat bar button and Timestamp Picker (Vencord `src/plugins/sendTimestamps`, GPL-3.0-or-later). Not
//! part of the pinned client; the backticked-time shortcut is in `plugins/outgoing_text.rs`.
//!
//! The button (the calendar glyph at 1.2 times, tooltip "Insert Timestamp") opens the picker: a date and time field
//! (`datetime-local`, typed here as `YYYY-MM-DD HH:MM`; empty or unreadable is now), "Format" over a three-column grid
//! of the nine formats (`R t T d s S D f F`), each drawn as the stamp it makes, the chosen one primary (`f` at first),
//! and "Raw Markdown:" with the `<t:unix:format>` it makes. Copy puts it on the clipboard with "Copied to clipboard!";
//! Insert puts it and a space in the message box and closes the picker.

use super::super::modal::{self, Spec, Tone, button};
use super::super::tooltip::{Side, Tip};
use super::super::{Root, color};
use crate::editor::Editor;
use chrono::{Local, NaiveDateTime, TimeZone};
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px, svg,
};
use std::cell::RefCell;

/// `Formats`, in their order.
pub(super) const FORMATS: [char; 9] = ['R', 't', 'T', 'd', 's', 'S', 'D', 'f', 'F'];

struct Picker {
    input: Entity<Editor>,
    format: char,
}

thread_local! {
    static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

/// `new Date(value).getTime() || Date.now()`, in seconds: the typed local date and time, or now.
pub(super) fn time_of(typed: &str, now: i64) -> i64 {
    let typed = typed.trim().replace('T', " ");
    ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(&typed, format).ok())
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(now, |at| at.timestamp())
}

/// `formatTimestamp(time, format)`.
pub(super) fn markdown(time: i64, format: char) -> String {
    format!("<t:{time}:{format}>")
}

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("SendTimestamps")
}

impl Root {
    /// The chat bar button, while the plugin is on.
    pub(in crate::ui) fn send_timestamps_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let button = div()
            .id("send-timestamps-button")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(8.))
            .text_color(color("--interactive-text-default"))
            .hover(|style| {
                style
                    .text_color(color("--interactive-text-active"))
                    .bg(color("--interactive-background-selected"))
            })
            .child(
                svg()
                    .path("icons/plugin_send_timestamp.svg")
                    .size(px(24.))
                    .flex_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.send_timestamps_open(cx)));
        Some(
            self.with_tip(
                "send-timestamps",
                Tip::text("Insert Timestamp", Side::Top),
                button,
                cx,
            )
            .into_any_element(),
        )
    }

    fn send_timestamps_open(&mut self, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut editor = Editor::new(super::super::editor_style(), cx);
            editor.set_single_line(true);
            editor.set_placeholder("YYYY-MM-DD HH:MM".to_owned());
            editor
        });
        PICKER.with(|picker| *picker.borrow_mut() = Some(Picker { input, format: 'f' }));
        cx.notify();
    }

    /// The Timestamp Picker while it is open.
    pub(in crate::ui) fn send_timestamps_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (input, chosen) = PICKER.with(|picker| {
            picker
                .borrow()
                .as_ref()
                .map(|picker| (picker.input.clone(), picker.format))
        })?;
        if !on() {
            return None;
        }
        let time = time_of(input.read(cx).text(), chrono::Utc::now().timestamp());
        let formatted = markdown(time, chosen);
        let grid = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .children(FORMATS.iter().map(|format| {
                let format = *format;
                let primary = format == chosen;
                div()
                    .id(SharedString::from(format!(
                        "send-timestamps-format-{format}"
                    )))
                    .w(px(130.))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .cursor_pointer()
                    .text_size(px(14.))
                    .bg(color(if primary {
                        "--control-primary-background-default"
                    } else {
                        "--control-secondary-background-default"
                    }))
                    .text_color(color(if primary {
                        "--control-primary-text-default"
                    } else {
                        "--control-secondary-text-default"
                    }))
                    .child(super::super::format_timestamp(time, format))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        PICKER.with(|picker| {
                            if let Some(picker) = picker.borrow_mut().as_mut() {
                                picker.format = format;
                            }
                        });
                        cx.notify();
                    }))
            }));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .h(px(40.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--input-border-default"))
                    .bg(color("--input-background-default"))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w(px(0.)).child(input)),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Format"),
            )
            .child(grid)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Raw Markdown:")
                    .child(
                        div()
                            .px(px(4.))
                            .rounded(px(4.))
                            .bg(color("--background-code"))
                            .text_size(px(14.))
                            .font_family(super::super::MONO)
                            .child(formatted.clone()),
                    ),
            )
            .into_any_element();
        let copy = formatted.clone();
        let insert = formatted;
        Some(modal::render(
            Spec {
                id: "send-timestamps-picker",
                title: "Timestamp Picker".into(),
                subtitle: None,
                body: Some(body),
                buttons: vec![
                    button(
                        "send-timestamps-copy",
                        "Copy",
                        Tone::Secondary,
                        move |this, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            this.put_app_toast("Copied to clipboard!".to_owned(), true, cx);
                        },
                    ),
                    button(
                        "send-timestamps-insert",
                        "Insert",
                        Tone::Primary,
                        move |this, _, cx| {
                            let text = format!("{insert} ");
                            this.composer
                                .update(cx, |composer, cx| composer.insert(&text, cx));
                            PICKER.with(|picker| *picker.borrow_mut() = None);
                            cx.notify();
                        },
                    ),
                ],
                close: Box::new(|_, _, cx| {
                    PICKER.with(|picker| *picker.borrow_mut() = None);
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
    fn the_typed_time_or_now_makes_the_markdown() {
        let at = Local
            .with_ymd_and_hms(2026, 11, 28, 17, 59, 0)
            .unwrap()
            .timestamp();
        assert_eq!(time_of("2026-11-28 17:59", 5), at);
        assert_eq!(time_of("2026-11-28T17:59", 5), at);
        assert_eq!(time_of("", 5), 5);
        assert_eq!(time_of("tomorrow", 5), 5);
        assert_eq!(markdown(at, 'R'), format!("<t:{at}:R>"));
        assert_eq!(FORMATS.len(), 9);
    }
}
