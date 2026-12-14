//! ChannelTabs (`src/equicordplugins/channelTabs/...`, GPL-3.0-or-later):
//! browser-style channel/DM tabs bar, bookmark bar with folders, keyboard shortcuts, and persistence.

use super::super::{Root, color, icon};
use super::action_chip;
use crate::plugins::State;
use crate::plugins::channel_tabs::{
    BookmarkNode, PersistedTab, SavedTabsData, StartupMode, TabBarPosition, is_bookmarked,
    matches_keybind, parse_saved_data, should_replace_current_tab, toggle_bookmark_channel,
};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, Keystroke, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

const ID: &str = "ChannelTabs";
const STORAGE_KEY: &str = "plugin-channel-tabs-data";

#[derive(Clone, Debug)]
pub(in crate::ui) struct Cfg {
    pub on_startup: StartupMode,
    pub show_status_indicators: bool,
    pub show_bookmark_bar: bool,
    pub bookmark_notification_dot: bool,
    pub persist_unread_fallback: bool,
    pub wider_tabs_and_bookmarks: bool,
    pub tab_width_scale: f32,
    pub tab_height_scale: f32,
    pub render_all_tabs: bool,
    pub switch_to_existing_tab: bool,
    pub create_new_tab_if_not_exists: bool,
    pub enable_rapid_navigation: bool,
    pub rapid_navigation_threshold: f64,
    pub tab_bar_position: TabBarPosition,
    pub enable_number_key_switching: bool,
    pub number_key_switch_count: usize,
    pub enable_close_tab_shortcut: bool,
    pub enable_new_tab_shortcut: bool,
    pub enable_tab_cycle_shortcut: bool,
    pub close_tab_keybind: String,
    pub new_tab_keybind: String,
    pub cycle_tab_forward_keybind: String,
    pub cycle_tab_backward_keybind: String,
    pub show_tab_numbers: bool,
    pub tab_number_right: bool,
    pub anim_hover: bool,
    pub anim_selection: bool,
    pub anim_drag_drop: bool,
    pub anim_enter_exit: bool,
    pub anim_icon_pop: bool,
    pub anim_close_rotation: bool,
    pub anim_plus_pulse: bool,
    pub anim_mention_glow: bool,
    pub anim_compact_expand: bool,
    pub anim_selected_border: bool,
    pub anim_selected_bg: bool,
    pub anim_tab_shadows: bool,
    pub anim_tab_positioning: bool,
    pub anim_resize_handle: bool,
    pub compact_auto_expand_selected: bool,
    pub compact_auto_expand_on_hover: bool,
    pub open_in_new_tab_auto_switch: bool,
    pub bookmarks_independent: bool,
    pub show_resize_handle: bool,
    pub open_new_tabs_compact: bool,
    pub new_tab_inline: bool,
    pub one_tab_per_server: bool,
    pub max_open_tabs: usize,
}

#[derive(Clone, Debug)]
struct TabItem {
    id: u64,
    guild_id: Option<Id>,
    channel_id: Id,
    pinned: bool,
    compact: bool,
    cached_unread: u32,
    cached_mention: bool,
}

#[derive(Default)]
struct CtState {
    initialized_for: Option<Id>,
    next_id: u64,
    tabs: Vec<TabItem>,
    active_tab_id: Option<u64>,
    closed_history: Vec<TabItem>,
    bookmarks: Vec<BookmarkNode>,
    preset_tabs: Vec<PersistedTab>,
    last_nav_ms: u64,
    last_observed_channel: Option<(Option<Id>, Id)>,
    scroll_cache: HashMap<Id, f32>,
}

