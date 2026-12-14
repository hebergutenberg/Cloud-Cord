//! FindReply UI hook (`src/equicordplugins/findReply`):
//! finds replies/pings after a message, jumps to the earliest one, and opens a navigator bar when multiple exist.

use super::super::{Root, color, icon};
use crate::plugins::State;
use dc_state::{Id, Message};
use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use std::cell::RefCell;

const ID: &str = "FindReply";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    enabled: bool,
    include_pings: bool,
    include_author: bool,
    hide_if_empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct NavigatorState {
    pub channel_id: Id,
    pub replies: Vec<Id>,
    pub index: usize,
}

thread_local! {
    static NAVIGATOR: RefCell<Option<NavigatorState>> = const { RefCell::new(None) };
}

fn options_in(state: &State) -> Options {
    if !state.is_on(ID) {
        return Options::default();
    }
    let pings = state.value(ID, "includePings");
    let author = state.value(ID, "includeAuthor");
    let hide = state.value(ID, "hideButtonIfNoReply");
    Options {
        enabled: true,
        include_pings: pings.as_bool().unwrap_or(false),
        include_author: author.as_bool().unwrap_or(false),
        hide_if_empty: hide.as_bool().unwrap_or(true),
    }
}

fn options() -> Options {
    if crate::plugins::bypassed() {
        return Options::default();
    }
    crate::plugins::with(options_in)
}

pub(in crate::ui) fn close() -> bool {
    NAVIGATOR.with(|cell| cell.borrow_mut().take().is_some())
}

/// Finds subsequent reply message IDs matching `target` according to `includePings` and `includeAuthor`.
pub(crate) fn find_reply_ids(
    messages: &[Message],
    target: &Message,
    include_pings: bool,
    include_author: bool,
) -> Vec<Id> {
    let mention_tag = format!("<@{}>", target.author.id);
    let mut found = Vec::new();
    for other in messages {
        if other.timestamp <= target.timestamp {
            continue;
        }
        let mut matched = other.reference_id == Some(target.id);
        if !matched && include_pings && other.content.contains(&mention_tag) {
            matched = true;
        }
        if !matched
            && include_author
            && let Some(ref_id) = other.reference_id
            && messages
                .iter()
                .find(|m| m.id == ref_id)
                .is_some_and(|replied| replied.author.id == target.author.id)
        {
            matched = true;
        }
        if matched && !found.contains(&other.id) {
            found.push(other.id);
        }
    }
    found
}

impl Root {
    pub(in crate::ui) fn find_reply_button_visible(&self, message: &Message) -> bool {
        let opts = options();
        if !opts.enabled || message.id == 0 {
            return false;
        }
        if !opts.hide_if_empty {
            return true;
        }
        let Some(messages) = self.stores.messages.get(&message.channel_id) else {
            return false;
        };
        !find_reply_ids(messages, message, opts.include_pings, opts.include_author).is_empty()
    }

    pub(in crate::ui) fn find_reply_jump(&mut self, message: &Message, cx: &mut Context<Self>) {
        let opts = options();
        if !opts.enabled {
            return;
        }
        crate::plugins::note(ID);
        let replies = self
            .stores
            .messages
            .get(&message.channel_id)
            .map(|list| find_reply_ids(list, message, opts.include_pings, opts.include_author))
            .unwrap_or_default();
        if let Some(&first) = replies.first() {
            if replies.len() > 1 {
                NAVIGATOR.with(|cell| {
                    *cell.borrow_mut() = Some(NavigatorState {
                        channel_id: message.channel_id,
                        replies: replies.clone(),
                        index: 0,
                    });
                });
            } else {
                close();
            }
            self.jump_to_message_id(message.channel_id, first, true, Some(message.id));
            cx.notify();
        } else {
            close();
            self.put_app_toast("Couldn't find a reply.".to_owned(), false, cx);
        }
    }

    fn step_reply_navigator(&mut self, delta: isize, cx: &mut Context<Self>) {
        let next = NAVIGATOR.with(|cell| {
            let mut guard = cell.borrow_mut();
            let nav = guard.as_mut()?;
            if nav.replies.is_empty() {
                return None;
            }
            let len = nav.replies.len() as isize;
            let next_ix = ((nav.index as isize + delta).rem_euclid(len)) as usize;
            nav.index = next_ix;
            Some((nav.channel_id, nav.replies[next_ix]))
        });
        if let Some((channel, message)) = next {
            self.jump_to_message_id(channel, message, true, None);
            cx.notify();
        }
    }

    pub(in crate::ui) fn find_reply_navigator_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let opts = options();
        if !opts.enabled {
            close();
            return None;
        }
        let state = NAVIGATOR.with(|cell| cell.borrow().clone())?;
        if self.channel != Some(state.channel_id) || state.replies.len() <= 1 {
            return None;
        }
        let total = state.replies.len();
        let current = state.index + 1;
        let current_msg = state.replies[state.index];
        let channel_id = state.channel_id;
        Some(
            div()
                .id("find-reply-navigator")
                .mb(px(6.))
                .px(px(12.))
                .py(px(6.))
                .rounded_t(px(8.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-surface-high"))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("menu_reply", 16., "--interactive-text-default"))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(format!("Replies ({current} / {total})")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("find-reply-prev")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .bg(color("--control-secondary-background-default"))
                                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(color("--text-default"))
                                .child("Prev")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.step_reply_navigator(-1, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("find-reply-next")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .bg(color("--control-secondary-background-default"))
                                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(color("--text-default"))
                                .child("Next")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.step_reply_navigator(1, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(SharedString::from("find-reply-jump"))
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .bg(color("--background-brand"))
                                .text_size(px(12.))
                                .text_color(color("--white"))
                                .cursor_pointer()
                                .child("Jump")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.jump_to_message_id(channel_id, current_msg, true, None);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("find-reply-close")
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child("Close")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    close();
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_msg(id: u64, author_id: u64, ts: &str, content: &str, ref_id: Option<u64>) -> Message {
        let mut value = json!({
            "id": id.to_string(),
            "channel_id": "10",
            "content": content,
            "timestamp": ts,
            "author": {"id": author_id.to_string(), "username": "u"},
        });
        if let Some(r) = ref_id {
            value["message_reference"] = json!({"message_id": r.to_string()});
        }
        Message::from_value(&value).unwrap()
    }

    #[test]
    fn finds_direct_ping_and_author_replies() {
        let root = make_msg(1, 100, "2026-01-01T00:00:00Z", "hi", None);
        let other = make_msg(2, 200, "2026-01-01T00:01:00Z", "ping <@100>", None);
        let direct = make_msg(3, 300, "2026-01-01T00:02:00Z", "reply", Some(1));
        let later_by_100 = make_msg(4, 100, "2026-01-01T00:03:00Z", "follow", None);
        let reply_to_author = make_msg(5, 400, "2026-01-01T00:04:00Z", "to u", Some(4));
        let list = [root.clone(), other, direct, later_by_100, reply_to_author];

        assert_eq!(find_reply_ids(&list, &root, false, false), vec![3]);
        assert_eq!(find_reply_ids(&list, &root, true, false), vec![2, 3]);
        assert_eq!(find_reply_ids(&list, &root, false, true), vec![3, 5]);
    }
}
