//! Translate (`src/plugins/translate/index.tsx`, GPL-3.0-or-later):
//! multi-provider message translation (Google, DeepL, Kagi), language selector modal,
//! and composer auto-translate before sending.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use super::super::{color, icon};
use super::{action_chip, plugin_modal};
use crate::net::Request;
use crate::plugins::translate_ext::{LANGUAGES, TranslateService};
use crate::plugins::{self, State};
use dc_state::{Id, Message};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;

const ID: &str = "Translate";
const RX_PREFIX: &str = "plugin-vctrans-rx:";
const TX_PREFIX: &str = "plugin-vctrans-tx:";

#[derive(Clone, Debug)]
struct Cfg {
    received_input: String,
    received_output: String,
    sent_input: String,
    sent_output: String,
    service: TranslateService,
    deepl_key: String,
    kagi_session: String,
    auto_translate: bool,
    show_tooltip: bool,
}

#[derive(Default)]
struct TransState {
    next_tx: u64,
    pending_tx: HashMap<u64, String>,
    shown_rx: HashMap<Id, (String, String)>,
    channel: Option<Id>,
    modal_open: bool,
    picking_field: Option<&'static str>,
    auto_notice: Option<String>,
}

thread_local! {
    static STATE: RefCell<TransState> = RefCell::new(TransState::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let received_input = state
        .value(ID, "receivedInput")
        .as_str()
        .unwrap_or("auto")
        .to_owned();
    let received_output = state
        .value(ID, "receivedOutput")
        .as_str()
        .unwrap_or("en")
        .to_owned();
    let sent_input = state
        .value(ID, "sentInput")
        .as_str()
        .unwrap_or("auto")
        .to_owned();
    let sent_output = state
        .value(ID, "sentOutput")
        .as_str()
        .unwrap_or("en")
        .to_owned();
    let svc = state
        .value(ID, "service")
        .as_str()
        .unwrap_or("google")
        .to_owned();
    let deepl_key = state
        .value(ID, "deeplApiKey")
        .as_str()
        .unwrap_or("")
        .to_owned();
    let kagi_session = state
        .value(ID, "kagiSession")
        .as_str()
        .unwrap_or("")
        .to_owned();
    Some(Cfg {
        received_input,
        received_output,
        sent_input,
        sent_output,
        service: TranslateService::parse(&svc),
        deepl_key,
        kagi_session,
        auto_translate: flag("autoTranslate"),
        show_tooltip: flag("showAutoTranslateTooltip"),
    })
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(read_in).is_some()
}

pub(in crate::ui) fn offers_translate(content: &str) -> bool {
    !content.is_empty() && on()
}

pub(in crate::ui) fn close_modal() -> bool {
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        st.picking_field = None;
        if st.modal_open {
            st.modal_open = false;
            true
        } else {
            false
        }
    })
}

fn secret_for(cfg: &Cfg) -> String {
    match cfg.service {
        TranslateService::DeeplFree | TranslateService::DeeplPro => cfg.deepl_key.clone(),
        TranslateService::Kagi => cfg.kagi_session.clone(),
        TranslateService::Google => String::new(),
    }
}

fn lang_name(code: &str) -> &str {
    LANGUAGES
        .iter()
        .find(|(c, _)| c.eq_ignore_ascii_case(code))
        .map_or(code, |(_, name)| *name)
}

impl Root {
    pub(in crate::ui) fn translate_start_message(&mut self, message: Id, content: String) {
        if plugins::bypassed() {
            return;
        }
        let Some(cfg) = plugins::with(read_in) else {
            return;
        };
        if content.trim().is_empty() {
            return;
        }
        let _ = self.requests.send(Request::PluginTranslateExt {
            key: format!("{RX_PREFIX}{message}"),
            service: cfg.service,
            secret: secret_for(&cfg),
            source: cfg.received_input,
            target: cfg.received_output,
            text: content,
        });
    }

