//! Timezones (`src/equicordplugins/timezones`, GPL-3.0-or-later):
//! shows users' local time in message headers and profiles, with local overrides and database sync.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use super::super::{color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::{Editor, EditorEvent};
use crate::net::{Request, ServiceBody};
use crate::plugins::timezones::{KNOWN_ZONES, format_display, parse_database_list, resolve_zone};
use crate::plugins::{self, State};
use chrono::{DateTime, Utc};
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;

const ID: &str = "Timezones";
const STORAGE_KEY: &str = "plugin-timezones-local";
const DB_FETCH_KEY: &str = "plugin-timezones-db";

#[derive(Clone, Debug)]
struct Cfg {
    show_own: bool,
    twenty_four: bool,
    show_info: bool,
    show_header: bool,
    recipient_in_dms: bool,
    show_profile: bool,
    use_db: bool,
    prefer_db: bool,
    show_local: bool,
    db_url: String,
    asked_tz: bool,
}

struct TzDialog {
    user_id: Id,
    user_label: String,
    search: Entity<Editor>,
    selected: Option<String>,
    _sub: Subscription,
}

#[derive(Default)]
struct TzState {
    loaded: bool,
    local_zones: HashMap<String, String>,
    db_zones: HashMap<String, String>,
    db_requested: bool,
    dialog: Option<TzDialog>,
}

thread_local! {
    static STATE: RefCell<TzState> = RefCell::new(TzState::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let db_url = state
        .value(ID, "databaseUrl")
        .as_str()
        .unwrap_or("https://timezone.creations.works")
        .trim_end_matches('/')
        .to_owned();
    Some(Cfg {
        show_own: flag("showOwnTimezone"),
        twenty_four: flag("twentyFourHourFormat"),
        show_info: flag("showTimezoneInfo"),
        show_header: flag("showMessageHeaderTime"),
        recipient_in_dms: flag("recipientTimezoneInDms"),
        show_profile: flag("showProfileTime"),
        use_db: flag("useDatabase"),
        prefer_db: flag("preferDatabaseOverLocal"),
        show_local: flag("showLocalTimezone"),
        db_url,
        asked_tz: flag("askedTimezone"),
    })
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(read_in).is_some()
}

fn ensure_loaded(st: &mut TzState) {
    if st.loaded {
        return;
    }
    st.loaded = true;
    if let Some(val) = crate::storage::get(STORAGE_KEY)
        && let Ok(map) = serde_json::from_value::<HashMap<String, String>>(val)
    {
        st.local_zones = map;
    }
}

fn persist_local(map: &HashMap<String, String>) {
    if let Ok(val) = serde_json::to_value(map) {
        crate::storage::set(STORAGE_KEY, val);
    }
}

pub(in crate::ui) fn close_modal() -> bool {
    STATE.with(|c| c.borrow_mut().dialog.take().is_some())
}

fn resolve_for_user(cfg: &Cfg, uid: Id) -> Option<String> {
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        ensure_loaded(&mut st);
        let key = uid.to_string();
        let local = st.local_zones.get(&key).cloned();
        let db = if cfg.use_db {
            st.db_zones.get(&key).cloned()
        } else {
            None
        };
        if cfg.use_db && (cfg.prefer_db || local.is_none()) {
            db.or(local)
        } else {
            local.or(db)
        }
    })
}

impl Root {
    pub(in crate::ui) fn timezones_ensure_db(&self) {
        if plugins::bypassed() {
            return;
        }
        let Some(cfg) = plugins::with(read_in) else {
            return;
        };
        let _ = cfg.asked_tz;
        if !cfg.use_db || cfg.db_url.is_empty() {
            return;
        }
        let due = STATE.with(|c| {
            let mut st = c.borrow_mut();
            if st.db_requested {
                false
            } else {
                st.db_requested = true;
                true
            }
        });
        if due {
            let _ = self.requests.send(Request::PluginService {
                key: DB_FETCH_KEY.to_owned(),
                method: reqwest::Method::GET,
                url: format!("{}/list", cfg.db_url),
                bearer: None,
                body: ServiceBody::None,
                exchange: false,
            });
        }
    }

