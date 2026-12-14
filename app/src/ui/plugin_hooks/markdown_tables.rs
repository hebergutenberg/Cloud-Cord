//! MarkdownTables (`src/equicordplugins/markdownTables/index.tsx`, GPL-3.0-or-later):
//! renders GitHub-Flavored Markdown tables and loose pipe tables natively inside chat messages.

use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::markdown_tables::{Align, ParsedTable, Segment, has_table, parse_tables};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;

const ID: &str = "MarkdownTables";

thread_local! {
    static RAW_TABLES: RefCell<HashSet<(Id, usize)>> = RefCell::new(HashSet::new());
}

fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    let hide_toggle = state.value(ID, "hideToggle") == Value::Bool(true);
    Some(hide_toggle)
}

pub(in crate::ui) fn on_hide_toggle() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

impl Root {
    /// Splits `source` into Markdown slices and interactive tables when `MarkdownTables` is active.
    pub(in crate::ui) fn markdown_table_segments(
        &self,
        source: &str,
    ) -> Option<(Vec<Segment>, bool)> {
        let hide_toggle = on_hide_toggle()?;
        if !has_table(source) {
            return None;
        }
        crate::plugins::note(ID);
        Some((parse_tables(source), hide_toggle))
    }

    pub(in crate::ui) fn render_markdown_table(
        &self,
        message_id: Id,
        table_idx: usize,
        table: &ParsedTable,
        hide_toggle: bool,
        text_color: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let show_raw =
            !hide_toggle && RAW_TABLES.with(|set| set.borrow().contains(&(message_id, table_idx)));
        let header_toggle = (!hide_toggle).then(|| {
            let label = if show_raw { "Table" } else { "Raw" };
            div()
                .id(SharedString::from(format!(
                    "md-table-toggle-{message_id}-{table_idx}"
                )))
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(color("--background-surface-higher"))
                .border_1()
                .border_color(color("--border-subtle"))
                .cursor_pointer()
                .text_size(px(11.))
                .font_weight(FontWeight(600.))
                .text_color(color("--text-muted"))
                .hover(|s| s.text_color(color("--text-strong")))
                .child(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    RAW_TABLES.with(|set| {
                        let mut s = set.borrow_mut();
                        let k = (message_id, table_idx);
                        if !s.remove(&k) {
                            s.insert(k);
                        }
                    });
                    cx.notify();
                }))
        });

        if show_raw {
            return div()
                .my(px(4.))
                .p(px(8.))
                .rounded(px(6.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(6.))
                .when_some(header_toggle, |box_, btn| {
                    box_.child(div().flex().justify_end().child(btn))
                })
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(text_color)
                        .child(table.raw.clone()),
                )
                .into_any_element();
        }

        let col_count = table.headers.len().max(1);
        let align_cell = |align: Align, el: gpui::Div| match align {
            Align::Center => el.justify_center(),
            Align::Right => el.justify_end(),
            Align::Left | Align::None => el.justify_start(),
        };

        let header_row = div()
            .flex()
            .bg(color("--background-surface-higher"))
            .border_b_1()
            .border_color(color("--border-subtle"))
            .children(table.headers.iter().enumerate().map(|(ci, cell)| {
                let align = table.alignments.get(ci).copied().unwrap_or(Align::None);
                let cell_div = div()
                    .flex_1()
                    .min_w(px(60.))
                    .px(px(10.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .when(ci + 1 < col_count, |d| {
                        d.border_r_1().border_color(color("--border-subtle"))
                    })
                    .text_size(px(13.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--text-strong"))
                    .child(self.spans_edited(
                        &dc_markdown::inline(cell),
                        color("--text-strong").into(),
                        (message_id, 50_000 + table_idx as u32 * 500 + ci as u32),
                        &[],
                    ));
                align_cell(align, cell_div)
            }));

        let body_rows = table.rows.iter().enumerate().map(|(ri, row)| {
            let striped = ri % 2 == 1;
            div()
                .flex()
                .when(striped, |r| r.bg(color("--background-base-lower")))
                .when(ri + 1 < table.rows.len(), |r| {
                    r.border_b_1().border_color(color("--border-subtle"))
                })
                .children((0..col_count).map(|ci| {
                    let text = row.get(ci).map(String::as_str).unwrap_or("");
                    let align = table.alignments.get(ci).copied().unwrap_or(Align::None);
                    let cell_div = div()
                        .flex_1()
                        .min_w(px(60.))
                        .px(px(10.))
                        .py(px(5.))
                        .flex()
                        .items_center()
                        .when(ci + 1 < col_count, |d| {
                            d.border_r_1().border_color(color("--border-subtle"))
                        })
                        .text_size(px(13.))
                        .text_color(text_color)
                        .child(self.spans_edited(
                            &dc_markdown::inline(text),
                            text_color,
                            (
                                message_id,
                                55_000 + table_idx as u32 * 500 + (ri as u32 + 1) * 40 + ci as u32,
                            ),
                            &[],
                        ));
                    align_cell(align, cell_div)
                }))
        });

        div()
            .my(px(4.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .when_some(header_toggle, |box_, btn| {
                box_.child(div().flex().justify_end().child(btn))
            })
            .child(
                div()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .flex()
                    .flex_col()
                    .child(header_row)
                    .children(body_rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_on_reads_hide_toggle() {
        assert_eq!(read_in(&State::default()), None);
        let mut s = State::default();
        s.set_enabled(ID, true);
        assert_eq!(read_in(&s), Some(true));
        s.set_value(ID, "hideToggle", &Value::Bool(false));
        assert_eq!(read_in(&s), Some(false));
    }
}
