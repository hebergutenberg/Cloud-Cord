//! ClientTheme (`src/plugins/clientTheme`, GPL-3.0-or-later):
//! applies the chosen hex tint color across Discord's background and surface theme tokens
//! (while native Client Themes preview is inactive) and adds presets + reset card UI.

use super::super::Root;
use super::super::color;
use super::super::settings::theme_mix_tokens;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::client_theme::{
    DEFAULT_COLOR, PRESETS, contrast_warning, hex_to_rgb, normalize_hex, prefers_light_base,
    tint_channel_color,
};
use dc_tokens::Theme;
use gpui::{
    AnyElement, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Rgba, StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px, rgba,
};
use std::cell::RefCell;

const ID: &str = "ClientTheme";

struct CardEditor {
    hex: Entity<Editor>,
    _sub: Subscription,
}

thread_local! {
    static CARD_EDITOR: RefCell<Option<CardEditor>> = const { RefCell::new(None) };
}

fn read_in(state: &State) -> Option<[u8; 3]> {
    if !state.is_on(ID) {
        return None;
    }
    let val = state.value(ID, "color");
    let raw = val.as_str().unwrap_or(DEFAULT_COLOR);
    hex_to_rgb(raw).or_else(|| hex_to_rgb(DEFAULT_COLOR))
}

pub(in crate::ui) fn active_tint() -> Option<[u8; 3]> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn mix_weight(name: &str, tint_is_light: bool, theme_is_light: bool) -> Option<f32> {
    let base_list = if theme_is_light {
        theme_mix_tokens::BASE_LIGHT
    } else {
        theme_mix_tokens::BASE_DARK
    };
    if base_list.binary_search(&name).is_ok() {
        let base_strength = match name {
            "--background-base-lowest" | "--app-frame-background" | "--home-background" => 0.56,
            "--background-base-lower" | "--channel-background-default" => 0.48,
            "--background-base-low" | "--chat-background" | "--chat-background-default" => 0.40,
            "--channeltextarea-background" => 0.44,
            "--modal-background" | "--modal-footer-background" | "--panel-bg" => 0.42,
            _ => 0.36,
        };
        let polarity_adjust = if tint_is_light == theme_is_light {
            1.0
        } else {
            0.72
        };
        return Some(base_strength * polarity_adjust);
    }
    let text_list = if theme_is_light {
        theme_mix_tokens::TEXT_LIGHT
    } else {
        theme_mix_tokens::TEXT_DARK
    };
    if text_list.binary_search(&name).is_ok() {
        return Some(0.18);
    }
    None
}

/// Resolves an overridden surface/accent color for `name`, or `None` when ClientTheme is off.
pub(in crate::ui) fn overlay(name: &str, theme: Theme) -> Option<Rgba> {
    let rgb = active_tint()?;
    let theme_is_light = theme == Theme::Light;
    let tint_is_light = prefers_light_base(rgb);
    let weight = mix_weight(name, tint_is_light, theme_is_light)?;
    let raw = rgba(theme.color(name));
    let mixed = tint_channel_color([raw.r, raw.g, raw.b, raw.a], rgb, weight);
    Some(Rgba {
        r: mixed[0],
        g: mixed[1],
        b: mixed[2],
        a: mixed[3],
    })
}

fn apply_hex(input: &str) {
    if let Some(norm) = normalize_hex(input) {
        crate::plugins::update(|state| {
            state.set_value(ID, "color", &serde_json::Value::String(norm));
        });
    }
}

impl Root {
    fn ensure_client_theme_editor(
        &self,
        current_hex: &str,
        cx: &mut Context<Self>,
    ) -> Entity<Editor> {
        CARD_EDITOR.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(existing) = slot.as_ref() {
                return existing.hex.clone();
            }
            let editor = cx.new(|cx| {
                let mut e = Editor::new(super::super::editor_style(), cx);
                e.set_text(current_hex);
                e.set_placeholder("313338".to_owned());
                e
            });
            let _sub = cx.subscribe(&editor, |_this, ed, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited | EditorEvent::Submit(_)) {
                    apply_hex(ed.read(cx).text());
                    cx.notify();
                }
            });
            *slot = Some(CardEditor {
                hex: editor.clone(),
                _sub,
            });
            editor
        })
    }

    pub(in crate::ui) fn client_theme_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = crate::plugins::with(|state| {
            state
                .value(ID, "color")
                .as_str()
                .and_then(normalize_hex)
                .unwrap_or_else(|| DEFAULT_COLOR.to_owned())
        });
        let editor = self.ensure_client_theme_editor(&current, cx);
        let rgb = hex_to_rgb(&current).unwrap_or([0x31, 0x33, 0x38]);
        let packed = (u32::from(rgb[0]) << 16) | (u32::from(rgb[1]) << 8) | u32::from(rgb[2]);
        let swatch: Hsla = rgba((packed << 8) | 0xff).into();
        let warning = contrast_warning(rgb, super::super::theme() == Theme::Light);

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(32.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(swatch),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(editor),
                    )
                    .child(
                        super::action_chip("client-theme-reset", "Reset Color", false, false)
                            .on_click(cx.listener(|_this, _, _, cx| {
                                apply_hex(DEFAULT_COLOR);
                                CARD_EDITOR.with(|cell| {
                                    if let Some(card) = cell.borrow().as_ref() {
                                        card.hex.update(cx, |ed, _| ed.set_text(DEFAULT_COLOR));
                                    }
                                });
                                cx.notify();
                            })),
                    ),
            )
            .when_some(warning, |this, msg| {
                this.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color("--text-feedback-warning"))
                        .child(msg),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(PRESETS.iter().map(|(label, hex)| {
                        let c = crate::plugins::client_theme::hex_to_u32(hex).unwrap_or(0x313338);
                        let active = current.eq_ignore_ascii_case(hex);
                        let target_hex = (*hex).to_owned();
                        div()
                            .id(gpui::SharedString::from(format!(
                                "client-theme-preset-{hex}"
                            )))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(8.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .bg(color(if active {
                                "--background-mod-strong"
                            } else {
                                "--background-mod-subtle"
                            }))
                            .hover(|s| s.bg(color("--background-mod-normal")))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                apply_hex(&target_hex);
                                CARD_EDITOR.with(|cell| {
                                    if let Some(card) = cell.borrow().as_ref() {
                                        card.hex.update(cx, |ed, _| ed.set_text(&target_hex));
                                    }
                                });
                                cx.notify();
                            }))
                            .child(div().size(px(14.)).rounded_full().bg(rgba((c << 8) | 0xff)))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-default"))
                                    .child(*label),
                            )
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_overlay_tint_follow_client_theme() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some([0x31, 0x33, 0x38]));
        state.set_value(ID, "color", &json!("5865F2"));
        assert_eq!(read_in(&state), Some([0x58, 0x65, 0xf2]));
    }
}