    pub(in crate::ui) fn timezones_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key != DB_FETCH_KEY {
            return false;
        }
        if body["ok"].as_bool() == Some(true) {
            let parsed = parse_database_list(&body["body"]);
            STATE.with(|c| {
                c.borrow_mut().db_zones = parsed;
            });
            cx.notify();
        }
        true
    }

    pub(in crate::ui) fn timezones_message_badge(
        &self,
        id_prefix: String,
        author_id: Id,
        channel_id: Id,
        timestamp: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if plugins::bypassed() {
            return None;
        }
        let cfg = plugins::with(read_in)?;
        if !cfg.show_header {
            return None;
        }
        self.timezones_ensure_db();
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let target_user = if Some(author_id) == me {
            if cfg.recipient_in_dms
                && let Some(recipient) = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|dm| dm.id == channel_id && dm.kind == 1)
                    .and_then(|dm| self.stores.dm_recipient(dm))
            {
                recipient.id
            } else if cfg.show_own {
                author_id
            } else {
                return None;
            }
        } else {
            author_id
        };
        let tz = resolve_for_user(&cfg, target_user)?;
        let (shown, long) = format_display(
            &tz,
            timestamp,
            cfg.twenty_four,
            cfg.show_info,
            cfg.show_local,
            true,
        )?;
        Some(
            self.with_tip(
                id_prefix,
                Tip::body(Body::Text(long.into()), Side::Top),
                div()
                    .ml(px(6.))
                    .text_size(px(12.))
                    .line_height(px(22.))
                    .text_color(color("--channels-default"))
                    .child(format!("({shown})")),
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn timezones_profile_badge(
        &self,
        id_prefix: String,
        user_id: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if plugins::bypassed() {
            return None;
        }
        let cfg = plugins::with(read_in)?;
        if !cfg.show_profile {
            return None;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        if Some(user_id) == me && !cfg.show_own {
            return None;
        }
        self.timezones_ensure_db();
        let tz = resolve_for_user(&cfg, user_id)?;
        let (shown, long) = format_display(
            &tz,
            Utc::now(),
            cfg.twenty_four,
            cfg.show_info,
            cfg.show_local,
            false,
        )?;
        Some(
            self.with_tip(
                id_prefix,
                Tip::body(Body::Text(long.into()), Side::Top),
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(color("--background-mod-subtle"))
                    .text_size(px(11.))
                    .text_color(color("--text-muted"))
                    .child(shown),
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn open_timezone_modal(
        &mut self,
        user_id: Id,
        user_label: String,
        cx: &mut Context<Self>,
    ) {
        let current = STATE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.local_zones.get(&user_id.to_string()).cloned()
        });
        let search = cx.new(|cx| {
            let mut e = Editor::new(editor_style(), cx);
            e.set_single_line(true);
            e.set_placeholder("Filter IANA timezone or type UTC+2...".to_owned());
            if let Some(ref cur) = current {
                e.set_text(cur);
            }
            e
        });
        let sub = cx.subscribe(&search, |_, _, ev: &EditorEvent, cx| {
            if matches!(ev, EditorEvent::Edited | EditorEvent::Submit(_)) {
                cx.notify();
            } else if matches!(ev, EditorEvent::Cancel) {
                close_modal();
                cx.notify();
            }
        });
        STATE.with(|c| {
            c.borrow_mut().dialog = Some(TzDialog {
                user_id,
                user_label,
                search,
                selected: current,
                _sub: sub,
            });
        });
        cx.notify();
    }

    pub(in crate::ui) fn timezones_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        STATE.with(|c| {
            let st = c.borrow();
            let dlg = st.dialog.as_ref()?;
            let user_id = dlg.user_id;
            let user_label = dlg.user_label.clone();
            let search = dlg.search.clone();
            let query = search.read(cx).text().trim().to_owned();
            let q_lower = query.to_ascii_lowercase();
            let selected = dlg.selected.clone();
            let custom_zone =
                (!query.is_empty() && resolve_zone(&query).is_some()).then(|| query.clone());
            let mut choices: Vec<(&'static str, String)> = KNOWN_ZONES
                .iter()
                .filter(|z| {
                    q_lower.is_empty()
                        || z.id.to_ascii_lowercase().contains(&q_lower)
                        || z.abbr.to_ascii_lowercase().contains(&q_lower)
                })
                .take(40)
                .map(|z| {
                    let sign = if z.offset_minutes >= 0 { '+' } else { '-' };
                    let abs = z.offset_minutes.abs();
                    (
                        z.id,
                        format!(
                            "{} ({} UTC{}{:02}:{:02})",
                            z.id,
                            z.abbr,
                            sign,
                            abs / 60,
                            abs % 60
                        ),
                    )
                })
                .collect();
            if let Some(ref c) = custom_zone
                && !choices.iter().any(|(id, _)| id.eq_ignore_ascii_case(c))
            {
                let owned = c.clone();
                choices.insert(0, ("__custom", format!("Use custom: {owned}")));
            }
            let card = plugin_modal::shell("timezone-modal", 400.)
                .child(plugin_modal::header(
                    "Set Local Timezone",
                    Some(format!("User: {user_label}")),
                    cx.listener(|_, _, _, cx| {
                        close_modal();
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .px(px(20.))
                        .pb(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(6.))
                                .bg(color("--input-background-default"))
                                .border_1()
                                .border_color(color("--input-border-default"))
                                .child(search),
                        )
                        .child(
                            div()
                                .id("tz-list-scroll")
                                .max_h(px(220.))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .children(choices.into_iter().enumerate().map(
                                    |(i, (raw_id, label))| {
                                        let val = if raw_id == "__custom" {
                                            query.clone()
                                        } else {
                                            raw_id.to_owned()
                                        };
                                        let active = selected.as_deref() == Some(val.as_str());
                                        div()
                                            .id(SharedString::from(format!("tz-opt-{i}")))
                                            .h(px(28.))
                                            .px(px(8.))
                                            .rounded(px(6.))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .bg(color(if active {
                                                "--background-mod-strong"
                                            } else {
                                                "--background-surface-higher"
                                            }))
                                            .hover(|s| {
                                                s.bg(color("--interactive-background-hover"))
                                            })
                                            .text_size(px(13.))
                                            .text_color(color("--text-strong"))
                                            .child(label)
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                STATE.with(|cell| {
                                                    if let Some(d) =
                                                        cell.borrow_mut().dialog.as_mut()
                                                    {
                                                        d.selected = Some(val.clone());
                                                    }
                                                });
                                                cx.notify();
                                            }))
                                    },
                                )),
                        ),
                )
                .child(plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "tz-clear",
                        "Delete Timezone",
                        cx.listener(move |_, _, _, cx| {
                            STATE.with(|cell| {
                                let mut s = cell.borrow_mut();
                                ensure_loaded(&mut s);
                                s.local_zones.remove(&user_id.to_string());
                                persist_local(&s.local_zones);
                                s.dialog = None;
                            });
                            cx.notify();
                        }),
                    ),
                    plugin_modal::primary_button(
                        "tz-save",
                        "Save",
                        cx.listener(move |_, _, _, cx| {
                            STATE.with(|cell| {
                                let mut s = cell.borrow_mut();
                                ensure_loaded(&mut s);
                                if let Some(d) = s.dialog.take()
                                    && let Some(choice) = d.selected
                                {
                                    s.local_zones.insert(user_id.to_string(), choice);
                                    persist_local(&s.local_zones);
                                }
                            });
                            cx.notify();
                        }),
                    ),
                ]));
            Some(plugin_modal::backdrop(
                "tz-modal-backdrop",
                card,
                cx.listener(|_, _, _, cx| {
                    close_modal();
                    cx.notify();
                }),
            ))
        })
    }

    pub(in crate::ui) fn timezones_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let me_id = self.stores.current_user.as_ref().map_or(0, |u| u.id);
        let me_name = self
            .stores
            .current_user
            .as_ref()
            .map_or_else(|| "Yourself".to_owned(), |u| u.display_name().to_owned());
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(
                action_chip("tz-set-own", "Set Own Local Timezone", true, me_id == 0).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if me_id != 0 {
                            this.open_timezone_modal(me_id, me_name.clone(), cx);
                        }
                    }),
                ),
            )
            .child(
                action_chip("tz-refresh-db", "Refresh Database Timezones", false, false).on_click(
                    cx.listener(|this, _, _, cx| {
                        STATE.with(|c| c.borrow_mut().db_requested = false);
                        this.timezones_ensure_db();
                        this.put_app_toast("Refreshing timezone database...".to_owned(), false, cx);
                        cx.notify();
                    }),
                ),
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
        assert!(cfg.show_own);
        assert!(!cfg.twenty_four);
        assert!(cfg.show_info);
        assert!(cfg.show_header);
        assert!(!cfg.recipient_in_dms);
        assert!(cfg.show_profile);
        assert!(cfg.use_db);
        assert!(cfg.prefer_db);
        assert!(!cfg.show_local);
        assert!(!cfg.asked_tz);
        assert_eq!(cfg.db_url, "https://timezone.creations.works");
    }
}
