//! The channel header's Notification Settings (`channel-context`): Mute Channel with its durations (module 995102:
//! 15 minutes to 24 hours, or -1 for until turned back on), or Unmute Channel with "Muted until"; then the levels as
//! radios, the first naming what the channel would inherit. Changes go out as
//! `PATCH /users/@me/guilds/settings` `{guilds: {g: {channel_overrides: {c: {...}}}}}` (TRAFFIC/notif, mute).
//! Measured in `design/dom/menus/notifications-darker-cozy.json` and `mute-submenu-darker-cozy.json`.

use super::{Root, color};
use crate::net::Request;
use dc_state::Id;
use dc_state::guild_settings::{ALL_MESSAGES, INHERIT, NO_MESSAGES, ONLY_MENTIONS};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, Window, deferred, div, prelude::*,
    px, svg,
};
use serde_json::json;

/// (seconds, label) of `p()` in module 995102.
const DURATIONS: [(i64, &str); 6] = [
    (900, "For 15 Minutes"),
    (3600, "For 1 Hour"),
    (10800, "For 3 Hours"),
    (28800, "For 8 Hours"),
    (86400, "For 24 Hours"),
    (-1, "Until I turn it back on"),
];

fn level_label(level: u64) -> &'static str {
    match level {
        ONLY_MENTIONS => "Only @mentions",
        NO_MESSAGES => "Nothing",
        _ => "All Messages",
    }
}

/// `j7h4AJ` with `toLocaleString(en-US, {month, day: numeric, hour: numeric, minute: 2-digit})`: `11/8, 4:46 AM`.
pub(crate) fn muted_until(end: chrono::DateTime<chrono::Utc>) -> String {
    let local = end.with_timezone(&chrono::Local);
    format!("Muted until {}", local.format("%-m/%-d, %-I:%M %p"))
}

/// Routes DM overrides (`guild == 0`) to `PATCH /users/@me/guilds/@me/settings` (`{"channel_overrides": ...}`,
/// module 931260) and server overrides to `PATCH /users/@me/guilds/settings`.
pub(super) fn channel_override_target(
    guild: Id,
    channel: Id,
    settings: serde_json::Value,
) -> (bool, serde_json::Value) {
    if guild == 0 {
        (
            true,
            json!({"channel_overrides": {channel.to_string(): settings}}),
        )
    } else {
        (
            false,
            json!({"guilds": {guild.to_string(): {"channel_overrides": {channel.to_string(): settings}}}}),
        )
    }
}

impl Root {
    fn channel_settings_target(&self) -> Option<(Id, Id, Option<Id>)> {
        let guild = self.guild?;
        // A forum post open beside its forum: the header (and its bell, module 187360) is still the forum's.
        if self.forum_post_in_split_viewport()
            && let Some(forum) = self.open_post_forum()
        {
            let forum = self
                .current_guild()?
                .channels
                .iter()
                .find(|known| known.id == forum)?;
            return Some((guild, forum.id, forum.parent_id));
        }
        let channel = self.current_channel()?;
        Some((guild, channel.id, channel.parent_id))
    }

    /// Writes one channel override field and mirrors it locally until the gateway's update arrives.
    pub(super) fn patch_channel_override(
        &mut self,
        guild: Id,
        channel: Id,
        settings: serde_json::Value,
    ) {
        {
            let entry = self
                .stores
                .guild_settings
                .guilds
                .entry(guild)
                .or_default()
                .channels
                .entry(channel)
                .or_insert(dc_state::guild_settings::Override {
                    message_notifications: INHERIT,
                    ..Default::default()
                });
            if let Some(level) = settings["message_notifications"].as_u64() {
                entry.message_notifications = level;
            }
            if let Some(flags) = settings["flags"].as_u64() {
                entry.flags = flags;
            }
            if let Some(muted) = settings["muted"].as_bool() {
                entry.muted = muted;
                entry.mute_end = settings["mute_config"]["end_time"]
                    .as_str()
                    .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
                    .map(|time| time.with_timezone(&chrono::Utc));
            }
        }
        let (is_dm, body) = channel_override_target(guild, channel, settings);
        let request = if is_dm {
            Request::DmSettings { body }
        } else {
            Request::GuildSettings { body }
        };
        let _ = self.requests.send(request);
    }

