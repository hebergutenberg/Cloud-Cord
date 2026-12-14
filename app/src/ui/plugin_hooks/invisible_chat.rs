//! InvisibleChat (`src/equicordplugins/invisibleChat.desktop`, GPL-3.0-or-later):
//! composer encryption modal + indicator badge + hover/menu decrypt actions + decrypted accessory.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use super::super::{color, editor_style, icon};
use super::plugin_modal;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::invisible_chat::{decrypt, encrypt, has_hidden_message, iterate_passwords};
use crate::plugins::{self, State};
use dc_state::{Id, Message};
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;

const ID: &str = "InvisibleChat";

struct EncDialog {
    secret: Entity<Editor>,
    cover: Entity<Editor>,
    password: Entity<Editor>,
    no_cover: bool,
    _subs: [Subscription; 3],
}

struct DecDialog {
    message_id: Id,
    content: String,
    password: Entity<Editor>,
    error: Option<&'static str>,
    _sub: Subscription,
}

#[derive(Default)]
struct HookState {
    enc: Option<EncDialog>,
    dec: Option<DecDialog>,
    revealed: HashMap<Id, String>,
}

thread_local! {
    static STATE: RefCell<HookState> = RefCell::new(HookState::default());
}

fn read_in(state: &State) -> Option<String> {
    if !state.is_on(ID) {
        return None;
    }
    Some(
        state
            .value(ID, "savedPasswords")
            .as_str()
            .unwrap_or("password, Password")
            .to_owned(),
    )
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(read_in).is_some()
}

pub(in crate::ui) fn offers_decrypt(content: &str) -> bool {
    on() && has_hidden_message(content)
}

pub(in crate::ui) fn close_modals() -> bool {
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        let a = st.enc.take().is_some();
        let b = st.dec.take().is_some();
        a || b
    })
}

