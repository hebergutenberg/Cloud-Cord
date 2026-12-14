//! BetterBackreading UI hooks (Equicord `src/equicordplugins/betterBackreading`, GPL-3.0-or-later).

use super::super::tooltip::{Side, Tip};
use super::super::{Root, Row, color};
use crate::plugins::State;
use crate::plugins::better_backreading::{
    ChannelOpenScrollMode, HistoryStore, ID, OpeningTarget, SavedPosition, Settings,
    parse_bounded_u32, should_show_jump_sooner,
};
use dc_state::Id;
use dc_state::message_window::{self, FetchSpec, Jump};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, deferred, div, prelude::*, px,
    svg,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;

const STORAGE_PREFIX: &str = "plugin-better-backreading-history:";

#[derive(Default)]
struct Runtime {
    account_id: Option<Id>,
    history: HistoryStore,
    /// Saved top-of-viewport offsets waiting for their opening jump to land.
    opening_offsets: HashMap<Id, SavedPosition>,
    /// Open state of the chatbar Channel Opening Position menu (`Some((x, y))`).
    menu: Option<(f32, f32)>,
}

thread_local! {
    static RUNTIME: RefCell<Runtime> = RefCell::new(Runtime::default());
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(in crate::ui) fn read_in(state: &State) -> Option<Settings> {
    if crate::plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    Some(Settings {
        image_scroll_margin: parse_bounded_u32(
            state.value(ID, "imageScrollMargin").as_str().unwrap_or(""),
            300,
            3000,
            1500,
        ),
        message_load_buffer: parse_bounded_u32(
            state.value(ID, "messageLoadBuffer").as_str().unwrap_or(""),
            500,
            3000,
            1500,
        ),
        use_discord_message_count: state.value(ID, "useDiscordMessageCount") == Value::Bool(true),
        message_count: parse_bounded_u32(
            state.value(ID, "messageCount").as_str().unwrap_or(""),
            30,
            100,
            50,
        ),
        channel_open_scroll_mode: ChannelOpenScrollMode::parse(
            state
                .value(ID, "channelOpenScrollMode")
                .as_str()
                .unwrap_or("saved"),
        ),
        maximum_last_read_age: parse_bounded_u32(
            state.value(ID, "maximumLastReadAge").as_str().unwrap_or(""),
            0,
            5_256_000,
            10_080,
        ),
        show_jump_to_present_sooner: state.value(ID, "showJumpToPresentSooner")
            == Value::Bool(true),
        add_chatbar_button: state.value(ID, "addChatbarButton") == Value::Bool(true),
    })
}

fn current() -> Option<Settings> {
    crate::plugins::with(read_in)
}

/// Whether the plugin is on: an open may then fetch around a saved or unread message instead of the newest page.
pub(in crate::ui) fn on() -> bool {
    current().is_some()
}

fn ensure_account_loaded(rt: &mut Runtime, user_id: Option<Id>) {
    if rt.account_id == user_id {
        return;
    }
    rt.account_id = user_id;
    rt.opening_offsets.clear();
    rt.history = match user_id {
        Some(uid) => crate::storage::get(&format!("{STORAGE_PREFIX}{uid}"))
            .map(|v| HistoryStore::from_value(&v, now_ms()))
            .unwrap_or_default(),
        None => HistoryStore::default(),
    };
}

fn persist_history(rt: &Runtime) {
    if crate::storage::is_capture_run() {
        return;
    }
    let Some(uid) = rt.account_id else {
        return;
    };
    let key = format!("{STORAGE_PREFIX}{uid}");
    if rt.history.channels.is_empty() {
        crate::storage::set(&key, Value::Null);
    } else {
        crate::storage::set(&key, rt.history.to_value(now_ms()));
    }
}

/// Effective message-load edge buffer in pixels when BetterBackreading is on, else `None`.
pub(in crate::ui) fn load_buffer() -> Option<f32> {
    let settings = current()?;
    crate::plugins::note(ID);
    Some(settings.message_load_buffer as f32)
}

/// Effective per-request message count when BetterBackreading is on, else `native`.
pub(in crate::ui) fn message_count(native: u32) -> u32 {
    let Some(settings) = current() else {
        return native;
    };
    let count = settings.effective_message_count(native);
    if count != native {
        crate::plugins::note(ID);
    }
    count
}

/// Optional `(truncate_limit, truncate_keep)` overrides when BetterBackreading is on.
pub(in crate::ui) fn truncate_bounds(projected_len: usize) -> Option<(usize, usize)> {
    let settings = current()?;
    crate::plugins::note(ID);
    let limit = settings.window_truncate_threshold(message_window::TRUNCATE_LIMIT);
    let keep = settings.window_truncate_target(message_window::TRUNCATE_KEEP, projected_len);
    Some((limit, keep))
}

/// Takes a pending saved viewport offset if `advance_jump` just landed on a restored opening target.
pub(in crate::ui) fn take_opening_offset(channel: Id, message: Id) -> Option<f32> {
    current()?;
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        let matches = rt
            .opening_offsets
            .get(&channel)
            .is_some_and(|saved| saved.message_id == message);
        if matches {
            crate::plugins::note(ID);
            rt.opening_offsets
                .remove(&channel)
                .map(|saved| saved.offset)
        } else {
            None
        }
    })
}

