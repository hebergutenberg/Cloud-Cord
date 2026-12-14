//! CustomTimestamps (Equicord `src/equicordplugins/customTimestamps`, GPL-3.0-or-later):
//! formats message header and tooltip timestamps with Moment.js templates (`plugin-custom-timestamps`).

use super::super::{Root, color};
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::custom_timestamps::{
    Formats, format_moment, formats, reset_formats, set_formats,
};
use chrono::{DateTime, Duration, Local};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, div, px,
};
use std::cell::RefCell;

const ID: &str = "CustomTimestamps";

#[derive(Default)]
struct CardState {
    editors: [Option<(Entity<Editor>, Subscription)>; 8],
}

thread_local! {
    static CARD: RefCell<CardState> = RefCell::new(CardState::default());
}

const FIELDS: [(&str, &str, &str); 8] = [
    (
        "cozyFormat",
        "Cozy mode",
        "Time format on messages in cozy mode",
    ),
    (
        "compactFormat",
        "Compact mode",
        "Time format on compact mode messages",
    ),
    (
        "tooltipFormat",
        "Tooltip",
        "Time format on message timestamp tooltips",
    ),
    (
        "ariaLabelFormat",
        "Aria label",
        "Time format on timestamp accessibility labels",
    ),
    ("sameDayFormat", "Same day", "[calendar] format for today"),
    (
        "lastDayFormat",
        "Last day",
        "[calendar] format for yesterday",
    ),
    (
        "lastWeekFormat",
        "Last week",
        "[calendar] format within the last week",
    ),
    (
        "sameElseFormat",
        "Older date",
        "[calendar] format for older dates",
    ),
];

pub(in crate::ui) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

/// Formats a message header timestamp when `CustomTimestamps` is active.
pub(in crate::ui) fn custom_header_time(
    local: DateTime<Local>,
    now: DateTime<Local>,
    compact: bool,
) -> Option<String> {
    if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
        return None;
    }
    crate::plugins::note(ID);
    let fmts = formats();
    let tmpl = if compact {
        &fmts.compact_format
    } else {
        &fmts.cozy_format
    };
    Some(format_moment(tmpl, local, now, &fmts))
}

/// Formats a message tooltip timestamp when `CustomTimestamps` is active.
pub(in crate::ui) fn custom_tooltip_time(
    local: DateTime<Local>,
    now: DateTime<Local>,
) -> Option<String> {
    if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
        return None;
    }
    crate::plugins::note(ID);
    let fmts = formats();
    Some(format_moment(&fmts.tooltip_format, local, now, &fmts))
}

fn read_field(fmts: &Formats, index: usize) -> &str {
    match index {
        0 => &fmts.cozy_format,
        1 => &fmts.compact_format,
        2 => &fmts.tooltip_format,
        3 => &fmts.aria_label_format,
        4 => &fmts.same_day_format,
        5 => &fmts.last_day_format,
        6 => &fmts.last_week_format,
        _ => &fmts.same_else_format,
    }
}

fn write_field(fmts: &mut Formats, index: usize, value: String) {
    match index {
        0 => fmts.cozy_format = value,
        1 => fmts.compact_format = value,
        2 => fmts.tooltip_format = value,
        3 => fmts.aria_label_format = value,
        4 => fmts.same_day_format = value,
        5 => fmts.last_day_format = value,
        6 => fmts.last_week_format = value,
        _ => fmts.same_else_format = value,
    }
}

fn format_editor(cx: &mut Context<Root>, index: usize, current: &str) -> Entity<Editor> {
    if let Some(editor) = CARD.with(|c| c.borrow().editors[index].as_ref().map(|(e, _)| e.clone()))
    {
        return editor;
    }
    let initial = current.to_owned();
    let editor = cx.new(|cx| {
        let mut style = super::super::editor_style();
        style.line_height = 20.;
        style.placeholder = "--input-placeholder-text-default".into();
        let mut ed = Editor::new(style, cx);
        ed.set_single_line(true);
        ed.set_text(&initial);
        ed
    });
    let ed_ref = editor.clone();
    let sub = cx.subscribe(&editor, move |_, _, event: &EditorEvent, cx| {
        if matches!(event, EditorEvent::Edited | EditorEvent::Submit(_)) {
            let text = ed_ref.read(cx).text().to_owned();
            let mut next = formats();
            write_field(&mut next, index, text);
            set_formats(next);
            cx.notify();
        }
    });
    CARD.with(|c| c.borrow_mut().editors[index] = Some((editor.clone(), sub)));
    editor
}

impl Root {
    /// Card section offering Moment.js format inputs, live previews, and a reset button.
    pub(in crate::ui) fn custom_timestamps_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let fmts = formats();
        let now = Local::now();
        let samples = [
            ("Today", now),
            ("Yesterday", now - Duration::days(1)),
            ("Last week", now - Duration::days(4)),
            ("Older", now - Duration::days(31)),
        ];
        let preview_rows: Vec<AnyElement> = samples
            .into_iter()
            .map(|(label, dt)| {
                let cozy = format_moment(&fmts.cozy_format, dt, now, &fmts);
                let tip = format_moment(&fmts.tooltip_format, dt, now, &fmts);
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(format!("{label}: {cozy}")),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(color("--text-muted"))
                            .child(tip),
                    )
                    .into_any_element()
            })
            .collect();

        let field_rows: Vec<AnyElement> = FIELDS
            .iter()
            .enumerate()
            .map(|(idx, (_, label, desc))| {
                let val = read_field(&fmts, idx);
                let editor = format_editor(cx, idx, val);
                let focus = gpui::Focusable::focus_handle(editor.read(cx), cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child(*label),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(*desc),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("custom-ts-field-{idx}")))
                            .min_h(px(36.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-base-lower"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                window.focus(&focus, cx);
                            }))
                            .child(editor),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Live Preview (supports Moment tokens plus [calendar] and [relative])"),
                    )
                    .children(preview_rows),
            )
            .children(field_rows)
            .child(
                div()
                    .id("custom-ts-reset")
                    .h(px(34.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(color("--control-secondary-background-default"))
                    .hover(|style| style.bg(color("--control-secondary-background-hover")))
                    .text_size(px(13.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--control-secondary-text-default"))
                    .child("Reset Formats to Defaults")
                    .on_click(cx.listener(|_, _, _, cx| {
                        let defaults = reset_formats();
                        CARD.with(|c| {
                            let borrow = c.borrow();
                            for (idx, slot) in borrow.editors.iter().enumerate() {
                                if let Some((editor, _)) = slot {
                                    let val = read_field(&defaults, idx).to_owned();
                                    editor.update(cx, |ed, _| ed.set_text(&val));
                                }
                            }
                        });
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_default_timestamps() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