impl Root {
    pub(in crate::ui) fn invisible_chat_composer_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let btn = div()
            .id("invisible-chat-btn")
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(color("--background-mod-subtle")))
            .child(icon(
                "channel_private_lock",
                18.,
                "--interactive-icon-default",
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tip = None;
                this.open_invisible_encrypt_modal(cx);
            }));
        Some(
            self.with_tip(
                "invisible-chat-tip",
                Tip::text("Encrypt Message", Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn open_invisible_encrypt_modal(&mut self, cx: &mut Context<Self>) {
        let mk_editor =
            |placeholder: &'static str, initial: &'static str, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut e = Editor::new(editor_style(), cx);
                    e.set_single_line(true);
                    e.set_placeholder(placeholder.to_owned());
                    if !initial.is_empty() {
                        e.set_text(initial);
                    }
                    e
                })
            };
        let secret = mk_editor("Secret message...", "", cx);
        let cover = mk_editor("Cover message (2 or more words)", "", cx);
        let password = mk_editor("Password", "password", cx);
        let s1 = cx.subscribe(&secret, |_, _, ev: &EditorEvent, cx| {
            if matches!(ev, EditorEvent::Edited) {
                cx.notify();
            }
        });
        let s2 = cx.subscribe(&cover, |_, _, ev: &EditorEvent, cx| {
            if matches!(ev, EditorEvent::Edited) {
                cx.notify();
            }
        });
        let s3 = cx.subscribe(&password, |_, _, ev: &EditorEvent, cx| {
            if matches!(ev, EditorEvent::Edited) {
                cx.notify();
            }
        });
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.dec = None;
            st.enc = Some(EncDialog {
                secret,
                cover,
                password,
                no_cover: false,
                _subs: [s1, s2, s3],
            });
        });
        cx.notify();
    }

    pub(in crate::ui) fn invisible_chat_decrypt_or_prompt(
        &mut self,
        message_id: Id,
        content: String,
        cx: &mut Context<Self>,
    ) {
        let saved = plugins::with(read_in).unwrap_or_default();
        if let Some(secret) = iterate_passwords(&content, &saved) {
            STATE.with(|c| {
                c.borrow_mut().revealed.insert(message_id, secret);
            });
            cx.notify();
            return;
        }
        let password = cx.new(|cx| {
            let mut e = Editor::new(editor_style(), cx);
            e.set_single_line(true);
            e.set_text("password");
            e.set_placeholder("Password".to_owned());
            e
        });
        let sub = cx.subscribe(&password, |this, _, ev: &EditorEvent, cx| {
            if matches!(ev, EditorEvent::Submit(_)) {
                this.submit_invisible_decrypt(cx);
            } else if matches!(ev, EditorEvent::Cancel) {
                close_modals();
                cx.notify();
            }
        });
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.enc = None;
            st.dec = Some(DecDialog {
                message_id,
                content,
                password,
                error: None,
                _sub: sub,
            });
        });
        cx.notify();
    }

    fn submit_invisible_decrypt(&mut self, cx: &mut Context<Self>) {
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            let Some(dlg) = st.dec.as_mut() else {
                return;
            };
            let pw = dlg.password.read(cx).text().to_owned();
            if let Some(secret) = decrypt(&dlg.content, &pw) {
                let id = dlg.message_id;
                st.dec = None;
                st.revealed.insert(id, secret);
            } else {
                dlg.error = Some("Wrong password or corrupted hidden payload.");
            }
        });
        cx.notify();
    }

    pub(in crate::ui) fn invisible_chat_indicator(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !offers_decrypt(&message.content) {
            return None;
        }
        let msg_id = message.id;
        let content = message.content.clone();
        Some(
            self.with_tip(
                format!("ic-lock-{msg_id}"),
                Tip::body(
                    Body::Text("This message has a hidden message! (InvisibleChat)".into()),
                    Side::Top,
                ),
                div()
                    .id(SharedString::from(format!("ic-badge-{msg_id}")))
                    .ml(px(4.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .child(icon("channel_private_lock", 14., "--text-brand"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.invisible_chat_decrypt_or_prompt(msg_id, content.clone(), cx);
                    })),
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn invisible_chat_accessory(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let revealed = STATE.with(|c| c.borrow().revealed.get(&message.id).cloned())?;
        let msg_id = message.id;
        Some(
            div()
                .id(SharedString::from(format!("ic-revealed-{msg_id}")))
                .mt(px(4.))
                .p(px(10.))
                .max_w(px(480.))
                .rounded(px(8.))
                .bg(color("--background-surface-higher"))
                .border_l_4()
                .border_color(gpui::rgba(0x45f5f5ff))
                .flex()
                .flex_col()
                .gap(px(4.))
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
                                .child("Decrypted Message"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("ic-dismiss-{msg_id}")))
                                .text_size(px(11.))
                                .text_color(color("--text-link"))
                                .cursor_pointer()
                                .child("Hide")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    STATE.with(|c| {
                                        c.borrow_mut().revealed.remove(&msg_id);
                                    });
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(color("--text-default"))
                        .child(revealed),
                )
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn invisible_chat_modals(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        STATE.with(|c| {
            let st = c.borrow();
            if let Some(enc) = st.enc.as_ref() {
                let secret = enc.secret.clone();
                let cover = enc.cover.clone();
                let password = enc.password.clone();
                let no_cover = enc.no_cover;
                let secret_txt = secret.read(cx).text().to_owned();
                let cover_txt = cover.read(cx).text().to_owned();
                let can_send = !secret_txt.trim().is_empty()
                    && (no_cover || cover_txt.split_whitespace().count() >= 2);
                let field_box = |label: &'static str, ed: Entity<Editor>| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-muted"))
                                .child(label),
                        )
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(6.))
                                .bg(color("--input-background-default"))
                                .border_1()
                                .border_color(color("--input-border-default"))
                                .child(ed),
                        )
                };
                let card = plugin_modal::shell("ic-encrypt-modal", 400.)
                    .child(plugin_modal::header(
                        "Encrypt Message",
                        Some("Hide a secret payload inside zero-width Unicode markers".into()),
                        cx.listener(|_, _, _, cx| {
                            close_modals();
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .px(px(20.))
                            .pb(px(14.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(field_box("Secret", secret))
                            .child(field_box("Cover (2 or more words)", cover))
                            .child(field_box("Password", password))
                            .child(
                                div()
                                    .id("ic-no-cover-toggle")
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        STATE.with(|cell| {
                                            if let Some(d) = cell.borrow_mut().enc.as_mut() {
                                                d.no_cover = !d.no_cover;
                                            }
                                        });
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        if no_cover {
                                            "check_mark"
                                        } else {
                                            "circle_empty"
                                        },
                                        16.,
                                        "--text-strong",
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(color("--text-default"))
                                            .child("Don't use a Cover"),
                                    ),
                            ),
                    )
                    .child(plugin_modal::footer(vec![
                        plugin_modal::secondary_button(
                            "ic-enc-cancel",
                            "Cancel",
                            cx.listener(|_, _, _, cx| {
                                close_modals();
                                cx.notify();
                            }),
                        ),
                        plugin_modal::primary_button(
                            "ic-enc-insert",
                            "Insert",
                            cx.listener(move |this, _, _, cx| {
                                if !can_send {
                                    return;
                                }
                                let out = STATE.with(|cell| {
                                    let mut guard = cell.borrow_mut();
                                    let d = guard.enc.take()?;
                                    let sec = d.secret.read(cx).text().to_owned();
                                    let cov = d.cover.read(cx).text().to_owned();
                                    let pw = d.password.read(cx).text().to_owned();
                                    Some(encrypt(&sec, &pw, &cov, d.no_cover))
                                });
                                if let Some(text) = out {
                                    this.composer
                                        .update(cx, |composer, cx| composer.insert(&text, cx));
                                }
                                cx.notify();
                            }),
                        ),
                    ]));
                return Some(plugin_modal::backdrop(
                    "ic-enc-backdrop",
                    card,
                    cx.listener(|_, _, _, cx| {
                        close_modals();
                        cx.notify();
                    }),
                ));
            }
            if let Some(dec) = st.dec.as_ref() {
                let password = dec.password.clone();
                let err = dec.error;
                let card = plugin_modal::shell("ic-decrypt-modal", 360.)
                    .child(plugin_modal::header(
                        "Decrypt Message",
                        Some("Enter the password used to hide this secret".into()),
                        cx.listener(|_, _, _, cx| {
                            close_modals();
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .px(px(20.))
                            .pb(px(14.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(7.))
                                    .rounded(px(6.))
                                    .bg(color("--input-background-default"))
                                    .border_1()
                                    .border_color(color("--input-border-default"))
                                    .child(password),
                            )
                            .when_some(err, |col, msg| {
                                col.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-feedback-critical"))
                                        .child(msg),
                                )
                            }),
                    )
                    .child(plugin_modal::footer(vec![
                        plugin_modal::secondary_button(
                            "ic-dec-cancel",
                            "Cancel",
                            cx.listener(|_, _, _, cx| {
                                close_modals();
                                cx.notify();
                            }),
                        ),
                        plugin_modal::primary_button(
                            "ic-dec-ok",
                            "Decrypt",
                            cx.listener(|this, _, _, cx| {
                                this.submit_invisible_decrypt(cx);
                            }),
                        ),
                    ]));
                return Some(plugin_modal::backdrop(
                    "ic-dec-backdrop",
                    card,
                    cx.listener(|_, _, _, cx| {
                        close_modals();
                        cx.notify();
                    }),
                ));
            }
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_passwords() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state).as_deref(), Some("password, Password"));
    }
}