/// Clears any pending opening offset for `channel` (e.g. on an explicit user jump).
pub(in crate::ui) fn clear_opening_offset(channel: Id) {
    if current().is_none() {
        return;
    }
    RUNTIME.with(|cell| {
        cell.borrow_mut().opening_offsets.remove(&channel);
    });
}

impl Root {
    fn better_backreading_account_id(&self) -> Option<Id> {
        self.stores.current_user.as_ref().map(|u| u.id)
    }

    /// Finds the index of the bottom-most message row currently intersecting the viewport.
    fn better_backreading_last_visible_msg_index(&self, channel: Id) -> Option<usize> {
        let viewport = self.list.viewport_bounds();
        let vh = f32::from(viewport.size.height);
        if vh <= 0. {
            return None;
        }
        let v_top = f32::from(viewport.top());
        let v_bottom = f32::from(viewport.bottom());
        let messages = self.stores.messages.get(&channel)?;
        if messages.is_empty() {
            return None;
        }
        for (row_ix, row) in self.rows.iter().enumerate().rev() {
            let Row::Message { index, .. } = row else {
                continue;
            };
            let Some(bounds) = self.list.bounds_for_item(row_ix) else {
                continue;
            };
            let top = f32::from(bounds.top());
            let bottom = f32::from(bounds.bottom());
            if top < v_bottom && bottom > v_top {
                return Some(*index);
            }
        }
        // Fallback using logical scroll top when item bounds have not settled yet.
        let top_ix = self.list.logical_scroll_top().item_ix;
        self.rows[..top_ix.min(self.rows.len())]
            .iter()
            .rev()
            .find_map(|row| match row {
                Row::Message { index, .. } => Some(*index),
                _ => None,
            })
    }

