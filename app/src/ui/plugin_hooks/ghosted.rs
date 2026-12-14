//! Ghosted (`src/equicordplugins/ghosted/index.tsx`, GPL-3.0-or-later):
//! tracks unanswered DMs, renders the server-rail indicator & DM row badge,
//! and opens the ghosted conversations modal.

use super::super::tooltip::{Body, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::ghosted::{DmCandidate, Rules, is_dm_ghosted, parse_exempted_channels};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, deferred, div, prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;

const ID: &str = "Ghosted";
const UNGHOSTED_STORAGE_KEY: &str = "plugin-ghosted-unghosted";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Config {
    pub show_indicator: bool,
    pub show_dm_icons: bool,
    pub ignore_group_dms: bool,
    pub ignore_bots: bool,
    pub max_inactive_ms: i64,
    pub exempted_raw: String,
}

#[derive(Default)]
struct GhostState {
    modal_open: bool,
    unghosted: Option<HashSet<u64>>,
}

thread_local! {
    static GHOST: RefCell<GhostState> = RefCell::new(GhostState::default());
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Config {
        show_indicator: state.value(ID, "showIndicator") != Value::Bool(false),
        show_dm_icons: state.value(ID, "showDmIcons") != Value::Bool(false),
        ignore_group_dms: state.value(ID, "ignoreGroupDms") == Value::Bool(true),
        ignore_bots: state.value(ID, "ignoreBots") != Value::Bool(false),
        max_inactive_ms: state.value(ID, "maxInactiveTimeMs").as_i64().unwrap_or(0),
        exempted_raw: state
            .value(ID, "exemptedChannels")
            .as_str()
            .unwrap_or("")
            .to_owned(),
    })
}

pub(in crate::ui) fn config() -> Option<Config> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn load_unghosted() -> HashSet<u64> {
    let Some(val) = crate::storage::get(UNGHOSTED_STORAGE_KEY) else {
        return HashSet::new();
    };
    val.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .collect()
}

fn save_unghosted(set: &HashSet<u64>) {
    let mut ids: Vec<u64> = set.iter().copied().collect();
    ids.sort_unstable();
    crate::storage::set(UNGHOSTED_STORAGE_KEY, json!(ids));
}

fn ensure_unghosted<R>(f: impl FnOnce(&mut HashSet<u64>) -> R) -> R {
    GHOST.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.unghosted.is_none() {
            st.unghosted = Some(load_unghosted());
        }
        f(st.unghosted.as_mut().expect("initialized above"))
    })
}

pub(in crate::ui) fn is_modal_open() -> bool {
    GHOST.with(|c| c.borrow().modal_open)
}

pub(in crate::ui) fn open_modal() {
    GHOST.with(|c| c.borrow_mut().modal_open = true);
}

pub(in crate::ui) fn close_modal() -> bool {
    GHOST.with(|c| {
        let mut st = c.borrow_mut();
        if st.modal_open {
            st.modal_open = false;
            true
        } else {
            false
        }
    })
}

impl Root {
    /// Clears manual unghost override when a DM receives a fresh message.
    pub(in crate::ui) fn ghosted_on_message(&self, channel_id: Id) {
        if config().is_none() {
            return;
        }
        ensure_unghosted(|set| {
            if set.remove(&channel_id) {
                save_unghosted(set);
            }
        });
    }

    pub(in crate::ui) fn unghost_dm(&mut self, channel_id: Id, cx: &mut Context<Self>) {
        ensure_unghosted(|set| {
            if set.insert(channel_id) {
                save_unghosted(set);
            }
        });
        cx.notify();
    }

    pub(in crate::ui) fn is_dm_ghosted_here(&self, channel_id: Id) -> bool {
        let Some(cfg) = config() else {
            return false;
        };
        let Some(ch) = self
            .stores
            .private_channels
            .iter()
            .find(|c| c.id == channel_id)
        else {
            return false;
        };
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let exempted = parse_exempted_channels(&cfg.exempted_raw);
        let recipient_is_bot = ch.kind != 3
            && self
                .stores
                .dm_recipient(ch)
                .is_some_and(|u| u.bot || u.system);
        let msgs = self.stores.messages.get(&channel_id);
        let (has_last_message, last_from_me, last_from_other, last_ts_ms) =
            if let Some(last) = msgs.and_then(|list| list.last()) {
                let from_me = me.is_some_and(|id| last.author.id == id);
                (true, from_me, !from_me, last.timestamp.timestamp_millis())
            } else {
                (false, false, false, 0)
            };
        let now_ms = chrono::Utc::now().timestamp_millis();
        ensure_unghosted(|unghosted| {
            let candidate = DmCandidate {
                channel_id,
                is_group: ch.kind == 3,
                recipient_is_bot,
                last_message_from_me: last_from_me,
                last_message_from_other: last_from_other,
                has_last_message,
                last_message_at_ms: last_ts_ms,
            };
            is_dm_ghosted(
                &candidate,
                &Rules {
                    ignore_group_dms: cfg.ignore_group_dms,
                    ignore_bots: cfg.ignore_bots,
                    max_inactive_ms: cfg.max_inactive_ms,
                    exempted_channels: &exempted,
                    unghosted_channels: unghosted,
                    now_ms,
                },
            )
        })
    }

    pub(in crate::ui) fn ghosted_dm_channels(&self) -> Vec<(Id, String)> {
        if config().is_none() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for ch in &self.stores.private_channels {
            if self.is_dm_ghosted_here(ch.id) {
                out.push((ch.id, self.private_channel_name(ch)));
            }
        }
        out
    }

