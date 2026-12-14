//! The titlebar Inbox (`container_uTMZTY`, 560 wide, at most 576 tall), measured in
//! `design/dom/popouts/inbox-*-darker-cozy.json`: a header (inbox icon, "Inbox", Mark All as Read on Unreads, View
//! Friend Requests), five tabs (Unreads, Mentions, Bookmarks, Reminders (n), Scheduled) and a scrolling page of
//! 12px-round cards. Reminders and bookmarks come from `GET /users/@me/saved-messages` (each result carries its
//! message), mentions from `GET /users/@me/mentions?limit=25&roles=true&everyone=true`.

use super::{Root, avatar_source, color, icon};
use crate::parity::Parity;
use dc_state::{Guild, Id, Message};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, Window, deferred, div, img,
    prelude::*, px,
};
use serde_json::Value;

const WIDTH: f32 = 560.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MessageRow {
    Inbox,
    Scheduled,
    Plugin,
}

/// `upsellImage_jMz1Ee` and `upsellImage_XzStbz`, and the demo message's Wumpus.
const BOOKMARKS_PICTURE: &str = "https://cdn.discordapp.com/assets/content/bd0327359da757ec3765798e53afa43e172da33e2255bf985c3667f9ff57c8cb.svg";
const SCHEDULED_PICTURE: &str = "https://cdn.discordapp.com/assets/content/c5582c3bbb97001b8a0f4686a09a93c734eef416f3d0e3c83eba4b6e8bbee2c2.svg";
const WUMPUS_AVATAR: &str = "https://cdn.discordapp.com/assets/content/2532e8cd0600ccfbc61ff81c21959bde90a6645d0e71644a92f6cde5bfc48439.png";
/// `.container_uTMZTY`: `max-height: 70vh`, `80vh` in a window 800px tall or less, `85vh` at 700px or less.
fn max_height(window_height: f32) -> f32 {
    window_height
        * if window_height <= 700. {
            0.85
        } else if window_height <= 800. {
            0.8
        } else {
            0.7
        }
}
pub(super) const MENTIONS_KEY: &str = "inbox-mentions";

/// RecentMentionsStore's filter (`recentMentionFilterSettings` in local storage): @everyone and role mentions on by
/// default, every server unless "This Server" was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MentionFilter {
    pub everyone: bool,
    pub roles: bool,
    pub all_servers: bool,
}

impl Default for MentionFilter {
    fn default() -> Self {
        Self {
            everyone: true,
            roles: true,
            all_servers: true,
        }
    }
}

const FILTER_STORAGE: &str = "recentMentionFilterSettings";

impl MentionFilter {
    pub(super) fn stored() -> Self {
        let Some(value) = crate::storage::get(FILTER_STORAGE) else {
            return Self::default();
        };
        Self {
            everyone: value["everyoneFilter"].as_bool().unwrap_or(true),
            roles: value["roleFilter"].as_bool().unwrap_or(true),
            all_servers: value["guildFilter"].as_str() != Some("THIS_SERVER"),
        }
    }

    fn store(self) {
        crate::storage::set(
            FILTER_STORAGE,
            serde_json::json!({
                "guildFilter": if self.all_servers { "ALL_SERVERS" } else { "THIS_SERVER" },
                "everyoneFilter": self.everyone,
                "roleFilter": self.roles,
            }),
        );
    }

    /// `fetchRecentMentions` query (module 378939: `before`, `limit`, `guild_id`, `roles`, `everyone`): `before` for an
    /// older page, `guild_id` only for "This Server" inside a server.
    pub(super) fn route(self, guild: Option<Id>, before: Option<Id>) -> String {
        let mut route = "/users/@me/mentions?".to_owned();
        if let Some(before) = before {
            route.push_str(&format!("before={before}&"));
        }
        route.push_str(&format!("limit={MENTIONS_PAGE}"));
        if let (false, Some(guild)) = (self.all_servers, guild) {
            route.push_str(&format!("&guild_id={guild}"));
        }
        route.push_str(&format!("&roles={}&everyone={}", self.roles, self.everyone));
        route
    }
}

/// `limit` of `fetchRecentMentions`: a page of 25, and a page that full means more may follow
/// (`hasMoreAfter: n.length >= 25`). Leaving the Mentions list keeps its first 25 (`truncateMentions(25)`).
const MENTIONS_PAGE: usize = 25;
/// An older page of mentions, by the id it was asked `before`.
pub(super) const MENTIONS_MORE_PREFIX: &str = "inbox-mentions-more:";
/// The Mentions list asks for an older page once less than this much of it is left below the view (`sp` of module
/// 713024: `scrollHeight - scrollTop - offsetHeight < 250`).
const MENTIONS_LOAD_DISTANCE: f32 = 250.;
/// The Unreads list loads more channels while less than this much of it is left below the view (`maybeLoadMore` of
/// module 713024: `< 2e3`).
const UNREADS_LOAD_DISTANCE: f32 = 2000.;
/// `FREQUENT_USER_ACTION` of module 355097: how long the tab's settings write waits.
const TAB_SAVE_DELAY: std::time::Duration = std::time::Duration::from_secs(10);
/// How many unread channels' messages are asked for at a time.
const UNREADS_BATCH: usize = 20;

/// `TRUNCATE_MENTIONS` of RecentMentionsStore (module 849171): the first `size` stay, and dropping any means more can
/// be loaded again.
fn truncate_mentions(list: &mut Vec<Value>, size: usize) -> bool {
    if list.len() <= size {
        return false;
    }
    list.truncate(size);
    true
}

/// `LOAD_RECENT_MENTIONS_SUCCESS` with `isAfter`: an older page goes after the list. A page asked for before the list
/// was replaced belongs to the old list and is dropped. Whether more may follow comes back when the page was taken.
fn append_mentions_page(list: &mut Vec<Value>, before: &str, page: Vec<Value>) -> Option<bool> {
    if list.last().and_then(|message| message["id"].as_str()) != Some(before) {
        return None;
    }
    let more = page.len() >= MENTIONS_PAGE;
    list.extend(page);
    Some(more)
}
pub(super) const UNREAD_PREFIX: &str = "inbox-unread:";
/// The Unreads tutorial card stays dismissed once "Got it!" is pressed.
const TUTORIAL_SEEN: &str = "inbox-unreads-tutorial-seen";
/// The join line's green arrow, a CSS background in the capture (`icon_bLMKT5`).
const JOIN_ARROW: &str = "https://discordapp.com/assets/8b9de960da063cb9.svg";
/// USER_JOIN.
const USER_JOIN: u64 = 7;
/// THREAD_CREATED: no Jump button on its row (`n0` of module 713024).
const THREAD_CREATED: u64 = 18;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InboxTab {
    #[default]
    Unreads,
    Mentions,
    Bookmarks,
    Reminders,
    Scheduled,
    /// Not in the pinned client: KeywordNotify's log (`plugin_hooks/keyword_notify.rs`).
    Keywords,
}

/// `InboxTab` of the settings proto (module 873298 `Y2`).
const PROTO_MENTIONS: u64 = 1;
const PROTO_UNREADS: u64 = 2;
const PROTO_FOR_YOU: u64 = 4;
const PROTO_GAME_INVITES: u64 = 5;
const PROTO_BOOKMARKS: u64 = 6;
const PROTO_SCHEDULED: u64 = 7;
const PROTO_REMINDERS: u64 = 8;

impl InboxTab {
    /// The page `inbox.current_tab` opens on. UNSPECIFIED, TODOS, FOR_YOU and GAME_INVITES show the Unreads page
    /// (the last branch of `s6` in module 713024).
    pub(super) fn from_proto(value: u64) -> Self {
        match value {
            PROTO_MENTIONS => Self::Mentions,
            PROTO_BOOKMARKS => Self::Bookmarks,
            PROTO_SCHEDULED => Self::Scheduled,
            PROTO_REMINDERS => Self::Reminders,
            _ => Self::Unreads,
        }
    }

    /// The value `inbox.current_tab` keeps for this tab; KeywordNotify's tab has none.
    pub(super) fn proto(self) -> Option<u64> {
        match self {
            Self::Unreads => Some(PROTO_UNREADS),
            Self::Mentions => Some(PROTO_MENTIONS),
            Self::Bookmarks => Some(PROTO_BOOKMARKS),
            Self::Reminders => Some(PROTO_REMINDERS),
            Self::Scheduled => Some(PROTO_SCHEDULED),
            Self::Keywords => None,
        }
    }
}

/// The tab the Inbox opens on: the account's `inbox.current_tab` (`?? UNREADS` when the account never chose one), or
/// the tab chosen in this run while the account's settings are unknown. KeywordNotify's tab, which the account cannot
/// hold, comes back while the plugin is on.
fn opening_tab(account: Option<u64>, chosen: Option<InboxTab>, keywords_on: bool) -> InboxTab {
    if chosen == Some(InboxTab::Keywords) && keywords_on {
        return InboxTab::Keywords;
    }
    match account {
        Some(value) => InboxTab::from_proto(value),
        None => chosen
            .filter(|tab| *tab != InboxTab::Keywords)
            .unwrap_or_default(),
    }
}

fn scheduled_status(local: chrono::DateTime<chrono::Local>) -> String {
    let timestamp = dc_intl::Arg::When {
        date: super::timestamps::long_date(local).into(),
        time: super::settings::prefs::clock(&local).into(),
    };
    dc_intl::format("CvHu/j", &[("timestamp", timestamp)])
}

fn scheduled_preview(
    item: &dc_state::scheduled_message::ScheduledMessageSend,
    me: Option<&dc_state::User>,
) -> Option<Message> {
    let mut record = item.record.clone();
    if !record.is_object() && me.is_some() {
        record = serde_json::json!({});
    }
    let object = record.as_object_mut()?;
    let author = me.filter(|me| item.user_id.is_none_or(|id| id == me.id));
    if let Some(user) = author
        && !object.get("author").is_some_and(Value::is_object)
    {
        object.insert(
            "author".into(),
            serde_json::json!({
                "id":user.id.to_string(),"username":user.username
            }),
        );
    }
    object.insert(
        "timestamp".into(),
        Value::String(item.send_at_timestamp.clone()),
    );
    object
        .entry("id")
        .or_insert_with(|| Value::String(item.scheduled_message_id.to_string()));
    if let Some(channel) = item.create_args.channel_id {
        object.insert("channel_id".into(), Value::String(channel.to_string()));
    }
    if let Some(flags) = item.create_args.flags {
        object.insert("flags".into(), Value::from(flags));
    }
    if !item.create_args.content.is_empty() {
        object.insert(
            "content".into(),
            Value::String(item.create_args.content.clone()),
        );
    }
    let mut preview = Message::from_value(&record)?;
    if let Some(user) = author.filter(|me| me.id == preview.author.id) {
        preview.author = user.clone();
    }
    Some(preview)
}

/// One saved message from the saved-messages answer: the message and its reminder time, if any.
pub(super) fn saved_entries(body: &Value) -> Vec<(Message, Option<String>)> {
    body["reminders"]
        .as_array()
        .or_else(|| body["results"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let message = Message::from_value(&entry["message"])?;
            let due = entry["save_data"]["due_at"].as_str().map(str::to_owned);
            Some((message, due))
        })
        .collect()
}

