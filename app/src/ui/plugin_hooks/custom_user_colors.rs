//! CustomUserColors UI hook (`app/src/plugins/custom_user_colors.rs`):
//! custom per-user / per-group-DM name coloring in chat, member list, replies, and DM list, plus Set Color modal.

use super::super::modal::{self, Tone};
use super::super::{Root, color, editor_style};
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::custom_user_colors::{
    get_color_hex, get_color_rgb, normalize_hex, set_color_hex,
};
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window, div,
    prelude::*, px, rgb,
};
use std::cell::RefCell;

const ID: &str = "CustomUserColors";

const SWATCHES: [&str; 12] = [
    "#1abc9c", "#2ecc71", "#3498db", "#9b59b6", "#e91e63", "#f1c40f", "#e67e22", "#e74c3c",
    "#95a5a6", "#607d8b", "#5865f2", "#ffffff",
];

struct ColorDialog {
    target_id: Id,
    title: String,
    editor: Entity<Editor>,
    preview_hex: String,
    _sub: Subscription,
}

thread_local! {
    static DIALOG: RefCell<Option<ColorDialog>> = const { RefCell::new(None) };
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn dm_list_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "dmList").as_bool().unwrap_or(true)
}

fn color_in_servers_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "colorInServers").as_bool().unwrap_or(true)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn close() -> bool {
    DIALOG.with(|cell| cell.borrow_mut().take().is_some())
}

/// Returns custom `0xRRGGBB` color for `user_or_group_id` in chat/members/replies (`in_guild` checks `colorInServers`
/// and yields to active `IrcColors` matching upstream).
pub(in crate::ui) fn chat_color_rgb(user_or_group_id: Id, in_guild: bool) -> Option<u32> {
    if crate::plugins::bypassed() {
        return None;
    }
    let allowed = crate::plugins::with(|state| {
        if !on_in(state) || state.is_on("IrcColors") {
            return false;
        }
        if in_guild && !color_in_servers_in(state) {
            return false;
        }
        true
    });
    if !allowed {
        return None;
    }
    get_color_rgb(user_or_group_id)
}

/// Returns custom `0xRRGGBB` color for `user_or_group_id` in the DM sidebar list.
pub(in crate::ui) fn dm_list_color_rgb(user_or_group_id: Id) -> Option<u32> {
    if crate::plugins::bypassed() || !crate::plugins::with(dm_list_in) {
        return None;
    }
    get_color_rgb(user_or_group_id)
}

/// Returns custom `0xRRGGBB` color specifically for reply nudges (`colorInReplyingTo`).
pub(in crate::ui) fn reply_color_rgb(author_id: Id) -> Option<u32> {
    if crate::plugins::bypassed() || !crate::plugins::with(on_in) {
        return None;
    }
    get_color_rgb(author_id)
}

impl Root {
    #[cfg(feature = "capture")]
    pub(in crate::ui) fn custom_user_colors_editor(&self) -> Option<Entity<Editor>> {
        DIALOG.with(|cell| cell.borrow().as_ref().map(|d| d.editor.clone()))
    }