    pub(in crate::ui) fn translate_intercept_outgoing(
        &mut self,
        content: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if plugins::bypassed() {
            return false;
        }
        let Some(cfg) = plugins::with(read_in) else {
            return false;
        };
        if !cfg.auto_translate || content.trim().is_empty() {
            return false;
        }
        let seq = STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.next_tx += 1;
            let seq = st.next_tx;
            st.pending_tx.insert(seq, content.to_owned());
            seq
        });
        let _ = self.requests.send(Request::PluginTranslateExt {
            key: format!("{TX_PREFIX}{seq}"),
            service: cfg.service,
            secret: secret_for(&cfg),
            source: cfg.sent_input,
            target: cfg.sent_output,
            text: content.to_owned(),
        });
        if cfg.show_tooltip {
            STATE.with(|c| {
                c.borrow_mut().auto_notice = Some("Auto-translating outgoing message...".into());
            });
        }
        cx.notify();
        true
    }

    pub(in crate::ui) fn translate_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(msg_str) = key.strip_prefix(RX_PREFIX) {
            if let (Ok(id), Some(true), Some(text)) = (
                msg_str.parse::<Id>(),
                body["ok"].as_bool(),
                body["text"].as_str(),
            ) {
                let src = body["src"].as_str().unwrap_or("auto").to_owned();
                STATE.with(|c| {
                    c.borrow_mut().shown_rx.insert(id, (src, text.to_owned()));
                });
            } else if let Some(err) = body["error"].as_str() {
                self.put_app_toast(err.to_owned(), true, cx);
            }
            cx.notify();
            return true;
        }
        if let Some(seq_str) = key.strip_prefix(TX_PREFIX) {
            let seq = seq_str.parse::<u64>().unwrap_or(0);
            let fallback = STATE.with(|c| c.borrow_mut().pending_tx.remove(&seq));
            STATE.with(|c| c.borrow_mut().auto_notice = None);
            let out = if body["ok"].as_bool() == Some(true) {
                body["text"].as_str().map(str::to_owned).or(fallback)
            } else {
                if let Some(err) = body["error"].as_str() {
                    self.put_app_toast(err.to_owned(), true, cx);
                }
                fallback
            };
            if let Some(text) = out {
                self.send_bypass_warning(text);
            }
            cx.notify();
            return true;
        }
        false
    }

    pub(in crate::ui) fn translate_accessory(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            STATE.with(|c| c.borrow_mut().shown_rx.clear());
            return None;
        }
        let moved = STATE.with(|c| {
            let mut st = c.borrow_mut();
            if st.channel != self.channel {
                st.channel = self.channel;
                true
            } else {
                false
            }
        });
        if moved {
            STATE.with(|c| c.borrow_mut().shown_rx.clear());
        }
        let (src, text) = STATE.with(|c| c.borrow().shown_rx.get(&message.id).cloned())?;
        let id = message.id;
        Some(
            div()
                .id(SharedString::from(format!("vc-trans-acc-{id}")))
                .mt(px(4.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .child(icon("plugin_translate", 14., "--text-muted"))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(color("--text-muted"))
                        .child(text),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(color("--text-muted"))
                        .child(format!("(translated from {} — ", lang_name(&src))),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("vc-trans-dismiss-{id}")))
                        .text_size(px(11.))
                        .text_color(color("--text-link"))
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child("Dismiss")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            STATE.with(|c| {
                                c.borrow_mut().shown_rx.remove(&id);
                            });
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(color("--text-muted"))
                        .child(")"),
                )
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn translate_composer_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        let tip = STATE
            .with(|c| c.borrow().auto_notice.clone())
            .unwrap_or_else(|| {
                if cfg.auto_translate {
                    "Translate (Auto-Translate ON — Shift+Click or Right-Click to toggle)".into()
                } else {
                    "Translate Settings (Shift+Click or Right-Click to toggle Auto-Translate)"
                        .into()
                }
            });
        let btn = div()
            .id("vc-translate-composer-btn")
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(color("--background-mod-subtle")))
            .child(icon(
                "plugin_translate",
                18.,
                if cfg.auto_translate {
                    "--text-brand"
                } else {
                    "--interactive-icon-default"
                },
            ))
            .on_mouse_up(
                gpui::MouseButton::Right,
                cx.listener(|_, _, _, cx| {
                    plugins::update(|s| {
                        let cur = s.value(ID, "autoTranslate") == Value::Bool(true);
                        s.set_value(ID, "autoTranslate", &Value::Bool(!cur));
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                this.tip = None;
                if ev.modifiers().shift {
                    plugins::update(|s| {
                        let cur = s.value(ID, "autoTranslate") == Value::Bool(true);
                        s.set_value(ID, "autoTranslate", &Value::Bool(!cur));
                    });
                } else {
                    STATE.with(|c| c.borrow_mut().modal_open = true);
                }
                cx.notify();
            }));
        Some(
            self.with_tip(
                "vc-translate-composer-tip",
                Tip::body(Body::Text(tip.into()), Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn translate_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        let (open, picking) = STATE.with(|c| {
            let st = c.borrow();
            (st.modal_open, st.picking_field)
        });
        if !open {
            return None;
        }
        let rows: [(&'static str, &'static str, &str); 4] = [
            (
                "receivedInput",
                "Incoming Source Language",
                &cfg.received_input,
            ),
            (
                "receivedOutput",
                "Incoming Target Language",
                &cfg.received_output,
            ),
            ("sentInput", "Outgoing Source Language", &cfg.sent_input),
            ("sentOutput", "Outgoing Target Language", &cfg.sent_output),
        ];
        let mut body = div().px(px(20.)).pb(px(16.)).flex().flex_col().gap(px(10.));
        if let Some(field_key) = picking {
            let allow_auto = field_key.ends_with("Input");
            body = body
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-muted"))
                        .child(format!("Choose language for {field_key}:")),
                )
                .child(
                    div()
                        .id("vc-trans-lang-list")
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(
                            LANGUAGES
                                .iter()
                                .filter(|(code, _)| allow_auto || *code != "auto")
                                .map(|(code, label)| {
                                    let code_str = *code;
                                    div()
                                        .id(SharedString::from(format!("tr-lang-{code_str}")))
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .hover(|s| s.bg(color("--interactive-background-hover")))
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            plugins::update(|s| {
                                                s.set_value(ID, field_key, &Value::from(code_str));
                                            });
                                            STATE.with(|c| c.borrow_mut().picking_field = None);
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(color("--text-strong"))
                                                .child(*label),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(color("--text-muted"))
                                                .child(*code),
                                        )
                                }),
                        ),
                );
        } else {
            for (k, label, cur) in rows {
                body = body.child(
                    div()
                        .id(SharedString::from(format!("tr-row-{k}")))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-higher"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            STATE.with(|c| c.borrow_mut().picking_field = Some(k));
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(color("--text-strong"))
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-link"))
                                .child(format!("{} ({cur})", lang_name(cur))),
                        ),
                );
            }
            body = body.child(
                div()
                    .id("tr-auto-toggle")
                    .mt(px(4.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(color("--background-surface-higher"))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(|_, _, _, cx| {
                        plugins::update(|s| {
                            let cur = s.value(ID, "autoTranslate") == Value::Bool(true);
                            s.set_value(ID, "autoTranslate", &Value::Bool(!cur));
                        });
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-strong"))
                            .child("Auto-Translate Outgoing Messages"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight(700.))
                            .text_color(color(if cfg.auto_translate {
                                "--text-feedback-positive"
                            } else {
                                "--text-muted"
                            }))
                            .child(if cfg.auto_translate { "ON" } else { "OFF" }),
                    ),
            );
        }
        let card = plugin_modal::shell("translate-modal", 400.)
            .child(plugin_modal::header(
                "Translate",
                Some("Configure translation languages & auto-translate".into()),
                cx.listener(|_, _, _, cx| {
                    close_modal();
                    cx.notify();
                }),
            ))
            .child(body)
            .child(plugin_modal::footer(vec![plugin_modal::primary_button(
                "tr-done",
                if picking.is_some() { "Back" } else { "Done" },
                cx.listener(move |_, _, _, cx| {
                    if picking.is_some() {
                        STATE.with(|c| c.borrow_mut().picking_field = None);
                    } else {
                        close_modal();
                    }
                    cx.notify();
                }),
            )]));
        Some(plugin_modal::backdrop(
            "tr-modal-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                close_modal();
                cx.notify();
            }),
        ))
    }

    pub(in crate::ui) fn translate_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .child(
                action_chip(
                    "tr-open-modal",
                    "Customize Languages & Auto-Translate",
                    true,
                    false,
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    STATE.with(|c| c.borrow_mut().modal_open = true);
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
    fn off_by_default_and_reads_all_settings() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        let cfg = read_in(&state).expect("enabled");
        assert_eq!(cfg.received_input, "auto");
        assert_eq!(cfg.received_output, "en");
        assert_eq!(cfg.sent_input, "auto");
        assert_eq!(cfg.sent_output, "en");
        assert_eq!(cfg.service, TranslateService::Google);
        assert!(cfg.deepl_key.is_empty());
        assert!(cfg.kagi_session.is_empty());
        assert!(!cfg.auto_translate);
        assert!(cfg.show_tooltip);
    }
}