/// Module 713024 unreads selection: unmuted text and announcement channels, joined active threads with
/// `READ_MESSAGE_HISTORY`, and mentioned unmuted DMs.
pub(super) fn collect_unread_channels(
    stores: &dc_state::Stores,
    inbox_read: &std::collections::HashSet<Id>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<(Option<Id>, Id)> {
    let me = stores.me();
    let required =
        dc_state::permissions::VIEW_CHANNEL | dc_state::permissions::READ_MESSAGE_HISTORY;
    let mut out: Vec<(Option<Id>, Id)> = stores
        .guilds
        .iter()
        .filter(|guild| !stores.guild_settings.is_guild_muted(guild.id, now))
        .flat_map(|guild| {
            let place = |channel: &dc_state::Channel| {
                let parent = channel
                    .parent_id
                    .and_then(|parent| guild.channels.iter().find(|known| known.id == parent))
                    .map_or(-1, |parent| parent.position);
                (parent, channel.position)
            };
            let channel_ok = |channel: &dc_state::Channel| -> bool {
                let cat_muted = channel.parent_id.is_some_and(|parent| {
                    stores.guild_settings.channel_muted(guild.id, parent, now)
                });
                !cat_muted
                    && !stores
                        .guild_settings
                        .channel_muted(guild.id, channel.id, now)
                    && me.is_none_or(|me| {
                        dc_state::permissions::can_in_channel(guild, channel, me, required)
                    })
            };
            let mut channels: Vec<&dc_state::Channel> = guild.channels.iter().collect();
            channels.sort_by_key(|channel| place(channel));
            let guild_channels = channels
                .into_iter()
                .filter(|channel| {
                    matches!(
                        channel.kind,
                        dc_state::ChannelKind::Text | dc_state::ChannelKind::Other(5)
                    )
                })
                .filter(move |channel| channel_ok(channel))
                .filter(|channel| stores.is_unread(channel.id))
                .map(move |channel| (Some(guild.id), channel.id));
            let guild_threads = guild
                .threads
                .iter()
                .filter(|thread| thread.joined && !thread.archived)
                .filter(move |thread| {
                    let thread_muted = (thread.muted
                        && thread.mute_end.is_none_or(|end| end > now))
                        || stores.guild_settings.channel_muted(guild.id, thread.id, now);
                    let parent_ok = guild
                        .channels
                        .iter()
                        .find(|ch| ch.id == thread.parent_id)
                        .is_some_and(channel_ok);
                    !thread_muted && parent_ok && stores.is_unread(thread.id)
                })
                .map(move |thread| (Some(guild.id), thread.id));
            guild_channels.chain(guild_threads).collect::<Vec<_>>()
        })
        .collect();
    for dm in &stores.private_channels {
        if !dm.is_request()
            && !stores.guild_settings.channel_muted(0, dm.id, now)
            && stores.read_states.mentions(dm.id) > 0
            && stores.is_unread(dm.id)
        {
            out.push((None, dm.id));
        }
    }
    out.retain(|(_, channel)| !inbox_read.contains(channel));
    // `sortOrder` of module 713024, its first steps: DMs, then channels that mention you, then the rest in server order
    // (the sort is stable).
    out.sort_by_key(|(guild, channel)| match guild {
        None => 1,
        Some(_) if stores.read_states.mentions(*channel) > 0 => 2,
        Some(_) => 4,
    });
    out
}

impl Root {
    /// Unread, unmuted channels, joined threads, and mentioned DMs, as module 713024 lists them.
    pub(super) fn unread_channels(&self) -> Vec<(Option<Id>, Id)> {
        collect_unread_channels(&self.stores, &self.inbox_read, chrono::Utc::now())
    }

    /// The first unread channels' messages, then (`load_more_unreads`) the next ones as the list nears its end.
    fn request_unreads(&mut self) {
        self.inbox_unreads_requested = 0;
        self.load_more_unreads();
    }

    fn load_more_unreads(&mut self) {
        let from = self.inbox_unreads_requested;
        let channels: Vec<(Option<Id>, Id)> = self
            .unread_channels()
            .into_iter()
            .skip(from)
            .take(UNREADS_BATCH)
            .collect();
        self.inbox_unreads_requested = from + channels.len();
        for (_, channel) in channels {
            let _ = self.requests.send(crate::net::Request::Fetch {
                key: format!("{UNREAD_PREFIX}{channel}"),
                route: format!("/channels/{channel}/messages?limit=25"),
            });
            // A DM's card leads with the person's avatar; the inbox asks for it before its card draws.
            if let Some(user) = self
                .stores
                .private_channels
                .iter()
                .find(|known| known.id == channel)
                .and_then(|dm| self.stores.dm_recipient(dm))
                && let (key, url) = avatar_source(user)
            {
                self.request_image(key, url);
            }
        }
    }

    pub(super) fn toggle_inbox(&mut self, cx: &mut Context<Self>) {
        self.leave_mentions();
        self.schedule.edit = None;
        if self.inbox.take().is_none() {
            self.close_competing_popouts(super::keyboard::Layer::Inbox);
            // `onOpen` of the inbox button (module 113367 `Vc`): the overdue reminders' notice stops.
            self.mark_inbox_opened();
            self.inbox_read.clear();
            self.keep_first_mentions_page();
            *self.inbox_window.borrow_mut() = PageWindow::default();
            let account = self.account_inbox_tab();
            let tab = opening_tab(account, self.inbox_last_tab, self.keyword_notify_tab());
            // Module 938483: FOR_YOU and GAME_INVITES, gone from this build, are set back to UNREADS.
            if matches!(account, Some(PROTO_FOR_YOU | PROTO_GAME_INVITES)) {
                self.remember_inbox_tab(InboxTab::Unreads, cx);
            }
            self.inbox = Some(tab);
            self.inbox_scroll.set_offset(gpui::point(px(0.), px(0.)));
            self.inbox_scroll_seen.set(f32::NAN);
            self.load_inbox_tab(tab);
            if tab != InboxTab::Unreads {
                self.request_unreads();
            }
            self.request_image("inbox:join".to_owned(), JOIN_ARROW.to_owned());
            if !self.saved_unavailable() {
                self.request_saved();
            }
            self.request_image("inbox:bookmarks".to_owned(), BOOKMARKS_PICTURE.to_owned());
            self.request_image("inbox:scheduled".to_owned(), SCHEDULED_PICTURE.to_owned());
            self.request_image("inbox:wumpus".to_owned(), WUMPUS_AVATAR.to_owned());
        }
        cx.notify();
    }

    /// `TOGGLE_INBOX` with the Scheduled tab (Manage Messages of the scheduled limit alert, module 859403).
    pub(super) fn open_inbox_scheduled(&mut self, cx: &mut Context<Self>) {
        if self.inbox.is_none() {
            self.toggle_inbox(cx);
        }
        self.set_inbox_tab(InboxTab::Scheduled, cx);
    }

    fn set_inbox_tab(&mut self, tab: InboxTab, cx: &mut Context<Self>) {
        if self.inbox != Some(tab) {
            self.schedule.edit = None;
            self.leave_mentions();
        }
        self.inbox = Some(tab);
        self.remember_inbox_tab(tab, cx);
        self.inbox_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.inbox_scroll_seen.set(f32::NAN);
        self.load_inbox_tab(tab);
        cx.notify();
    }

    /// What a page asks for when it shows.
    fn load_inbox_tab(&mut self, tab: InboxTab) {
        match tab {
            InboxTab::Unreads => self.request_unreads(),
            InboxTab::Mentions => self.fetch_mentions(None),
            // The Scheduled list is read when its tab opens (`sy` in module 713024).
            InboxTab::Scheduled => self.fetch_scheduled_messages(),
            InboxTab::Bookmarks => {
                let _ = self.requests.send(crate::net::Request::Fetch {
                    key: "inbox-bookmarks".to_owned(),
                    route: crate::net::BOOKMARKS_ROUTE.to_owned(),
                });
            }
            InboxTab::Reminders | InboxTab::Keywords => {}
        }
    }

    /// `inbox.current_tab` of the account's settings, `None` while they are unknown or hold no `inbox`.
    fn account_inbox_tab(&self) -> Option<u64> {
        let pref = &dc_proto::settings::INBOX_CURRENT_TAB;
        self.stores.proto_varint(pref.path, pref.field)
    }

    /// `setTab` of module 938483: `updateAsync("inbox", t => { t.currentTab = e }, FREQUENT_USER_ACTION)`, skipped
    /// when the account already holds that tab. The account's copy changes at once and is written after
    /// [`TAB_SAVE_DELAY`] (a write already waiting is not pushed back). The choice is also kept for this run, for
    /// KeywordNotify's tab and before the settings arrive.
    fn remember_inbox_tab(&mut self, tab: InboxTab, cx: &mut Context<Self>) {
        self.inbox_last_tab = Some(tab);
        let Some(value) = tab.proto() else {
            return;
        };
        if self.account_inbox_tab() == Some(value) {
            return;
        }
        if self
            .stores
            .set_pref(&dc_proto::settings::INBOX_CURRENT_TAB, value)
            .is_empty()
            || self.inbox_tab_save_scheduled
        {
            return;
        }
        self.inbox_tab_save_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TAB_SAVE_DELAY).await;
            let _ = this.update(cx, |this, _| this.write_inbox_tab());
        })
        .detach();
    }

    /// The delayed write: the whole `inbox` message as it is now.
    fn write_inbox_tab(&mut self) {
        self.inbox_tab_save_scheduled = false;
        if crate::storage::settings_writes_blocked() {
            return;
        }
        let Some(value) = self.account_inbox_tab() else {
            return;
        };
        let patch = self
            .stores
            .set_pref(&dc_proto::settings::INBOX_CURRENT_TAB, value);
        if !patch.is_empty() {
            let _ = self.requests.send(crate::net::Request::Rest {
                key: None,
                method: reqwest::Method::PATCH,
                route: "/users/@me/settings-proto/1".to_owned(),
                body: Some(serde_json::json!({ "settings": patch })),
            });
        }
    }

    /// The Mentions list unmounting (`useUnmount` of `sp`): `truncateMentions(25)`.
    fn leave_mentions(&mut self) {
        if self.inbox == Some(InboxTab::Mentions) {
            self.keep_first_mentions_page();
        }
    }

    /// `truncateMentions(25)`, also when the Inbox opens, since it can close without passing through here.
    fn keep_first_mentions_page(&mut self) {
        if let Some(Value::Array(list)) = self.fetched.get_mut(MENTIONS_KEY)
            && truncate_mentions(list, MENTIONS_PAGE)
        {
            self.mentions_has_more = true;
        }
    }

    /// RecentMentionsStore (module 398269): `MESSAGE_DELETE`, `RECENT_MENTION_DELETE {message_id}` and
    /// `MESSAGE_DELETE_BULK` drop the messages from the Mentions list.
    pub(super) fn mentions_deleted(&mut self, name: &str, data: &Value, cx: &mut Context<Self>) {
        let ids: Vec<&str> = match name {
            "RECENT_MENTION_DELETE" => data["message_id"].as_str().into_iter().collect(),
            "MESSAGE_DELETE" => data["id"].as_str().into_iter().collect(),
            "MESSAGE_DELETE_BULK" => data["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect(),
            _ => return,
        };
        if let Some(Value::Array(list)) = self.fetched.get_mut(MENTIONS_KEY)
            && drop_mentions(list, &ids)
        {
            cx.notify();
        }
    }

    /// `deleteRecentMention` (module 378939): `DELETE /users/@me/mentions/{id}` and `RECENT_MENTION_DELETE`, which
    /// drops the message from the list at once.
    pub(super) fn delete_recent_mention(&mut self, message: Id, cx: &mut Context<Self>) {
        let _ = self.requests.send(crate::net::Request::Rest {
            key: None,
            method: reqwest::Method::DELETE,
            route: format!("/users/@me/mentions/{message}"),
            body: None,
        });
        let id = message.to_string();
        if let Some(Value::Array(list)) = self.fetched.get_mut(MENTIONS_KEY)
            && drop_mentions(list, &[id.as_str()])
        {
            cx.notify();
        }
    }

    /// `fetchRecentMentions` (module 378939): the newest page, or the page older than `before`.
    fn fetch_mentions(&mut self, before: Option<Id>) {
        let key = match before {
            Some(before) => format!("{MENTIONS_MORE_PREFIX}{before}"),
            None => MENTIONS_KEY.to_owned(),
        };
        self.mentions_pending = Some(key.clone());
        let _ = self.requests.send(crate::net::Request::Fetch {
            key,
            route: self.mention_filter.route(self.guild, before),
        });
    }

    /// The answer to `fetch_mentions`, already under its key in `fetched`: the newest page is the list, an older page
    /// joins its end (`LOAD_RECENT_MENTIONS_SUCCESS`); a failed read only ends the loading.
    pub(super) fn mentions_fetched(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.mentions_pending.as_deref() == Some(key) {
            self.mentions_pending = None;
        }
        if key == MENTIONS_KEY {
            if let Some(list) = self.fetched.get(MENTIONS_KEY).and_then(Value::as_array) {
                self.mentions_has_more = list.len() >= MENTIONS_PAGE;
            }
            cx.notify();
            return;
        }
        let Some(before) = key.strip_prefix(MENTIONS_MORE_PREFIX) else {
            return;
        };
        if let Some(Value::Array(page)) = self.fetched.remove(key)
            && let Some(Value::Array(list)) = self.fetched.get_mut(MENTIONS_KEY)
            && let Some(more) = append_mentions_page(list, before, page)
        {
            self.mentions_has_more = more;
        }
        cx.notify();
    }

    /// The Mentions list's `onScroll` and "Load more messages": the page older than the last mention, while more may
    /// follow and none is on its way.
    fn load_more_mentions(&mut self, cx: &mut Context<Self>) {
        if !self.mentions_has_more || self.mentions_pending.is_some() {
            return;
        }
        let last = self
            .fetched
            .get(MENTIONS_KEY)
            .and_then(Value::as_array)
            .and_then(|list| list.last())
            .and_then(|message| message["id"].as_str())
            .and_then(|id| id.parse::<Id>().ok());
        if let Some(last) = last {
            self.fetch_mentions(Some(last));
            cx.notify();
        }
    }

    /// Whether the page in view is close enough to its end to load more: `scrollHeight - scrollTop - offsetHeight`
    /// under the page's distance.
    fn inbox_near_end(&self, distance: f32) -> bool {
        let max = f32::from(self.inbox_scroll.max_offset().y).max(0.);
        let scrolled = -f32::from(self.inbox_scroll.offset().y);
        max - scrolled < distance
    }

    /// The pages' `onScroll` (module 713024), checked after each frame: Mentions asks for its next page, Unreads for
    /// the next channels' messages.
    fn inbox_load_on_scroll(&mut self, cx: &mut Context<Self>) {
        match self.inbox {
            Some(InboxTab::Mentions) if self.inbox_near_end(MENTIONS_LOAD_DISTANCE) => {
                self.load_more_mentions(cx);
            }
            Some(InboxTab::Unreads)
                if self.inbox_near_end(UNREADS_LOAD_DISTANCE)
                    && self.inbox_unreads_requested < self.unread_channels().len() =>
            {
                self.load_more_unreads();
            }
            _ => {}
        }
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_inbox_state(&self) -> String {
        let mentions = self
            .fetched
            .get(MENTIONS_KEY)
            .and_then(Value::as_array)
            .map(Vec::len);
        format!(
            "inbox tab={:?} account_tab={:?} mentions={mentions:?} has_more={} pending={:?} scroll={:.0}/{:.0} page_h={:.0}",
            self.inbox,
            self.account_inbox_tab(),
            self.mentions_has_more,
            self.mentions_pending,
            -f32::from(self.inbox_scroll.offset().y),
            f32::from(self.inbox_scroll.max_offset().y),
            f32::from(self.inbox_scroll.bounds().size.height),
        )
    }

    /// `setGuildFilter`: the choice is kept and the list asked for again.
    fn set_mention_filter(&mut self, filter: MentionFilter, cx: &mut Context<Self>) {
        self.mention_filter = filter;
        filter.store();
        self.fetch_mentions(None);
        cx.notify();
    }

    /// The Mentions filter (`mentions-filter`, module 713024): checkbox rows under the Filter button, right-aligned to
    /// it 8px below. "Include all servers" only inside a server.
    pub(super) fn mentions_filter_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.mentions_filter_open || self.inbox != Some(InboxTab::Mentions) {
            return None;
        }
        let anchor = self.tip_anchors.borrow().get("inbox-filter").copied()?;
        let filter = self.mention_filter;
        let in_guild = self.guild.is_some() && self.current_dm().is_none();
        let row = |id: &'static str, label: &'static str, checked: bool, next: MentionFilter| {
            div()
                .id(id)
                .h(px(36.))
                .px(px(8.))
                .rounded(px(2.))
                .cursor_pointer()
                .hover(|style| {
                    style
                        .bg(color("--interactive-background-hover"))
                        .rounded(px(4.))
                })
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(label),
                )
                .child(
                    div()
                        .size(px(20.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(if checked {
                            color("--checkbox-border-selected-default")
                        } else {
                            color("--checkbox-border-default")
                        })
                        .bg(if checked {
                            color("--checkbox-background-selected-default")
                        } else {
                            color("--checkbox-background-default")
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |this| {
                            this.child(icon("checkbox_check", 18., "--white"))
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_mention_filter(next, cx)))
        };
        let menu = div()
            .parity_with_border("mentions-filter", 1.)
            .id("mentions-filter")
            .occlude()
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(super::settings::client_theme::menu_border()))
            .bg(color("--background-surface-higher"))
            .shadow(vec![super::shadow_high()])
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                let on_button = this
                    .tip_anchors
                    .borrow()
                    .get("inbox-filter")
                    .is_some_and(|bounds| bounds.contains(&event.position));
                if !on_button
                    && this.press_outside(super::keyboard::Layer::MentionsFilter, cx)
                    && event.button != gpui::MouseButton::Right
                {
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .child(row(
                "mentions-filter-everyone",
                dc_intl::tr("Include @everyone mentions"),
                filter.everyone,
                MentionFilter {
                    everyone: !filter.everyone,
                    ..filter
                },
            ))
            .child(row(
                "mentions-filter-roles",
                dc_intl::tr("Include @role mentions"),
                filter.roles,
                MentionFilter {
                    roles: !filter.roles,
                    ..filter
                },
            ))
            .when(in_guild, |this| {
                this.child(row(
                    "mentions-filter-servers",
                    dc_intl::tr("Include all servers"),
                    filter.all_servers,
                    MentionFilter {
                        all_servers: !filter.all_servers,
                        ..filter
                    },
                ))
            });
        Some(
            deferred(
                gpui::anchored()
                    .anchor(gpui::Anchor::TopRight)
                    .position(gpui::point(anchor.right(), anchor.bottom() + px(8.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(menu),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// Saved messages still listed by the store (a removed one disappears at once), reminders or bookmarks.
    fn inbox_saved(&self, reminders: bool) -> Vec<(Message, Option<String>)> {
        self.fetched
            .get(if reminders {
                super::saved::SAVED_KEY
            } else {
                "inbox-bookmarks"
            })
            .map(saved_entries)
            .unwrap_or_default()
            .into_iter()
            .filter(|(message, _)| {
                self.saved_state(message.channel_id, message.id)
                    .is_some_and(|due| due.is_some() == reminders)
            })
            .collect()
    }

    /// `channelHeader_8ZcKCk`: the guild's 32px icon, a chevron, `#name` over "guild › category", and the buttons.
    pub(in crate::ui) fn inbox_channel_header(
        &self,
        message: &Message,
        buttons: Vec<AnyElement>,
    ) -> AnyElement {
        let guild: Option<&Guild> = self.stores.guilds.iter().find(|guild| {
            guild
                .channels
                .iter()
                .any(|channel| channel.id == message.channel_id)
                || guild
                    .threads
                    .iter()
                    .any(|thread| thread.id == message.channel_id)
        });
        let channel = guild.and_then(|guild| {
            guild
                .channels
                .iter()
                .find(|channel| channel.id == message.channel_id)
        });
        let thread = guild
            .filter(|_| channel.is_none())
            .and_then(|guild| {
                guild
                    .threads
                    .iter()
                    .find(|thread| thread.id == message.channel_id)
            });
        let parent_place = if let Some(channel) = channel {
            guild.and_then(|guild| {
                let parent = channel.parent_id?;
                guild
                    .channels
                    .iter()
                    .find(|known| known.id == parent)
                    .map(|known| known.name.clone())
            })
        } else if let Some(thread) = thread {
            guild.and_then(|guild| {
                guild
                    .channels
                    .iter()
                    .find(|known| known.id == thread.parent_id)
                    .map(|known| format!("#{}", known.name))
            })
        } else {
            None
        };
        let place = match (guild, parent_place) {
            (Some(guild), Some(category)) => format!("{} \u{203a} {category}", guild.name),
            (Some(guild), None) => guild.name.clone(),
            _ => String::new(),
        };
        let dm_channel = guild.is_none().then(|| {
            self.stores
                .private_channels
                .iter()
                .find(|known| known.id == message.channel_id)
        }).flatten();
        let name = channel
            .map(|channel| channel.name.clone())
            .or_else(|| thread.map(|thread| thread.name.clone()))
            .unwrap_or_else(|| self.dm_name(message.channel_id));
        let guild_icon =
            guild.and_then(|guild| self.images.get(&format!("guild:{}", guild.id)).cloned());
        let dm_avatar = dm_channel
            .and_then(|dm| self.stores.dm_recipient(dm))
            .and_then(|user| self.images.get(&avatar_source(user).0).cloned());
        let acronym = guild.map(Guild::acronym).unwrap_or_default();
        let lead_icon = if thread.is_some() {
            "search_thread"
        } else if let Some(dm) = dm_channel {
            if dm.kind == 3 {
                "roles_group"
            } else {
                "inbox_at"
            }
        } else {
            "inbox_channel"
        };
        div()
            .p(px(12.))
            .bg(color("--background-surface-higher"))
            .border_b_1()
            .border_color(color("--border-subtle"))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(32.))
                    .flex_none()
                    .rounded(px(if guild.is_some() { 8. } else { 16. }))
                    .overflow_hidden()
                    .bg(color("--background-surface-high"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(color("--text-default"))
                    .when_some(guild_icon.or(dm_avatar), |this, image| {
                        this.child(img(image).size(px(32.)))
                    })
                    .when(guild.is_some_and(|guild| guild.icon.is_none()), |this| {
                        this.child(acronym)
                    })
                    .when(guild.is_none() && dm_channel.is_some_and(|dm| self.stores.dm_recipient(dm).is_none()), |this| {
                        this.child(icon("roles_group", 16., "--channels-default"))
                    }),
            )
            .child(icon("inbox_chevron", 12., "--interactive-text-default"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(icon(lead_icon, 12., "--channels-default"))
                            .child(
                                div()
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-default"))
                                    .child(name),
                            ),
                    )
                    .when(!place.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color("--text-default"))
                                .child(place),
                        )
                    }),
            )
            .child(div().flex().gap(px(8.)).children(buttons))
            .into_any_element()
    }

    fn dm_name(&self, channel: Id) -> String {
        self.stores
            .private_channels
            .iter()
            .find(|known| known.id == channel)
            .map(|known| self.private_channel_name(known))
            .unwrap_or_default()
    }

    /// `singleMessage_0JZW4Z`: the message as the list draws a group's first line, 72px in, 12px above and below.
    fn inbox_message(&self, message: &Message, cx: &mut Context<Self>) -> AnyElement {
        // Inbox cards can belong to another server. Use the card's channel while resolving roles.
        let channel = self.inbox_message_channel.replace(Some(message.channel_id));
        let width = self.media_width_override.replace(Some(308.));
        let offset = self
            .block_offset_override
            .replace(crate::inline::PINNED_BLOCK_OFFSET);
        let preview = match self.reply_reference(message) {
            Some(super::Reference::Loaded(target))
                if self
                    .client_side_block_reply_display(
                        target.author.id,
                        self.mention_guild().map(|guild| guild.id),
                    )
                    .is_some() =>
            {
                None
            }
            Some(super::Reference::Loaded(target)) => {
                let mention = message.mention_user_ids.contains(&target.author.id);
                Some(
                    self.reply_preview(message.id, &target, mention, false, None)
                        .into_any_element(),
                )
            }
            Some(super::Reference::Deleted) => Some(self.reply_missing(message.id, true, false)),
            Some(super::Reference::NotLoaded { .. }) => {
                Some(self.reply_missing(message.id, false, false))
            }
            None => None,
        };
        let body = (!message.content.is_empty() && !self.hides_inline_media_content(message))
            .then(|| self.content_in(message, cx));
        let content = div()
            .debug_selector(|| "inbox-message-body".to_owned())
            .children(body)
            .children(self.forwarded_block(message, cx))
            .children(self.accessories(message, cx));
        self.block_offset_override.set(offset);
        self.media_width_override.set(width);
        self.inbox_message_channel.set(channel);
        self.inbox_message_row(message, preview, content, MessageRow::Inbox, cx)
    }

    /// The same, with the content drawn by the caller.
    pub(in crate::ui) fn inbox_message_with(
        &self,
        message: &Message,
        content: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.inbox_message_row(message, None, content, MessageRow::Plugin, cx)
    }

    /// The Inbox has a separate Jump button. Keep the whole-row shortcut
    /// only in plugin views, so clicking a role or selecting text stays here.
    fn inbox_message_row(
        &self,
        message: &Message,
        reply: Option<AnyElement>,
        content: impl IntoElement,
        row_kind: MessageRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let guild = self
            .stores
            .guild_of_channel(message.channel_id)
            .map(|g| g.id);
        let avatar_key = self.guild_avatar_source_in(&message.author, guild).0;
        let avatar = self
            .images
            .get(&avatar_key)
            .or_else(|| self.images.get(&avatar_source(&message.author).0))
            .cloned();
        let time = if row_kind == MessageRow::Scheduled {
            super::header_time(message.local_time(), chrono::Local::now())
        } else {
            super::settings::prefs::clock(&message.local_time())
        };
        let offset = if reply.is_some() { 22. } else { 0. };
        div()
            .id(SharedString::from(format!("inbox-message-{}", message.id)))
            .relative()
            .my(px(12.))
            .pl(px(72.))
            .pr(px(16.))
            .py(px(2.))
            .min_h(px(48. + offset))
            .when(row_kind == MessageRow::Plugin, |row| {
                let jump = message.clone();
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.inbox = None;
                        this.jump_to_message_checked(&jump, cx);
                    }))
            })
            .children(reply.map(|line| {
                div()
                    .debug_selector(|| "inbox-reply-preview".into())
                    .mb(px(4.))
                    .child(line)
            }))
            .child(
                div()
                    .debug_selector(|| "inbox-message-avatar".into())
                    .absolute()
                    .left(px(16.))
                    .top(px(4. + offset))
                    .size(px(40.))
                    .rounded_full()
                    .children(avatar.map(|image| img(image).size(px(40.)).rounded_full())),
            )
            .child(
                div()
                    .debug_selector(|| "inbox-message-header".into())
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .font_weight(FontWeight(500.))
                            .text_color(self.guild_author_color_for(
                                guild,
                                message.author.id,
                                "--text-strong",
                            ))
                            .child(self.guild_display_name_in(guild, &message.author)),
                    )
                    .children(self.message_author_tag(message, cx))
                    .child(
                        div()
                            .ml(px(8.))
                            .text_size(px(12.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-muted"))
                            .child(time),
                    ),
            )
            .child(content)
            .into_any_element()
    }

    pub(in crate::ui) fn inbox_button(
        &self,
        id: String,
        name: &'static str,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Root, &mut Context<Root>) + 'static,
    ) -> AnyElement {
        self.inbox_button_shift(id, name, cx, move |this, _, cx| run(this, cx))
    }

    /// The same button, told whether Shift was held (Mark All as Read skips its question then, module 713024).
    fn inbox_button_shift(
        &self,
        id: String,
        name: &'static str,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Root, bool, &mut Context<Root>) + 'static,
    ) -> AnyElement {
        div()
            .id(SharedString::from(id))
            .debug_selector(move || name.to_owned())
            .size(px(32.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--control-secondary-border-default"))
            .bg(color("--control-secondary-background-default"))
            .cursor_pointer()
            .hover(|style| style.bg(color("--control-secondary-background-hover")))
            .flex()
            .items_center()
            .justify_center()
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.click_at = window.mouse_position();
                    run(this, event.modifiers().shift, cx);
                    cx.notify();
                }),
            )
            .child(icon(name, 16., "--control-secondary-text-default"))
            .into_any_element()
    }

    /// `box_0JZW4Z` for a reminder: the due line, the channel with Snooze / Jump / Remove, then the message.
    fn reminder_card(&self, message: &Message, due: &str, cx: &mut Context<Self>) -> AnyElement {
        let (channel, id) = (message.channel_id, message.id);
        let jump = message.clone();
        let due_label = chrono::DateTime::parse_from_rfc3339(due)
            .map(|due| {
                let delta = due.timestamp_millis() - chrono::Utc::now().timestamp_millis();
                let span = super::saved::humanize(delta);
                if delta < 0 {
                    dc_intl::t!("Uq7Y+7", duration = span)
                } else {
                    dc_intl::t!("H4gnX9", duration = span)
                }
            })
            .unwrap_or_default();
        let overdue = chrono::DateTime::parse_from_rfc3339(due)
            .is_ok_and(|due| due.timestamp_millis() < chrono::Utc::now().timestamp_millis());
        let buttons = vec![
            self.inbox_button(
                format!("snooze-{id}"),
                "inbox_snooze",
                cx,
                move |this, _cx| {
                    // The edit menu (module 243656), labelled Snooze Reminder once the reminder is overdue.
                    this.snooze_menu = Some((channel, id, overdue, this.click_at));
                },
            ),
            self.inbox_button(format!("jump-{id}"), "inbox_jump", cx, move |this, cx| {
                this.inbox = None;
                this.jump_to_message_checked(&jump, cx);
            }),
            self.inbox_button(
                format!("remove-{id}"),
                "inbox_remove",
                cx,
                move |this, cx| {
                    this.complete_reminder(channel, id, cx);
                },
            ),
        ];
        div()
            .mb(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .overflow_hidden()
            .child(
                div()
                    .p(px(12.))
                    .bg(color("--background-base-low"))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .when(overdue, |this| {
                        this.child(icon("inbox_overdue", 16., "--text-feedback-critical"))
                    })
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-subtle"))
                            .child(due_label),
                    ),
            )
            .child(self.inbox_channel_header(message, buttons))
            .child(self.inbox_message(message, cx))
            .into_any_element()
    }

    /// A bookmark: the channel with Jump and Remove Bookmark, then the message.
    fn bookmark_card(&self, message: &Message, cx: &mut Context<Self>) -> AnyElement {
        let (channel, id) = (message.channel_id, message.id);
        let jump = message.clone();
        let buttons = vec![
            self.inbox_button(format!("jump-{id}"), "inbox_jump", cx, move |this, cx| {
                this.inbox = None;
                this.jump_to_message_checked(&jump, cx);
            }),
            self.inbox_button(
                format!("unsave-{id}"),
                "inbox_remove",
                cx,
                move |this, cx| {
                    this.toggle_bookmark(channel, id, cx);
                },
            ),
        ];
        div()
            .mb(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .overflow_hidden()
            .child(self.inbox_channel_header(message, buttons))
            .child(self.inbox_message(message, cx))
            .into_any_element()
    }

    fn inbox_empty(&self, title: &'static str, body: &'static str) -> AnyElement {
        div()
            .py(px(48.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(color("--text-subtle"))
                    .child(body),
            )
            .into_any_element()
    }

    /// `container_FgrH4y`: the @ in an 80px circle with its stars, the title, and the green "Protip:".
    fn mentions_empty(&self) -> AnyElement {
        // `container_FgrH4y` starts at the page's top edge: no 16px above it.
        div()
            .mt(px(-16.))
            .h(px(360.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                div()
                    .relative()
                    .mb(px(16.))
                    .w(px(80.))
                    .h(px(83.))
                    .child(
                        div()
                            .size(px(80.))
                            .rounded_full()
                            .bg(color("--background-base-low"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("inbox_at", 36., "--text-muted")),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(-10.))
                            .top(px(0.))
                            .child(img("icons/inbox_stars.svg").w(px(104.)).h(px(80.))),
                    ),
            )
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::tr("You made it through everything!")),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.67))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-feedback-positive"))
                            .child(dc_intl::tr("Protip:")),
                    )
                    .child(
                        div()
                            .ml(px(3.5))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::tr(
                                "Whenever someone mentions you it will be saved here for 7 days.",
                            )),
                    ),
            )
            .into_any_element()
    }

    /// `menu_jMz1Ee` / `menu_XzStbz`: the demo menu, rows 30 tall, the highlighted one on `--background-mod-subtle`.
    fn demo_menu(rows: [(&'static str, &'static str, bool); 2]) -> AnyElement {
        div()
            .p(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-highest"))
            .shadow(vec![super::shadow_high()])
            .children(rows.into_iter().map(|(name, label, lit)| {
                div()
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(lit, |this| this.bg(color("--background-mod-subtle")))
                    .child(icon(
                        name,
                        16.,
                        if lit {
                            "--text-strong"
                        } else {
                            "--text-subtle"
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(label),
                    )
            }))
            .into_any_element()
    }

    /// The upsell column shared by Bookmarks and Scheduled: picture, title, the line with its bold action, demo.
    fn upsell(
        &self,
        picture: &str,
        title: &'static str,
        runs: Vec<(String, Option<Box<str>>)>,
        demo: AnyElement,
    ) -> AnyElement {
        let image = self.images.get(picture).cloned();
        let mut full = String::new();
        let mut highlights = Vec::new();
        for (part, tag) in runs {
            let start = full.len();
            full.push_str(&part);
            if tag.as_deref() == Some("$b") {
                highlights.push((
                    start..full.len(),
                    gpui::HighlightStyle {
                        font_weight: Some(FontWeight(600.)),
                        ..Default::default()
                    },
                ));
            }
        }
        let subtitle = gpui::StyledText::new(full).with_highlights(highlights);
        // The upsell pages keep no scrollbar gutter: 528 wide, 16px from both sides.
        div()
            .mr(px(-8.))
            .h(px(458.4))
            .pb(px(16.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                div()
                    .mb(px(24.))
                    .w(px(140.))
                    .h(px(93.33))
                    .children(image.map(|image| img(image).w(px(140.)).h(px(93.33)))),
            )
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(title),
            )
            .child(
                div()
                    .mb(px(16.))
                    .w_full()
                    .text_center()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-subtle"))
                    .child(subtitle),
            )
            .child(div().w_full().child(demo))
            .into_any_element()
    }

    fn bookmarks_empty(&self) -> AnyElement {
        let wumpus = self.images.get("inbox:wumpus").cloned();
        let line = |text: &'static str| {
            div()
                .h(px(26.))
                .pl(px(72.))
                .py(px(2.))
                .line_height(px(22.))
                .text_color(color("--text-default"))
                .child(text)
        };
        let demo = div()
            .relative()
            .h(px(150.))
            .child(
                div()
                    .mt(px(16.))
                    .py(px(8.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-lowest"))
                    .child(
                        div()
                            .relative()
                            .h(px(48.))
                            .pl(px(72.))
                            .pt(px(2.))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(16.))
                                    .top(px(4.))
                                    .size(px(40.))
                                    .children(
                                        wumpus.map(|image| img(image).size(px(40.)).rounded_full()),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(22.))
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .font_weight(FontWeight(500.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::tr("Wumpus")),
                                    )
                                    .child(
                                        div()
                                            .ml(px(8.))
                                            .text_size(px(12.))
                                            .font_weight(FontWeight(500.))
                                            .text_color(color("--text-muted"))
                                            .child(
                                                chrono::Local::now()
                                                    .format("%-I:%M %p")
                                                    .to_string(),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .line_height(px(22.))
                                    .text_color(color("--text-default"))
                                    .child(dc_intl::tr(
                                        "Concert tickets go on sale Friday at 10am!",
                                    )),
                            ),
                    )
                    .child(line(dc_intl::tr("wait, did you see this")))
                    .child(line(dc_intl::tr("the setlist for tonight looks unreal"))),
            )
            .child(
                div()
                    .absolute()
                    .left(px(301.))
                    .top(px(52.))
                    .child(Self::demo_menu([
                        ("inbox_bookmark", dc_intl::tr("Bookmark Message"), true),
                        ("menu_create_reminder", dc_intl::tr("Create Reminder"), false),
                    ])),
            )
            .into_any_element();
        self.upsell(
            "inbox:bookmarks",
            dc_intl::tr("Collect your favorite memories"),
            dc_intl::format_runs(
                "legvTg",
                &[("itemName", dc_intl::tr("Bookmark Message").into())],
            ),
            demo,
        )
    }

    /// Scheduled Inbox row (713024, s1). The preview does not exist in chat yet.
    fn scheduled_card(
        &self,
        item: &dc_state::scheduled_message::ScheduledMessageSend,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = item.scheduled_message_id;
        let time = item.send_at_timestamp.clone();
        let pending = self
            .stores
            .scheduled_messages
            .get_messages_pending_removal()
            .contains(&id);
        let editing = self.schedule.edit.as_ref().filter(|edit| edit.id == id);
        let preview = scheduled_preview(item, self.stores.current_user.as_ref());
        let mut actions = Vec::new();
        if !pending && !editing.is_some_and(|e| e.saving) {
            for (action, image, label) in [
                ("send-now", "send_message", "JLba51"),
                ("edit", "settings_edit_pencil", "ZXE1s4"),
                ("edit-time", "webhook_clock", "SBcdAN"),
                ("cancel", "inbox_remove", "O3sL8F"),
            ] {
                let when = time.clone();
                let button = div()
                    .id(SharedString::from(format!("scheduled-{action}-{id}")))
                    .debug_selector(move || format!("scheduled-{action}"))
                    .size(px(32.))
                    .rounded(px(8.))
                    .flex_none()
                    .border_1()
                    .border_color(color("--control-secondary-border-default"))
                    .bg(color("--control-secondary-background-default"))
                    .hover(|s| s.bg(color("--control-secondary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(image, 16., "--control-secondary-text-default"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this
                            .stores
                            .scheduled_messages
                            .get_messages_pending_removal()
                            .contains(&id)
                        {
                            return;
                        }
                        match action {
                            "send-now" => this.send_now_scheduled_message(id, cx),
                            "edit" => this.edit_scheduled_text(id, window, cx),
                            "edit-time" => this.open_update_scheduled_modal(id, &when, window, cx),
                            "cancel" => this.cancel_scheduled_message(id, cx),
                            _ => unreachable!(),
                        }
                    }));
                actions.push(
                    self.with_tip(
                        format!("scheduled-{action}-tip-{id}"),
                        super::tooltip::Tip::text(dc_intl::t(label), super::tooltip::Side::Top),
                        button,
                        cx,
                    )
                    .into_any_element(),
                );
            }
        }
        let error = dc_state::scheduled_message::state_message(item.state)
            .filter(|(error, _)| *error)
            .map(|(_, message)| message);
        let status = if let Some(message) = error {
            dc_intl::tr(message).to_string()
        } else {
            chrono::DateTime::parse_from_rfc3339(&time)
                .map(|stamp| scheduled_status(stamp.with_timezone(&chrono::Local)))
                .unwrap_or(time)
        };
        let header = match preview.as_ref() {
            Some(message) => self.inbox_channel_header(message, actions),
            None => div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .p(px(12.))
                .children(actions)
                .into_any_element(),
        };
        let content = if let Some(edit) = editing {
            self.edit_box(super::EditBox::Scheduled(edit), cx)
                .into_any_element()
        } else if let Some(message) = preview.as_ref() {
            let width = self.media_width_override.replace(Some(308.));
            let channel = self.inbox_message_channel.replace(Some(message.channel_id));
            let content = self.content_in(message, cx).into_any_element();
            self.inbox_message_channel.set(channel);
            self.media_width_override.set(width);
            content
        } else {
            div()
                .child(item.create_args.content.clone())
                .into_any_element()
        };
        let body = if let Some(message) = preview.as_ref() {
            self.inbox_message_row(message, None, content, MessageRow::Scheduled, cx)
        } else {
            div().p(px(12.)).child(content).into_any_element()
        };
        div()
            .id(SharedString::from(format!("scheduled-row-{id}")))
            .mb(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .overflow_hidden()
            .child(
                div()
                    .debug_selector(|| "scheduled-status".into())
                    .px(px(12.))
                    .py(px(10.))
                    .bg(color("--background-surface-high"))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .justify_center()
                    .gap(px(6.))
                    .items_center()
                    .text_size(px(12.))
                    .text_color(color(if error.is_some() {
                        "--text-feedback-critical"
                    } else {
                        "--text-muted"
                    }))
                    .child(icon("webhook_clock", 14., "--icon-subtle"))
                    .child(status)
                    .when(
                        item.create_args.flags.unwrap_or_default()
                            & dc_state::SUPPRESS_NOTIFICATIONS_FLAG
                            != 0,
                        |row| {
                            row.child(self.with_tip(
                                format!("scheduled-silent-tip-{id}"),
                                super::tooltip::Tip::text(
                                    dc_intl::t("RO/KYj"),
                                    super::tooltip::Side::Top,
                                ),
                                icon("bell_z", 14., "--icon-subtle"),
                                cx,
                            ))
                        },
                    ),
            )
            .child(header)
            .child(body)
            .children(
                item.attachment_uploads
                    .iter()
                    .filter_map(|upload| upload.filename.clone())
                    .map(|name| {
                        div()
                            .px(px(12.))
                            .pb(px(8.))
                            .text_size(px(12.))
                            .text_color(color("--text-subtle"))
                            .child(name)
                    }),
            )
            .into_any_element()
    }

    fn scheduled_empty(&self) -> AnyElement {
        let channel = self
            .current_channel()
            .map(|channel| {
                dc_intl::format("4c+CAx", &[("channel", format!("#{}", channel.name).into())])
            })
            .unwrap_or_else(|| dc_intl::tr("Message").to_owned());
        let demo = div()
            .mt(px(16.))
            .h(px(107.))
            .child(
                div()
                    .ml(px(12.))
                    .mb(px(-5.))
                    .w(px(161.44))
                    .child(Self::demo_menu([
                        ("inbox_upload", dc_intl::tr("Upload a File"), false),
                        ("inbox_schedule", dc_intl::tr("Schedule Message"), true),
                    ])),
            )
            .child(
                div()
                    .h(px(42.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(24.))
                            .rounded_full()
                            .bg(color("--background-mod-strong"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("inbox_plus", 16., "--text-strong")),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-muted"))
                            .child(channel),
                    ),
            )
            .into_any_element();
        self.upsell(
            "inbox:scheduled",
            dc_intl::tr("Send it at the perfect moment"),
            dc_intl::format_runs("FAn5lu", &[]),
            demo,
        )
    }

    /// `tutorial_TqjWYy`: the Unreads introduction with its Got it! button.
    fn unreads_tutorial(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .mt(px(16.))
            .mb(px(16.))
            .p(px(16.))
            .rounded(px(8.))
            .bg(super::settings::client_theme::solid("--background-base-lowest"))
            .flex()
            .gap(px(16.))
            .child(
                div()
                    .size(px(40.))
                    .flex_none()
                    .rounded_full()
                    .bg(color("--background-base-low"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("inbox_tutorial", 24., "--text-subtle")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(dc_intl::tr("Stay up to date with latest messages!")),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::tr(
                                "Unread messages from all your unmuted channels will show up here. Time to get to that zero inbox!",
                            )),
                    )
                    .child(
                        div().mt(px(8.)).flex().child(
                            div()
                                .id("inbox-tutorial-got-it")
                                .h(px(32.))
                                .px(px(11.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--control-primary-border-default"))
                                .bg(color("--control-primary-background-default"))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--white"))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    crate::storage::set(TUTORIAL_SEEN, serde_json::json!(true));
                                    cx.notify();
                                }))
                                .child(dc_intl::tr("Got it!")),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// A message of an unread card: a join line with the green arrow, or the message as the list draws it, with the
    /// Jump button (`messageContainer_gtuI7R`, module 713024 `n1`) on every message but a thread's start (`n0`).
    fn unread_message(&self, message: &Message, cx: &mut Context<Self>) -> AnyElement {
        let row = self.unread_message_body(message, cx);
        if message.kind == THREAD_CREATED {
            return row;
        }
        let jump = message.clone();
        let group = SharedString::from(format!("inbox-unread-{}", message.id));
        div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .child(row)
            .child(
                // `.jumpButton_gduzfv` (design/dom/popouts/inbox: 47x26 at 8px from the message's top and end): 4px 8px,
                // a 1px `--border-subtle` edge, 4px corners, `--background-surface-high` (`-higher` on hover) and
                // `--shadow-medium`; the text is `body-xs/medium` in `--text-default`, `--interactive-text-hover` on
                // hover. The row's top margin collapses through this box, as it does in the official list, so the
                // 8px are measured from the message itself.
                div()
                    .id(SharedString::from(format!(
                        "inbox-unread-jump-{}",
                        message.id
                    )))
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .opacity(0.)
                    .group_hover(group, |style| style.opacity(1.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .shadow(vec![super::shadow_medium()])
                    .cursor_pointer()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-default"))
                    .hover(|style| {
                        style
                            .bg(color("--background-surface-higher"))
                            .text_color(color("--interactive-text-hover"))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.inbox = None;
                        this.jump_to_message_checked(&jump, cx);
                    }))
                    .child(dc_intl::t("k5WiPf")),
            )
            .into_any_element()
    }

    /// The row of `unread_message`.
    fn unread_message_body(&self, message: &Message, cx: &mut Context<Self>) -> AnyElement {
        if message.kind == USER_JOIN {
            return div()
                .relative()
                .mt(px(17.))
                .pl(px(72.))
                .py(px(2.))
                .child(
                    div()
                        .absolute()
                        .left(px(28.))
                        .top(px(7.))
                        .size(px(16.))
                        .child(self.join_arrow()),
                )
                .child(self.join_message_line(message, "inbox-join", cx))
                .into_any_element();
        }
        self.inbox_message(message, cx)
    }

    /// One unread channel: the header with Notification Settings, Mark As Read and Collapse, then its new messages
    /// under their date line.
    fn unread_card(
        &self,
        guild: Option<Id>,
        channel: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let joined = guild
            .and_then(|id| self.stores.guild(id))
            .map_or(0, Guild::joined_snowflake);
        let acked = self.stores.read_states.acked(channel, joined);
        let mut messages: Vec<Message> = self
            .fetched
            .get(&format!("{UNREAD_PREFIX}{channel}"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Message::from_value)
            .filter(|message| message.id > acked)
            .collect();
        messages.sort_by_key(|message| message.id);
        let first = messages.first()?.clone();
        let last = messages
            .last()
            .map(|message| message.id)
            .unwrap_or(first.id);
        let collapsed = self.inbox_collapsed.contains(&channel);
        let mut buttons = Vec::new();
        if let Some(guild) = guild {
            buttons.push(self.inbox_button(
                format!("unread-bell-{channel}"),
                "inbox_bell",
                cx,
                move |this, _| {
                    this.inbox = None;
                    this.select(guild, Some(channel));
                    this.notify_anchor = Some("notifications");
                    this.notify_open = true;
                },
            ));
        }
        buttons.push(self.inbox_button(
            format!("unread-read-{channel}"),
            "inbox_mark_read",
            cx,
            move |this, _| {
                this.ack_channel(channel, last);
            },
        ));
        buttons.push(
            div()
                .id(SharedString::from(format!("unread-collapse-{channel}")))
                .size(px(24.))
                .p(px(4.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.inbox_collapsed.remove(&channel) {
                        this.inbox_collapsed.insert(channel);
                    }
                    cx.notify();
                }))
                .child(
                    gpui::svg()
                        .path("icons/inbox_collapse.svg")
                        .size(px(16.))
                        .text_color(color("--text-subtle"))
                        // Folded, the chevron turns a quarter to the left.
                        // `chevron_UpFw5t`: `transform .2s`.
                        .with_transformation(super::motion::rotation(
                            super::motion::key(&("inbox-chevron", channel)),
                            if collapsed {
                                -std::f32::consts::FRAC_PI_2
                            } else {
                                0.
                            },
                            super::motion::css(200., super::motion::Ease::Ease),
                        )),
                )
                .into_any_element(),
        );
        let date = first.local_time().format("%B %-d, %Y").to_string();
        Some(
            div()
                .mb(px(16.))
                .rounded(px(12.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-surface-higher"))
                .overflow_hidden()
                .child(self.inbox_channel_header(&first, buttons))
                .when(!collapsed, |this| {
                    this.child(
                        div()
                            .pr(px(16.))
                            .pb(px(16.))
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .child(
                                div()
                                    .relative()
                                    .ml(px(16.))
                                    .mt(px(16.))
                                    .h(px(1.))
                                    .bg(color("--border-subtle"))
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .absolute()
                                            .top(px(-8.))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .rounded(px(8.))
                                            .bg(color("--background-surface-high"))
                                            .text_size(px(12.))
                                            .line_height(px(13.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-muted"))
                                            .child(date),
                                    ),
                            )
                            .children(
                                messages
                                    .iter()
                                    .map(|message| self.unread_message(message, cx)),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    /// Mark As Read on a card: ack its newest message, and drop the card.
    pub(super) fn ack_channel(&mut self, channel: Id, message: Id) {
        self.stores.read_states.ack_local(channel, message, false);
        self.data_revision += 1;
        self.inbox_read.insert(channel);
        let _ = self.requests.send(crate::net::Request::Ack {
            channel,
            message,
            manual: false,
            mention_count: 0,
            last_viewed: dc_state::read_state::days_since_epoch(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis() as u64)
                    .unwrap_or_default(),
            ),
        });
    }

    /// Mark All as Read (module 713024 `tI`): asks first, unless Shift is held; then every card's channel is acked
    /// at once through the bulk route (module 182179 `K`: `P.Uq`).
    fn ask_ack_all_unreads(&mut self, shift: bool, cx: &mut Context<Self>) {
        let listed = self.unread_reads();
        if listed.is_empty() {
            return;
        }
        if shift {
            self.ack_all_unreads(cx);
        } else {
            self.ask_destructive(super::destructive::Pending::mark_all_read(listed), cx);
        }
    }

    fn ack_all_unreads(&mut self, cx: &mut Context<Self>) {
        let listed = self.unread_reads();
        for (channel, _) in &listed {
            self.inbox_read.insert(*channel);
        }
        self.mark_read_bulk(&listed, cx);
    }

    /// The `(channel, newest message)` of every card of the Unreads tab.
    fn unread_reads(&self) -> Vec<(Id, Id)> {
        self.unread_channels()
            .into_iter()
            .filter_map(|(_, channel)| {
                let newest = self
                    .fetched
                    .get(&format!("{UNREAD_PREFIX}{channel}"))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Message::from_value)
                    .map(|message| message.id)
                    .max()?;
                let known = self.stores.read_states.latest.get(&channel).copied();
                Some((channel, known.map_or(newest, |known| known.max(newest))))
            })
            .collect()
    }

    fn inbox_page(&self, tab: InboxTab, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match tab {
            InboxTab::Reminders => {
                let mut list = self.inbox_saved(true);
                list.sort_by(|a, b| a.1.cmp(&b.1));
                if list.is_empty() {
                    return vec![self.inbox_empty(
                        "No reminders",
                        "Right-click any message and pick Remind Me to get a nudge later.",
                    )];
                }
                list.iter()
                    .map(|(message, due)| {
                        self.reminder_card(message, due.as_deref().unwrap_or_default(), cx)
                    })
                    .collect()
            }
            InboxTab::Bookmarks => {
                let list = self.inbox_saved(false);
                if list.is_empty() {
                    return vec![self.bookmarks_empty()];
                }
                list.iter()
                    .map(|(message, _)| self.bookmark_card(message, cx))
                    .collect()
            }
            InboxTab::Mentions => {
                let loaded = self.fetched.get(MENTIONS_KEY).and_then(Value::as_array);
                let raw: Vec<&Value> = loaded.into_iter().flatten().collect();
                let loading = self.mentions_pending.is_some();
                // `sp` of module 713024: the spinner until the first answer (or while an empty list loads again).
                if loaded.is_none() || (loading && raw.is_empty()) {
                    return vec![mentions_loading()];
                }
                if raw.is_empty() {
                    return vec![self.mentions_empty()];
                }
                let footer = if loading {
                    Some(mentions_loading())
                } else if self.mentions_has_more {
                    Some(self.mentions_load_more(cx))
                } else {
                    None
                };
                let ids: Vec<u64> = raw
                    .iter()
                    .map(|message| {
                        message["id"]
                            .as_str()
                            .and_then(|id| id.parse().ok())
                            .unwrap_or_default()
                    })
                    .collect();
                let shown = self.inbox_rows_in_view(tab, &ids);
                raw.into_iter()
                    .zip(shown)
                    .filter_map(|(raw, shown)| match shown {
                        Some(height) => Some(div().mb(px(16.)).h(px(height)).into_any_element()),
                        None => {
                            Message::from_value(raw).map(|message| self.mention_card(&message, cx))
                        }
                    })
                    .chain(footer)
                    .collect()
            }
            InboxTab::Scheduled => {
                let rows = self.stores.scheduled_messages.sorted_for_inbox();
                if rows.is_empty() {
                    vec![self.scheduled_empty()]
                } else {
                    rows.into_iter()
                        .map(|item| self.scheduled_card(item, cx))
                        .collect()
                }
            }
            InboxTab::Keywords => self.keyword_notify_page_cards(cx),
            InboxTab::Unreads => {
                let mut list = Vec::new();
                if crate::storage::get(TUTORIAL_SEEN).is_none() {
                    list.push(self.unreads_tutorial(cx));
                }
                let unread_list = self.unread_channels();
                let cards: Vec<AnyElement> = unread_list
                    .iter()
                    .copied()
                    .filter_map(|(guild, channel)| self.unread_card(guild, channel, cx))
                    .collect();
                if cards.is_empty() && unread_list.is_empty() {
                    list.push(self.inbox_empty(dc_intl::t("6XMM+D"), dc_intl::t("BiUJC6")));
                } else {
                    list.extend(cards);
                }
                list
            }
        }
    }

    /// One mention: its channel's header with Jump to Message and Mark As Read (`deleteRecentMention`), over the
    /// message (`sy` of module 713024).
    fn mention_card(&self, message: &Message, cx: &mut Context<Self>) -> AnyElement {
        let jump = message.clone();
        let id = message.id;
        let buttons = vec![
            self.inbox_button(
                format!("mention-jump-{id}"),
                "inbox_jump",
                cx,
                move |this, cx| {
                    this.inbox = None;
                    this.jump_to_message_checked(&jump, cx);
                },
            ),
            self.inbox_button(
                format!("mention-read-{id}"),
                "inbox_mark_read",
                cx,
                move |this, cx| this.delete_recent_mention(id, cx),
            ),
        ];
        div()
            .mb(px(MENTION_GAP))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .overflow_hidden()
            .child(self.inbox_channel_header(message, buttons))
            .child(self.inbox_message(message, cx))
            .into_any_element()
    }

    /// The page's rows by id, `None` for each to draw and the last drawn height for each far from the view, which
    /// keeps its place as an empty box. The heights the last frame laid out are learnt first.
    fn inbox_rows_in_view(&self, tab: InboxTab, ids: &[u64]) -> Vec<Option<f32>> {
        let mut guard = self.inbox_window.borrow_mut();
        let window = &mut *guard;
        let scroll = &self.inbox_scroll;
        let page_top = scroll.bounds().top();
        let mut first_top = None;
        if window.tab == Some(tab) {
            for (index, id) in window.ids.iter().enumerate() {
                if let Some(bounds) = scroll.bounds_for_item(index) {
                    window.heights.insert(*id, f32::from(bounds.size.height));
                    if index == 0 && window.ids.first() == ids.first() {
                        first_top = Some(f32::from(bounds.top() - page_top));
                    }
                }
            }
        } else {
            window.heights.clear();
        }
        window.tab = Some(tab);
        window.ids = ids.to_vec();
        let height = f32::from(scroll.bounds().size.height);
        let top = -f32::from(scroll.offset().y);
        rows_in_view(
            ids,
            &window.heights,
            first_top,
            (top, top + height),
            MENTION_GAP,
        )
    }

    /// "Load more messages" under the Mentions list while more may follow (`hasMore_OeC0C1`, `margin-bottom: 16px`,
    /// around a full-width `secondary` `sm` button of module 821609).
    fn mentions_load_more(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .mb(px(16.))
            .child(
                div()
                    .id("inbox-mentions-load-more")
                    .w_full()
                    .h(px(32.))
                    .px(px(11.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--control-secondary-border-default"))
                    .bg(color("--control-secondary-background-default"))
                    .hover(|style| style.bg(color("--control-secondary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--control-secondary-text-default"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_more_mentions(cx)))
                    .child(dc_intl::t("XBlaiC")),
            )
            .into_any_element()
    }

    pub(super) fn inbox_popout(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.inbox?;
        let anchor = self.tip_anchors.borrow().get("bar-inbox").copied()?;
        let viewport = window.viewport_size();
        // The popout's right edge is the button's, 4px under the title bar.
        let right = f32::from(viewport.width) - f32::from(anchor.right());
        let top = self.title_popout_top();
        let reminders = self
            .stores
            .saved
            .values()
            .filter(|due| due.is_some())
            .count();
        let friend_requests = self.friend_request_count();
        let tabs: Vec<AnyElement> = [
            (InboxTab::Unreads, dc_intl::tr("Unreads").to_owned()),
            (InboxTab::Mentions, dc_intl::tr("Mentions").to_owned()),
            (InboxTab::Bookmarks, dc_intl::tr("Bookmarks").to_owned()),
            (
                InboxTab::Reminders,
                if reminders > 0 {
                    dc_intl::format(
                        "5en8ya",
                        &[("count", dc_intl::Arg::Num(reminders as f64))],
                    )
                } else {
                    dc_intl::tr("Reminders").to_owned()
                },
            ),
            (InboxTab::Scheduled, dc_intl::tr("Scheduled").to_owned()),
        ]
        .into_iter()
        // Not in the pinned client: KeywordNotify's tab after Scheduled (`plugin_hooks/keyword_notify.rs`).
        .chain(self.keyword_notify_tab().then(|| {
            (
                InboxTab::Keywords,
                super::plugin_hooks::KEYWORD_TAB_LABEL.to_owned(),
            )
        }))
        .map(|(which, label)| {
            let selected = which == tab;
            div()
                .id(SharedString::from(format!("inbox-tab-{which:?}")))
                .relative()
                .flex_1()
                // 35.6 in the capture with the bar's 1px rule inside it (the tabs sit 1px over it).
                .h(px(34.6))
                .px(px(8.))
                .pb(px(16.))
                .cursor_pointer()
                .flex()
                .justify_center()
                .text_size(px(14.))
                .line_height(px(19.6))
                .font_weight(FontWeight(600.))
                .text_color(if selected {
                    color("--text-brand")
                } else {
                    color("--text-subtle")
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_inbox_tab(which, cx)))
                .child(label)
                .when(selected, |this| {
                    this.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom(px(-1.))
                            .h(px(2.))
                            .rounded(px(2.))
                            .bg(color("--text-brand")),
                    )
                })
                .into_any_element()
        })
        .collect();
        let page = self.inbox_page(tab, cx);
        let max_h = max_height(self.viewport.1).min((self.viewport.1 - top - 8.).max(1.));
        let popout = div()
            .parity("inbox")
            .id("inbox")
            .occlude()
            .w(px(WIDTH.min((self.viewport.0 - 16.).max(300.))))
            .max_h(px(max_h))
            .rounded(px(8.))
            .overflow_hidden()
            // `container_uTMZTY`: `--background-surface-high`, and its edge is `--shadow-border`, a 1px ring outside
            // the 560px box, with `--shadow-high` under it.
            .bg(super::settings::client_theme::solid(
                "--background-surface-high",
            ))
            .shadow(vec![super::shadow_border(), super::shadow_high()])
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if this.press_outside(super::keyboard::Layer::Inbox, cx)
                    && event.button != gpui::MouseButton::Right
                {
                    cx.stop_propagation();
                }
            }))
            .child(
                // The header keeps its height; the page under it takes what is left.
                div()
                    .flex_none()
                    .pt(px(16.))
                    .child(
                        div()
                            .mx(px(16.))
                            .h(px(34.))
                            .flex()
                            .items_center()
                            .child(icon("inbox_title", 20., "--text-strong"))
                            .child(
                                div()
                                    .ml(px(8.))
                                    .flex_1()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::tr("Inbox")),
                            )
                            .when(tab == InboxTab::Mentions, |this| {
                                this.child(
                                    div()
                                        .mr(px(8.))
                                        .relative()
                                        .child(self.anchor_probe("inbox-filter"))
                                        .child(self.inbox_button(
                                            "inbox-filter".to_owned(),
                                            "inbox_filter",
                                            cx,
                                            |this, _| {
                                                this.mentions_filter_open =
                                                    !this.mentions_filter_open
                                            },
                                        )),
                                )
                            })
                            .when(tab == InboxTab::Keywords, |this| {
                                this.child(self.keyword_notify_clear_all(cx))
                            })
                            .when(tab == InboxTab::Unreads, |this| {
                                this.child(div().mr(px(8.)).child(self.inbox_button_shift(
                                    "inbox-mark-all".to_owned(),
                                    "inbox_mark_all",
                                    cx,
                                    |this, shift, cx| this.ask_ack_all_unreads(shift, cx),
                                )))
                            })
                            .child(
                                // `friendRequestsButton_QwUPp6`: Friends, where requests wait.
                                div()
                                    .id("inbox-friend-requests")
                                    .h(px(32.))
                                    .px(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--control-secondary-border-default"))
                                    .bg(color("--control-secondary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.inbox = None;
                                        this.select_home(None);
                                        this.set_friends_tab(
                                            super::friends::FriendsTab::Pending,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(icon(
                                        "inbox_friend_requests",
                                        16.,
                                        "--control-secondary-text-default",
                                    ))
                                    // `e7` of module 713024: the pending requests as a `numberBadge_QwUPp6` count.
                                    .children((friend_requests > 0).then(|| {
                                        super::unread_badges::number(
                                            friend_requests,
                                            "--background-mod-strong",
                                            None,
                                        )
                                        .text_color(color("--text-default"))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(16.))
                            .border_b_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .children(tabs),
                    ),
            )
            .child(page_scroller(&self.inbox_scroll, page));
        // `onScroll` of the pages: a frame drawn at a new scroll position checks whether to load more.
        let scrolled = f32::from(self.inbox_scroll.offset().y);
        if self.inbox_scroll_seen.get() != scrolled {
            self.inbox_scroll_seen.set(scrolled);
            cx.defer_in(window, |this, _, cx| this.inbox_load_on_scroll(cx));
        }
        Some(
            deferred(div().absolute().top(px(top)).right(px(right)).child(popout))
                .with_priority(2)
                .into_any_element(),
        )
    }
}

/// The space under each mention card (`box_0JZW4Z`: `margin-bottom: var(--space-16)`).
const MENTION_GAP: f32 = 16.;

/// The rows of a long page drawn last frame and the heights they were laid out at, so that rows far from the view
/// can be left out.
#[derive(Default)]
pub(super) struct PageWindow {
    tab: Option<InboxTab>,
    ids: Vec<u64>,
    heights: std::collections::HashMap<u64, f32>,
}

/// Which rows to draw, `first_top` being where the first row starts in the page and `view` the span of the page in
/// view. A row within one view's height of it is drawn (`None`), and so is every row from the first one never
/// measured; the others keep their place with their last height (`Some`).
fn rows_in_view(
    ids: &[u64],
    heights: &std::collections::HashMap<u64, f32>,
    first_top: Option<f32>,
    view: (f32, f32),
    gap: f32,
) -> Vec<Option<f32>> {
    let reach = view.1 - view.0;
    let (from, to) = (view.0 - reach, view.1 + reach);
    let mut y = first_top;
    ids.iter()
        .map(|id| {
            let (Some(top), Some(&height)) = (y, heights.get(id)) else {
                y = None;
                return None;
            };
            y = Some(top + height + gap);
            (top + height < from || top > to).then_some(height)
        })
        .collect()
}

/// The spinner of a page that is loading (`loading_0JZW4Z`: centred, 48px around).
fn mentions_loading() -> AnyElement {
    div()
        .m(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .child(super::login::wandering_cubes())
        .into_any_element()
}

/// The page under the tabs (`scroller_0JZW4Z`: `516521.Ch` with `thin_tqapBM`, `padding: 16px 16px 0`). The scroller
/// is itself the flexed child, so it takes the height the column leaves under the header and its content scrolls
/// inside that.
fn page_scroller(scroll: &gpui::ScrollHandle, page: Vec<AnyElement>) -> gpui::Div {
    div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .child(
            div()
                .id("inbox-page")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                // `scrollbarGutterStable`: 8px kept for the thin scrollbar on the right.
                .pl(px(16.))
                .pr(px(24.))
                .pt(px(16.))
                .children(page)
                // The scroll range ends at the last child's border box; this empty row sits under the last
                // card's 16px bottom margin so the end of the list keeps that gap, as `box_0JZW4Z` does.
                .child(div()),
        )
        .child(super::scrollbar::thin_vertical(scroll.clone()))
}

impl Root {
    /// `SavedMessagesStore.hasOverdueReminder` (module 85109 / 938483): whether any saved reminder is past due.
    pub(super) fn has_overdue_reminder(&self) -> bool {
        has_overdue_reminder_at(self.stores.saved.values(), chrono::Utc::now())
    }

    /// The snooze menu under the card's button: its label, the times of the reminder menu and Custom...
    pub(super) fn snooze_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (channel, message, overdue, at) = self.snooze_menu?;
        let now = chrono::Local::now();
        let item = |id: SharedString, text: &'static str| {
            div()
                .id(id)
                .h(px(34.))
                .p(px(8.))
                .rounded(px(2.))
                .cursor_pointer()
                .hover(|style| {
                    style
                        .bg(color("--interactive-background-hover"))
                        .rounded(px(4.))
                })
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text)
        };
        let mut rows: Vec<AnyElement> = vec![
            div()
                .min_h(px(32.))
                .p(px(8.))
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-muted"))
                .child(if overdue {
                    dc_intl::tr("Snooze Reminder")
                } else {
                    dc_intl::tr("Remind Me")
                })
                .into_any_element(),
        ];
        for (index, (text, time)) in super::saved::reminder_choices(now).into_iter().enumerate() {
            rows.push(
                item(SharedString::from(format!("snooze-choice-{index}")), text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.snooze_menu = None;
                        this.set_reminder(channel, message, time, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows.push(
            item("snooze-custom".into(), dc_intl::tr("Custom..."))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.snooze_menu = None;
                    this.custom_reminder =
                        Some(super::reminder_modal::CustomReminder::new(channel, message));
                    cx.notify();
                }))
                .into_any_element(),
        );
        let layer = div()
            .id("snooze-layer")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                div()
                    .id("snooze-menu")
                    .occlude()
                    .absolute()
                    .left(px((f32::from(at.x) - 180.).max(8.)))
                    .top(px(f32::from(at.y) + 16.))
                    .w(px(222.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .flex()
                    .flex_col()
                    .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        this.snooze_menu = None;
                        cx.notify();
                        if event.button != gpui::MouseButton::Right {
                            cx.stop_propagation();
                        }
                    }))
                    .children(rows),
            );
        Some(gpui::deferred(layer).with_priority(3).into_any_element())
    }
}

fn has_overdue_reminder_at<'a>(
    saved: impl IntoIterator<Item = &'a Option<String>>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    saved.into_iter().flatten().any(|due| {
        chrono::DateTime::parse_from_rfc3339(due)
            .is_ok_and(|parsed| parsed.with_timezone(&chrono::Utc) <= now)
    })
}

/// Removes the listed message ids from a mentions answer; true when anything went.
fn drop_mentions(list: &mut Vec<Value>, ids: &[&str]) -> bool {
    let before = list.len();
    list.retain(|message| message["id"].as_str().is_none_or(|id| !ids.contains(&id)));
    list.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inbox_height_follows_the_window_breakpoints() {
        // design/dom/popouts/inbox: 576 in the 720px window.
        assert_eq!(max_height(720.), 576.);
        assert_eq!(max_height(800.), 640.);
        assert_eq!(max_height(1080.), 756.);
        assert_eq!(max_height(500.), 425.);
    }

    #[test]
    fn deleted_messages_leave_the_mentions_list() {
        let mut list = vec![
            serde_json::json!({"id": "1"}),
            serde_json::json!({"id": "2"}),
            serde_json::json!({"id": "3"}),
        ];
        assert!(drop_mentions(&mut list, &["2"]));
        assert!(!drop_mentions(&mut list, &["9"]));
        assert!(drop_mentions(&mut list, &["1", "3"]));
        assert!(list.is_empty());
    }

    #[test]
    fn the_mentions_query_follows_the_filter() {
        let all = MentionFilter::default();
        assert_eq!(
            all.route(Some(5), None),
            "/users/@me/mentions?limit=25&roles=true&everyone=true"
        );
        let narrow = MentionFilter {
            everyone: false,
            roles: true,
            all_servers: false,
        };
        // Module 378939's query order: before, limit, guild_id, roles, everyone.
        assert_eq!(
            narrow.route(Some(5), Some(77)),
            "/users/@me/mentions?before=77&limit=25&guild_id=5&roles=true&everyone=false"
        );
        assert_eq!(
            narrow.route(None, None),
            "/users/@me/mentions?limit=25&roles=true&everyone=false"
        );
    }

    #[test]
    fn the_inbox_tab_maps_to_the_settings_enum_both_ways() {
        for tab in [
            InboxTab::Unreads,
            InboxTab::Mentions,
            InboxTab::Bookmarks,
            InboxTab::Reminders,
            InboxTab::Scheduled,
        ] {
            assert_eq!(InboxTab::from_proto(tab.proto().unwrap()), tab);
        }
        assert_eq!(InboxTab::Mentions.proto(), Some(1));
        assert_eq!(InboxTab::Unreads.proto(), Some(2));
        assert_eq!(InboxTab::Bookmarks.proto(), Some(6));
        assert_eq!(InboxTab::Scheduled.proto(), Some(7));
        assert_eq!(InboxTab::Reminders.proto(), Some(8));
        assert_eq!(InboxTab::Keywords.proto(), None);
        // UNSPECIFIED, TODOS, FOR_YOU and GAME_INVITES open the Unreads page.
        for value in [0, 3, 4, 5, 99] {
            assert_eq!(InboxTab::from_proto(value), InboxTab::Unreads);
        }
    }

    #[test]
    fn the_inbox_reopens_on_the_tab_last_chosen() {
        // The account's choice wins, even over a tab picked in this run before the settings arrived.
        assert_eq!(opening_tab(Some(8), None, false), InboxTab::Reminders);
        assert_eq!(
            opening_tab(Some(1), Some(InboxTab::Bookmarks), false),
            InboxTab::Mentions
        );
        // No `inbox` in the account: UNREADS, or this run's choice while the settings are unknown.
        assert_eq!(opening_tab(None, None, false), InboxTab::Unreads);
        assert_eq!(
            opening_tab(None, Some(InboxTab::Scheduled), false),
            InboxTab::Scheduled
        );
        // KeywordNotify's tab comes back only while the plugin is on.
        assert_eq!(
            opening_tab(Some(6), Some(InboxTab::Keywords), true),
            InboxTab::Keywords
        );
        assert_eq!(
            opening_tab(Some(6), Some(InboxTab::Keywords), false),
            InboxTab::Bookmarks
        );
        assert_eq!(
            opening_tab(None, Some(InboxTab::Keywords), false),
            InboxTab::Unreads
        );
    }

    #[test]
    fn choosing_a_tab_writes_it_to_the_account_and_a_restart_reads_it_back() {
        let mut stores = dc_state::Stores::default();
        // The fixture account's READY: `inbox { current_tab: MENTIONS }`.
        stores.dispatch(
            "READY",
            &json!({"users": [], "user_settings_proto": "CgIYVBICCAE="}),
        );
        let pref = &dc_proto::settings::INBOX_CURRENT_TAB;
        let account = |stores: &dc_state::Stores| stores.proto_varint(pref.path, pref.field);
        assert_eq!(
            opening_tab(account(&stores), None, false),
            InboxTab::Mentions
        );
        let patch = stores.set_pref(pref, InboxTab::Scheduled.proto().unwrap());
        assert_eq!(
            dc_proto::settings::varint_at(&patch, pref.path, pref.field),
            Some(7)
        );
        assert_eq!(
            opening_tab(account(&stores), None, false),
            InboxTab::Scheduled
        );
        // The next run's READY carries what was written.
        let saved = stores.settings_base64().unwrap();
        let mut next = dc_state::Stores::default();
        next.dispatch("READY", &json!({"users": [], "user_settings_proto": saved}));
        assert_eq!(
            opening_tab(account(&next), None, false),
            InboxTab::Scheduled
        );
    }

    #[test]
    fn only_rows_near_the_view_are_drawn() {
        let ids: Vec<u64> = (1..=10).collect();
        let heights: std::collections::HashMap<u64, f32> =
            ids.iter().map(|id| (*id, 100.)).collect();
        // Rows start at 16 and every 116px; the view shows 1000..1400, so 600..1800 is drawn.
        let shown = rows_in_view(&ids, &heights, Some(16.), (1000., 1400.), 16.);
        let drawn: Vec<u64> = ids
            .iter()
            .zip(&shown)
            .filter(|(_, shown)| shown.is_none())
            .map(|(id, _)| *id)
            .collect();
        // Row n spans 16 + 116 (n - 1) to that + 100: row 5 ends at 580, row 6 starts at 596.
        assert_eq!(drawn, vec![6, 7, 8, 9, 10]);
        assert_eq!(shown[0], Some(100.));
        // Nothing measured yet, or the first row unplaced: everything is drawn.
        assert!(
            rows_in_view(&ids, &Default::default(), Some(16.), (1000., 1400.), 16.)
                .iter()
                .all(Option::is_none)
        );
        assert!(
            rows_in_view(&ids, &heights, None, (1000., 1400.), 16.)
                .iter()
                .all(Option::is_none)
        );
        // An unmeasured row draws itself and every row after it.
        let mut partial = heights.clone();
        partial.remove(&3);
        let shown = rows_in_view(&ids, &partial, Some(16.), (3000., 3400.), 16.);
        assert_eq!(shown[0], Some(100.));
        assert!(shown[2..].iter().all(Option::is_none));
    }

    #[test]
    fn older_mentions_join_the_list_and_leaving_keeps_the_first_page() {
        let page = |from: u64, count: u64| -> Vec<Value> {
            (from..from + count)
                .map(|n| json!({"id": (1000 - n).to_string()}))
                .collect()
        };
        let mut list = page(0, 25);
        // A full page: more may follow.
        assert_eq!(
            append_mentions_page(&mut list, "976", page(25, 25)),
            Some(true)
        );
        assert_eq!(list.len(), 50);
        // A page asked for after an older last mention is dropped.
        assert_eq!(append_mentions_page(&mut list, "976", page(50, 10)), None);
        assert_eq!(list.len(), 50);
        // A short page is the end.
        assert_eq!(
            append_mentions_page(&mut list, "951", page(50, 10)),
            Some(false)
        );
        assert_eq!(list.len(), 60);
        assert_eq!(list.last().unwrap()["id"], "941");
        // `truncateMentions(25)`.
        assert!(truncate_mentions(&mut list, 25));
        assert_eq!(list.len(), 25);
        assert!(!truncate_mentions(&mut list, 25));
    }
    use serde_json::json;

    #[test]
    fn saved_entries_carry_their_message_and_due_time() {
        let body = json!({"results": [{
            "save_data": {"channel_id": "1", "message_id": "2", "due_at": "2026-11-08T03:00:00+00:00"},
            "message": {"id": "2", "channel_id": "1", "content": "hi", "timestamp": "2026-11-08T01:00:00+00:00",
                "author": {"id": "3", "username": "a"}}
        }]});
        let entries = saved_entries(&body);
        assert_eq!(
            saved_entries(&json!({"reminders": body["results"]}))[0]
                .0
                .id,
            2
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].1.as_deref(), Some("2026-11-08T03:00:00+00:00"));
    }

    #[test]
    fn scheduled_cards_use_the_destination_and_latest_text_without_mutating_the_preview() {
        let mut item = dc_state::scheduled_message::ScheduledMessageSend::from_value(&json!({
            "scheduled_message_id":"9", "send_at_timestamp":"2026-12-14T05:00:00Z",
            "create_args":{"channel_id":"7","content":"updated","flags":4096},
            "message_preview":{"content":"old","author":{"id":"1","username":"me"}}
        }))
        .unwrap();
        let preview = scheduled_preview(&item, None).unwrap();
        assert_eq!((preview.id, preview.channel_id), (9, 7));
        assert_eq!(preview.content, "updated");
        assert_eq!(preview.flags, dc_state::SUPPRESS_NOTIFICATIONS_FLAG);
        assert!(item.record.get("flags").is_none());
        assert_eq!(item.record["content"], "old");
        item.record = Value::Null;
        assert!(scheduled_preview(&item, None).is_none());
    }

    #[test]
    fn inbox_saves_keep_stickers_and_reply_targets_without_message_text() {
        let entries = saved_entries(&json!({"results": [{"message": {
            "id":"3", "channel_id":"1", "type":19, "content":"",
            "timestamp":"2026-11-08T01:00:00+00:00", "author":{"id":"4","username":"a"},
            "sticker_items":[{"id":"5","name":"wave","format_type":1}],
            "referenced_message":{"id":"2","channel_id":"1","content":"hello",
                "timestamp":"2026-11-08T00:00:00+00:00","author":{"id":"6","username":"b"}}
        }}]}));
        assert_eq!(entries[0].0.sticker_items.len(), 1);
        assert_eq!(entries[0].0.referenced.as_ref().unwrap().id, 2);
    }

    #[test]
    fn overdue_reminder_badge_tracks_past_due_reminders() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-14T02:00:00+00:00")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let bookmarks_and_future = [None, Some("2026-11-14T03:00:00+00:00".to_owned())];
        assert!(!has_overdue_reminder_at(&bookmarks_and_future, now));
        let past_due = [None, Some("2026-11-14T01:59:59+00:00".to_owned())];
        assert!(has_overdue_reminder_at(&past_due, now));
    }

    #[test]
    fn unread_channels_include_announcements_joined_threads_and_dm_mentions_with_history_gate() {
        let mut stores = dc_state::Stores::default();
        let perms = dc_state::permissions::VIEW_CHANNEL
            | dc_state::permissions::READ_MESSAGE_HISTORY;
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "10", "username": "me"},
                "guilds": [{
                    "id": "1",
                    "name": "g",
                    "owner_id": "99",
                    "roles": [{"id": "1", "name": "@everyone", "permissions": perms.to_string()}],
                    "members": [{"user": {"id": "10", "username": "me"}, "roles": []}],
                    "channels": [
                        {"id": "100", "name": "news", "type": 5, "position": 0, "last_message_id": "500"},
                        {"id": "101", "name": "no-history", "type": 0, "position": 1, "last_message_id": "500", "permission_overwrites": [
                            {"id": "1", "type": 0, "allow": "0", "deny": dc_state::permissions::READ_MESSAGE_HISTORY.to_string()}
                        ]}
                    ],
                    "threads": [
                        {"id": "200", "parent_id": "100", "name": "joined", "type": 11, "last_message_id": "600", "member": {"flags": 2}},
                        {"id": "201", "parent_id": "100", "name": "not-joined", "type": 11, "last_message_id": "600"}
                    ]
                }],
                "private_channels": [
                    {"id": "300", "type": 1, "last_message_id": "700"},
                    {"id": "301", "type": 1, "last_message_id": "700"}
                ],
                "read_state": {"entries": [
                    {"id": "100", "last_message_id": "1"},
                    {"id": "101", "last_message_id": "1"},
                    {"id": "200", "last_message_id": "1"},
                    {"id": "201", "last_message_id": "1"},
                    {"id": "300", "last_message_id": "1", "mention_count": 1},
                    {"id": "301", "last_message_id": "1", "mention_count": 0}
                ]}
            }),
        );
        let found = collect_unread_channels(&stores, &Default::default(), chrono::Utc::now());
        // The DM first, as `sortOrder` puts private channels before the server's.
        assert_eq!(found, vec![(None, 300), (Some(1), 100), (Some(1), 200)]);
    }
}

#[cfg(all(test, feature = "capture"))]
mod layout_tests {
    use super::page_scroller;
    use gpui::{
        AnyElement, Context, IntoElement, Render, ScrollHandle, TestAppContext, Window, div,
        prelude::*, px,
    };

    const MAX_HEIGHT: f32 = 504.;
    const HEADER: f32 = 101.6;

    /// The popout's column as `inbox_popout` builds it: a header over the page, at most `MAX_HEIGHT` tall, in an
    /// absolutely placed box under the title bar.
    struct Column {
        scroll: ScrollHandle,
        rows: usize,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let page: Vec<AnyElement> = (0..self.rows)
                .map(|_| div().mb(px(16.)).h(px(120.)).into_any_element())
                .collect();
            div().size_full().child(
                div().absolute().top(px(36.)).right(px(12.)).child(
                    div()
                        .w(px(560.))
                        .max_h(px(MAX_HEIGHT))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(div().flex_none().h(px(HEADER)))
                        .child(page_scroller(&self.scroll, page)),
                ),
            )
        }
    }

    fn laid_out(rows: usize, cx: &mut TestAppContext) -> ScrollHandle {
        let scroll = ScrollHandle::new();
        let handle = scroll.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Column {
            scroll: handle,
            rows,
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        scroll
    }

    #[gpui::test]
    fn a_long_page_is_the_height_left_under_the_header_and_scrolls(cx: &mut TestAppContext) {
        let scroll = laid_out(30, cx);
        let height = f32::from(scroll.bounds().size.height);
        assert!(
            (height - (MAX_HEIGHT - HEADER)).abs() < 0.5,
            "page height {height}"
        );
        // 30 rows of 136 and the 16px top padding, less the page in view.
        let max = f32::from(scroll.max_offset().y);
        assert!(
            (max - (30. * 136. + 16. - height)).abs() < 0.5,
            "scrollable {max}"
        );
    }

    #[gpui::test]
    fn a_short_page_keeps_its_own_height(cx: &mut TestAppContext) {
        let scroll = laid_out(2, cx);
        assert!((f32::from(scroll.bounds().size.height) - (2. * 136. + 16.)).abs() < 0.5);
        assert_eq!(f32::from(scroll.max_offset().y), 0.);
    }
}
