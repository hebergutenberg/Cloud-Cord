//! RecentDMSwitcher (Equicord `src/equicordplugins/recentDMSwitcher`, GPL-3.0-or-later):
//! tracks recently opened DMs and cycles through them on Ctrl+Tab / Ctrl+Shift+Tab with overlay or toast feedback.

use super::super::{Root, avatar_source, color, icon};
use crate::plugins::State;
use crate::plugins::recent_dm_switcher::{clear, history, push_front, sanitize_snapshot};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, Keystroke, Modifiers,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, deferred, div, img, px,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "RecentDMSwitcher";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VisualStyle {
    Overlay,
    Toast,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OverlayMode {
    Row,
    Current,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub visual_style: VisualStyle,
    pub overlay_mode: OverlayMode,
    pub amount_of_users: usize,
    pub overlay_row_length: usize,
    pub overlay_show_avatars: bool,
    pub toast_duration_ms: u64,
}

#[derive(Default)]
struct CycleSession {
    active: bool,
    suppress_record: bool,
    snapshot: Vec<Id>,
    index: usize,
}

thread_local! {
    static SESSION: RefCell<CycleSession> = RefCell::new(CycleSession::default());
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let visual_style = match state.value(ID, "visualStyle").as_str().unwrap_or("overlay") {
        "toast" => VisualStyle::Toast,
        "off" => VisualStyle::Off,
        _ => VisualStyle::Overlay,
    };
    let overlay_mode = match state.value(ID, "overlayMode").as_str().unwrap_or("row") {
        "current" => OverlayMode::Current,
        _ => OverlayMode::Row,
    };
    let amount_of_users =
        (state.value(ID, "amountOfUsers").as_f64().unwrap_or(20.) as usize).clamp(5, 100);
    let overlay_row_length =
        (state.value(ID, "overlayRowLength").as_f64().unwrap_or(5.) as usize).clamp(1, 15);
    let overlay_show_avatars = state.value(ID, "overlayShowAvatars") != Value::Bool(false);
    let toast_duration_ms =
        (state.value(ID, "toastDurationMs").as_f64().unwrap_or(600.) as u64).clamp(100, 10_000);
    Some(Settings {
        visual_style,
        overlay_mode,
        amount_of_users,
        overlay_row_length,
        overlay_show_avatars,
        toast_duration_ms,
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(super) fn step_index(current_idx: usize, len: usize, forward: bool) -> usize {
    if len <= 1 {
        return 0;
    }
    if forward {
        (current_idx + 1) % len
    } else if current_idx == 0 {
        len - 1
    } else {
        current_idx - 1
    }
}

impl Root {
    fn is_dm_channel(&self, channel_id: Id) -> bool {
        self.stores
            .private_channels
            .iter()
            .any(|ch| ch.id == channel_id && matches!(ch.kind, 1 | 3))
    }

    fn dm_display_title(&self, channel_id: Id) -> String {
        let Some(ch) = self
            .stores
            .private_channels
            .iter()
            .find(|c| c.id == channel_id)
        else {
            return "Direct Message".to_owned();
        };
        if ch.kind == 3 {
            return self.private_channel_name(ch);
        }
        self.stores
            .dm_recipient(ch)
            .map(|u| u.display_name().to_owned())
            .unwrap_or_else(|| "Direct Message".to_owned())
    }

    /// Records a newly opened DM / Group DM channel in RecentDMSwitcher history.
    pub(in crate::ui) fn recent_dm_record(&self, channel_id: Option<Id>) {
        let Some(settings) = current() else {
            return;
        };
        let Some(cid) = channel_id.filter(|id| self.is_dm_channel(*id)) else {
            return;
        };
        let suppressed = SESSION.with(|s| s.borrow().suppress_record);
        if suppressed {
            return;
        }
        crate::plugins::note(ID);
        push_front(cid, settings.amount_of_users);
    }

    fn commit_cycle(&mut self, channel_id: Id, limit: usize, cx: &mut Context<Self>) {
        SESSION.with(|s| {
            let mut sess = s.borrow_mut();
            sess.active = false;
            sess.suppress_record = true;
            sess.snapshot.clear();
            sess.index = 0;
        });
        push_front(channel_id, limit);
        self.select_home(Some(channel_id));
        SESSION.with(|s| s.borrow_mut().suppress_record = false);
        cx.notify();
    }

    /// Intercepts Ctrl+Tab / Ctrl+Shift+Tab (and Escape while the switcher overlay is open).
    pub(in crate::ui) fn recent_dm_key_down(
        &mut self,
        keys: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(settings) = current() else {
            SESSION.with(|s| *s.borrow_mut() = CycleSession::default());
            return false;
        };
        let active = SESSION.with(|s| s.borrow().active);
        if active && keys.key == "escape" {
            SESSION.with(|s| *s.borrow_mut() = CycleSession::default());
            cx.notify();
            return true;
        }
        if keys.key != "tab"
            || !keys.modifiers.control
            || keys.modifiers.alt
            || keys.modifiers.platform
        {
            return false;
        }
        crate::plugins::note(ID);
        let forward = !keys.modifiers.shift;
        let current_dm = self.current_dm().map(|c| c.id);
        let mut stored = history();
        for ch in &self.stores.private_channels {
            if matches!(ch.kind, 1 | 3) && !stored.contains(&ch.id) {
                stored.push(ch.id);
            }
        }
        let next_target = SESSION.with(|cell| {
            let mut sess = cell.borrow_mut();
            if !sess.active {
                sess.snapshot =
                    sanitize_snapshot(current_dm, &stored, settings.amount_of_users, |id| {
                        self.is_dm_channel(id)
                    });
                if sess.snapshot.is_empty() {
                    return None;
                }
                sess.active = true;
                sess.index = step_index(0, sess.snapshot.len(), forward);
            } else if !sess.snapshot.is_empty() {
                sess.index = step_index(sess.index, sess.snapshot.len(), forward);
            }
            sess.snapshot.get(sess.index).copied()
        });
        let Some(target) = next_target else {
            return true;
        };
        match settings.visual_style {
            VisualStyle::Off => {
                self.commit_cycle(target, settings.amount_of_users, cx);
            }
            VisualStyle::Toast => {
                let name = self.dm_display_title(target);
                let _keep_ms = settings.toast_duration_ms;
                self.show_success_toast(format!("DM: {name}"), cx);
                cx.notify();
            }
            VisualStyle::Overlay => {
                cx.notify();
            }
        }
        true
    }

    /// Commits the cycled DM when Ctrl is released.
    pub(in crate::ui) fn recent_dm_modifiers(
        &mut self,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let target = SESSION.with(|cell| {
            let sess = cell.borrow();
            (sess.active && !modifiers.control)
                .then(|| sess.snapshot.get(sess.index).copied())
                .flatten()
        });
        let Some(target) = target else {
            return;
        };
        let limit = current().map_or(20, |s| s.amount_of_users);
        self.commit_cycle(target, limit, cx);
    }

    /// Alt+Tab-style centered DM switcher overlay shown while cycling with `visualStyle = overlay`.
    pub(in crate::ui) fn recent_dm_switcher_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = current()?;
        if settings.visual_style != VisualStyle::Overlay {
            return None;
        }
        let (active, snapshot, selected_idx) = SESSION.with(|cell| {
            let s = cell.borrow();
            (s.active, s.snapshot.clone(), s.index)
        });
        if !active || snapshot.is_empty() {
            return None;
        }
        let row_len = if settings.overlay_mode == OverlayMode::Current {
            1
        } else {
            settings.overlay_row_length.min(snapshot.len())
        };
        let window_start = (selected_idx + 1).saturating_sub(row_len);
        let slice_end = (window_start + row_len).min(snapshot.len());
        let visible = &snapshot[window_start..slice_end];

        let cards: Vec<AnyElement> = visible
            .iter()
            .enumerate()
            .map(|(offset, &cid)| {
                let real_idx = window_start + offset;
                let selected = real_idx == selected_idx;
                let name = self.dm_display_title(cid);
                let avatar = if settings.overlay_show_avatars {
                    self.stores
                        .private_channels
                        .iter()
                        .find(|ch| ch.id == cid && ch.kind == 1)
                        .and_then(|ch| self.stores.dm_recipient(ch))
                        .and_then(|u| {
                            let (key, url) = avatar_source(u);
                            let cached = self.images.get(&key).cloned();
                            if cached.is_none() {
                                self.want_image(key, url, cx);
                            }
                            cached
                        })
                } else {
                    None
                };
                div()
                    .id(SharedString::from(format!("rdms-item-{cid}")))
                    .w(px(110.))
                    .px(px(10.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(color(if selected {
                        "--border-strong"
                    } else {
                        "--border-subtle"
                    }))
                    .bg(color(if selected {
                        "--interactive-background-selected"
                    } else {
                        "--background-base-lower"
                    }))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .when(settings.overlay_show_avatars, |card| {
                        card.child(
                            div()
                                .size(px(36.))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(color("--background-mod-subtle"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(match avatar {
                                    Some(pic) => {
                                        img(pic).size(px(36.)).rounded_full().into_any_element()
                                    }
                                    None => icon("chat_bubble", 18., "--interactive-text-default")
                                        .into_any_element(),
                                }),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_size(px(12.))
                            .font_weight(FontWeight(if selected { 600. } else { 500. }))
                            .text_color(color(if selected {
                                "--text-strong"
                            } else {
                                "--text-default"
                            }))
                            .child(name),
                    )
                    .into_any_element()
            })
            .collect();

        let count_label = format!("{} / {}", selected_idx + 1, snapshot.len());
        Some(
            deferred(
                div()
                    .id("rdms-overlay-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("rdms-overlay-card")
                            .occlude()
                            .p(px(14.))
                            .rounded(px(12.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-highest"))
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(10.))
                            .child(div().flex().items_center().gap(px(8.)).children(cards))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(color("--text-muted"))
                                    .child(format!(
                                        "Recent DMs • {count_label} • Release Ctrl to switch"
                                    )),
                            ),
                    ),
            )
            .into_any_element(),
        )
    }

    /// Card section offering "Clear RDMS History" button cleanly inside settings.
    pub(in crate::ui) fn recent_dm_switcher_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("rdms-clear-history")
            .h(px(36.))
            .px(px(14.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(color("--control-critical-primary-background-default"))
            .hover(|style| style.bg(color("--control-critical-primary-background-hover")))
            .text_size(px(14.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child("Clear RDMS History")
            .on_click(cx.listener(|this, _, _, cx| {
                clear();
                SESSION.with(|s| *s.borrow_mut() = CycleSession::default());
                this.show_success_toast("Cleared RDMS history".to_owned(), cx);
                cx.notify();
            }))
            .into_any_element()
    }
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_step_wrapping_follow_recent_dm_switcher() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).unwrap();
        assert_eq!(s.visual_style, VisualStyle::Overlay);
        assert_eq!(s.overlay_mode, OverlayMode::Row);
        assert_eq!(s.amount_of_users, 20);
        assert_eq!(s.overlay_row_length, 5);
        assert!(s.overlay_show_avatars);
        assert_eq!(s.toast_duration_ms, 600);

        assert_eq!(step_index(0, 4, true), 1);
        assert_eq!(step_index(3, 4, true), 0);
        assert_eq!(step_index(0, 4, false), 3);
        assert_eq!(step_index(0, 1, true), 0);
    }
}