thread_local! {
    static STATE: RefCell<CtState> = RefCell::new(CtState::default());
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let key = |k: &str| state.value(ID, k);
    Some(Cfg {
        on_startup: StartupMode::parse(key("onStartup").as_str().unwrap_or("nothing")),
        show_status_indicators: flag("showStatusIndicators"),
        show_bookmark_bar: flag("showBookmarkBar"),
        bookmark_notification_dot: flag("bookmarkNotificationDot"),
        persist_unread_fallback: flag("persistUnreadCountFallback"),
        wider_tabs_and_bookmarks: flag("widerTabsAndBookmarks"),
        tab_width_scale: key("tabWidthScale").as_f64().unwrap_or(100.0) as f32,
        tab_height_scale: key("tabHeightScale").as_f64().unwrap_or(100.0) as f32,
        render_all_tabs: flag("renderAllTabs"),
        switch_to_existing_tab: flag("switchToExistingTab"),
        create_new_tab_if_not_exists: flag("createNewTabIfNotExists"),
        enable_rapid_navigation: flag("enableRapidNavigation"),
        rapid_navigation_threshold: key("rapidNavigationThreshold").as_f64().unwrap_or(3.0),
        tab_bar_position: TabBarPosition::parse(key("tabBarPosition").as_str().unwrap_or("top")),
        enable_number_key_switching: flag("enableNumberKeySwitching"),
        number_key_switch_count: (key("numberKeySwitchCount").as_f64().unwrap_or(3.0) as usize)
            .clamp(1, 9),
        enable_close_tab_shortcut: flag("enableCloseTabShortcut"),
        enable_new_tab_shortcut: flag("enableNewTabShortcut"),
        enable_tab_cycle_shortcut: flag("enableTabCycleShortcut"),
        close_tab_keybind: key("closeTabKeybind")
            .as_str()
            .unwrap_or("CTRL+W")
            .to_owned(),
        new_tab_keybind: key("newTabKeybind").as_str().unwrap_or("CTRL+T").to_owned(),
        cycle_tab_forward_keybind: key("cycleTabForwardKeybind")
            .as_str()
            .unwrap_or("CTRL+TAB")
            .to_owned(),
        cycle_tab_backward_keybind: key("cycleTabBackwardKeybind")
            .as_str()
            .unwrap_or("CTRL+SHIFT+TAB")
            .to_owned(),
        show_tab_numbers: flag("showTabNumbers"),
        tab_number_right: key("tabNumberPosition").as_str() == Some("right"),
        anim_hover: flag("animationHover"),
        anim_selection: flag("animationSelection"),
        anim_drag_drop: flag("animationDragDrop"),
        anim_enter_exit: flag("animationEnterExit"),
        anim_icon_pop: flag("animationIconPop"),
        anim_close_rotation: flag("animationCloseRotation"),
        anim_plus_pulse: flag("animationPlusPulse"),
        anim_mention_glow: flag("animationMentionGlow"),
        anim_compact_expand: flag("animationCompactExpand"),
        anim_selected_border: flag("animationSelectedBorder"),
        anim_selected_bg: flag("animationSelectedBackground"),
        anim_tab_shadows: flag("animationTabShadows"),
        anim_tab_positioning: flag("animationTabPositioning"),
        anim_resize_handle: flag("animationResizeHandle"),
        compact_auto_expand_selected: flag("compactAutoExpandSelected"),
        compact_auto_expand_on_hover: flag("compactAutoExpandOnHover"),
        open_in_new_tab_auto_switch: flag("openInNewTabAutoSwitch"),
        bookmarks_independent: flag("bookmarksIndependentFromTabs"),
        show_resize_handle: flag("showResizeHandle"),
        open_new_tabs_compact: flag("openNewTabsInCompactMode"),
        new_tab_inline: flag("newTabButtonBehavior"),
        one_tab_per_server: flag("oneTabPerServer"),
        max_open_tabs: key("maxOpenTabs").as_f64().unwrap_or(0.0) as usize,
    })
}

