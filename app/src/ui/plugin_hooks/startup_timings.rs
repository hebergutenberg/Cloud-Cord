//! StartupTimings (`src/plugins/startupTimings/index.tsx`, GPL-3.0-or-later):
//! renders startup phase timings recorded in `app/src/start_trace.rs`.

use super::super::{Root, color};
use crate::plugins::startup_timings::build_rows;
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};

const ID: &str = "StartupTimings";

impl Root {
    pub(in crate::ui) fn startup_timings_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let _ = ID;
        let stages = crate::start_trace::snapshot();
        let rows = build_rows(&stages);
        let summary_text: String = rows
            .iter()
            .map(|r| {
                format!(
                    "{:.3}s (+{:.3}s)  {}",
                    r.since_start_ms as f64 / 1000.0,
                    r.delta_ms as f64 / 1000.0,
                    r.label
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(format!("Startup Phase Breakdown ({} phases)", rows.len())),
                    )
                    .child(
                        super::action_chip("startup-timings-copy", "Copy Report", false, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    summary_text.clone(),
                                ));
                                this.put_app_toast(
                                    "Copied startup timings to clipboard.".to_owned(),
                                    true,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .children(rows.into_iter().map(|r| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .text_size(px(12.))
                            .child(
                                div()
                                    .w(px(64.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(format!("{:.3}s", r.since_start_ms as f64 / 1000.0)),
                            )
                            .child(
                                div()
                                    .w(px(72.))
                                    .text_color(color("--text-muted"))
                                    .child(format!("+{}ms", r.delta_ms)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(color("--text-default"))
                                    .child(r.label),
                            )
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_timings_rows_from_start_trace() {
        crate::start_trace::mark("startup_timings_test_stage");
        let rows = build_rows(&crate::start_trace::snapshot());
        assert!(rows.iter().any(|r| r.stage == "startup_timings_test_stage"));
        let _ = ID;
    }
}
