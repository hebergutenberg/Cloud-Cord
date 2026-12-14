//! UnreadCountBadge (`src/equicordplugins/unreadBadgeCount`, GPL-3.0-or-later):
//! tracks per-channel unread message counts and renders numeric unread pills in the channel list.

use super::super::color;
use crate::plugins::State;
use crate::plugins::unread_count_badge::{UnreadTracker, format_unread_badge};
use dc_state::Id;
use gpui::{Div, FontWeight, ParentElement, Styled, div, px};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "UnreadCountBadge";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub show_on_muted: bool,
    pub limit_99_plus: bool,
}

thread_local! {
    static TRACKER: RefCell<UnreadTracker> = RefCell::new(UnreadTracker::default());
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k| state.value(ID, k) == Value::Bool(true);
    Some(Settings {
        show_on_muted: flag("showOnMutedChannels"),
        limit_99_plus: flag("notificationCountLimit"),
    })
}

pub(in crate::ui) fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn dispatch_event(name: &str, data: &Value, stores: &dc_state::Stores) {
    let parse_id = |v: &Value| v.as_str().and_then(|s| s.parse::<Id>().ok());
    let me = stores.current_user.as_ref().map(|u| u.id);
    match name {
        "MESSAGE_CREATE" => {
            if let (Some(channel), Some(message)) =
                (parse_id(&data["channel_id"]), parse_id(&data["id"]))
            {
                let author = parse_id(&data["author"]["id"]);
                let flags = data["flags"].as_u64().unwrap_or(0);
                let silent = flags & (1 << 12) != 0;
                let acked = stores
                    .read_states
                    .states
                    .get(&channel)
                    .map_or(0, |s| s.acked);
                TRACKER.with(|t| {
                    t.borrow_mut().on_message_create(
                        channel,
                        message,
                        acked,
                        Some(author) == Some(me) || silent,
                    );
                });
            }
        }
        "MESSAGE_DELETE" => {
            if let (Some(channel), Some(message)) =
                (parse_id(&data["channel_id"]), parse_id(&data["id"]))
            {
                TRACKER.with(|t| t.borrow_mut().on_message_delete(channel, message));
            }
        }
        "MESSAGE_DELETE_BULK" => {
            if let Some(channel) = parse_id(&data["channel_id"]) {
                let ids: Vec<Id> = data["ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(parse_id)
                    .collect();
                TRACKER.with(|t| t.borrow_mut().on_message_delete_bulk(channel, &ids));
            }
        }
        "MESSAGE_ACK" => {
            if let Some(channel) = parse_id(&data["channel_id"]) {
                let acked = parse_id(&data["message_id"]).unwrap_or(0);
                TRACKER.with(|t| t.borrow_mut().on_ack(channel, acked));
            }
        }
        _ => {}
    }
}

pub(in crate::ui) fn on_local_ack(channel: Id, acked: Id) {
    TRACKER.with(|t| t.borrow_mut().on_ack(channel, acked));
}

pub(in crate::ui) fn unread_pill_for_channel(
    stores: &dc_state::Stores,
    guild_id: Option<Id>,
    channel_id: Id,
    muted: bool,
    mentions: u64,
) -> Option<Div> {
    if mentions > 0 {
        return None;
    }
    let cfg = current()?;
    if muted && !cfg.show_on_muted {
        return None;
    }
    let is_unread = stores.is_unread(channel_id);
    if !is_unread {
        return None;
    }
    let joined = guild_id
        .and_then(|gid| stores.guild(gid))
        .map_or(0, dc_state::Guild::joined_snowflake);
    let acked = stores.read_states.acked(channel_id, joined);
    let cached_ids = stores
        .messages
        .get(&channel_id)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|m| m.id);
    let count = TRACKER.with(|t| t.borrow().count(channel_id, acked, is_unread, cached_ids));
    let label = format_unread_badge(count, cfg.limit_99_plus)?;
    Some(render_pill(&label, muted))
}

fn render_pill(label: &str, muted: bool) -> Div {
    let width = if label.len() <= 1 {
        16.
    } else if label.len() == 2 {
        22.
    } else {
        28.
    };
    div()
        .min_w(px(width))
        .px(px(4.))
        .h(px(16.))
        .flex_none()
        .rounded_full()
        .bg(color(if muted {
            "--background-mod-strong"
        } else {
            "--background-brand"
        }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(FontWeight(700.))
        .text_color(color("--white"))
        .child(label.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_unread_count_badge() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(
            read_in(&state),
            Some(Settings {
                show_on_muted: false,
                limit_99_plus: false,
            })
        );
        state.set_value(ID, "showOnMutedChannels", &Value::Bool(true));
        state.set_value(ID, "notificationCountLimit", &Value::Bool(true));
        assert_eq!(
            read_in(&state),
            Some(Settings {
                show_on_muted: true,
                limit_99_plus: true,
            })
        );
    }
}