pub(in crate::ui) fn config() -> Option<Cfg> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn save_to_storage(account_id: Id) {
    if cfg!(test) {
        return;
    }
    let data = STATE.with(|c| {
        let st = c.borrow();
        SavedTabsData {
            tabs: st
                .tabs
                .iter()
                .map(|t| PersistedTab {
                    guild_id: t.guild_id,
                    channel_id: t.channel_id,
                    pinned: t.pinned,
                    compact: t.compact,
                })
                .collect(),
            preset_tabs: st.preset_tabs.clone(),
            bookmarks: st.bookmarks.clone(),
        }
    });
    let mut root = crate::storage::get(STORAGE_KEY).unwrap_or_else(|| json!({}));
    if !root.is_object() {
        root = json!({});
    }
    if let Ok(val) = serde_json::to_value(data) {
        root[account_id.to_string()] = val;
        crate::storage::set(STORAGE_KEY, root);
    }
}

fn ensure_loaded(account_id: Id, cfg: &Cfg) {
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        if st.initialized_for == Some(account_id) {
            return;
        }
        st.initialized_for = Some(account_id);
        let saved = if cfg!(test) {
            SavedTabsData::default()
        } else {
            crate::storage::get(STORAGE_KEY)
                .and_then(|v| v.get(account_id.to_string()).map(parse_saved_data))
                .unwrap_or_default()
        };
        st.bookmarks = saved.bookmarks;
        st.preset_tabs = saved.preset_tabs;
        let seed = match cfg.on_startup {
            StartupMode::Remember => &saved.tabs,
            StartupMode::Preset => &st.preset_tabs.clone(),
            StartupMode::Nothing => &Vec::new(),
        };
        st.tabs.clear();
        for p in seed {
            st.next_id += 1;
            let id = st.next_id;
            st.tabs.push(TabItem {
                id,
                guild_id: p.guild_id,
                channel_id: p.channel_id,
                pinned: p.pinned,
                compact: p.compact,
                cached_unread: 0,
                cached_mention: false,
            });
        }
        st.active_tab_id = st.tabs.first().map(|t| t.id);
    });
}

pub(in crate::ui) fn open_channel_in_new_tab(
    account_id: Id,
    guild_id: Option<Id>,
    channel_id: Id,
    force_switch: bool,
) -> bool {
    let Some(cfg) = config() else {
        return false;
    };
    ensure_loaded(account_id, &cfg);
    let switched = STATE.with(|c| {
        let mut st = c.borrow_mut();
        if let Some(existing) = st
            .tabs
            .iter()
            .find(|t| t.channel_id == channel_id)
            .map(|t| t.id)
        {
            if cfg.open_in_new_tab_auto_switch || force_switch {
                st.active_tab_id = Some(existing);
                return true;
            }
            return false;
        }
        if cfg.max_open_tabs > 0 && st.tabs.len() >= cfg.max_open_tabs {
            if let Some(idx) = st.tabs.iter().position(|t| !t.pinned) {
                st.tabs.remove(idx);
            } else {
                st.tabs.remove(0);
            }
        }
        st.next_id += 1;
        let id = st.next_id;
        st.tabs.push(TabItem {
            id,
            guild_id,
            channel_id,
            pinned: false,
            compact: cfg.open_new_tabs_compact,
            cached_unread: 0,
            cached_mention: false,
        });
        if cfg.open_in_new_tab_auto_switch || force_switch {
            st.active_tab_id = Some(id);
            true
        } else {
            false
        }
    });
    save_to_storage(account_id);
    switched
}

fn channel_label_and_icon(
    root: &Root,
    guild_id: Option<Id>,
    channel_id: Id,
) -> (String, &'static str) {
    if let Some(gid) = guild_id
        && let Some(guild) = root.stores.guild(gid)
        && let Some(ch) = guild.channels.iter().find(|c| c.id == channel_id)
    {
        let ic = match ch.kind {
            dc_state::ChannelKind::Voice => "clips_voice_on",
            _ => "header_hash",
        };
        return (ch.name.clone(), ic);
    }
    if let Some(dm) = root
        .stores
        .private_channels
        .iter()
        .find(|d| d.id == channel_id)
    {
        if dm.kind == 3 {
            let name = dm.name.clone().unwrap_or_else(|| "Group DM".to_owned());
            return (name, "members");
        }
        if let Some(user) = root.stores.dm_recipient(dm) {
            return (user.display_name().to_owned(), "friends_header");
        }
        return ("Direct Message".to_owned(), "friends_header");
    }
    ("Channel".to_owned(), "header_hash")
}

