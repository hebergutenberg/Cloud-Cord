//! TextReplace (Vencord `src/plugins/textReplace`, GPL-3.0-or-later): outgoing and incoming message text
//! replacement, Rule Tester, invalid regex diagnostics, and rule JSON import/export. Not part of the pinned client.

use super::super::{Root, color};
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::text_replace::{
    Rule, Scope, apply_rules, compile_regex, export_rules_json, import_rules_json,
    is_exempt_channel, rules_from_value,
};
use dc_state::{Id, Message};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "TextReplace";

#[derive(Default)]
struct CardState {
    tester: Option<(Entity<Editor>, Subscription)>,
    status: Option<(bool, String)>,
}

thread_local! {
    static CARD: RefCell<CardState> = RefCell::new(CardState::default());
}

fn read_rules(state: &State) -> Option<(Vec<Rule>, Vec<Rule>)> {
    if !state.is_on(ID) {
        return None;
    }
    Some((
        rules_from_value(&state.value(ID, "stringRules")),
        rules_from_value(&state.value(ID, "regexRules")),
    ))
}

fn current_rules_unconditionally(state: &State) -> (Vec<Rule>, Vec<Rule>) {
    (
        rules_from_value(&state.value(ID, "stringRules")),
        rules_from_value(&state.value(ID, "regexRules")),
    )
}

/// Outgoing `onBeforeMessageSend` rewrite while TextReplace is on and the channel is not exempt.
pub(crate) fn text_replace_send(content: &str, channel: Option<Id>) -> String {
    if crate::plugins::bypassed() {
        return content.to_owned();
    }
    crate::plugins::with(|state| text_replace_send_in(state, content, channel))
        .unwrap_or_else(|| content.to_owned())
}

pub(super) fn text_replace_send_in(
    state: &State,
    content: &str,
    channel: Option<Id>,
) -> Option<String> {
    let (string_rules, regex_rules) = read_rules(state)?;
    if is_exempt_channel(channel) {
        return Some(content.to_owned());
    }
    Some(apply_rules(
        content,
        Scope::Mine,
        &string_rules,
        &regex_rules,
    ))
}

/// Incoming `modifyIncomingMessage` rewrite when rendering another user's message.
pub(super) fn text_replace_incoming_in(
    state: &State,
    content: &str,
    author: Id,
    me: Option<Id>,
) -> Option<String> {
    if content.is_empty() || me.is_none_or(|me| me == author) {
        return None;
    }
    let (string_rules, regex_rules) = read_rules(state)?;
    Some(apply_rules(
        content,
        Scope::Others,
        &string_rules,
        &regex_rules,
    ))
}

/// Inline validation error shown inside a `regexRules` row card when Rust's `regex` engine cannot compile `find`.
pub(in crate::ui) fn regex_rule_error(row: &Value) -> Option<String> {
    let find = row.get("find").and_then(Value::as_str).unwrap_or_default();
    if find.is_empty() {
        return None;
    }
    compile_regex(find).err()
}

impl Root {
    pub(in crate::ui) fn text_replace_incoming(&self, message: &Message) -> Option<String> {
        if crate::plugins::bypassed() || message.content.is_empty() {
            return None;
        }
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        crate::plugins::with(|state| {
            text_replace_incoming_in(state, &message.content, message.author.id, me)
        })
    }

    fn text_replace_tester(&self, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(editor) =
            CARD.with(|card| card.borrow().tester.as_ref().map(|(e, _)| e.clone()))
        {
            return editor;
        }
        let editor = cx.new(|cx| {
            let mut style = super::super::editor_style();
            style.line_height = 20.;
            style.placeholder = "--input-placeholder-text-default".into();
            let mut editor = Editor::new(style, cx);
            editor.set_single_line(true);
            editor.set_placeholder_message("Type a message to test rules on");
            editor
        });
        let sub = cx.subscribe(&editor, |_, _, _: &EditorEvent, cx| cx.notify());
        CARD.with(|card| {
            card.borrow_mut().tester = Some((editor.clone(), sub));
        });
        editor
    }