    /// Collapses or opens a category (`collapsed` in its channel override).
    pub(super) fn toggle_category(&mut self, guild: Id, category: Id) {
        let collapsed = self
            .stores
            .guild_settings
            .channel(guild, category)
            .collapsed;
        self.stores
            .guild_settings
            .guilds
            .entry(guild)
            .or_default()
            .channels
            .entry(category)
            .or_insert(dc_state::guild_settings::Override {
                message_notifications: INHERIT,
                ..Default::default()
            })
            .collapsed = !collapsed;
        let body = json!({"guilds": {guild.to_string(): {"channel_overrides": {category.to_string(): {"collapsed": !collapsed}}}}});
        let _ = self.requests.send(Request::GuildSettings { body });
    }

    pub(super) fn channel_muted_now(&self) -> bool {
        self.channel_settings_target()
            .is_some_and(|(guild, channel, _)| {
                self.stores
                    .guild_settings
                    .channel_muted(guild, channel, chrono::Utc::now())
            })
    }

    fn thread_with_guild(&self, id: Id) -> Option<(Id, dc_state::Thread)> {
        let guild = self.guild_of_channel(id).or(self.guild)?;
        let thread = self
            .stores
            .guild(guild)?
            .threads
            .iter()
            .find(|known| known.id == id)
            .cloned()?;
        Some((guild, thread))
    }

    pub(super) fn thread_bell_slashed(&self, id: Id) -> bool {
        let Some((guild, thread)) = self.thread_with_guild(id) else {
            return false;
        };
        let Some(guild_ref) = self.stores.guild(guild) else {
            return false;
        };
        let now = chrono::Utc::now();
        thread.is_muted(now)
            || dc_state::notifications::thread_level(&self.stores, guild_ref, &thread, now)
                != dc_state::THREAD_ALL_MESSAGES
    }

