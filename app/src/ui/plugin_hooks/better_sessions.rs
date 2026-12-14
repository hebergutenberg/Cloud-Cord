//! BetterSessions (`src/plugins/betterSessions/index.tsx`, GPL-3.0-or-later):
//! custom session names, NEW badges, hover timestamps, Rename dialog, and background session checks.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use super::super::{color, editor_style};
use super::plugin_modal;
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::better_sessions::{
    SavedSession, SessionStoreData, display_session_name, os_accent_rgb, reconcile_sessions,
};
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px, rgba,
};
use serde_json::Value;
use std::cell::RefCell;
use std::time::{Duration, Instant};

const ID: &str = "BetterSessions";
const STORAGE_KEY: &str = "plugin-better-sessions-data";
const POLL_KEY: &str = "plugin-better-sessions-poll";

struct RenameDialog {
    account: String,
    hash: String,
    default_name: String,
    editor: Entity<Editor>,
    _sub: Subscription,
}

#[derive(Default)]
struct HookState {
    loaded: bool,
    data: SessionStoreData,
    last_poll: Option<Instant>,
    rename: Option<RenameDialog>,
}

thread_local! {
    static STATE: RefCell<HookState> = RefCell::new(HookState::default());
}

fn read_in(state: &State) -> Option<(bool, u64)> {
    if !state.is_on(ID) {
        return None;
    }
    let bg = state
        .value(ID, "backgroundCheck")
        .as_bool()
        .unwrap_or(false);
    let interval = state
        .value(ID, "checkInterval")
        .as_f64()
        .unwrap_or(20.0)
        .clamp(1.0, 1440.0) as u64;
    Some((bg, interval))
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in).is_some()
}

fn ensure_loaded(st: &mut HookState) {
    if st.loaded {
        return;
    }
    st.loaded = true;
    if let Some(saved) = crate::storage::get(STORAGE_KEY)
        .and_then(|v| serde_json::from_value::<SessionStoreData>(v).ok())
    {
        st.data = saved;
    }
}

fn persist(data: &SessionStoreData) {
    if let Ok(val) = serde_json::to_value(data) {
        crate::storage::set(STORAGE_KEY, val);
    }
}

pub(in crate::ui) fn close_rename() -> bool {
    STATE.with(|c| c.borrow_mut().rename.take().is_some())
}

pub(in crate::ui) fn is_session_new(account: &str, hash: &str) -> bool {
    if !on() {
        return false;
    }
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        ensure_loaded(&mut st);
        st.data
            .by_account
            .get(account)
            .and_then(|m| m.get(hash))
            .is_some_and(|s| s.is_new)
    })
}

pub(in crate::ui) fn display_name(account: &str, hash: &str, os: &str, platform: &str) -> String {
    if !on() {
        return os.to_owned();
    }
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        ensure_loaded(&mut st);
        let custom = st
            .data
            .by_account
            .get(account)
            .and_then(|m| m.get(hash))
            .map(|s| s.name.as_str());
        display_session_name(custom, os, platform)
    })
}

pub(in crate::ui) fn os_tint(os: &str) -> Option<gpui::Rgba> {
    if !on() {
        return None;
    }
    os_accent_rgb(os).map(|rgb| rgba((rgb << 8) | 0xff))
}