    /// The card's own section: Rule Tester (`TextReplaceTesting`) and Import/Export JSON (`TextReplaceImportExport`).
    pub(in crate::ui) fn text_replace_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let tester = self.text_replace_tester(cx);
        let focus = gpui::Focusable::focus_handle(tester.read(cx), cx);
        let sample = tester.read(cx).text().to_owned();
        let preview = if sample.is_empty() {
            String::new()
        } else {
            let (string_rules, regex_rules) = crate::plugins::with(current_rules_unconditionally);
            apply_rules(&sample, Scope::All, &string_rules, &regex_rules)
        };
        let status = CARD.with(|card| card.borrow().status.clone());
        let action_btn = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .flex_1()
                .h(px(36.))
                .px(px(14.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(color("--control-primary-background-default"))
                .hover(|style| style.bg(color("--control-primary-background-hover")))
                .text_size(px(14.))
                .font_weight(FontWeight(500.))
                .text_color(color("--white"))
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Rule Tester"),
                    )
                    .child(
                        div()
                            .min_h(px(38.))
                            .px(px(12.))
                            .py(px(9.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .cursor_text()
                            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                                window.focus(&focus, cx);
                            })
                            .child(tester),
                    )
                    .child(
                        div()
                            .min_h(px(38.))
                            .px(px(12.))
                            .py(px(9.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-base-low"))
                            .opacity(0.75)
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(if preview.is_empty() {
                                color("--input-placeholder-text-default")
                            } else {
                                color("--text-default")
                            })
                            .child(if preview.is_empty() {
                                "Message with rules applied".to_owned()
                            } else {
                                preview
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Import and Export"),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-subtle"))
                            .child(
                                "Export your rules as a JSON file or import rules to add them to your existing rules.",
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(action_btn("text-replace-export", "Export JSON").on_click(
                                cx.listener(|this, _, _, cx| this.text_replace_export(cx)),
                            ))
                            .child(action_btn("text-replace-import", "Import JSON").on_click(
                                cx.listener(|this, _, _, cx| this.text_replace_import(cx)),
                            )),
                    )
                    .when_some(status, |this, (ok, text)| {
                        this.child(
                            div()
                                .text_size(px(13.))
                                .text_color(color(if ok {
                                    "--status-positive"
                                } else {
                                    "--text-feedback-critical"
                                }))
                                .child(text),
                        )
                    }),
            )
            .into_any_element()
    }

    fn text_replace_export(&mut self, cx: &mut Context<Self>) {
        let directory = crate::storage::home_dir().unwrap_or_default();
        let bytes = crate::plugins::with(|state| {
            export_rules_json(
                &state.value(ID, "stringRules"),
                &state.value(ID, "regexRules"),
            )
        });
        let chosen = super::super::native_dialog::save_path(
            &directory,
            Some("textreplace-rules.json"),
            super::super::native_dialog::JSON_FILTERS,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let ok = cx
                .background_executor()
                .spawn(async move { std::fs::write(&path, bytes).is_ok() })
                .await;
            let _ = this.update(cx, |this, cx| {
                CARD.with(|card| {
                    card.borrow_mut().status = Some(if ok {
                        (true, "Rules exported successfully.".to_owned())
                    } else {
                        (false, "Could not export rules.".to_owned())
                    });
                });
                let _ = this;
                cx.notify();
            });
        })
        .detach();
    }

    fn text_replace_import(&mut self, cx: &mut Context<Self>) {
        let picked = super::super::native_dialog::open_paths(
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            },
            super::super::native_dialog::JSON_FILTERS,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let bytes = cx
                .background_executor()
                .spawn(async move { std::fs::read(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let outcome = match bytes {
                    Ok(bytes) => {
                        let mut outcome = Err(String::new());
                        crate::plugins::update(|state| {
                            outcome = import_rules_json(
                                &bytes,
                                &state.value(ID, "stringRules"),
                                &state.value(ID, "regexRules"),
                            )
                            .map(|(next_str, next_rx)| {
                                state.set_value(ID, "stringRules", &next_str);
                                state.set_value(ID, "regexRules", &next_rx);
                            });
                        });
                        outcome
                    }
                    Err(_) => Err("Could not read the selected file.".to_owned()),
                };
                CARD.with(|card| {
                    card.borrow_mut().status = Some(match outcome {
                        Ok(()) => (true, "Rules imported successfully.".to_owned()),
                        Err(err) => (false, err),
                    });
                });
                let _ = this;
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hooks_rewrite_only_when_on_and_respect_exempt_channels() {
        let off = State::default();
        assert_eq!(text_replace_send_in(&off, "brb", Some(1)), None);
        assert_eq!(text_replace_incoming_in(&off, "brb", 2, Some(1)), None);

        let mut on = State::default();
        on.set_enabled(ID, true);
        on.set_value(
            ID,
            "stringRules",
            &json!([
                {"find": "brb", "replace": "be right back", "scope": "myMessages"},
                {"find": "ty", "replace": "thank you", "scope": "othersMessages"}
            ]),
        );
        on.set_value(
            ID,
            "regexRules",
            &json!([{"find": "/foo/gi", "replace": "bar", "scope": "allMessages"}]),
        );

        assert_eq!(
            text_replace_send_in(&on, "brb FOO", Some(42)).as_deref(),
            Some("be right back bar")
        );
        // Exempt channel keeps outgoing text unchanged.
        assert_eq!(
            text_replace_send_in(
                &on,
                "brb FOO",
                Some(crate::plugins::text_replace::EXEMPT_CHANNEL_IDS[0]),
            )
            .as_deref(),
            Some("brb FOO")
        );
        // Incoming only runs on others' messages.
        assert_eq!(text_replace_incoming_in(&on, "ty", 1, Some(1)), None);
        assert_eq!(
            text_replace_incoming_in(&on, "ty foo", 2, Some(1)).as_deref(),
            Some("thank you bar")
        );
        // Error check on regex rule rows.
        assert!(regex_rule_error(&json!({"find": "(?=x)"})).is_some());
        assert!(regex_rule_error(&json!({"find": "/abc/i"})).is_none());
    }
}