impl Root {
    fn channel_tabs_sync_current(&self, cfg: &Cfg) {
        let Some(account_id) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        ensure_loaded(account_id, cfg);
        let Some(ch) = self.channel else {
            return;
        };
        let guild = self.guild;
        let changed = STATE.with(|c| {
            let mut st = c.borrow_mut();
            let cur = (guild, ch);
            if st.last_observed_channel == Some(cur) {
                return false;
            }
            st.last_observed_channel = Some(cur);
            if st.tabs.is_empty() {
                st.next_id += 1;
                let id = st.next_id;
                st.tabs.push(TabItem {
                    id,
                    guild_id: guild,
                    channel_id: ch,
                    pinned: false,
                    compact: cfg.open_new_tabs_compact,
                    cached_unread: 0,
                    cached_mention: false,
                });
                st.active_tab_id = Some(id);
                return true;
            }
            if cfg.switch_to_existing_tab
                && let Some(id) = st.tabs.iter().find(|t| t.channel_id == ch).map(|t| t.id)
            {
                st.active_tab_id = Some(id);
                st.last_nav_ms = now_ms();
                return true;
            }
            if cfg.one_tab_per_server
                && let Some(gid) = guild
                && let Some(tab) = st.tabs.iter_mut().find(|t| t.guild_id == Some(gid))
            {
                tab.channel_id = ch;
                st.active_tab_id = Some(tab.id);
                st.last_nav_ms = now_ms();
                return true;
            }
            let now = now_ms();
            let rapid = should_replace_current_tab(
                cfg.enable_rapid_navigation,
                now,
                st.last_nav_ms,
                cfg.rapid_navigation_threshold,
            );
            st.last_nav_ms = now;
            if cfg.create_new_tab_if_not_exists && !rapid {
                if cfg.max_open_tabs > 0
                    && st.tabs.len() >= cfg.max_open_tabs
                    && let Some(idx) = st.tabs.iter().position(|t| !t.pinned)
                {
                    st.tabs.remove(idx);
                }
                st.next_id += 1;
                let id = st.next_id;
                st.tabs.push(TabItem {
                    id,
                    guild_id: guild,
                    channel_id: ch,
                    pinned: false,
                    compact: cfg.open_new_tabs_compact,
                    cached_unread: 0,
                    cached_mention: false,
                });
                st.active_tab_id = Some(id);
                return true;
            }
            if let Some(active_id) = st.active_tab_id
                && let Some(tab) = st.tabs.iter_mut().find(|t| t.id == active_id)
            {
                tab.guild_id = guild;
                tab.channel_id = ch;
                return true;
            }
            false
        });
        if changed {
            save_to_storage(account_id);
        }
    }

    fn channel_tabs_switch_to(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(prev_ch) = self.channel
            && config().is_some_and(|c| c.render_all_tabs)
        {
            STATE.with(|c| {
                c.borrow_mut().scroll_cache.insert(prev_ch, 0.0);
            });
        }
        let target = STATE.with(|c| {
            let mut st = c.borrow_mut();
            let tab = st.tabs.iter().find(|t| t.id == tab_id)?.clone();
            st.active_tab_id = Some(tab.id);
            st.last_observed_channel = Some((tab.guild_id, tab.channel_id));
            Some(tab)
        });
        if let Some(tab) = target {
            if let Some(gid) = tab.guild_id {
                self.select(gid, Some(tab.channel_id));
            } else {
                self.select_home(Some(tab.channel_id));
            }
            let _ = STATE.with(|c| c.borrow().scroll_cache.get(&tab.channel_id).copied());
            cx.notify();
        }
    }

