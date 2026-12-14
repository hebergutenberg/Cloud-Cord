//! ScheduledMessages (Equicord `src/equicordplugins/scheduledMessages`, GPL-3.0-or-later):
//! schedules outgoing messages for a delay or timestamp, shows phantom rows in chat, and dispatches on timer.

use super::super::modal::{self, Spec, Tone};
use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use super::action_chip;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::scheduled_messages::{
    ScheduledMessage, cancel, format_time_label, list_all, list_for_channel, parse_schedule_input,
    schedule, take_due,
};
use crate::plugins::{self, State};
use dc_state::Id;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder as _, px, svg,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "ScheduledMessages";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub max_messages_per_minute: u64,
    pub check_interval_seconds: u64,
    pub show_notifications: bool,
    pub show_phantom_messages: bool,
}

pub(in crate::ui) fn read_in(state: &State) -> Option<Settings> {
    if plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    let num = |value: Value, default: u64, min: u64, max: u64| -> u64 {
        match value {
            Value::Number(n) => n
                .as_u64()
                .or_else(|| n.as_f64().map(|f| f.round().max(0.) as u64))
                .unwrap_or(default)
                .clamp(min, max),
            _ => default,
        }
    };
    Some(Settings {
        max_messages_per_minute: num(state.value(ID, "maxMessagesPerMinute"), 3, 1, 5),
        check_interval_seconds: num(state.value(ID, "checkIntervalSeconds"), 10, 5, 60),
        show_notifications: state.value(ID, "showNotifications") != Value::Bool(false),
        show_phantom_messages: state.value(ID, "showPhantomMessages") != Value::Bool(false),
    })
}

pub(in crate::ui) fn on() -> bool {
    plugins::with(read_in).is_some()
}

struct ScheduleModal {
    channel_id: Id,
    content: String,
    input: Entity<Editor>,
    error: Option<String>,
    _sub: Subscription,
}

#[derive(Default)]
struct UiState {
    schedule_mode: bool,
    time_modal: Option<ScheduleModal>,
    view_open: bool,
    loop_started: bool,
}

thread_local! {
    static UI: RefCell<UiState> = RefCell::new(UiState::default());
}

pub(in crate::ui) fn is_open() -> bool {
    UI.with(|u| {
        let st = u.borrow();
        st.time_modal.is_some() || st.view_open
    })
}

pub(in crate::ui) fn close_modals() {
    UI.with(|u| {
        let mut st = u.borrow_mut();
        st.time_modal = None;
        st.view_open = false;
    });
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    UI.with(|u| {
        u.borrow()
            .time_modal
            .as_ref()
            .map(|m| vec![m.input.clone()])
            .unwrap_or_default()
    })
}