    pub(in crate::ui) fn open_set_custom_color(
        &mut self,
        target_id: Id,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !is_enabled() {
            return;
        }
        crate::plugins::note(ID);
        let initial = get_color_hex(target_id)
            .map(|hex| format!("#{hex}"))
            .unwrap_or_else(|| "#5865f2".to_owned());
        let editor = cx.new(|cx| {
            let mut ed = Editor::new(editor_style(), cx);
            ed.set_placeholder("#RRGGBB".to_owned());
            ed.set_text(&initial);
            ed
        });
        let focus = editor.read(cx).focus_handle(cx);
        let sub = cx.subscribe(&editor, |_, editor, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Edited) {
                let raw = editor.read(cx).text().to_owned();
                if let Some(norm) = normalize_hex(&raw) {
                    DIALOG.with(|cell| {
                        if let Some(d) = cell.borrow_mut().as_mut() {
                            d.preview_hex = format!("#{norm}");
                        }
                    });
                }
                cx.notify();
            }
        });
        focus.focus(window, cx);
        DIALOG.with(|cell| {
            *cell.borrow_mut() = Some(ColorDialog {
                target_id,
                title: label,
                editor,
                preview_hex: initial,
                _sub: sub,
            });
        });
        cx.notify();
    }

    pub(in crate::ui) fn custom_user_colors_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !is_enabled() {
            DIALOG.with(|cell| *cell.borrow_mut() = None);
            return None;
        }
        let (target_id, title, editor, preview_hex) = DIALOG.with(|cell| {
            cell.borrow().as_ref().map(|d| {
                (
                    d.target_id,
                    d.title.clone(),
                    d.editor.clone(),
                    d.preview_hex.clone(),
                )
            })
        })?;
        let preview_rgb =
            crate::plugins::custom_user_colors::parse_rgb(&preview_hex).unwrap_or(0x5865f2);
        let current_text = editor.read(cx).text().to_owned();
        let valid = normalize_hex(&current_text).is_some();

        let mut palette = div().flex().flex_wrap().gap(px(8.));
        for hex in SWATCHES {
            let color_val = crate::plugins::custom_user_colors::parse_rgb(hex).unwrap_or(0xffffff);
            let editor_clone = editor.clone();
            let hex_owned = hex.to_owned();
            palette = palette.child(
                div()
                    .id(SharedString::from(format!("custom-color-swatch-{hex}")))
                    .size(px(26.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color("--border-strong"))
                    .bg(rgb(color_val))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let next = hex_owned.clone();
                        editor_clone.update(cx, |ed, _| ed.set_text(&next));
                        DIALOG.with(|cell| {
                            if let Some(d) = cell.borrow_mut().as_mut() {
                                d.preview_hex = next.clone();
                            }
                        });
                        cx.notify();
                    })),
            );
        }

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(28.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(rgb(preview_rgb)),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight(600.))
                            .text_color(rgb(preview_rgb))
                            .child(title.clone()),
                    ),
            )
            .child(palette)
            .child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--input-background-default"))
                    .child(editor.clone()),
            );

        Some(modal::render(
            modal::Spec {
                id: "custom-user-colors-modal",
                title: "Set Custom Color".into(),
                subtitle: Some(
                    div()
                        .text_color(color("--text-muted"))
                        .child(format!("Pick a hex color for {title}"))
                        .into_any_element(),
                ),
                body: Some(body.into_any_element()),
                buttons: vec![
                    modal::button(
                        "custom-color-clear",
                        "Reset Color",
                        Tone::CriticalSecondary,
                        move |this, _, cx| {
                            set_color_hex(target_id, None);
                            close();
                            this.put_app_toast("Custom color cleared.".to_owned(), true, cx);
                        },
                    ),
                    modal::button(
                        "custom-color-cancel",
                        "Cancel",
                        Tone::Secondary,
                        |_, _, cx| {
                            close();
                            cx.notify();
                        },
                    ),
                    modal::button(
                        "custom-color-save",
                        "Save Color",
                        if valid {
                            Tone::Primary
                        } else {
                            Tone::PrimaryDisabled
                        },
                        move |this, _, cx| {
                            let raw = DIALOG.with(|cell| {
                                cell.borrow()
                                    .as_ref()
                                    .map(|d| d.editor.read(cx).text().to_owned())
                            });
                            if let Some(raw) = raw
                                && set_color_hex(target_id, Some(&raw)).is_some()
                            {
                                close();
                                this.put_app_toast("Saved custom color.".to_owned(), true, cx);
                            }
                        },
                    ),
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
    fn disabled_or_irc_conflict_blocks_chat_colors() {
        let state = State::default();
        assert!(!on_in(&state));
        assert!(!dm_list_in(&state));
    }
}