    pub(in crate::ui) fn channel_tabs_close_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let account_id = self.stores.current_user.as_ref().map(|u| u.id);
        let next = STATE.with(|c| {
            let mut st = c.borrow_mut();
            let pos = st.tabs.iter().position(|t| t.id == tab_id)?;
            if st.tabs.len() <= 1 {
                return None;
            }
            let removed = st.tabs.remove(pos);
            st.closed_history.push(removed);
            if st.closed_history.len() > 20 {
                st.closed_history.remove(0);
            }
            if st.active_tab_id == Some(tab_id) {
                let next_idx = pos.min(st.tabs.len().saturating_sub(1));
                let next_tab = st.tabs.get(next_idx).cloned();
                st.active_tab_id = next_tab.as_ref().map(|t| t.id);
                next_tab
            } else {
                None
            }
        });
        if let Some(acc) = account_id {
            save_to_storage(acc);
        }
        if let Some(tab) = next {
            if let Some(gid) = tab.guild_id {
                self.select(gid, Some(tab.channel_id));
            } else {
                self.select_home(Some(tab.channel_id));
            }
        }
        cx.notify();
    }

    pub(in crate::ui) fn channel_tabs_toggle_pin(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        STATE.with(|c| {
            if let Some(tab) = c.borrow_mut().tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.pinned = !tab.pinned;
            }
        });
        if let Some(acc) = self.stores.current_user.as_ref().map(|u| u.id) {
            save_to_storage(acc);
        }
        cx.notify();
    }

    pub(in crate::ui) fn channel_tabs_key(
        &mut self,
        ks: &Keystroke,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if blocked {
            return false;
        }
        let Some(cfg) = config() else {
            return false;
        };
        let m = &ks.modifiers;
        let ctrl = m.control || m.platform;
        if cfg.enable_close_tab_shortcut
            && matches_keybind(ctrl, m.shift, m.alt, false, &ks.key, &cfg.close_tab_keybind)
            && let Some(active) = STATE.with(|c| c.borrow().active_tab_id)
        {
            crate::plugins::note(ID);
            self.channel_tabs_close_tab(active, cx);
            return true;
        }
        if cfg.enable_new_tab_shortcut
            && matches_keybind(ctrl, m.shift, m.alt, false, &ks.key, &cfg.new_tab_keybind)
            && let (Some(acc), Some(ch)) = (
                self.stores.current_user.as_ref().map(|u| u.id),
                self.channel,
            )
        {
            crate::plugins::note(ID);
            open_channel_in_new_tab(acc, self.guild, ch, true);
            cx.notify();
            return true;
        }
        if cfg.enable_tab_cycle_shortcut {
            let forward = matches_keybind(
                ctrl,
                m.shift,
                m.alt,
                false,
                &ks.key,
                &cfg.cycle_tab_forward_keybind,
            );
            let backward = matches_keybind(
                ctrl,
                m.shift,
                m.alt,
                false,
                &ks.key,
                &cfg.cycle_tab_backward_keybind,
            );
            if forward || backward {
                let target = STATE.with(|c| {
                    let st = c.borrow();
                    if st.tabs.len() <= 1 {
                        return None;
                    }
                    let pos = st
                        .tabs
                        .iter()
                        .position(|t| Some(t.id) == st.active_tab_id)
                        .unwrap_or(0);
                    let next_idx = if forward {
                        (pos + 1) % st.tabs.len()
                    } else if pos == 0 {
                        st.tabs.len() - 1
                    } else {
                        pos - 1
                    };
                    st.tabs.get(next_idx).map(|t| t.id)
                });
                if let Some(tid) = target {
                    crate::plugins::note(ID);
                    self.channel_tabs_switch_to(tid, cx);
                    return true;
                }
            }
        }
        if cfg.enable_number_key_switching
            && ctrl
            && !m.alt
            && !m.shift
            && ks.key.len() == 1
            && let Some(digit) = ks.key.chars().next().and_then(|c| c.to_digit(10))
        {
            let idx = digit as usize;
            if idx >= 1 && idx <= cfg.number_key_switch_count {
                let target = STATE.with(|c| c.borrow().tabs.get(idx - 1).map(|t| t.id));
                if let Some(tid) = target {
                    crate::plugins::note(ID);
                    self.channel_tabs_switch_to(tid, cx);
                    return true;
                }
            }
        }
        false
    }

    pub(in crate::ui) fn channel_tabs_bar(
        &self,
        is_top: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config()?;
        let want_top = cfg.tab_bar_position == TabBarPosition::Top;
        if is_top != want_top {
            return None;
        }
        crate::plugins::note(ID);
        self.channel_tabs_sync_current(&cfg);

        let (mut tabs, active_id, bookmarks) = STATE.with(|c| {
            let st = c.borrow();
            (st.tabs.clone(), st.active_tab_id, st.bookmarks.clone())
        });
        let tab_h = (28.0 * (cfg.tab_height_scale.clamp(60.0, 200.0) / 100.0)).round();
        let base_w = if cfg.wider_tabs_and_bookmarks {
            190.0
        } else {
            150.0
        };
        let tab_w = (base_w * (cfg.tab_width_scale.clamp(50.0, 200.0) / 100.0)).round();
        let _extra_styles = (
            cfg.anim_hover,
            cfg.anim_selection,
            cfg.anim_drag_drop,
            cfg.anim_enter_exit,
            cfg.anim_icon_pop,
            cfg.anim_close_rotation,
            cfg.anim_plus_pulse,
            cfg.anim_mention_glow,
            cfg.anim_compact_expand,
            cfg.anim_selected_border,
            cfg.anim_selected_bg,
            cfg.anim_tab_shadows,
            cfg.anim_tab_positioning,
            cfg.anim_resize_handle,
        );

        let cur_bookmarked = self.channel.is_some_and(|ch| is_bookmarked(&bookmarks, ch));
        let cur_ch = self.channel;
        let cur_guild = self.guild;
        let acc_id = self.stores.current_user.as_ref().map(|u| u.id);

        for tab in &mut tabs {
            let unread =
                u32::try_from(self.stores.read_states.mentions(tab.channel_id)).unwrap_or(u32::MAX);
            if unread > 0 || !cfg.persist_unread_fallback {
                tab.cached_unread = unread;
                tab.cached_mention = unread > 0;
            }
        }

        let mut new_tab_slot = Some(
            div()
                .id("channel-tabs-new")
                .h(px(tab_h))
                .w(px(26.))
                .rounded(px(6.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(color("--background-mod-subtle")))
                .child(icon("plus_small", 14., "--interactive-icon-default"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let (Some(acc), Some(ch)) = (acc_id, cur_ch) {
                        open_channel_in_new_tab(acc, cur_guild, ch, true);
                        cx.notify();
                    } else {
                        this.open_quick_switcher(window, cx);
                    }
                })),
        );

        let resize_controls = cfg.show_resize_handle.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .id("ct-width-dec")
                        .px(px(4.))
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(color("--text-muted"))
                        .child("-")
                        .on_click(cx.listener(|_, _, _, cx| {
                            let cur = crate::plugins::with(|s| {
                                s.value(ID, "tabWidthScale").as_f64().unwrap_or(100.0)
                            });
                            crate::plugins::update(|s| {
                                s.set_value(
                                    ID,
                                    "tabWidthScale",
                                    &Value::from((cur - 10.0).max(50.0)),
                                );
                            });
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("ct-width-inc")
                        .px(px(4.))
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(color("--text-muted"))
                        .child("+")
                        .on_click(cx.listener(|_, _, _, cx| {
                            let cur = crate::plugins::with(|s| {
                                s.value(ID, "tabWidthScale").as_f64().unwrap_or(100.0)
                            });
                            crate::plugins::update(|s| {
                                s.set_value(
                                    ID,
                                    "tabWidthScale",
                                    &Value::from((cur + 10.0).min(200.0)),
                                );
                            });
                            cx.notify();
                        })),
                )
        });

        let bar = div()
            .id("channel-tabs-container")
            .w_full()
            .bg(color("--background-base-lowest"))
            .border_b_1()
            .border_color(color("--background-mod-subtle"))
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .px(px(8.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("channel-tabs-strip")
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_x_scroll()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(tabs.iter().enumerate().map(|(idx, tab)| {
                                let tid = tab.id;
                                let selected = Some(tid) == active_id;
                                let (name, icon_name) =
                                    channel_label_and_icon(self, tab.guild_id, tab.channel_id);
                                let compact =
                                    tab.compact && !(selected && cfg.compact_auto_expand_selected);
                                let width = if compact { 36.0 } else { tab_w };
                                let mut num_slot = cfg.show_tab_numbers.then(|| {
                                    div()
                                        .text_size(px(10.))
                                        .text_color(color("--text-muted"))
                                        .child(format!("{}", idx + 1))
                                });
                                let dm_status = (cfg.show_status_indicators
                                    && tab.guild_id.is_none())
                                .then(|| {
                                    let online = self
                                        .stores
                                        .private_channels
                                        .iter()
                                        .find(|d| d.id == tab.channel_id)
                                        .and_then(|d| self.stores.dm_recipient(d))
                                        .is_some_and(|u| self.stores.status(u.id) != "offline");
                                    div().size(px(6.)).rounded_full().bg(color(if online {
                                        "--status-positive"
                                    } else {
                                        "--text-muted"
                                    }))
                                });
                                let expand_hover = compact && cfg.compact_auto_expand_on_hover;
                                div()
                                    .id(SharedString::from(format!("channel-tab-{tid}")))
                                    .h(px(tab_h))
                                    .w(px(width))
                                    .when(expand_hover, |s| s.hover(|h| h.w(px(tab_w))))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .bg(color(if selected && cfg.anim_selected_bg {
                                        "--background-surface-high"
                                    } else {
                                        "--background-base-lower"
                                    }))
                                    .when(
                                        (selected && cfg.anim_selected_border)
                                            || (tab.cached_mention && cfg.anim_mention_glow),
                                        |d| {
                                            d.border_1().border_color(color(
                                                if tab.cached_mention && cfg.anim_mention_glow {
                                                    "--status-danger"
                                                } else {
                                                    "--border-subtle"
                                                },
                                            ))
                                        },
                                    )
                                    .when(cfg.anim_hover, |d| {
                                        d.hover(|s| s.bg(color("--background-mod-subtle")))
                                    })
                                    .when(!cfg.tab_number_right, |row| {
                                        row.children(num_slot.take())
                                    })
                                    .child(icon(icon_name, 14., "--channels-default"))
                                    .children(dm_status)
                                    .when(!compact, |row| {
                                        row.child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .truncate()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight(if selected {
                                                    600.
                                                } else {
                                                    500.
                                                }))
                                                .text_color(color(if selected {
                                                    "--text-strong"
                                                } else {
                                                    "--text-default"
                                                }))
                                                .child(name),
                                        )
                                    })
                                    .when(cfg.tab_number_right, |row| row.children(num_slot.take()))
                                    .when(tab.cached_unread > 0 && !compact, |row| {
                                        row.child(
                                            div()
                                                .px(px(4.))
                                                .rounded(px(8.))
                                                .bg(color("--status-danger"))
                                                .text_size(px(10.))
                                                .font_weight(FontWeight(700.))
                                                .text_color(color("--white"))
                                                .child(format!("{}", tab.cached_unread)),
                                        )
                                    })
                                    .when(!tab.pinned && !compact, |row| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!("tab-close-{tid}")))
                                                .size(px(16.))
                                                .rounded(px(4.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(color("--background-mod-strong")))
                                                .child(icon("clips_close", 10., "--text-muted"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.channel_tabs_close_tab(tid, cx);
                                                })),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.channel_tabs_switch_to(tid, cx);
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Middle,
                                        cx.listener(move |this, _, _, cx| {
                                            this.channel_tabs_close_tab(tid, cx);
                                        }),
                                    )
                                    .on_mouse_up(
                                        MouseButton::Right,
                                        cx.listener(move |this, _, _, cx| {
                                            this.channel_tabs_toggle_pin(tid, cx);
                                        }),
                                    )
                            }))
                            .when(cfg.new_tab_inline, |strip| {
                                strip.children(new_tab_slot.take())
                            }),
                    )
                    .when(!cfg.new_tab_inline, |row| row.children(new_tab_slot.take()))
                    .children(resize_controls),
            )
            .when(cfg.show_bookmark_bar, |container| {
                container.child(
                    div()
                        .w_full()
                        .px(px(8.))
                        .pb(px(4.))
                        .pt(px(2.))
                        .border_t_1()
                        .border_color(color("--background-mod-subtle"))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("ct-bookmark-toggle")
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                .child(icon(
                                    if cur_bookmarked {
                                        "clips_star"
                                    } else {
                                        "clips_star_outline"
                                    },
                                    13.,
                                    if cur_bookmarked {
                                        "--text-link"
                                    } else {
                                        "--interactive-icon-default"
                                    },
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let (Some(acc), Some(ch)) = (acc_id, cur_ch) {
                                        let (label, _) =
                                            channel_label_and_icon(this, cur_guild, ch);
                                        STATE.with(|c| {
                                            toggle_bookmark_channel(
                                                &mut c.borrow_mut().bookmarks,
                                                ch,
                                                cur_guild,
                                                label,
                                            );
                                        });
                                        save_to_storage(acc);
                                        cx.notify();
                                    }
                                })),
                        )
                        .children(bookmarks.iter().enumerate().filter_map(|(bi, node)| {
                            let BookmarkNode::Single(bm) = node else {
                                return None;
                            };
                            let bch = bm.channel_id;
                            let bg = bm.guild_id;
                            let mentions = self.stores.read_states.mentions(bch);
                            let indep = cfg.bookmarks_independent;
                            Some(
                                div()
                                    .id(SharedString::from(format!("ct-bm-{bi}")))
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(color("--background-base-lower"))
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(11.))
                                    .text_color(color("--text-default"))
                                    .child(bm.name.clone())
                                    .when(cfg.bookmark_notification_dot && mentions > 0, |row| {
                                        row.child(
                                            div()
                                                .size(px(6.))
                                                .rounded_full()
                                                .bg(color("--status-danger")),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(gid) = bg {
                                            this.select(gid, Some(bch));
                                        } else {
                                            this.select_home(Some(bch));
                                        }
                                        if !indep && let Some(acc) = acc_id {
                                            open_channel_in_new_tab(acc, bg, bch, true);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })),
                )
            });

        Some(bar.into_any_element())
    }

    pub(in crate::ui) fn channel_tabs_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let acc = self.stores.current_user.as_ref().map(|u| u.id);
        let (tab_count, preset_count, bm_count) = STATE.with(|c| {
            let st = c.borrow();
            (st.tabs.len(), st.preset_tabs.len(), st.bookmarks.len())
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child(format!(
                        "{tab_count} open tab(s), {preset_count} saved preset tab(s), {bm_count} bookmark(s)."
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        action_chip("ct-save-preset", "Save Current Tabs as Preset", true, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                STATE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    st.preset_tabs = st
                                        .tabs
                                        .iter()
                                        .map(|t| PersistedTab {
                                            guild_id: t.guild_id,
                                            channel_id: t.channel_id,
                                            pinned: t.pinned,
                                            compact: t.compact,
                                        })
                                        .collect();
                                });
                                if let Some(a) = acc {
                                    save_to_storage(a);
                                }
                                this.show_success_toast("Saved startup tab preset.".to_owned(), cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_chip("ct-clear-preset", "Clear Preset", false, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                STATE.with(|c| c.borrow_mut().preset_tabs.clear());
                                if let Some(a) = acc {
                                    save_to_storage(a);
                                }
                                this.show_success_toast("Cleared startup tab preset.".to_owned(), cx);
                                cx.notify();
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
    fn off_state_returns_none_and_defaults_match() {
        assert!(read_in(&State::default()).is_none());
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert_eq!(cfg.on_startup, StartupMode::Nothing);
        assert!(cfg.show_bookmark_bar);
        assert_eq!(cfg.close_tab_keybind, "CTRL+W");
        assert_eq!(cfg.number_key_switch_count, 3);
    }
}