impl Root {
    pub(in crate::ui) fn better_sessions_sync_list(&self, list: &[Value]) {
        if !on() {
            return;
        }
        let Some(uid) = self.stores.current_user.as_ref().map(|u| u.id.to_string()) else {
            return;
        };
        let parsed: Vec<(String, String, String)> = list
            .iter()
            .map(|s| {
                (
                    s["id_hash"].as_str().unwrap_or("").to_owned(),
                    s["client_info"]["os"].as_str().unwrap_or("").to_owned(),
                    s["client_info"]["platform"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned(),
                )
            })
            .collect();
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            let map = st.data.by_account.entry(uid).or_default();
            reconcile_sessions(map, &parsed);
            persist(&st.data);
        });
    }

    pub(in crate::ui) fn better_sessions_poll_tick(&mut self) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some((true, mins)) = crate::plugins::with(read_in) else {
            return;
        };
        if self.stores.current_user.is_none() {
            return;
        }
        let interval = Duration::from_secs(mins * 60);
        let due = STATE.with(|c| {
            let mut st = c.borrow_mut();
            match st.last_poll {
                Some(t) if t.elapsed() < interval => false,
                _ => {
                    st.last_poll = Some(Instant::now());
                    true
                }
            }
        });
        if due {
            let _ = self.requests.send(Request::Fetch {
                key: POLL_KEY.to_owned(),
                route: "/auth/sessions".to_owned(),
            });
        }
    }

    pub(in crate::ui) fn better_sessions_answered(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key != POLL_KEY {
            return false;
        }
        if !on() {
            return true;
        }
        let Some(uid) = self.stores.current_user.as_ref().map(|u| u.id.to_string()) else {
            return true;
        };
        let Some(list) = body["user_sessions"].as_array() else {
            return true;
        };
        let parsed: Vec<(String, String, String)> = list
            .iter()
            .map(|s| {
                (
                    s["id_hash"].as_str().unwrap_or("").to_owned(),
                    s["client_info"]["os"].as_str().unwrap_or("").to_owned(),
                    s["client_info"]["platform"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned(),
                )
            })
            .collect();
        let added = STATE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            let map = st.data.by_account.entry(uid).or_default();
            let added = reconcile_sessions(map, &parsed);
            persist(&st.data);
            added
        });
        if !added.is_empty() {
            self.put_app_toast(
                format!("New login session detected: {}", added.join(", ")),
                true,
                cx,
            );
            cx.notify();
        }
        true
    }

    pub(in crate::ui) fn open_better_session_rename(
        &mut self,
        hash: String,
        os: &str,
        platform: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.stores.current_user.as_ref().map(|u| u.id.to_string()) else {
            return;
        };
        let default_name = crate::plugins::better_sessions::default_session_name(os, platform);
        let current = STATE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.data
                .by_account
                .get(&account)
                .and_then(|m| m.get(&hash))
                .map(|s| s.name.clone())
                .unwrap_or_default()
        });
        let editor = cx.new(|cx| {
            let mut ed = Editor::new(editor_style(), cx);
            ed.set_single_line(true);
            ed.set_text(&current);
            ed.set_placeholder(default_name.clone());
            ed
        });
        let sub = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Submit(_)) {
                this.save_better_session_rename(cx);
            } else if matches!(event, EditorEvent::Cancel) {
                close_rename();
                cx.notify();
            }
        });
        STATE.with(|c| {
            c.borrow_mut().rename = Some(RenameDialog {
                account,
                hash,
                default_name,
                editor,
                _sub: sub,
            });
        });
        cx.notify();
    }

    fn save_better_session_rename(&mut self, cx: &mut Context<Self>) {
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            let Some(dlg) = st.rename.take() else {
                return;
            };
            let next_name = dlg.editor.read(cx).text().trim().to_owned();
            ensure_loaded(&mut st);
            let entry = st
                .data
                .by_account
                .entry(dlg.account)
                .or_default()
                .entry(dlg.hash)
                .or_insert_with(|| SavedSession {
                    name: String::new(),
                    is_new: false,
                });
            entry.name = next_name;
            persist(&st.data);
        });
        cx.notify();
    }

    pub(in crate::ui) fn better_sessions_rename_button(
        &self,
        hash: String,
        os: String,
        platform: String,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        Some(
            div()
                .id(SharedString::from(format!("better-session-rename-{hash}")))
                .px(px(8.))
                .h(px(26.))
                .rounded(px(6.))
                .bg(color("--control-secondary-background-default"))
                .border_1()
                .border_color(color("--control-secondary-border-default"))
                .flex()
                .items_center()
                .text_size(px(12.))
                .font_weight(FontWeight(500.))
                .text_color(color("--control-secondary-text-default"))
                .cursor_pointer()
                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                .child("Rename")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_better_session_rename(hash.clone(), &os, &platform, cx);
                }))
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn better_sessions_timestamp_tip(
        &self,
        id: String,
        label: String,
        raw_timestamp: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !on() || raw_timestamp.trim().is_empty() {
            return div().child(label).into_any_element();
        }
        let nice = chrono::DateTime::parse_from_rfc3339(&raw_timestamp)
            .map(|dt| {
                dt.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or(raw_timestamp);
        self.with_tip(
            id,
            Tip::body(Body::Text(nice.into()), Side::Top),
            div().child(label),
            cx,
        )
        .into_any_element()
    }

    pub(in crate::ui) fn better_sessions_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        STATE.with(|c| {
            let st = c.borrow();
            let dlg = st.rename.as_ref()?;
            let editor = dlg.editor.clone();
            let hint = format!("Default: {}", dlg.default_name);
            let card = plugin_modal::shell("better-sessions-rename", 380.)
                .child(plugin_modal::header(
                    "Rename Session",
                    Some(hint),
                    cx.listener(|_, _, _, cx| {
                        close_rename();
                        cx.notify();
                    }),
                ))
                .child(
                    div().px(px(20.)).pb(px(16.)).child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(editor),
                    ),
                )
                .child(plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "bs-reset",
                        "Reset",
                        cx.listener(|this, _, _, cx| {
                            STATE.with(|cell| {
                                if let Some(d) = cell.borrow().rename.as_ref() {
                                    d.editor.update(cx, |e, _| e.set_text(""));
                                }
                            });
                            this.save_better_session_rename(cx);
                        }),
                    ),
                    plugin_modal::primary_button(
                        "bs-save",
                        "Save",
                        cx.listener(|this, _, _, cx| {
                            this.save_better_session_rename(cx);
                        }),
                    ),
                ]));
            Some(plugin_modal::backdrop(
                "better-sessions-backdrop",
                card,
                cx.listener(|_, _, _, cx| {
                    close_rename();
                    cx.notify();
                }),
            ))
        })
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
        assert_eq!(read_in(&state), Some((false, 20)));
    }
}