    pub(super) fn toggle_thread_notify_menu(
        &mut self,
        thread_id: Id,
        anchor: &'static str,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        if shift {
            if let Some((_, thread)) = self.thread_with_guild(thread_id) {
                let muted = thread.is_muted(chrono::Utc::now());
                self.patch_thread_settings(thread_id, json!({"muted": !muted}));
            }
            cx.notify();
            return;
        }
        if self.notify_open && self.notify_anchor != Some(anchor) {
            self.notify_anchor = Some(anchor);
            self.notify_submenu = None;
        } else {
            self.notify_open = !self.notify_open;
            self.notify_anchor = self.notify_open.then_some(anchor);
            self.notify_submenu = None;
        }
        cx.notify();
    }

    /// Module 187360's icon: `BellSlashIcon` when `isChannelMuted` or `resolvedMessageNotifications` is not
    /// ALL_MESSAGES.
    pub(super) fn channel_bell_slashed(&self) -> bool {
        if let Some((guild, channel, category)) = self.channel_settings_target() {
            let settings = &self.stores.guild_settings;
            return settings.channel_muted(guild, channel, chrono::Utc::now())
                || settings.resolved(guild, channel, category) != ALL_MESSAGES;
        }
        if !self.forum_post_in_split_viewport()
            && let Some(thread) = self.current_thread()
        {
            return self.thread_bell_slashed(thread.id);
        }
        false
    }

    /// Module 187360's shift-click: `updateChannelOverrideSettings({muted: !muted})`.
    pub(super) fn toggle_channel_mute_now(&mut self) {
        if let Some((guild, channel, _)) = self.channel_settings_target() {
            let muted = self.channel_muted_now();
            self.patch_channel_override(guild, channel, json!({"muted": !muted}));
        } else if !self.forum_post_in_split_viewport()
            && let Some(thread) = self.current_thread()
        {
            let muted = thread.is_muted(chrono::Utc::now());
            self.patch_thread_settings(thread.id, json!({"muted": !muted}));
        }
    }

    fn notify_row(
        &self,
        id: &'static str,
        label: AnyElement,
        subtext: Option<String>,
        trailing: Option<AnyElement>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .min_h(px(36.))
            .p(px(8.))
            .rounded(px(2.))
            .cursor_pointer()
            .hover(|style| {
                style
                    .bg(color("--interactive-background-hover"))
                    .rounded(px(4.))
            })
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(label)
                    .children(subtext.map(|subtext| {
                        div()
                            .mt(px(2.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(400.))
                            .text_color(color("--text-muted"))
                            .child(subtext)
                    })),
            )
            .children(trailing.map(|trailing| div().ml(px(8.)).child(trailing)))
    }

    fn label(text: &'static str) -> AnyElement {
        div()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(color("--text-strong"))
            .child(text)
            .into_any_element()
    }

    fn notify_button_anchor(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        let anchors = self.tip_anchors.borrow();
        let key = self.notify_anchor.unwrap_or("notifications");
        anchors
            .get(key)
            .or_else(|| anchors.get("notifications"))
            .copied()
    }

    pub(super) fn notify_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.notify_open {
            return None;
        }
        let thread = match self.notify_anchor {
            Some("thread-side-notifications") => self
                .thread_side
                .as_ref()
                .and_then(|side| self.thread_with_guild(side.channel))
                .map(|(_, thread)| thread),
            Some("forum-post-notifications") => self.current_thread(),
            _ => self
                .current_thread()
                .filter(|_| !self.forum_post_in_split_viewport()),
        };
        if let Some(thread) = thread {
            return self.thread_notify_menu(&thread, window, cx);
        }
        let (guild, channel, category) = self.channel_settings_target()?;
        let button = self.notify_button_anchor()?;
        let own = self.stores.guild_settings.channel(guild, channel);
        let muted = self
            .stores
            .guild_settings
            .channel_muted(guild, channel, chrono::Utc::now());
        let inherited = self.stores.guild_settings.inherited(guild, category);
        let level = own.message_notifications;
        let is_forum_like = self
            .stores
            .guild(guild)
            .and_then(|g| g.channels.iter().find(|c| c.id == channel))
            .is_some_and(|c| c.kind.is_forum_like());
        let forum_posts_section: Vec<AnyElement> = if is_forum_like {
            let enabled = self
                .stores
                .new_forum_threads_created(guild, channel, category);
            let checkbox = div()
                .size(px(20.))
                .rounded(px(4.))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .border_color(if enabled {
                    color("--checkbox-border-selected-default")
                } else {
                    color("--checkbox-border-default")
                })
                .bg(if enabled {
                    color("--checkbox-background-selected-default")
                } else {
                    color("--checkbox-background-default")
                })
                .when(enabled, |d| {
                    d.child(super::icon("checkbox_check", 16., "--white"))
                })
                .into_any_element();
            vec![
                self.notify_row(
                    "notify-new-forum-threads",
                    Self::label(dc_intl::t("Rkgjph")),
                    None,
                    Some(checkbox),
                )
                .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                    if *inside && this.notify_submenu.is_some() {
                        this.notify_submenu = None;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let current = this
                        .stores
                        .new_forum_threads_created(guild, channel, category);
                    let flags =
                        dc_state::guild_settings::GuildSettingsStore::set_new_forum_threads_flags(
                            this.stores.guild_settings.channel(guild, channel).flags,
                            !current,
                        );
                    this.patch_channel_override(guild, channel, json!({"flags": flags}));
                    this.notify_open = false;
                    this.notify_submenu = None;
                    cx.notify();
                }))
                .into_any_element(),
                div()
                    .my(px(8.))
                    .h(px(1.))
                    .bg(color("--border-subtle"))
                    .into_any_element(),
            ]
        } else {
            Vec::new()
        };
        let radio = |selected: bool| super::settings::radio_dot(selected).into_any_element();
        let mute_row = if muted {
            self.notify_row(
                "notify-unmute",
                Self::label("Unmute Channel"),
                own.mute_end.map(muted_until),
                None,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.patch_channel_override(guild, channel, json!({"muted": false}));
                this.notify_open = false;
                this.notify_submenu = None;
                cx.notify();
            }))
            .into_any_element()
        } else {
            self.notify_row(
                "notify-mute",
                Self::label("Mute Channel"),
                None,
                Some(
                    svg()
                        .path("icons/menu_caret.svg")
                        .size(px(20.))
                        .text_color(color("--text-muted"))
                        .into_any_element(),
                ),
            )
            .relative()
            .child(self.anchor_probe("notify-mute-row"))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if *inside {
                    this.notify_submenu = this.tip_anchors.borrow().get("notify-mute-row").copied();
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                // The row itself mutes until turned back on (`muted: true` alone).
                this.patch_channel_override(guild, channel, json!({"muted": true}));
                this.notify_open = false;
                this.notify_submenu = None;
                cx.notify();
            }))
            .into_any_element()
        };
        let levels: [(&'static str, u64); 4] = [
            ("notify-inherit", INHERIT),
            ("notify-all", ALL_MESSAGES),
            ("notify-mentions", ONLY_MENTIONS),
            ("notify-nothing", NO_MESSAGES),
        ];
        let level_rows: Vec<AnyElement> = levels
            .into_iter()
            .map(|(id, value)| {
                let (label, subtext) = match value {
                    INHERIT => (
                        Self::label(if category.is_some() {
                            "Use Category Default"
                        } else {
                            "Use Server Default"
                        }),
                        Some(level_label(inherited).to_owned()),
                    ),
                    ONLY_MENTIONS => (
                        div()
                            .flex()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child("Only\u{a0}")
                            .child(div().font_weight(FontWeight(600.)).child("@mentions"))
                            .into_any_element(),
                        None,
                    ),
                    other => (Self::label(level_label(other)), None),
                };
                self.notify_row(id, label, subtext, Some(radio(level == value)))
                    .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                        if *inside && this.notify_submenu.is_some() {
                            this.notify_submenu = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.patch_channel_override(
                            guild,
                            channel,
                            json!({"message_notifications": value}),
                        );
                        this.notify_open = false;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let right = (f32::from(window.viewport_size().width) - f32::from(button.right())).max(8.);
        let top = f32::from(button.bottom()) + 8.;
        Some(
            deferred(
                div()
                    .id("notify-menu")
                    .occlude()
                    .absolute()
                    .top(px(top))
                    .right(px(right))
                    .min_w(px(144.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color(super::settings::client_theme::menu_border()))
                    .bg(color("--background-surface-higher"))
                    .shadow(vec![super::shadow_high()])
                    .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        let in_submenu = this
                            .tip_anchors
                            .borrow()
                            .get("submenu")
                            .is_some_and(|bounds| bounds.contains(&event.position));
                        if !in_submenu && this.press_outside(super::keyboard::Layer::Notify, cx) {
                            this.notify_submenu = None;
                            if event.button != gpui::MouseButton::Right {
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .child(mute_row)
                    .child(div().my(px(8.)).h(px(1.)).bg(color("--border-subtle")))
                    .children(forum_posts_section)
                    .children(level_rows),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// A thread's notifications bell (module 914703): Join Thread (not joined) and Mute Thread, the three levels as
    /// radios (`EU`: All Messages, Only @mentions, Nothing; the ticked one is 607508's `l`), then Leave Thread
    /// (module 804006, joined). A level or a mute goes out as `PATCH /channels/:id/thread-members/@me/settings`, joining
    /// the thread first when it is not joined (`setNotificationSettings`). Mute Thread's durations are not built:
    /// the row mutes until it is turned back on.
    fn thread_notify_menu(
        &self,
        thread: &dc_state::Thread,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let button = self.notify_button_anchor()?;
        let guild = self.current_guild()?;
        let selected =
            dc_state::notifications::thread_level(&self.stores, guild, thread, chrono::Utc::now());
        let id = thread.id;
        let joined = thread.joined;
        let radio = |selected: bool| super::settings::radio_dot(selected).into_any_element();
        let settings = move |this: &mut Self, body: serde_json::Value| {
            this.patch_thread_settings(id, body);
            this.notify_open = false;
            this.notify_submenu = None;
        };
        let mut top: Vec<AnyElement> = Vec::new();
        if !joined {
            top.push(
                self.notify_row("thread-join", Self::label("Join Thread"), None, None)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.join_thread(id);
                        this.notify_open = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let mute = if !joined {
            self.notify_row(
                "thread-mute-disabled",
                Self::label("Mute Thread"),
                None,
                None,
            )
            .opacity(0.5)
            .cursor_default()
            .into_any_element()
        } else if thread.muted {
            self.notify_row(
                "thread-unmute",
                Self::label("Unmute Thread"),
                thread.mute_end.map(muted_until),
                None,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                settings(this, json!({"muted": false}));
                cx.notify();
            }))
            .into_any_element()
        } else {
            // `mute-channel` (module 57907): the row mutes until it is turned back on, its children are the durations.
            self.notify_row(
                "thread-mute",
                Self::label("Mute Thread"),
                None,
                Some(
                    svg()
                        .path("icons/menu_caret.svg")
                        .size(px(20.))
                        .text_color(color("--text-muted"))
                        .into_any_element(),
                ),
            )
            .relative()
            .child(self.anchor_probe("notify-mute-row"))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if *inside {
                    this.notify_submenu = this.tip_anchors.borrow().get("notify-mute-row").copied();
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                settings(this, json!({"muted": true}));
                cx.notify();
            }))
            .into_any_element()
        };
        top.push(mute);
        let levels: [(&'static str, &'static str, u64); 3] = [
            ("thread-all", "All Messages", dc_state::THREAD_ALL_MESSAGES),
            (
                "thread-mentions",
                "Only @mentions",
                dc_state::THREAD_ONLY_MENTIONS,
            ),
            ("thread-nothing", "Nothing", dc_state::THREAD_NO_MESSAGES),
        ];
        let level_rows: Vec<AnyElement> = levels
            .into_iter()
            .map(|(row, label, flag)| {
                self.notify_row(row, Self::label(label), None, Some(radio(selected == flag)))
                    .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                        if *inside && this.notify_submenu.is_some() {
                            this.notify_submenu = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        settings(this, json!({"flags": flag}));
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let leave = joined.then(|| {
            self.notify_row("thread-leave", Self::label("Leave Thread"), None, None)
                .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                    if *inside && this.notify_submenu.is_some() {
                        this.notify_submenu = None;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.leave_thread(id);
                    this.notify_open = false;
                    cx.notify();
                }))
                .into_any_element()
        });
        let divider = || div().my(px(8.)).h(px(1.)).bg(color("--border-subtle"));
        let right = (f32::from(window.viewport_size().width) - f32::from(button.right())).max(8.);
        let top_edge = f32::from(button.bottom()) + 8.;
        Some(
            deferred(
                div()
                    .id("notify-menu")
                    .occlude()
                    .absolute()
                    .top(px(top_edge))
                    .right(px(right))
                    .min_w(px(144.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color(super::settings::client_theme::menu_border()))
                    .bg(color("--background-surface-higher"))
                    .shadow(vec![super::shadow_high()])
                    .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        let in_submenu = this
                            .tip_anchors
                            .borrow()
                            .get("submenu")
                            .is_some_and(|bounds| bounds.contains(&event.position));
                        if !in_submenu && this.press_outside(super::keyboard::Layer::Notify, cx) {
                            this.notify_submenu = None;
                            if event.button != gpui::MouseButton::Right {
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .children(top)
                    .child(divider())
                    .children(level_rows)
                    .children(
                        leave.map(|leave| div().flex().flex_col().child(divider()).child(leave)),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// `joinThread` (module 7909): `POST /channels/:id/thread-members/@me?location=...`; the gateway's
    /// THREAD_MEMBER_UPDATE puts the account into the joined-threads store.
    pub(super) fn join_thread(&mut self, thread: Id) {
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::POST,
            route: format!("/channels/{thread}/thread-members/@me?location=Notifications%20Bell"),
            body: None,
        });
    }

    /// `leaveThread`: `DELETE /channels/:id/thread-members/@me`.
    pub(super) fn leave_thread(&mut self, thread: Id) {
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::DELETE,
            route: format!("/channels/{thread}/thread-members/@me"),
            body: None,
        });
    }

    /// Mute Channel's durations, beside the row.
    pub(super) fn notify_mute_submenu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.notify_open {
            return None;
        }
        let row = self.notify_submenu?;
        // A thread's durations (module 57907) go out as the account's thread member settings, not as a channel override.
        let open_thread = self.channel.filter(|open| {
            self.current_guild()
                .is_some_and(|guild| guild.threads.iter().any(|known| known.id == *open))
        });
        let thread = open_thread.is_some();
        let (guild, channel) = match open_thread {
            Some(thread) => (0, thread),
            None => {
                let (guild, channel, _) = self.channel_settings_target()?;
                (guild, channel)
            }
        };
        let rows: Vec<(AnyElement, f32)> = DURATIONS
            .into_iter()
            .enumerate()
            .map(|(index, (seconds, label))| {
                (
                    self.submenu_item(
                        SharedString::from(format!("mute-for-{index}")),
                        None,
                        label.to_owned(),
                        34.,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if thread {
                            this.patch_thread_settings(channel, Self::thread_mute_body(seconds));
                        } else {
                            let end = (seconds > 0).then(|| {
                                (chrono::Utc::now() + chrono::Duration::seconds(seconds))
                                    .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                                    .to_string()
                            });
                            this.patch_channel_override(
                                guild,
                                channel,
                                json!({"muted": true, "mute_config": {"selected_time_window": seconds, "end_time": end}}),
                            );
                        }
                        this.notify_open = false;
                        this.notify_submenu = None;
                        cx.notify();
                    }))
                    .into_any_element(),
                    34.,
                )
            })
            .collect();
        Some(self.submenu_frame(rows, row, window))
    }
}

#[cfg(test)]
mod tests {
    use super::{channel_override_target, muted_until};
    use serde_json::json;

    #[test]
    fn channel_override_target_uses_dm_settings_for_me_and_bulk_for_guilds() {
        let (is_dm, dm_body) = channel_override_target(0, 42, json!({"flags": 2048}));
        assert!(is_dm);
        assert_eq!(dm_body, json!({"channel_overrides": {"42": {"flags": 2048}}}));

        let (is_dm, guild_body) = channel_override_target(99, 42, json!({"flags": 2048}));
        assert!(!is_dm);
        assert_eq!(
            guild_body,
            json!({"guilds": {"99": {"channel_overrides": {"42": {"flags": 2048}}}}})
        );
    }

    #[test]
    fn muted_until_reads_like_the_locale_string() {
        let end = chrono::DateTime::parse_from_rfc3339("2026-11-08T01:46:03Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let text = muted_until(end);
        assert!(text.starts_with("Muted until 11/8, ") || text.starts_with("Muted until 11/7, "));
        assert!(text.ends_with("AM") || text.ends_with("PM"));
    }
}
