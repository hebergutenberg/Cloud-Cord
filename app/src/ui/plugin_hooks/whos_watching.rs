//! WhosWatching (`src/equicordplugins/whosWatching`, GPL-3.0-or-later):
//! lists viewers watching your stream on icon hover and in a spectators panel under the stream card.

use super::super::{Root, avatar_source, color};
use crate::plugins::State;
use dc_state::Id;
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px};
use serde_json::Value;

const ID: &str = "WhosWatching";

pub(super) fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "showPanel") != Value::Bool(false))
}

pub(in crate::ui) fn show_panel() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn tooltip_text(stores: &dc_state::Stores, viewer_ids: &[Id]) -> Option<String> {
    show_panel()?;
    if viewer_ids.is_empty() {
        return Some("No spectators".to_owned());
    }
    let mut lines = vec![format!(
        "{} {}",
        viewer_ids.len(),
        if viewer_ids.len() == 1 {
            "Spectator"
        } else {
            "Spectators"
        }
    )];
    let mut missing = 0usize;
    for uid in viewer_ids {
        if let Some(user) = stores.users.get(uid) {
            lines.push(user.display_name().to_owned());
        } else {
            missing += 1;
        }
    }
    if missing > 0 {
        lines.push(format!("+{missing} more"));
    }
    Some(lines.join("\n"))
}

impl Root {
    pub(in crate::ui) fn whos_watching_panel(
        &self,
        viewer_ids: &[Id],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if show_panel() != Some(true) {
            return None;
        }
        let header = format!(
            "{} {}",
            viewer_ids.len(),
            if viewer_ids.len() == 1 {
                "Spectator"
            } else {
                "Spectators"
            }
        );
        let avatars: Vec<AnyElement> = viewer_ids
            .iter()
            .take(12)
            .enumerate()
            .filter_map(|(ix, &uid)| {
                let user = self.stores.users.get(&uid)?;
                let (key, url) = avatar_source(user);
                let image = self.images.get(&key).cloned();
                if image.is_none() {
                    self.want_image(key, url, cx);
                }
                Some(
                    div()
                        .id(SharedString::from(format!("whos-watching-avatar-{ix}")))
                        .size(px(20.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(color("--background-mod-normal"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_full_profile(uid, window, cx);
                        }))
                        .children(image.map(|image| img(image).size(px(20.)).rounded_full()))
                        .into_any_element(),
                )
            })
            .collect();
        let overflow = viewer_ids.len().saturating_sub(12);
        Some(
            div()
                .ml(px(-1.))
                .px(px(12.))
                .py(px(6.))
                .bg(color("--background-surface-high"))
                .border_b_1()
                .border_color(color("--background-mod-subtle"))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-muted"))
                        .child(header),
                )
                .child(if viewer_ids.is_empty() {
                    div()
                        .text_size(px(12.))
                        .text_color(color("--text-muted"))
                        .child("No spectators")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.))
                        .children(avatars)
                        .when(overflow > 0, |this| {
                            this.child(
                                div()
                                    .px(px(5.))
                                    .h(px(20.))
                                    .rounded_full()
                                    .bg(color("--background-mod-subtle"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.))
                                    .text_color(color("--text-default"))
                                    .child(format!("+{overflow}")),
                            )
                        })
                        .into_any_element()
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_show_panel_setting() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(true));
        state.set_value(ID, "showPanel", &json!(false));
        assert_eq!(read_in(&state), Some(false));
    }
}