    /// Saves the currently open channel's scroll position (or clears it when within 5 messages of latest).
    pub(in crate::ui) fn better_backreading_save_current(&mut self) {
        let Some(settings) = current() else {
            return;
        };
        let Some(channel) = self.channel else {
            return;
        };
        let window = self.stores.window(channel);
        if !window.ready || self.jump_pending() {
            return;
        }
        let Some(messages) = self.stores.messages.get(&channel) else {
            return;
        };
        if messages.is_empty() {
            return;
        }
        let uid = self.better_backreading_account_id();
        let at_end = !window.has_more_after && self.list.is_scrolled_to_end() == Some(true);
        let (top_msg, offset, below_bottom) = if at_end {
            (messages[messages.len() - 1].id, 0.0, 0usize)
        } else {
            let Some((msg_id, off)) = self.scroll_anchor() else {
                return;
            };
            let last_visible = self
                .better_backreading_last_visible_msg_index(channel)
                .or_else(|| messages.iter().position(|m| m.id == msg_id));
            let below = last_visible
                .map(|ix| messages.len().saturating_sub(ix + 1))
                .unwrap_or(0);
            (msg_id, off, below)
        };
        let _ = settings;
        let has_more_after = window.has_more_after;
        RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            ensure_account_loaded(&mut rt, uid);
            rt.history.save_position(
                channel,
                top_msg,
                offset,
                below_bottom,
                has_more_after,
                now_ms(),
            );
            persist_history(&rt);
        });
        crate::plugins::note(ID);
    }

    /// Clears any saved scroll position for `channel` (e.g. when explicitly jumping to present).
    pub(in crate::ui) fn better_backreading_clear_channel(&self, channel: Id) {
        if current().is_none() {
            return;
        }
        let uid = self.better_backreading_account_id();
        RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            ensure_account_loaded(&mut rt, uid);
            rt.opening_offsets.remove(&channel);
            rt.history.delete_channel(channel);
            persist_history(&rt);
        });
    }

    /// Called from `open_channel_messages`: restores saved scroll position or oldest unread when configured.
    /// Returns `true` if BetterBackreading took over loading/jumping for `channel`.
    pub(in crate::ui) fn better_backreading_open_channel(&mut self, channel: Id) -> bool {
        let Some(settings) = current() else {
            return false;
        };
        // Skip voice/stage text chats (matching `ChannelStore.getChannel(id)?.isGuildVocal()`).
        if self.current_channel().is_some_and(|ch| {
            matches!(
                ch.kind,
                dc_state::ChannelKind::Voice | dc_state::ChannelKind::Other(13)
            )
        }) {
            return false;
        }
        let uid = self.better_backreading_account_id();
        let history = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            ensure_account_loaded(&mut rt, uid);
            rt.history.channels.get(&channel).copied()
        });
        let tracked_ack = self
            .stores
            .read_states
            .states
            .get(&channel)
            .and_then(|s| (s.acked > 0).then_some(s.acked));
        let latest_id = self.stores.read_states.latest.get(&channel).copied();
        let has_unread = self.has_unread_or_mentions(channel);
        let target = settings.resolve_opening_target(
            history.as_ref(),
            tracked_ack,
            latest_id,
            has_unread,
            now_ms(),
        );
        match target {
            OpeningTarget::Default => false,
            OpeningTarget::Saved(saved) => {
                crate::plugins::note(ID);
                RUNTIME.with(|cell| {
                    cell.borrow_mut().opening_offsets.insert(channel, saved);
                });
                let limit = settings.effective_message_count(message_window::JUMP_PAGE);
                let spec = FetchSpec {
                    channel,
                    limit,
                    jump: Some(Jump::to_message(saved.message_id, false, None)),
                    last_message_id: latest_id,
                    started_ms: now_ms().max(0) as u64,
                    ..FetchSpec::default()
                };
                self.fetch_window_spec(spec);
                true
            }
            OpeningTarget::Unread(message_id) => {
                crate::plugins::note(ID);
                RUNTIME.with(|cell| {
                    cell.borrow_mut().opening_offsets.remove(&channel);
                });
                let limit = settings.effective_message_count(message_window::JUMP_PAGE);
                let spec = FetchSpec {
                    channel,
                    limit,
                    jump: Some(Jump::to_message(message_id, false, None)),
                    last_message_id: latest_id,
                    started_ms: now_ms().max(0) as u64,
                    ..FetchSpec::default()
                };
                self.fetch_window_spec(spec);
                true
            }
            OpeningTarget::Bottom => {
                if !settings.use_discord_message_count
                    && !self
                        .stores
                        .windows
                        .get(&channel)
                        .is_some_and(|w| w.loading_more || w.ready)
                {
                    crate::plugins::note(ID);
                    let spec = FetchSpec {
                        channel,
                        limit: settings.message_count,
                        last_message_id: latest_id,
                        started_ms: now_ms().max(0) as u64,
                        ..FetchSpec::default()
                    };
                    self.fetch_window_spec(spec);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// True when BetterBackreading should show the Jump To Present bar early (>= 5 messages above latest).
    pub(in crate::ui) fn better_backreading_show_jump_sooner(&self, channel: Id) -> bool {
        let Some(settings) = current() else {
            return false;
        };
        if !settings.show_jump_to_present_sooner {
            return false;
        }
        let state = self.stores.window(channel);
        if state.has_more_after || !state.ready {
            return false;
        }
        let Some(messages) = self.stores.messages.get(&channel) else {
            return false;
        };
        let last_visible = self.better_backreading_last_visible_msg_index(channel);
        let show = should_show_jump_sooner(messages.len(), last_visible);
        if show {
            crate::plugins::note(ID);
        }
        show
    }

    /// Called every frame from `pump_window`: prefetches cached edge images within `imageScrollMargin` px.
    pub(in crate::ui) fn better_backreading_on_pump(&mut self, channel: Id) {
        let Some(settings) = current() else {
            return;
        };
        let preload_px = settings.effective_image_preload_px();
        let viewport = self.list.viewport_bounds();
        let viewport_height = f32::from(viewport.size.height);
        if viewport_height <= 0. {
            return;
        }
        let into = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        let max = f32::from(self.list.max_offset_for_scrollbar().y);
        let near_top = into <= preload_px;
        let near_bottom = max > viewport_height && (max - into) <= preload_px;
        if !near_top && !near_bottom {
            return;
        }
        let Some(window) = self.stores.windows.get(&channel) else {
            return;
        };
        let mut urls: Vec<(String, String)> = Vec::new();
        let collect = |msgs: &[dc_state::Message], out: &mut Vec<(String, String)>| {
            for msg in msgs {
                for att in &msg.attachments {
                    if att
                        .content_type
                        .as_deref()
                        .is_some_and(|ct| ct.starts_with("image/"))
                    {
                        let src = if att.proxy_url.is_empty() {
                            &att.url
                        } else {
                            &att.proxy_url
                        };
                        if !src.is_empty() {
                            out.push((format!("att:{}", att.id), src.clone()));
                        }
                    }
                }
            }
        };
        if near_top && !window.before_cache().is_empty() {
            let cached = window.before_cache().messages();
            let start = cached.len().saturating_sub(10);
            collect(&cached[start..], &mut urls);
        }
        if near_bottom && !window.after_cache().is_empty() {
            let cached = window.after_cache().messages();
            let end = cached.len().min(10);
            collect(&cached[..end], &mut urls);
        }
        for (key, url) in urls {
            if !self.images.contains_key(&key) && !self.requested.contains(&key) {
                crate::plugins::note(ID);
                self.request_image(key, url);
            }
        }
    }

    /// Syncs saved history with `MESSAGE_ACK`, `CHANNEL_DELETE`, and `THREAD_DELETE` gateway events.
    pub(in crate::ui) fn better_backreading_on_dispatch(&mut self, name: &str, data: &Value) {
        if current().is_none() {
            return;
        }
        let uid = self.better_backreading_account_id();
        match name {
            "MESSAGE_ACK" => {
                let Some(channel_id) = data["channel_id"]
                    .as_str()
                    .and_then(|s| s.parse::<Id>().ok())
                else {
                    return;
                };
                let message_id = data["message_id"]
                    .as_str()
                    .and_then(|s| s.parse::<Id>().ok());
                let manual = data["manual"].as_bool().unwrap_or(false);
                RUNTIME.with(|cell| {
                    let mut rt = cell.borrow_mut();
                    ensure_account_loaded(&mut rt, uid);
                    if manual {
                        rt.opening_offsets.remove(&channel_id);
                    }
                    rt.history
                        .sync_ack(channel_id, message_id, manual, now_ms());
                    persist_history(&rt);
                });
                crate::plugins::note(ID);
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                let Some(channel_id) = data["id"].as_str().and_then(|s| s.parse::<Id>().ok())
                else {
                    return;
                };
                RUNTIME.with(|cell| {
                    let mut rt = cell.borrow_mut();
                    ensure_account_loaded(&mut rt, uid);
                    rt.opening_offsets.remove(&channel_id);
                    rt.history.delete_channel(channel_id);
                    persist_history(&rt);
                });
                crate::plugins::note(ID);
            }
            _ => {}
        }
    }

    /// Chatbar button for quickly switching Channel Opening Position (`OpeningPositionButton`).
    pub(in crate::ui) fn better_backreading_chatbar_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = current()?;
        if !settings.add_chatbar_button {
            return None;
        }
        crate::plugins::note(ID);
        let tip_label = settings.channel_open_scroll_mode.label();
        let button = div()
            .id("better-backreading-chatbar-button")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(8.))
            .text_color(color("--interactive-text-default"))
            .hover(|style| {
                style
                    .text_color(color("--interactive-text-active"))
                    .bg(color("--interactive-background-selected"))
            })
            .child(
                svg()
                    .path("icons/plugin_history.svg")
                    .size(px(20.))
                    .flex_none(),
            )
            .on_click(cx.listener(|_, ev: &gpui::ClickEvent, _, cx| {
                let p = ev.position();
                RUNTIME.with(|cell| {
                    let mut rt = cell.borrow_mut();
                    rt.menu = if rt.menu.is_some() {
                        None
                    } else {
                        Some((f32::from(p.x), f32::from(p.y)))
                    };
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_plugin_settings(ID, cx);
                }),
            );
        Some(
            self.with_tip(
                "better-backreading-tip",
                Tip::text(tip_label, Side::Top),
                button,
                cx,
            )
            .into_any_element(),
        )
    }

    /// Radio menu popout opened by the BetterBackreading chatbar button (`ChannelOpeningMenu`).
    pub(in crate::ui) fn better_backreading_menu_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = current()?;
        let (ax, ay) = RUNTIME.with(|cell| cell.borrow().menu)?;
        let active_mode = settings.channel_open_scroll_mode;
        let menu_w = 310.0_f32;
        let menu_h = 205.0_f32;
        let left = (ax - menu_w + 24.)
            .max(8.)
            .min((self.viewport.0 - menu_w - 8.).max(8.));
        let top = (ay - menu_h - 12.).max(8.);

        let rows: Vec<AnyElement> = ChannelOpenScrollMode::ALL
            .iter()
            .map(|mode| {
                let mode = *mode;
                let selected = mode == active_mode;
                div()
                    .id(SharedString::from(format!(
                        "better-backreading-mode-{}",
                        mode.wire()
                    )))
                    .w_full()
                    .px(px(8.))
                    .py(px(7.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color("--brand-500")).text_color(color("--white")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--interactive-text-default"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::plugins::update(|st| {
                            st.set_value(ID, "channelOpenScrollMode", &Value::from(mode.wire()));
                        });
                        RUNTIME.with(|cell| cell.borrow_mut().menu = None);
                        cx.notify();
                    }))
                    .child(mode.label())
                    .child(super::super::create_channel::radio(selected))
                    .into_any_element()
            })
            .collect();

        Some(
            deferred(
                div()
                    .id("better-backreading-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            RUNTIME.with(|cell| cell.borrow_mut().menu = None);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|_, _, _, cx| {
                            RUNTIME.with(|cell| cell.borrow_mut().menu = None);
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("better-backreading-menu")
                            .occlude()
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(menu_w))
                            .p(px(6.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-high"))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-muted"))
                                    .child("CHANNEL OPENING POSITION"),
                            )
                            .children(rows),
                    ),
            )
            .with_priority(96)
            .into_any_element(),
        )
    }

    /// Custom section on the BetterBackreading plugin card (`HistoryControls` / `clearSavedHistory`).
    pub(in crate::ui) fn better_backreading_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let uid = self.better_backreading_account_id();
        let saved_count = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            ensure_account_loaded(&mut rt, uid);
            rt.history.channels.len()
        });
        div()
            .w_full()
            .p(px(10.))
            .rounded(px(8.))
            .bg(color("--background-base-lower"))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Saved Channel Scroll History"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(format!("Saved channels for this account: {saved_count}")),
                    ),
            )
            .child(
                div()
                    .id("better-backreading-clear-history")
                    .h(px(32.))
                    .px(px(12.))
                    .rounded(px(6.))
                    .bg(color("--control-critical-primary-background-default"))
                    .when(saved_count == 0, |d| d.opacity(0.5))
                    .when(saved_count > 0, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(color("--control-critical-primary-background-hover")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let uid = this.better_backreading_account_id();
                                RUNTIME.with(|cell| {
                                    let mut rt = cell.borrow_mut();
                                    ensure_account_loaded(&mut rt, uid);
                                    rt.opening_offsets.clear();
                                    rt.history.clear();
                                    persist_history(&rt);
                                });
                                this.put_app_toast(
                                    "Cleared saved BetterBackreading history.".to_owned(),
                                    true,
                                    cx,
                                );
                                cx.notify();
                            }))
                    })
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--control-primary-text-default"))
                    .child("Clear Saved History"),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_on_state_reads_all_defaults() {
        assert!(read_in(&State::default()).is_none());
        let mut st = State::default();
        st.set_enabled(ID, true);
        let parsed = read_in(&st).expect("enabled");
        assert_eq!(parsed, Settings::default());

        st.set_value(ID, "imageScrollMargin", &Value::from("900"));
        st.set_value(ID, "messageLoadBuffer", &Value::from("2000"));
        st.set_value(ID, "useDiscordMessageCount", &Value::Bool(false));
        st.set_value(ID, "messageCount", &Value::from("80"));
        st.set_value(ID, "channelOpenScrollMode", &Value::from("unread"));
        st.set_value(ID, "maximumLastReadAge", &Value::from("60"));
        st.set_value(ID, "showJumpToPresentSooner", &Value::Bool(false));
        st.set_value(ID, "addChatbarButton", &Value::Bool(true));

        let updated = read_in(&st).expect("enabled");
        assert_eq!(updated.image_scroll_margin, 900);
        assert_eq!(updated.message_load_buffer, 2000);
        assert!(!updated.use_discord_message_count);
        assert_eq!(updated.message_count, 80);
        assert_eq!(
            updated.channel_open_scroll_mode,
            ChannelOpenScrollMode::Unread
        );
        assert_eq!(updated.maximum_last_read_age, 60);
        assert!(!updated.show_jump_to_present_sooner);
        assert!(updated.add_chatbar_button);
    }
}