    /// Server-rail counter pill shown when Ghosted `showIndicator` is active.
    pub(in crate::ui) fn ghosted_rail_indicator(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config()?;
        if !cfg.show_indicator {
            return None;
        }
        let count = self.ghosted_dm_channels().len();
        if count == 0 {
            return None;
        }
        let tip = if count == 1 {
            "1 Ghosted DM".to_owned()
        } else {
            format!("{count} Ghosted DMs")
        };
        let label = format!("{count} Boo");
        Some(
            self.with_tip(
                "ghosted-indicator",
                Tip::rail(Body::Heading(tip.into())),
                div()
                    .id("ghosted-rail-btn")
                    .w(px(40.))
                    .h(px(24.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(rgba(0xff80_0033))
                    .border_1()
                    .border_color(rgba(0xff80_00aa))
                    .hover(|s| s.bg(rgba(0xff80_0055)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|_this, _, _, cx| {
                        GHOST.with(|c| {
                            let mut st = c.borrow_mut();
                            st.modal_open = !st.modal_open;
                        });
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight(700.))
                            .text_color(rgba(0xffa6_4dff))
                            .child(label),
                    ),
                cx,
            )
            .into_any_element(),
        )
    }

    /// Ghost icon shown on unanswered DM rows when `showDmIcons` is enabled.
    pub(in crate::ui) fn ghosted_dm_badge(&self, channel_id: Id) -> Option<AnyElement> {
        let cfg = config()?;
        if !cfg.show_dm_icons || !self.is_dm_ghosted_here(channel_id) {
            return None;
        }
        Some(
            div()
                .ml(px(4.))
                .flex_none()
                .px(px(4.))
                .h(px(16.))
                .rounded(px(4.))
                .bg(rgba(0xff80_0028))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.))
                .font_weight(FontWeight(700.))
                .text_color(rgba(0xff99_33ff))
                .child("Boo")
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn ghosted_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !is_modal_open() {
            return None;
        }
        let list = self.ghosted_dm_channels();
        Some(
            deferred(
                div()
                    .id("ghosted-modal-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(rgba(0x0000_0099))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _, _, cx| {
                            close_modal();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("ghosted-modal-card")
                            .w(px(440.))
                            .max_h(px(520.))
                            .rounded(px(12.))
                            .bg(color("--modal-background"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .p(px(16.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .border_b_1()
                                    .border_color(color("--border-subtle"))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(format!("Ghosted DMs ({})", list.len())),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .children((!list.is_empty()).then(|| {
                                                let clear_ids: Vec<Id> =
                                                    list.iter().map(|(id, _)| *id).collect();
                                                super::action_chip(
                                                    "ghosted-clear-all",
                                                    "Clear All",
                                                    false,
                                                    false,
                                                )
                                                .on_click(cx.listener(move |_this, _, _, cx| {
                                                    ensure_unghosted(|set| {
                                                        set.extend(clear_ids.iter().copied());
                                                        save_unghosted(set);
                                                    });
                                                    cx.notify();
                                                }))
                                            }))
                                            .child(
                                                div()
                                                    .id("ghosted-close")
                                                    .size(px(28.))
                                                    .rounded(px(6.))
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(color("--background-mod-subtle"))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|_this, _, _, cx| {
                                                        close_modal();
                                                        cx.notify();
                                                    }))
                                                    .child(icon(
                                                        "modal_close",
                                                        16.,
                                                        "--interactive-icon-default",
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ghosted-modal-scroll")
                                    .overflow_y_scroll()
                                    .p(px(12.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .when(list.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .py(px(24.))
                                                .text_center()
                                                .text_size(px(13.))
                                                .text_color(color("--text-muted"))
                                                .child("No ghosted conversations right now."),
                                        )
                                    })
                                    .children(list.into_iter().map(|(ch_id, name)| {
                                        div()
                                            .id(SharedString::from(format!("ghosted-row-{ch_id}")))
                                            .px(px(10.))
                                            .py(px(8.))
                                            .rounded(px(8.))
                                            .bg(color("--background-base-lower"))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight(500.))
                                                    .text_color(color("--text-default"))
                                                    .truncate()
                                                    .child(name),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(
                                                        super::action_chip(
                                                            SharedString::from(format!(
                                                                "ghosted-jump-{ch_id}"
                                                            )),
                                                            "Open",
                                                            true,
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                close_modal();
                                                                this.select_home(Some(ch_id));
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        super::action_chip(
                                                            SharedString::from(format!(
                                                                "ghosted-unghost-{ch_id}"
                                                            )),
                                                            "Dismiss",
                                                            false,
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.unghost_dm(ch_id, cx);
                                                            },
                                                        )),
                                                    ),
                                            )
                                    })),
                            ),
                    ),
            )
            .with_priority(18)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_ghosted() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert!(cfg.show_indicator);
        assert!(cfg.show_dm_icons);
        assert!(cfg.ignore_bots);
        assert!(!cfg.ignore_group_dms);
        assert_eq!(cfg.max_inactive_ms, 0);

        state.set_value(ID, "ignoreGroupDms", &json!(true));
        state.set_value(ID, "exemptedChannels", &json!("111,222"));
        state.set_value(ID, "maxInactiveTimeMs", &json!(86_400_000));
        let cfg2 = read_in(&state).unwrap();
        assert!(cfg2.ignore_group_dms);
        assert_eq!(cfg2.exempted_raw, "111,222");
        assert_eq!(cfg2.max_inactive_ms, 86_400_000);
    }
}