pub(in crate::ui) fn phantom_messages_for(channel_id: Id) -> Vec<ScheduledMessage> {
    let Some(cfg) = plugins::with(read_in) else {
        return Vec::new();
    };
    if !cfg.show_phantom_messages {
        return Vec::new();
    }
    let list = list_for_channel(channel_id);
    if !list.is_empty() {
        plugins::note(ID);
    }
    list
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Root {
    pub(in crate::ui) fn ensure_scheduled_messages_loop(&mut self, cx: &mut Context<Self>) {
        let already = UI.with(|u| {
            let mut st = u.borrow_mut();
            let was = st.loop_started;
            st.loop_started = true;
            was
        });
        if already {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let wait_secs = plugins::with(read_in)
                    .map_or(10, |s| s.check_interval_seconds)
                    .clamp(5, 60);
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(wait_secs))
                    .await;
                let keep_going = this
                    .update(cx, |root, cx| {
                        root.flush_due_scheduled_messages(cx);
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub(in crate::ui) fn flush_due_scheduled_messages(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = plugins::with(read_in) else {
            return;
        };
        let due = take_due(now_ms(), cfg.max_messages_per_minute);
        if due.is_empty() {
            return;
        }
        plugins::note(ID);
        let sent_count = due.len();
        for msg in due {
            self.start_local_text(msg.channel_id, msg.content);
        }
        if cfg.show_notifications {
            let notice = if sent_count == 1 {
                "Sent 1 scheduled message.".to_owned()
            } else {
                format!("Sent {sent_count} scheduled messages.")
            };
            self.show_success_toast(notice, cx);
        }
        cx.notify();
    }

    pub(in crate::ui) fn scheduled_messages_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        plugins::note(ID);
        let active = UI.with(|u| u.borrow().schedule_mode);
        let queued = list_all().len();
        let button = div()
            .id("scheduled-messages-button")
            .relative()
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(8.))
            .text_color(if active {
                color("--brand-500")
            } else {
                color("--interactive-text-default")
            })
            .when(active, |s| s.bg(color("--background-mod-strong")))
            .hover(|style| {
                style
                    .text_color(color("--interactive-text-active"))
                    .bg(color("--interactive-background-selected"))
            })
            .child(
                svg()
                    .path("icons/cp_schedule.svg")
                    .size(px(22.))
                    .flex_none(),
            )
            .when(queued > 0, |this| {
                this.child(
                    div()
                        .absolute()
                        .right(px(2.))
                        .top(px(2.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(color("--brand-500")),
                )
            })
            .on_click(cx.listener(|_, _, _, cx| {
                UI.with(|u| {
                    let mut st = u.borrow_mut();
                    st.schedule_mode = !st.schedule_mode;
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_scheduled_messages_list(window, cx);
                }),
            );
        Some(
            self.with_tip(
                "scheduled-messages",
                Tip::text(
                    if active {
                        "Schedule Mode ON (Right-click to view queue)"
                    } else {
                        "Schedule Message (Right-click to view queue)"
                    },
                    Side::Top,
                ),
                button,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn scheduled_messages_submit(
        &mut self,
        content: &str,
        window_or_cx: &mut Context<Self>,
    ) -> bool {
        if !on() {
            UI.with(|u| u.borrow_mut().schedule_mode = false);
            return false;
        }
        let mode_on = UI.with(|u| u.borrow().schedule_mode);
        if !mode_on {
            return false;
        }
        let Some(channel_id) = self.channel else {
            return false;
        };
        let trimmed = content.trim().to_owned();
        if trimmed.is_empty() {
            return false;
        }
        plugins::note(ID);
        self.ensure_scheduled_messages_loop(window_or_cx);
        UI.with(|u| u.borrow_mut().schedule_mode = false);
        let input = window_or_cx.new(|cx| {
            let mut style = super::super::editor_style();
            style.line_height = 20.;
            style.placeholder = "--input-placeholder-text-default".into();
            let mut ed = Editor::new(style, cx);
            ed.set_single_line(true);
            ed.set_placeholder("e.g. 15m, 2h, 18:30, or YYYY-MM-DD HH:MM".to_owned());
            ed.set_text("15m");
            ed
        });
        let sub = window_or_cx.subscribe(&input, |_, _, event: &EditorEvent, cx| match event {
            EditorEvent::Edited => {
                UI.with(|u| {
                    if let Some(modal) = u.borrow_mut().time_modal.as_mut() {
                        modal.error = None;
                    }
                });
                cx.notify();
            }
            EditorEvent::Cancel => {
                UI.with(|u| u.borrow_mut().time_modal = None);
                cx.notify();
            }
            EditorEvent::Submit(_) => {}
        });
        UI.with(|u| {
            u.borrow_mut().time_modal = Some(ScheduleModal {
                channel_id,
                content: trimmed,
                input,
                error: None,
                _sub: sub,
            });
        });
        window_or_cx.notify();
        true
    }

    fn commit_scheduled_time(&mut self, ts_ms: i64, cx: &mut Context<Self>) {
        let Some(taken) = UI.with(|u| u.borrow_mut().time_modal.take()) else {
            return;
        };
        schedule(taken.channel_id, taken.content, ts_ms, now_ms());
        self.ensure_scheduled_messages_loop(cx);
        if plugins::with(read_in).is_some_and(|cfg| cfg.show_notifications) {
            self.show_success_toast(
                format!("Message scheduled for {}", format_time_label(ts_ms)),
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::ui) fn open_scheduled_messages_list(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        plugins::note(ID);
        self.ensure_scheduled_messages_loop(cx);
        UI.with(|u| u.borrow_mut().view_open = true);
        cx.notify();
    }

    pub(in crate::ui) fn scheduled_messages_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if !is_open() {
            return false;
        }
        close_modals();
        cx.notify();
        true
    }

    pub(in crate::ui) fn scheduled_phantom_row(
        &self,
        item: &ScheduledMessage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id_send = item.id.clone();
        let id_cancel = item.id.clone();
        let when_label = format_time_label(item.scheduled_time_ms);
        div()
            .id(SharedString::from(format!("phantom-sched-{}", item.id)))
            .mx(px(16.))
            .my(px(4.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(color("--background-base-lower"))
            .border_1()
            .border_color(color("--brand-500"))
            .flex()
            .items_start()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--brand-400"))
                            .child(icon("cp_schedule", 14., "--brand-400"))
                            .child(format!("Scheduled for {when_label}")),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(color("--text-default"))
                            .child(item.content.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        action_chip(
                            SharedString::from(format!("phantom-send-{}", item.id)),
                            "Send Now",
                            true,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(removed) = cancel(&id_send) {
                                this.start_local_text(removed.channel_id, removed.content);
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        action_chip(
                            SharedString::from(format!("phantom-cancel-{}", item.id)),
                            "Cancel",
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cancel(&id_cancel);
                            cx.notify();
                        })),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn scheduled_messages_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            close_modals();
            return None;
        }
        let time_info = UI.with(|u| {
            u.borrow()
                .time_modal
                .as_ref()
                .map(|m| (m.input.clone(), m.content.clone(), m.error.clone()))
        });
        if let Some((input, content, error)) = time_info {
            let input_ref = input.clone();
            let presets = [
                ("In 5 min", 5 * 60_000i64),
                ("In 15 min", 15 * 60_000i64),
                ("In 1 hour", 3_600_000i64),
                ("In 3 hours", 3 * 3_600_000i64),
                ("In 24 hours", 86_400_000i64),
            ];
            let preset_row =
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(presets.into_iter().map(|(label, delta)| {
                        action_chip(
                            SharedString::from(format!("sched-preset-{delta}")),
                            label,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.commit_scheduled_time(now_ms().saturating_add(delta), cx);
                        }))
                    }));
            let body = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(color("--background-base-lower"))
                        .text_size(px(13.))
                        .text_color(color("--text-muted"))
                        .child(content),
                )
                .child(preset_row)
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child("Or enter delay/time (e.g. 15m, 2h, 18:30, 2026-12-01 09:00)"),
                )
                .child(
                    div()
                        .h(px(38.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(color("--input-background-default"))
                        .border_1()
                        .border_color(color("--input-border-default"))
                        .flex()
                        .items_center()
                        .child(input),
                )
                .children(error.map(|err| {
                    div()
                        .text_size(px(12.))
                        .text_color(color("--text-feedback-critical"))
                        .child(err)
                }));
            return Some(modal::render(
                Spec {
                    id: "schedule-time-modal",
                    title: "Schedule Message".into(),
                    subtitle: None,
                    body: Some(body.into_any_element()),
                    buttons: vec![
                        modal::button("sched-cancel", "Cancel", Tone::Secondary, |_, _, cx| {
                            UI.with(|u| u.borrow_mut().time_modal = None);
                            cx.notify();
                        }),
                        modal::button(
                            "sched-confirm",
                            "Schedule",
                            Tone::Primary,
                            move |this, _, cx| {
                                let text = input_ref.read(cx).text().to_owned();
                                match parse_schedule_input(&text, now_ms()) {
                                    Some(ts) => this.commit_scheduled_time(ts, cx),
                                    None => {
                                        UI.with(|u| {
                                            if let Some(m) = u.borrow_mut().time_modal.as_mut() {
                                                m.error = Some(
                                                    "Enter a future time like 15m, 18:30, or YYYY-MM-DD HH:MM."
                                                        .into(),
                                                );
                                            }
                                        });
                                        cx.notify();
                                    }
                                }
                            },
                        ),
                    ],
                    close: Box::new(|_, _, cx| {
                        UI.with(|u| u.borrow_mut().time_modal = None);
                        cx.notify();
                    }),
                },
                cx,
            ));
        }

        let view_open = UI.with(|u| u.borrow().view_open);
        if !view_open {
            return None;
        }
        let queued = list_all();
        let rows: Vec<AnyElement> = queued
            .into_iter()
            .map(|item| {
                let ch_name = self.scheduled_channel_title(item.channel_id);
                let when = format_time_label(item.scheduled_time_ms);
                let id_send = item.id.clone();
                let id_cancel = item.id.clone();
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .child(ch_name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(color("--text-muted"))
                                            .child(when),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(color("--text-default"))
                                    .child(item.content),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                action_chip(
                                    SharedString::from(format!("sched-list-send-{}", item.id)),
                                    "Send Now",
                                    true,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(msg) = cancel(&id_send) {
                                            this.start_local_text(msg.channel_id, msg.content);
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                            .child(
                                action_chip(
                                    SharedString::from(format!("sched-list-del-{}", item.id)),
                                    "Cancel",
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        cancel(&id_cancel);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let body = if rows.is_empty() {
            div()
                .py(px(24.))
                .flex()
                .justify_center()
                .text_size(px(14.))
                .text_color(color("--text-muted"))
                .child("No scheduled messages queued.")
                .into_any_element()
        } else {
            div()
                .id("scheduled-messages-list")
                .max_h(px(360.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(rows)
                .into_any_element()
        };
        Some(modal::render_large(
            Spec {
                id: "scheduled-messages-modal",
                title: "Scheduled Messages".into(),
                subtitle: None,
                body: Some(body),
                buttons: vec![modal::button(
                    "sched-list-close",
                    "Close",
                    Tone::Secondary,
                    |_, _, cx| {
                        UI.with(|u| u.borrow_mut().view_open = false);
                        cx.notify();
                    },
                )],
                close: Box::new(|_, _, cx| {
                    UI.with(|u| u.borrow_mut().view_open = false);
                    cx.notify();
                }),
            },
            cx,
        ))
    }

    fn scheduled_channel_title(&self, channel_id: Id) -> String {
        if let Some(dm) = self
            .stores
            .private_channels
            .iter()
            .find(|c| c.id == channel_id)
        {
            return self.private_channel_name(dm);
        }
        for guild in &self.stores.guilds {
            if let Some(ch) = guild.channels.iter().find(|c| c.id == channel_id) {
                return format!("{} / #{}", guild.name, ch.name);
            }
            if let Some(th) = guild.threads.iter().find(|t| t.id == channel_id) {
                return format!("{} / {}", guild.name, th.name);
            }
        }
        format!("Channel {channel_id}")
    }

    pub(in crate::ui) fn scheduled_messages_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = list_all().len();
        div()
            .pt(px(4.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child(format!("{count} queued scheduled messages")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        action_chip("sched-flush-now", "Send Due Now", false, count == 0).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.flush_due_scheduled_messages(cx);
                            }),
                        ),
                    )
                    .child(
                        action_chip("sched-card-view", "View Scheduled", true, false).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_scheduled_messages_list(window, cx);
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_validation() {
        assert!(read_in(&State::default()).is_none());
        let mut st = State::default();
        st.set_enabled(ID, true);
        let cfg = read_in(&st).expect("enabled");
        assert_eq!(cfg.max_messages_per_minute, 3);
        assert_eq!(cfg.check_interval_seconds, 10);
        assert!(cfg.show_notifications);
        assert!(cfg.show_phantom_messages);
    }
}
