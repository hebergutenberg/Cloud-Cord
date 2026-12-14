//! StatusPresets (Equicord `src/equicordplugins/statusPresets`, GPL-3.0-or-later):
//! Keep button in Custom Status modal, Presets submenu in account status menu, and card preset list.

use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::status_presets::{
    StatusPreset, duration_label, keep_preset, presets, remove_preset,
};
use dc_proto::settings::CustomStatus;
use gpui::{
    AnyElement, BoxShadow, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, point, px,
};
use std::time::{SystemTime, UNIX_EPOCH};

const ID: &str = "StatusPresets";

pub(in crate::ui) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

/// Whether `StatusPresets` is active cleanly.
pub(in crate::ui) fn status_presets_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

impl Root {
    /// Saves the text + expiry currently in `custom_status` as a reusable preset.
    pub(in crate::ui) fn keep_status_preset(&mut self, cx: &mut Context<Self>) {
        if !status_presets_on() {
            return;
        }
        let Some(open) = self.custom_status.as_ref() else {
            return;
        };
        let text = open.input.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let clear_after_ms = open.clear.millis();
        crate::plugins::note(ID);
        if keep_preset(&text, clear_after_ms, "", 0).is_some() {
            self.show_success_toast("Saved status preset".to_owned(), cx);
        }
        cx.notify();
    }

    /// Applies `preset` immediately as the account's custom status.
    pub(in crate::ui) fn apply_status_preset(
        &mut self,
        preset: StatusPreset,
        cx: &mut Context<Self>,
    ) {
        if !status_presets_on() {
            return;
        }
        crate::plugins::note(ID);
        let now = now_ms();
        let custom = CustomStatus {
            text: preset.text,
            emoji_id: preset.emoji_id,
            emoji_name: preset.emoji_name,
            expires_at_ms: preset.clear_after_ms.map_or(0, |ms| now + ms),
        };
        let patch = self.stores.set_custom_status(Some(&custom), now);
        self.patch_settings(patch);
        self.refresh_own_presence();
        self.status_popout = None;
        cx.notify();
    }

    /// Floating submenu off the account status popout listing saved presets.
    pub(in crate::ui) fn status_presets_submenu(
        &self,
        menu_bg: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let saved = presets();
        let top = (self.viewport.1 - 320.).clamp(8., (self.viewport.1 - 240.).max(8.));
        let mut rows: Vec<AnyElement> = saved
            .into_iter()
            .enumerate()
            .map(|(idx, preset)| {
                let id_for_remove = preset.id.clone();
                let preset_apply = preset.clone();
                let sub = duration_label(preset.clear_after_ms);
                div()
                    .id(SharedString::from(format!("status-preset-row-{idx}")))
                    .min_h(px(36.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_status_preset(preset_apply.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-strong"))
                                    .child(preset.text),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(color("--text-muted"))
                                    .child(sub),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("status-preset-del-{idx}")))
                            .size(px(22.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(color("--background-mod-subtle")))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                remove_preset(&id_for_remove);
                                cx.stop_propagation();
                                cx.notify();
                            }))
                            .child(icon("close", 12., "--text-muted")),
                    )
                    .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            rows.push(
                div()
                    .px(px(8.))
                    .py(px(10.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(color("--text-muted"))
                    .child("No saved presets yet. Open Edit Custom Status and press Keep.")
                    .into_any_element(),
            );
        }
        div()
            .id("status-presets-submenu")
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .absolute()
            .left(px(591.))
            .top(px(top))
            .w(px(240.))
            .max_h(px(300.))
            .p(px(9.))
            .rounded(px(8.))
            .bg(menu_bg)
            .border_1()
            .border_color(color("--border-subtle"))
            .shadow(vec![BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.24),
                offset: point(px(0.), px(8.)),
                blur_radius: px(16.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(rows)
            .into_any_element()
    }

    /// Card section managing saved status presets directly inside Settings -> Plugins -> StatusPresets.
    pub(in crate::ui) fn status_presets_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let saved = presets();
        let rows: Vec<AnyElement> = saved
            .into_iter()
            .enumerate()
            .map(|(idx, preset)| {
                let remove_id = preset.id.clone();
                let preset_apply = preset.clone();
                let label = format!(
                    "{} ({})",
                    preset.text,
                    duration_label(preset.clear_after_ms)
                );
                div()
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
                            .text_color(color("--text-default"))
                            .child(label),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("card-preset-use-{idx}")))
                            .px(px(10.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(color("--control-secondary-background-default"))
                            .hover(|style| style.bg(color("--control-secondary-background-hover")))
                            .text_size(px(12.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--control-secondary-text-default"))
                            .child("Apply")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_status_preset(preset_apply.clone(), cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("card-preset-del-{idx}")))
                            .px(px(10.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .border_1()
                            .border_color(color("--control-secondary-border-default"))
                            .text_size(px(12.))
                            .text_color(color("--text-feedback-critical"))
                            .child("Delete")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                remove_preset(&remove_id);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Saved Status Presets"),
            )
            .when(rows.is_empty(), |col| {
                col.child(
                    div()
                        .text_size(px(13.))
                        .text_color(color("--text-muted"))
                        .child("No saved status presets yet. Use Keep inside Edit Custom Status."),
                )
            })
            .children(rows)
            .into_any_element()
    }
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_status_presets() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
