//! ToastNotifications (`src/equicordplugins/toastNotifications/index.tsx`, GPL-3.0-or-later):
//! configurable in-app message toast stack rendered in the selected viewport corner.

use super::super::Root;
use super::super::{color, icon};
use super::action_chip;
use crate::plugins::toast_notifications::{ToastPosition, parse_id_list};
use crate::plugins::{self, State};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::time::{Duration, Instant};

const ID: &str = "ToastNotifications";

#[derive(Clone, Debug)]
struct Cfg {
    position: ToastPosition,
    timeout_secs: f64,
    opacity_pct: f64,
    max_notifications: usize,
    disable_in_streamer: bool,
    respect_dnd: bool,
    direct_messages: bool,
    group_messages: bool,
    friend_server: bool,
    ignore_users: Vec<Id>,
    notify_for: Vec<Id>,
}

#[derive(Clone)]
struct ToastCard {
    seq: u64,
    title: String,
    body: String,
    avatar_key: Option<String>,
    channel_id: Option<Id>,
    guild_id: Option<Id>,
    created_at: Instant,
    duration: Duration,
}

#[derive(Default)]
struct ToastState {
    next_seq: u64,
    items: Vec<ToastCard>,
    ticking: bool,
}

thread_local! {
    static STATE: RefCell<ToastState> = RefCell::new(ToastState::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let pos_raw = state
        .value(ID, "position")
        .as_str()
        .unwrap_or("bottom-left")
        .to_owned();
    let timeout_secs = state
        .value(ID, "timeout")
        .as_f64()
        .unwrap_or(5.0)
        .clamp(1.0, 15.0);
    let opacity_pct = state
        .value(ID, "opacity")
        .as_f64()
        .unwrap_or(100.0)
        .clamp(10.0, 100.0);
    let max_notifications = state
        .value(ID, "maxNotifications")
        .as_f64()
        .unwrap_or(3.0)
        .clamp(1.0, 5.0) as usize;
    let ignore_users = parse_id_list(state.value(ID, "ignoreUsers").as_str().unwrap_or(""));
    let notify_for = parse_id_list(state.value(ID, "notifyFor").as_str().unwrap_or(""));
    Some(Cfg {
        position: ToastPosition::parse(&pos_raw),
        timeout_secs,
        opacity_pct,
        max_notifications,
        disable_in_streamer: flag("disableInStreamerMode"),
        respect_dnd: flag("respectDoNotDisturb"),
        direct_messages: flag("directMessages"),
        group_messages: flag("groupMessages"),
        friend_server: flag("friendServerNotifications"),
        ignore_users,
        notify_for,
    })
}

fn push_card(
    cfg: &Cfg,
    title: String,
    body: String,
    avatar_key: Option<String>,
    channel_id: Option<Id>,
    guild_id: Option<Id>,
    cx: &mut Context<Root>,
) {
    let needs_timer = STATE.with(|c| {
        let mut st = c.borrow_mut();
        st.next_seq += 1;
        let seq = st.next_seq;
        st.items.push(ToastCard {
            seq,
            title,
            body,
            avatar_key,
            channel_id,
            guild_id,
            created_at: Instant::now(),
            duration: Duration::from_secs_f64(cfg.timeout_secs),
        });
        while st.items.len() > cfg.max_notifications {
            st.items.remove(0);
        }
        if !st.ticking {
            st.ticking = true;
            true
        } else {
            false
        }
    });
    if needs_timer {
        let root = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep = root
                    .update(cx, |_, cx| {
                        let empty = STATE.with(|c| {
                            let mut st = c.borrow_mut();
                            let now = Instant::now();
                            st.items
                                .retain(|item| now.duration_since(item.created_at) < item.duration);
                            if st.items.is_empty() {
                                st.ticking = false;
                                true
                            } else {
                                false
                            }
                        });
                        cx.notify();
                        !empty
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }
    cx.notify();
}

impl Root {
    pub(in crate::ui) fn toast_notifications_on_message(
        &mut self,
        message: &Value,
        cx: &mut Context<Self>,
    ) {
        if plugins::bypassed() {
            return;
        }
        let Some(cfg) = plugins::with(read_in) else {
            return;
        };
        if cfg.disable_in_streamer && self.streamer_hides_personal() {
            return;
        }
        if cfg.respect_dnd && self.stores.status == "dnd" {
            return;
        }
        let Some(channel_id) = message["channel_id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok())
        else {
            return;
        };
        if self.channel == Some(channel_id) && self.notification_focused {
            return;
        }
        let Some(author) = dc_state::User::from_value(&message["author"]) else {
            return;
        };
        if self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == author.id)
        {
            return;
        }
        if cfg.ignore_users.contains(&author.id) {
            return;
        }
        let guild = self.stores.guilds.iter().find(|g| {
            g.channels.iter().any(|c| c.id == channel_id)
                || g.threads.iter().any(|t| t.id == channel_id)
        });
        let now = chrono::Utc::now();
        let allow = if let Some(g) = guild {
            let allowlisted = cfg.notify_for.contains(&channel_id);
            let friend_msg =
                cfg.friend_server && self.stores.relationships.get(&author.id) == Some(&1);
            let muted = self
                .stores
                .guild_settings
                .channel_muted(g.id, channel_id, now);
            let me_id = self.stores.current_user.as_ref().map(|u| u.id);
            let mentioned = me_id.is_some_and(|uid| {
                message["content"]
                    .as_str()
                    .is_some_and(|txt| txt.contains(&format!("<@{uid}>")))
            });
            allowlisted || (!muted && (friend_msg || mentioned))
        } else if let Some(dm) = self
            .stores
            .private_channels
            .iter()
            .find(|d| d.id == channel_id)
        {
            let is_group = dm.kind == 3;
            let allowed_kind = if is_group {
                cfg.group_messages
            } else {
                cfg.direct_messages
            };
            allowed_kind && !self.stores.guild_settings.channel_muted(0, channel_id, now)
        } else {
            false
        };
        if !allow {
            return;
        }
        let guild_id = guild.map(|g| g.id);
        let channel_label = guild
            .and_then(|g| {
                g.channels
                    .iter()
                    .find(|c| c.id == channel_id)
                    .map(|c| format!("{} (#{})", author.display_name(), c.name))
            })
            .unwrap_or_else(|| author.display_name().to_owned());
        let (avatar_key, avatar_url) = super::super::avatar_source(&author);
        self.request_image(avatar_key.clone(), avatar_url);
        let body = self.notification_body(message);
        let body = if body.trim().is_empty() {
            "Sent an attachment".to_owned()
        } else {
            body
        };
        push_card(
            &cfg,
            channel_label,
            body,
            Some(avatar_key),
            Some(channel_id),
            guild_id,
            cx,
        );
    }

    pub(in crate::ui) fn toast_notifications_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        let items: Vec<ToastCard> = STATE.with(|c| c.borrow().items.clone());
        if items.is_empty() {
            return None;
        }
        let alpha = (cfg.opacity_pct / 100.0) as f32;
        let container = div()
            .id("toast-notifications-stack")
            .w(px(320.))
            .flex()
            .flex_col()
            .gap(px(8.));
        let positioned = match cfg.position {
            ToastPosition::BottomLeft => container.absolute().left(px(16.)).bottom(px(16.)),
            ToastPosition::TopLeft => container.absolute().left(px(16.)).top(px(56.)),
            ToastPosition::TopRight => container.absolute().right(px(16.)).top(px(56.)),
            ToastPosition::BottomRight => container.absolute().right(px(16.)).bottom(px(16.)),
        };
        Some(
            positioned
                .children(items.into_iter().map(|card| {
                    let seq = card.seq;
                    let pic = card
                        .avatar_key
                        .as_ref()
                        .and_then(|k| self.images.get(k).cloned());
                    let channel = card.channel_id;
                    let guild = card.guild_id;
                    div()
                        .id(SharedString::from(format!("toast-notif-card-{seq}")))
                        .occlude()
                        .opacity(alpha)
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-higher"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .shadow(vec![super::super::shadow_high()])
                        .cursor_pointer()
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            STATE.with(|c| {
                                c.borrow_mut().items.retain(|it| it.seq != seq);
                            });
                            if let Some(ch) = channel {
                                if let Some(g) = guild {
                                    this.select(g, Some(ch));
                                } else {
                                    this.select_home(Some(ch));
                                }
                                this.request_images();
                            }
                            cx.notify();
                        }))
                        .when_some(pic, |row, p| {
                            row.child(img(p).size(px(32.)).rounded_full().flex_none())
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .truncate()
                                        .child(card.title),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-default"))
                                        .child(card.body),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("toast-notif-close-{seq}")))
                                .cursor_pointer()
                                .child(icon("close_small", 14., "--interactive-icon-default"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    STATE.with(|c| {
                                        c.borrow_mut().items.retain(|it| it.seq != seq);
                                    });
                                    cx.notify();
                                })),
                        )
                }))
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn toast_notifications_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .child(
                action_chip(
                    "toast-notif-example",
                    "Show Example Notification",
                    true,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(cfg) = plugins::with(read_in) else {
                        return;
                    };
                    let key = this.stores.current_user.as_ref().map(|u| {
                        let (k, _) = super::super::avatar_source(u);
                        k
                    });
                    push_card(
                        &cfg,
                        "Example Notification".to_owned(),
                        "This is an example toast notification!".to_owned(),
                        key,
                        None,
                        None,
                        cx,
                    );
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
        assert_eq!(cfg.position, ToastPosition::BottomLeft);
        assert_eq!(cfg.timeout_secs, 5.0);
        assert_eq!(cfg.opacity_pct, 100.0);
        assert_eq!(cfg.max_notifications, 3);
        assert!(cfg.disable_in_streamer);
        assert!(!cfg.respect_dnd);
        assert!(cfg.direct_messages && cfg.group_messages && cfg.friend_server);
    }
}
