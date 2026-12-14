//! ViewRaw UI hook (`app/src/plugins/view_raw.rs`):
//! displays and copies inspectable JSON for messages, channels, DMs, and guilds.

use super::super::context_menu::{Act, Entry, Row, Target};
use super::super::modal::{self, Tone};
use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::view_raw::{
    channel_value, dm_channel_value, format_json, guild_value, message_value,
};
use dc_state::{Channel, Guild, Id, Message, PrivateChannel};
use gpui::{AnyElement, ClipboardItem, Context, div, prelude::*, px};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "ViewRaw";

#[derive(Clone, Debug)]
struct OpenRawModal {
    title: String,
    json: String,
    content: Option<String>,
}

thread_local! {
    static OPEN: RefCell<Option<OpenRawModal>> = const { RefCell::new(None) };
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn right_click_primary_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "clickMethod").as_str() == Some("Right")
}

fn context_menu_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "messageContextMenu") == Value::Bool(true)
}

fn sort_keys_in(state: &State) -> bool {
    state.value(ID, "sortKeys") != Value::Bool(false)
}

fn strip_sensitive_in(state: &State) -> bool {
    state.value(ID, "stripSensitiveData") != Value::Bool(false)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn message_context_menu_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(context_menu_in)
}

pub(in crate::ui) fn right_click_primary() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(right_click_primary_in)
}

pub(in crate::ui) fn close() -> bool {
    OPEN.with(|cell| cell.borrow_mut().take().is_some())
}

fn formatted(value: Value) -> String {
    let sort_keys = crate::plugins::with(sort_keys_in);
    let strip = crate::plugins::with(strip_sensitive_in);
    format_json(value, sort_keys, strip)
}

impl Root {
    /// Opens the ViewRaw inspector modal for a message.
    pub(in crate::ui) fn open_view_raw_message(
        &mut self,
        message: &Message,
        guild_id: Option<Id>,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let json = formatted(message_value(message, guild_id));
        OPEN.with(|cell| {
            *cell.borrow_mut() = Some(OpenRawModal {
                title: format!("Message {} Raw JSON", message.id),
                json,
                content: (!message.content.is_empty()).then(|| message.content.clone()),
            });
        });
        cx.notify();
    }

    /// Opens the ViewRaw inspector modal for a guild channel.
    pub(in crate::ui) fn open_view_raw_channel(
        &mut self,
        channel: &Channel,
        guild_id: Option<Id>,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let json = formatted(channel_value(channel, guild_id));
        OPEN.with(|cell| {
            *cell.borrow_mut() = Some(OpenRawModal {
                title: format!("Channel #{} Raw JSON", channel.name),
                json,
                content: None,
            });
        });
        cx.notify();
    }

    /// Opens the ViewRaw inspector modal for a DM or group DM channel.
    pub(in crate::ui) fn open_view_raw_dm(
        &mut self,
        channel: &PrivateChannel,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let json = formatted(dm_channel_value(channel));
        OPEN.with(|cell| {
            *cell.borrow_mut() = Some(OpenRawModal {
                title: format!("DM {} Raw JSON", channel.id),
                json,
                content: None,
            });
        });
        cx.notify();
    }

    /// Opens the ViewRaw inspector modal for a server.
    pub(in crate::ui) fn open_view_raw_guild(&mut self, guild: &Guild, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let json = formatted(guild_value(guild));
        OPEN.with(|cell| {
            *cell.borrow_mut() = Some(OpenRawModal {
                title: format!("Server {} Raw JSON", guild.name),
                json,
                content: None,
            });
        });
        cx.notify();
    }

    /// Copies the raw message markdown text (or JSON when content is empty).
    pub(in crate::ui) fn copy_raw_message(
        &mut self,
        message: &Message,
        guild_id: Option<Id>,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let copied = if !message.content.is_empty() {
            message.content.clone()
        } else {
            formatted(message_value(message, guild_id))
        };
        cx.write_to_clipboard(ClipboardItem::new_string(copied));
        self.put_app_toast("Copied raw content to clipboard.".to_owned(), true, cx);
    }

    pub(in crate::ui) fn with_view_raw_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !on()
            || !matches!(
                target,
                Target::Guild(_) | Target::Channel(_) | Target::Dm(_)
            )
        {
            return items;
        }
        crate::plugins::note(ID);
        let row = Entry::Row(Row::new(Act::PluginViewRaw, "View Raw").icon("clips_copy"));
        let at = items
            .iter()
            .rposition(|entry| matches!(entry, Entry::Separator))
            .unwrap_or(items.len());
        items.insert(at, row);
        items
    }

    pub(in crate::ui) fn view_raw_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !on() {
            OPEN.with(|cell| *cell.borrow_mut() = None);
            return None;
        }
        let open = OPEN.with(|cell| cell.borrow().clone())?;
        let json_for_copy = open.json.clone();
        let mut buttons = vec![modal::button(
            "view-raw-copy-json",
            "Copy JSON",
            Tone::Secondary,
            move |this, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(json_for_copy.clone()));
                this.put_app_toast("Copied raw JSON.".to_owned(), true, cx);
            },
        )];
        if let Some(content) = open.content.clone() {
            buttons.push(modal::button(
                "view-raw-copy-content",
                "Copy Content",
                Tone::Secondary,
                move |this, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(content.clone()));
                    this.put_app_toast("Copied raw content.".to_owned(), true, cx);
                },
            ));
        }
        buttons.push(modal::button(
            "view-raw-close",
            "Close",
            Tone::Primary,
            |_, _, cx| {
                close();
                cx.notify();
            },
        ));

        let body = div()
            .id("view-raw-scroll")
            .max_h(px(380.))
            .overflow_y_scroll()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-base-lower"))
            .font_family("Consolas")
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(color("--text-default"))
            .child(open.json);

        Some(modal::render(
            modal::Spec {
                id: "view-raw-modal",
                title: open.title.into(),
                subtitle: None,
                body: Some(body.into_any_element()),
                buttons,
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
    fn defaults_follow_vencord_options() {
        let mut state = State::default();
        assert!(!on_in(&state));
        assert!(!context_menu_in(&state));
        assert!(!right_click_primary_in(&state));
        state.set_enabled(ID, true);
        assert!(sort_keys_in(&state));
        assert!(strip_sensitive_in(&state));
        state.set_value(ID, "clickMethod", &Value::from("Right"));
        state.set_value(ID, "messageContextMenu", &Value::Bool(true));
        assert!(right_click_primary_in(&state));
        assert!(context_menu_in(&state));
    }
}
