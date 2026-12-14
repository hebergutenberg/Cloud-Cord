//! What each shortcut does to the window. Every action calls the function the same control calls with the mouse, so a
//! key and a click cannot drift apart.

use super::nav::{self, HOME, Place, ServerTarget};
use super::{Action, Hit};
use crate::ui::{Root, picker};
use dc_state::{ChannelKind, Id};
use gpui::{ClipboardItem, Context, Window, point, px};
use std::time::{Duration, Instant};

/// `throttle(..., 50)` on the server step (module 194482).
const SERVER_STEP_GAP: Duration = Duration::from_millis(50);

/// One stop of the Home channel step: the fixed pages first, then the direct messages (module 980372 `I()` and
/// `getPrivateChannelIds`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HomeStop {
    Friends,
    MessageRequests,
    Nitro,
    Shop,
    FamilyCenter,
    Quests,
    Dm(Id),
}

/// Pure sidebar order for Home `Alt+Up`/`Alt+Down` stepping (`980372` `I()` + `getPrivateChannelIds`).
pub(super) fn build_home_stops(
    show_requests: bool,
    show_shop: bool,
    show_family_center: bool,
    show_quests: bool,
    dm_ids: &[Id],
) -> Vec<HomeStop> {
    let mut stops = vec![HomeStop::Friends];
    if show_requests {
        stops.push(HomeStop::MessageRequests);
    }
    stops.push(HomeStop::Nitro);
    if show_shop {
        stops.push(HomeStop::Shop);
    }
    if show_family_center {
        stops.push(HomeStop::FamilyCenter);
    }
    if show_quests {
        stops.push(HomeStop::Quests);
    }
    stops.extend(dm_ids.iter().copied().map(HomeStop::Dm));
    stops
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GuildStop {
    Guide,
    Channel(Id),
}

/// Steps across Server Guide (`GUILD_HOME`, module 980372) and navigable guild channels.
pub(super) fn step_guild_stops(
    has_guide: bool,
    channels: &[Id],
    in_guide: bool,
    current: Option<Id>,
    delta: i32,
) -> Option<GuildStop> {
    let mut stops = Vec::with_capacity(channels.len() + usize::from(has_guide));
    if has_guide {
        stops.push(GuildStop::Guide);
    }
    stops.extend(channels.iter().copied().map(GuildStop::Channel));
    let len = stops.len() as i32;
    if len == 0 {
        return None;
    }
    let here = if in_guide && has_guide {
        Some(GuildStop::Guide)
    } else {
        current.map(GuildStop::Channel)
    };
    let start = here
        .and_then(|target| stops.iter().position(|stop| *stop == target))
        .map_or(-1, |index| index as i32);
    let mut next = start + delta;
    if next < 0 {
        next = len - 1;
    } else if next >= len {
        next = 0;
    }
    Some(stops[next as usize])
}

/// Resolves `Ctrl+1..9` (`64460.js`) with optional Favorites slot at `digit == 2`.
pub(super) fn jump_digit_target(
    guilds: &[Id],
    favorites_enabled: bool,
    digit: usize,
) -> Option<ServerTarget> {
    if digit == 1 {
        return Some(ServerTarget::Home);
    }
    if favorites_enabled {
        if digit == 2 {
            return Some(ServerTarget::Favorites);
        }
        return guilds.get(digit - 3).copied().map(ServerTarget::Guild);
    }
    guilds.get(digit - 2).copied().map(ServerTarget::Guild)
}

/// Identifies the currently open Home stop, checking fixed pages (including Message Requests with an open preview
/// sidebar channel) before plain DMs.
pub(super) fn resolve_home_here(
    message_requests: bool,
    nitro: bool,
    shop: bool,
    quests: bool,
    channel: Option<Id>,
) -> HomeStop {
    if message_requests {
        HomeStop::MessageRequests
    } else if nitro {
        HomeStop::Nitro
    } else if shop {
        HomeStop::Shop
    } else if quests {
        HomeStop::Quests
    } else if let Some(channel) = channel {
        HomeStop::Dm(channel)
    } else {
        HomeStop::Friends
    }
}

/// Computes the next or previous `HomeStop`, wrapping across ends like `channel_step`.
pub(super) fn step_home_stops(stops: &[HomeStop], here: HomeStop, delta: i32) -> Option<HomeStop> {
    let len = stops.len() as i32;
    if len == 0 {
        return None;
    }
    let at = stops.iter().position(|stop| *stop == here).map(|at| at as i32);
    let next = at.unwrap_or(-1) + delta;
    let next = if next < 0 {
        len - 1
    } else if next >= len {
        0
    } else {
        next
    };
    Some(stops[next as usize])
}

/// `TOGGLE_CATEGORY_COLLAPSED` (module 151199): with any category open every open one collapses
/// (`collapseAllCategories`), otherwise every one opens (`expandAllCategories`). The categories whose state changes.
pub(super) fn categories_to_toggle(categories: &[(Id, bool)]) -> Vec<Id> {
    let collapse = categories.iter().any(|(_, collapsed)| !collapsed);
    categories
        .iter()
        .filter(|(_, collapsed)| *collapsed != collapse)
        .map(|(category, _)| *category)
        .collect()
}

impl Root {
    /// Runs the action a key hit. True when the key is used up.
    pub(super) fn run_shortcut(
        &mut self,
        hit: Hit,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        tracing::debug!(
            action = hit.entry.name,
            bind = hit.bind,
            module = hit.entry.source,
            "shortcut"
        );
        match hit.entry.action {
            Action::ServerNext => self.step_server(1, held, cx),
            Action::ServerPrev => self.step_server(-1, held, cx),
            Action::ChannelNext => self.step_channel(1, cx),
            Action::ChannelPrev => self.step_channel(-1, cx),
            Action::NavigateBack => self.go_back(cx),
            Action::NavigateForward => self.go_forward(cx),
            Action::UnreadNext => self.step_unread(1, false, cx),
            Action::UnreadPrev => self.step_unread(-1, false, cx),
            Action::MentionChannelNext => self.step_unread(1, true, cx),
            Action::MentionChannelPrev => self.step_unread(-1, true, cx),
            Action::TogglePreviousGuild => self.toggle_previous_guild(cx),
            Action::JumpToGuild => {
                let digit = hit
                    .bind
                    .rsplit('+')
                    .next()
                    .and_then(|digit| digit.parse::<usize>().ok());
                if let Some(digit) = digit
                    && !self.jump_to_guild(digit, cx)
                {
                    return false;
                }
            }
            Action::MarkChannelRead => {
                self.escape_chain(window, cx);
            }
            Action::MarkServerRead => self.mark_server_read(cx),
            Action::ToggleChannelPins => {
                let anchor = if self.current_dm().is_some() {
                    "dm-pins"
                } else {
                    "pins"
                };
                self.toggle_pins(anchor, cx);
            }
            Action::ToggleInbox => self.toggle_inbox(cx),
            Action::MarkTopInboxChannelRead => self.mark_top_inbox_channel_read(cx),
            Action::ToggleUsers => self.toggle_users(cx),
            Action::ToggleHelp => cx.open_url("https://support.discord.com"),
            Action::ToggleMute => self.toggle_self_mute(cx),
            Action::ToggleDeafen => self.toggle_self_deaf(cx),
            Action::ToggleCategoryCollapsed => self.toggle_all_categories(cx),
            Action::SearchSoundboard => self.toggle_soundboard(window, cx),
            Action::ScrollUp | Action::ScrollDown => {
                let page = f32::from(self.list.viewport_bounds().size.height) * 0.9;
                let page = if hit.entry.action == Action::ScrollUp {
                    -page
                } else {
                    page
                };
                self.list.scroll_by(px(page));
                cx.notify();
            }
            Action::QuickSwitcherShow => {
                self.open_quick_switcher(window, cx);
            }
            Action::OpenChannelTab => {
                if self.channel_tabs.enabled
                    && let Some(cid) = self.channel
                {
                    self.channel_tabs.open_channel(self.guild, cid);
                    cx.notify();
                } else {
                    self.open_quick_switcher(window, cx);
                }
            }
            Action::CreateDmGroup => {
                if self.guild.is_some() {
                    self.select_home(None);
                }
                self.open_group_dm_picker(window, cx);
            }
            Action::CreateThread => {
                if self
                    .current_channel()
                    .is_some_and(|channel| channel.kind == ChannelKind::Text)
                {
                    self.open_new_thread(window, cx);
                }
            }
            Action::SearchEmojis | Action::SearchGifs | Action::SearchStickers => {
                self.toggle_expression_picker(hit.entry.action, window, cx);
            }
            Action::JumpToFirstUnread => self.jump_to_first_unread(),
            Action::CreateGuild => self.open_add_server(window, cx),
            Action::UploadFile => {
                if self.composer_reachable() {
                    self.pick_files(cx);
                }
            }
            Action::ReturnToAudioChannel | Action::JumpToCurrentCall => self.go_to_call(cx),
            Action::FocusSearch => {
                if self.composer_reachable() {
                    // `mod+f` prefills the open place's `in:` filter; `mod+shift+f` only focuses
                    // (`!t.includes("shift")` of module 158781).
                    if hit.bind.contains("shift") {
                        self.focus_search(window, cx);
                    } else {
                        self.focus_search_in_channel(window, cx);
                    }
                }
            }
            Action::BrowserDevtools => {}
            Action::CopyChannelLink => self.copy_channel_link(cx),
            Action::OpenSettings => {
                if self.settings.is_none() {
                    self.open_settings(cx);
                }
            }
            Action::ToggleFullscreen => window.toggle_fullscreen(),
            Action::Reload => match crate::relaunch::start_successor() {
                Ok(()) => cx.quit(),
                Err(error) => tracing::warn!(%error, "reload: could not start a new copy"),
            },
            Action::ToggleHotkeys => self.toggle_keyboard_help(cx),
            // Shift+F10 opens the menu of the focused element (`context_key`).
            Action::OpenContextMenu => return self.open_focused_context_menu(window, cx),
            // The root key handler steps the zoom before the table is read (`zoom_key`).
            Action::ZoomIn | Action::ZoomOut | Action::ZoomReset => return false,
            Action::CallStart => self.call_start_shortcut(hit.bind, cx),
            Action::CallAccept => self.call_accept_shortcut(cx),
            Action::CloseChannelTab => {
                if let Some(active_id) = self.channel_tabs.active_tab_id {
                    self.channel_tabs.close_tab(active_id);
                    if let Some(next_id) = self.channel_tabs.active_tab_id
                        && let Some(tab) = self.channel_tabs.set_active(next_id).cloned()
                    {
                        self.guild = tab.guild_id;
                        self.channel = Some(tab.channel_id);
                    }
                    cx.notify();
                    return true;
                }
                return false;
            }
            Action::ToggleChannelTabPin => {
                if let Some(active_id) = self.channel_tabs.active_tab_id {
                    self.channel_tabs.toggle_pin(active_id);
                    cx.notify();
                    return true;
                }
                return false;
            }
            Action::VibeWithWumpus | Action::OpenAppDirectory => return false,
            Action::RecordVoiceMessage => {
                let started = self.voice_recording_enabled() && self.voice_record_shortcut(cx);
                if started {
                    window.focus(&self.focus, cx);
                }
                return started;
            }
        }
        true
    }

    pub(in crate::ui) fn guild_ids(&self) -> Vec<Id> {
        let mut ids = Vec::new();
        for id in self.stores.folders.flattened() {
            if self.stores.guild(id).is_some() && !ids.contains(&id) {
                ids.push(id);
            }
        }
        for guild in &self.stores.guilds {
            if !ids.contains(&guild.id) {
                ids.push(guild.id);
            }
        }
        ids
    }

    fn guild_of(&self, channel: Id) -> Option<Id> {
        self.stores.guilds.iter().find_map(|guild| {
            (guild.channels.iter().any(|known| known.id == channel)
                || guild.threads.iter().any(|known| known.id == channel))
            .then_some(guild.id)
        })
    }

    /// The channel last open in a server (`SelectedChannelStore.getChannelId(guild)`), else its first text channel.
    pub(in crate::ui) fn last_channel_of(&self, guild: Id) -> Option<Id> {
        let known = self.stores.guild(guild)?;
        self.channel_history
            .iter()
            .copied()
            .find(|channel| {
                self.guild_of(*channel) == Some(guild)
                    && self.can_select_guild_channel(known, *channel)
            })
            // From an earlier run: only a viewable channel the server still has.
            .or_else(|| {
                crate::ui::last_channel::channel_of(guild).filter(|channel| {
                    self.guild_of(*channel) == Some(guild)
                        && self.can_select_guild_channel(known, *channel)
                })
            })
            .or_else(|| self.default_guild_channel(known))
    }

    pub(in crate::ui) fn go_guild(&mut self, guild: Id, cx: &mut Context<Self>) {
        let channel = self.last_channel_of(guild);
        self.select(guild, channel);
        self.request_images();
        cx.notify();
    }

    /// Home by `mod+1` and the previous-server toggle: the direct message last open, else Friends
    /// (`SelectedChannelStore.getChannelId(ME)` through modules 345942 and 879982).
    fn go_home(&mut self, cx: &mut Context<Self>) {
        let dm = self.channel_history.iter().copied().find(|channel| {
            self.stores
                .private_channels
                .iter()
                .any(|known| known.id == *channel)
        });
        self.select_home(dm);
        self.request_images();
        cx.notify();
    }

    fn step_server(&mut self, delta: i32, held: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        // Distinct presses can arrive together after a busy frame. Only throttle auto-repeat.
        if held && self.keys.last_step
            .is_some_and(|last| now.duration_since(last) < SERVER_STEP_GAP)
        {
            return;
        }
        self.keys.last_step = Some(now);
        let here = if self.in_favorites() {
            Place::Favorites
        } else {
            self.guild.map_or(Place::Home, Place::Guild)
        };
        match nav::server_step_with_favorites(
            &self.guild_ids(),
            self.favorites_guild_enabled(),
            here,
            delta,
        ) {
            // Module 194482: stepping past the server list's end opens `AppViewStore.getHomeLink()`.
            ServerTarget::Home => self.open_last_home(cx),
            ServerTarget::Favorites => self.open_favorites(cx),
            ServerTarget::Guild(guild) => self.go_guild(guild, cx),
        }
    }

    fn toggle_previous_guild(&mut self, cx: &mut Context<Self>) {
        if self.guild.is_some() {
            self.go_home(cx);
        } else if let Some(guild) = self.keys.previous_guild
            && self.stores.guild(guild).is_some()
        {
            self.go_guild(guild, cx);
        }
    }

    /// `mod+1`: Home; `mod+2` to `mod+9`: Favorites (when enabled) + flattened servers (`64460.js`).
    fn jump_to_guild(&mut self, digit: usize, cx: &mut Context<Self>) -> bool {
        match jump_digit_target(&self.guild_ids(), self.favorites_guild_enabled(), digit) {
            Some(ServerTarget::Home) => {
                if self.guild.is_none() && !self.in_favorites() {
                    self.select_home(None);
                    cx.notify();
                } else {
                    self.go_home(cx);
                }
                true
            }
            Some(ServerTarget::Favorites) => {
                self.open_favorites(cx);
                true
            }
            Some(ServerTarget::Guild(guild)) => {
                self.go_guild(guild, cx);
                true
            }
            None => false,
        }
    }

    /// The text channels the sidebar shows, in its order: collapsed categories keep only their open, mentioned,
    /// unread or thread-listing channels and the call (`forEachShownChannel` with `withCurrentVoiceChannel`, module
    /// 310953).
    fn navigable_channels(&self, guild: Id) -> Vec<Id> {
        let Some(known) = self.stores.guild(guild) else {
            return Vec::new();
        };
        let now = chrono::Utc::now();
        known
            .sidebar_rows()
            .into_iter()
            .filter(|row| row.kind != ChannelKind::Category)
            .filter(|row| self.sidebar_can_view(known, row))
            .filter(|row| self.view_as_role_shows(known, row))
            .filter(|row| self.followed_sidebar_row(known, row))
            .filter(|row| {
                !self.hide_muted(guild)
                    || self.sidebar_pinned(guild, row.id)
                    || self.sidebar_channel_attention(known, row)
                    || !self.stores.guild_settings.channel_muted(guild, row.id, now)
                    || !self.sidebar_threads_in(known, row.id).is_empty()
            })
            .filter(|row| !self.sidebar_collapse_hides(known, row))
            .filter(|row| {
                row.kind == ChannelKind::Text
                    || row.is_forum()
                    || self.channel == Some(row.id)
                    || self
                        .call
                        .as_ref()
                        .is_some_and(|call| call.channel == row.id)
            })
            .map(|row| row.id)
            .collect()
    }

    /// Direct messages in exact Home sidebar display order (`PinDMs` sections if enabled, then pinned-first sorted DMs).
    fn sidebar_dm_ids(&self) -> Vec<Id> {
        let sorted = dc_state::private_channels::sorted_channels(&self.stores);
        let mut ids = Vec::new();
        if let Some(layout) = self.pin_dms_layout() {
            let dm_collapsed = layout.look.can_collapse && layout.look.dm_collapsed;
            for (_, category, channels) in &layout.sections {
                for id in channels {
                    if super::super::plugin_hooks::hide_messages::is_channel_hidden(*id) {
                        continue;
                    }
                    if category.collapsed && self.channel != Some(*id) {
                        continue;
                    }
                    if self.stores.private_channels.iter().any(|dm| dm.id == *id) {
                        ids.push(*id);
                    }
                }
            }
            if !dm_collapsed {
                ids.extend(
                    sorted
                        .into_iter()
                        .filter(|channel| {
                            !layout.pinned.contains(&channel.id)
                                && !super::super::plugin_hooks::hide_messages::is_channel_hidden(
                                    channel.id,
                                )
                        })
                        .map(|channel| channel.id),
                );
            }
        } else {
            ids.extend(
                sorted
                    .into_iter()
                    .filter(|channel| {
                        !super::super::plugin_hooks::hide_messages::is_channel_hidden(channel.id)
                    })
                    .map(|channel| channel.id),
            );
        }
        ids
    }

    fn home_stops(&self) -> Vec<HomeStop> {
        build_home_stops(
            self.stores.message_requests_entry_visible(),
            !super::super::plugin_hooks::declutter::hides_home_link("shop"),
            self.family_center_row_shown()
                && !super::super::plugin_hooks::declutter::hides_home_link("family-center"),
            !super::super::plugin_hooks::declutter::hides_home_link("quests")
                && !super::super::plugin_hooks::questify::hides_home_quests_tab(),
            &self.sidebar_dm_ids(),
        )
    }

    fn home_here(&self) -> HomeStop {
        resolve_home_here(
            self.message_requests_active(),
            self.nitro_open,
            self.shop_active(),
            self.quests_active(),
            self.channel,
        )
    }

    fn open_home_stop(&mut self, stop: HomeStop, cx: &mut Context<Self>) {
        match stop {
            HomeStop::Friends => self.select_home(None),
            HomeStop::MessageRequests => self.open_message_requests(cx),
            HomeStop::Nitro => self.open_nitro(cx),
            HomeStop::Shop => self.open_shop(cx),
            HomeStop::FamilyCenter => self.open_family_center_panel(cx),
            HomeStop::Quests => self.open_quests(cx),
            HomeStop::Dm(channel) => self.select_home(Some(channel)),
        }
        self.request_images();
        cx.notify();
    }

    /// `CHANNEL_NEXT` and `CHANNEL_PREV` (module 980372 `p`).
    fn step_channel(&mut self, delta: i32, cx: &mut Context<Self>) {
        match self.guild {
            None => {
                let stops = self.home_stops();
                let here = self.home_here();
                if let Some(target) = step_home_stops(&stops, here, delta) {
                    self.open_home_stop(target, cx);
                }
            }
            Some(guild) => {
                let list = self.navigable_channels(guild);
                match step_guild_stops(
                    self.has_guild_guide(),
                    &list,
                    self.guild_guide_open,
                    self.channel,
                    delta,
                ) {
                    Some(GuildStop::Guide) => self.open_guild_guide(cx),
                    Some(GuildStop::Channel(channel)) => {
                        self.select(guild, Some(channel));
                        cx.notify();
                    }
                    None => {}
                }
            }
        }
    }

    /// The channels of a stop of the unread walk: Home lists the direct messages, a server its navigable channels
    /// plus vocal channels (`GUILD_VOCAL_PRIMARY`, modules 513291 / 95701).
    fn walk_channels(&self, guild: Id) -> Vec<Id> {
        if guild == HOME {
            return self.sidebar_dm_ids();
        }
        let Some(known) = self.stores.guild(guild) else {
            return Vec::new();
        };
        let shown = self.navigable_channels(guild);
        known
            .sidebar_rows()
            .into_iter()
            .filter(|row| self.sidebar_can_view(known, row))
            .filter(|row| self.view_as_role_shows(known, row))
            .filter(|row| {
                shown.contains(&row.id)
                    || matches!(row.kind, ChannelKind::Voice | ChannelKind::Other(13))
            })
            .map(|row| row.id)
            .collect()
    }

    fn guild_muted(&self, guild: Id) -> bool {
        self.stores
            .guild_settings
            .guilds
            .get(&guild)
            .is_some_and(|settings| {
                dc_state::guild_settings::mute_active(
                    settings.muted,
                    settings.mute_end,
                    chrono::Utc::now(),
                )
            })
    }

    /// The `y` predicate of module 513291 for unread navigation, and `U` for mention navigation.
    fn unread_hit(&self, guild: Id, channel: Id, mentions_only: bool) -> bool {
        let mentions = self.stores.read_states.mentions(channel);
        if mentions_only {
            return mentions > 0;
        }
        if guild == HOME {
            return mentions > 0
                || self
                    .call
                    .as_ref()
                    .is_some_and(|call| call.guild == HOME && call.channel == channel);
        }
        let Some(known) = self.stores.guild(guild) else {
            return false;
        };
        let Some(row) = known.channels.iter().find(|row| row.id == channel) else {
            return false;
        };
        if matches!(row.kind, ChannelKind::Voice | ChannelKind::Other(13)) {
            return mentions > 0
                || self
                    .call
                    .as_ref()
                    .is_some_and(|call| call.channel == channel);
        }
        let muted = self
            .stores
            .guild_settings
            .channel_muted(guild, channel, chrono::Utc::now());
        // `S.Y`: unread, and the unread setting (not the notification level) counts every message.
        (!muted || mentions > 0)
            && self.stores.is_unread(channel)
            && self.stores.channel_counts_all_unreads(guild, channel)
    }

    /// `UNREAD_NEXT`, `UNREAD_PREV` and the mention variants.
    fn step_unread(&mut self, delta: i32, mentions_only: bool, cx: &mut Context<Self>) {
        let here = self.guild.unwrap_or(HOME);
        let mut order = vec![HOME];
        order.extend(self.guild_ids());
        let found = nav::unread_step(
            &order,
            &|guild| self.walk_channels(guild),
            (here, self.channel),
            delta,
            &|guild| mentions_only || guild == here || !self.guild_muted(guild),
            &|guild, channel| self.unread_hit(guild, channel, mentions_only),
        );
        let Some((guild, channel)) = found else {
            return;
        };
        let voice = self
            .stores
            .guild(guild)
            .and_then(|known| known.channels.iter().find(|row| row.id == channel))
            .is_some_and(|row| matches!(row.kind, ChannelKind::Voice | ChannelKind::Other(13)));
        if guild == HOME {
            self.select_home(Some(channel));
        } else {
            self.select(guild, Some(channel));
            if voice {
                let open_chat = self.stores.read_states.mentions(channel) > 0
                    || (self
                        .call
                        .as_ref()
                        .is_some_and(|call| call.channel == channel)
                        && self.stores.is_unread(channel));
                if open_chat {
                    self.vv.chat_open.insert(channel);
                }
            }
        }
        self.request_images();
        cx.notify();
    }

    /// `MARK_SERVER_READ` (module 795737): nothing when the server has nothing unread; then the chat jumps to the
    /// newest message.
    fn mark_server_read(&mut self, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else {
            return;
        };
        let Some(known) = self.stores.guild(guild) else {
            return;
        };
        if !self.stores.guild_unread(known) {
            return;
        }
        // One bulk request per hundred channels, not one ack per channel (module 567035 through BULK_ACK).
        let reads = self.guild_unread_reads(guild);
        self.mark_read_bulk(&reads, cx);
        self.unread_from = None;
        self.list.scroll_to_end();
        cx.notify();
    }

    /// `TOGGLE_USERS` (module 158781): the chat of a voice channel, the profile panel of a direct message, and
    /// otherwise the member list (`toggleMembersSection`): a group's, or the servers' one, even from a page that does
    /// not show it.
    fn toggle_users(&mut self, cx: &mut Context<Self>) {
        if self.voice_view_open() {
            if let Some(channel) = self.channel
                && !self.vv.chat_open.remove(&channel)
            {
                self.vv.chat_open.insert(channel);
            }
        } else if let Some(kind) = self.current_dm().map(|dm| dm.kind) {
            if kind == 3 {
                self.group_members = !self.group_members;
            } else {
                self.show_dm_profile = !self.show_dm_profile;
            }
        } else {
            self.show_members = !self.show_members;
        }
        self.sections_toggled();
        cx.notify();
    }

    /// `CALL_START` (module 774603): the voice call button of the open direct message's header (`handleVoiceClick`
    /// of module 289287) when it is there and enabled: it joins the call when one is going on, starts one otherwise,
    /// and with Shift starts it without ringing (`ctrl+shift+'`).
    fn call_start_shortcut(&mut self, bind: &str, cx: &mut Context<Self>) {
        if self.guild.is_some() {
            return;
        }
        let Some(dm) = self.current_dm() else {
            return;
        };
        if self.stores.is_system_dm(dm) {
            return;
        }
        let channel = dm.id;
        let other = self.stores.dm_recipient(dm).map(|user| user.id);
        let enabled = self
            .dm_call_buttons(channel, other)
            .voice
            .is_some_and(|(_, disabled)| !disabled);
        if enabled {
            self.dm_call_clicked(channel, false, bind.contains("shift"), cx);
        }
    }

    /// `CALL_ACCEPT` (module 774603): the Join Call button of module 496841, on an incoming call's card (760571) or
    /// in the tray of a direct message's call this account is not in (105225). Every mounted button joins; the last
    /// one wins.
    fn call_accept_shortcut(&mut self, cx: &mut Context<Self>) {
        let tray = self
            .channel
            .filter(|&channel| self.dm_call_shown() && !self.dm_call_in(Some(channel)));
        let target = tray.or_else(|| self.incoming_call_channels().last().copied());
        if let Some(channel) = target {
            self.join_dm_call(channel, false, cx);
        }
    }

    /// `TOGGLE_CATEGORY_COLLAPSED` (module 151199): collapses every open category, or opens them all when all are
    /// collapsed.
    fn toggle_all_categories(&mut self, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else {
            return;
        };
        let Some(known) = self.stores.guild(guild) else {
            return;
        };
        let categories: Vec<(Id, bool)> = known
            .channels
            .iter()
            .filter(|channel| channel.kind == ChannelKind::Category)
            .map(|channel| {
                (
                    channel.id,
                    self.stores
                        .guild_settings
                        .channel(guild, channel.id)
                        .collapsed,
                )
            })
            .collect();
        for category in categories_to_toggle(&categories) {
            self.toggle_category(guild, category);
        }
        cx.notify();
    }

    /// The emoji, GIF and sticker pickers open from the composer's own buttons, so they open from the same place.
    fn toggle_expression_picker(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Module 989161 `nf`: the shortcuts open nothing while the text area is disabled.
        if !self.composer_reachable() || self.composer_disabled() {
            return;
        }
        let Some(bounds) = self.tip_anchors.borrow().get("composer-box").copied() else {
            return;
        };
        let at = point(bounds.left(), bounds.top() - px(9.));
        match action {
            Action::SearchGifs => self.open_picker_tab(picker::Tab::Gifs, at, window, cx),
            Action::SearchStickers => self.open_picker_tab(picker::Tab::Stickers, at, window, cx),
            _ => self.open_picker(picker::Target::Composer, at, window, cx),
        }
    }

    /// `JUMP_TO_FIRST_UNREAD` (module 314519): the first message after the channel's ack, when it is loaded.
    fn jump_to_first_unread(&mut self) {
        let Some(channel) = self.channel else {
            return;
        };
        if !self.stores.is_unread(channel) {
            return;
        }
        let joined = self
            .current_guild()
            .map_or(0, dc_state::Guild::joined_snowflake);
        let acked = self.stores.read_states.acked(channel, joined);
        let first = self
            .stores
            .messages
            .get(&channel)
            .and_then(|messages| messages.iter().find(|message| message.id > acked))
            .map(|message| message.id);
        if let Some(message) = first {
            self.scroll_to_message(message);
        }
    }

    fn go_to_call(&mut self, cx: &mut Context<Self>) {
        let Some((guild, channel)) = self.call.as_ref().map(|call| (call.guild, call.channel))
        else {
            return;
        };
        if guild == HOME {
            self.select_home(Some(channel));
        } else {
            self.select(guild, Some(channel));
        }
        cx.notify();
    }

    fn copy_channel_link(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let guild = self.guild_of(channel).unwrap_or_default();
        let place = if guild == HOME {
            "@me".to_owned()
        } else {
            guild.to_string()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(format!(
            "https://discord.com/channels/{place}/{channel}"
        )));
        self.show_success_toast("Link Copied!".to_owned(), cx);
    }

    /// `MARK_TOP_INBOX_CHANNEL_READ`: only with the inbox open on its unread list.
    fn mark_top_inbox_channel_read(&mut self, cx: &mut Context<Self>) {
        if self.inbox != Some(crate::ui::inbox::InboxTab::Unreads) {
            return;
        }
        let Some((_, channel)) = self.unread_channels().into_iter().next() else {
            return;
        };
        let newest = self
            .fetched
            .get(&format!("{}{channel}", crate::ui::inbox::UNREAD_PREFIX))
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(dc_state::Message::from_value)
            .map(|message| message.id)
            .max();
        if let Some(message) = newest {
            self.ack_channel(channel, message);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::nav::ServerTarget;
    use super::{
        GuildStop, HomeStop, build_home_stops, categories_to_toggle, jump_digit_target,
        resolve_home_here, step_guild_stops, step_home_stops,
    };

    #[test]
    fn any_open_category_collapses_the_open_ones_else_all_open() {
        assert_eq!(categories_to_toggle(&[(1, false), (2, true)]), vec![1]);
        assert_eq!(categories_to_toggle(&[(1, false), (2, false)]), vec![1, 2]);
        assert_eq!(categories_to_toggle(&[(1, true), (2, true)]), vec![1, 2]);
        assert!(categories_to_toggle(&[]).is_empty());
    }

    #[test]
    fn home_stops_visit_message_requests_and_pinned_dms_in_sidebar_order() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &serde_json::json!({
                "user": {"id": "1", "username": "self"},
                "private_channels": [
                    {"id": "100", "type": 1, "last_message_id": (1u64 << 22).to_string()},
                    {"id": "200", "type": 1, "last_message_id": (5u64 << 22).to_string()},
                    {"id": "300", "type": 1, "last_message_id": (3u64 << 22).to_string()},
                    {"id": "400", "type": 1, "last_message_id": (9u64 << 22).to_string(), "is_message_request": true}
                ],
                "user_guild_settings": {"entries": [{"guild_id": null, "channel_overrides": [{"channel_id": "100", "flags": 2048}]}]}
            }),
        );
        let dm_ids: Vec<u64> = dc_state::private_channels::sorted_channels(&stores)
            .into_iter()
            .map(|ch| ch.id)
            .collect();
        assert_eq!(dm_ids, vec![100, 200, 300]);

        let stops = build_home_stops(
            stores.message_requests_entry_visible(),
            true,
            true,
            true,
            &dm_ids,
        );
        assert_eq!(
            stops,
            vec![
                HomeStop::Friends,
                HomeStop::MessageRequests,
                HomeStop::Nitro,
                HomeStop::Shop,
                HomeStop::FamilyCenter,
                HomeStop::Quests,
                HomeStop::Dm(100),
                HomeStop::Dm(200),
                HomeStop::Dm(300),
            ]
        );

        let mut here = HomeStop::Friends;
        let mut visited_down = Vec::new();
        for _ in 0..stops.len() {
            here = step_home_stops(&stops, here, 1).unwrap();
            visited_down.push(here);
        }
        assert_eq!(
            visited_down,
            vec![
                HomeStop::MessageRequests,
                HomeStop::Nitro,
                HomeStop::Shop,
                HomeStop::FamilyCenter,
                HomeStop::Quests,
                HomeStop::Dm(100),
                HomeStop::Dm(200),
                HomeStop::Dm(300),
                HomeStop::Friends,
            ]
        );
        assert_eq!(step_home_stops(&stops, HomeStop::Friends, -1), Some(HomeStop::Dm(300)));
        assert_eq!(
            step_home_stops(&stops, HomeStop::Dm(100), -1),
            Some(HomeStop::Quests)
        );
    }

    #[test]
    fn home_stops_omit_hidden_entries_and_preserve_message_requests_when_previewing() {
        let stops = build_home_stops(false, false, false, true, &[10, 20]);
        assert_eq!(
            stops,
            vec![
                HomeStop::Friends,
                HomeStop::Nitro,
                HomeStop::Quests,
                HomeStop::Dm(10),
                HomeStop::Dm(20),
            ]
        );
        assert_eq!(
            resolve_home_here(true, false, false, false, Some(400)),
            HomeStop::MessageRequests
        );
        assert_eq!(
            resolve_home_here(false, false, false, false, Some(10)),
            HomeStop::Dm(10)
        );
        assert_eq!(
            resolve_home_here(false, false, false, false, None),
            HomeStop::Friends
        );
    }

    #[test]
    fn guild_stops_visit_server_guide_and_digits_account_for_favorites() {
        assert_eq!(
            step_guild_stops(true, &[10, 20], true, Some(10), 1),
            Some(GuildStop::Channel(10))
        );
        assert_eq!(
            step_guild_stops(true, &[10, 20], false, Some(10), -1),
            Some(GuildStop::Guide)
        );
        assert_eq!(
            step_guild_stops(true, &[10, 20], true, None, -1),
            Some(GuildStop::Channel(20))
        );
        assert_eq!(
            step_guild_stops(false, &[10, 20], true, Some(20), 1),
            Some(GuildStop::Channel(10))
        );

        let guilds = [100, 200];
        assert_eq!(jump_digit_target(&guilds, false, 1), Some(ServerTarget::Home));
        assert_eq!(
            jump_digit_target(&guilds, false, 2),
            Some(ServerTarget::Guild(100))
        );
        assert_eq!(jump_digit_target(&guilds, false, 4), None);

        assert_eq!(jump_digit_target(&guilds, true, 1), Some(ServerTarget::Home));
        assert_eq!(
            jump_digit_target(&guilds, true, 2),
            Some(ServerTarget::Favorites)
        );
        assert_eq!(
            jump_digit_target(&guilds, true, 3),
            Some(ServerTarget::Guild(100))
        );
        assert_eq!(jump_digit_target(&guilds, true, 5), None);
    }
}

/// The whole window drawn while switching servers from the keyboard.
#[cfg(all(test, feature = "capture"))]
mod switch_focus_tests {
    use crate::net::request_channel;
    use crate::ui::Root;
    use gpui::{Entity, Focusable, VisualTestContext};
    use serde_json::json;

    const ME: u64 = 1;
    const OWNER: u64 = 2;
    const WRITABLE: u64 = 100;
    const READ_ONLY: u64 = 200;
    const OTHER: u64 = 300;

    /// A server whose `@everyone` has `permissions` and one text channel, the channel's id being `guild + 1`.
    fn guild(id: u64, permissions: &str) -> serde_json::Value {
        json!({
            "id": id.to_string(),
            "properties": {"name": format!("server {id}"), "owner_id": OWNER.to_string()},
            "roles": [{"id": id.to_string(), "name": "@everyone", "permissions": permissions}],
            "channels": [{"id": (id + 1).to_string(), "type": 0, "name": "chat", "position": 0}],
            "members": [{"user": {"id": ME.to_string(), "username": "me"}, "roles": []}],
        })
    }

    fn root(cx: &mut gpui::TestAppContext) -> (Entity<Root>, &mut VisualTestContext) {
        let (requests, _queue) = request_channel();
        let (updates, _) = tokio::sync::mpsc::unbounded_channel();
        let (root, cx) = cx.add_window_view(|_, cx| Root::new(requests, updates, cx));
        root.update_in(cx, |root, window, cx| {
            root.watch_server_shortcuts(window, cx);
            root.stores.dispatch(
                "READY",
                &json!({
                    "user": {"id": ME.to_string(), "username": "me"},
                    // View Channel and Send Messages; View Channel alone for the read-only server.
                    "guilds": [guild(WRITABLE, "3072"), guild(READ_ONLY, "1024"), guild(OTHER, "3072")],
                    "private_channels": [],
                }),
            );
            root.select(WRITABLE, Some(WRITABLE + 1));
            cx.notify();
        });
        cx.run_until_parked();
        (root, cx)
    }

    /// A key pressed, then the frame after it: the test platform draws but runs no next-frame callback, so the focus
    /// check of that frame (`settle_undrawn_focus`) runs here.
    fn press(root: &Entity<Root>, cx: &mut VisualTestContext, keys: &str) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        root.update_in(cx, |root, window, cx| {
            if let Some(focused) = window.focused(cx) {
                root.settle_undrawn_focus(focused, window, cx);
            }
        });
        cx.run_until_parked();
    }

    fn open(root: &Entity<Root>, cx: &mut VisualTestContext) -> (Option<u64>, bool) {
        cx.update(|_, cx| {
            let root = root.read(cx);
            (root.guild, root.composer_disabled())
        })
    }

    /// Ctrl+Tab, Ctrl+Shift+Tab and Ctrl+digit pressed one after another: a switch into a channel the account may
    /// not send in must not leave the focus on the composer of the channel before, which the read-only text area does
    /// not draw. Every following switch, and typing once back in a writable channel, still reach the window.
    #[test]
    fn every_ctrl_switch_after_a_read_only_channel_still_switches() {
        // The root view is deeper than the default test thread's stack in a debug build.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                every_ctrl_switch_after_a_read_only_channel_still_switches_body(&mut gpui::TestAppContext::single())
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn every_ctrl_switch_after_a_read_only_channel_still_switches_body(cx: &mut gpui::TestAppContext) {
        let (root, cx) = root(cx);
        let composer = cx.update(|_, cx| root.read(cx).composer.read(cx).focus_handle(cx));
        cx.update(|window, cx| window.focus(&composer, cx));
        cx.run_until_parked();
        assert_eq!(open(&root, cx), (Some(WRITABLE), false));

        root.update(cx, |root, cx| {
            root.notification_focused = true;
            root.update(crate::net::Update::Dispatch {
                name: "MESSAGE_CREATE".into(),
                data: json!({
                    "id": "1400000000000000000", "guild_id": "100", "channel_id": "101",
                    "author": {"id": "2", "username": "other"}, "content": "hello",
                    "timestamp": "2026-11-01T12:00:00Z", "type": 0
                }),
            }, cx);
            assert_eq!(root.stores.read_states.acked(101, 0), 1400000000000000000);
        });
        let _gone = cx.update(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            handle
        });
        press(&root, cx, "ctrl-tab");
        assert_eq!(open(&root, cx), (Some(READ_ONLY), true));

        press(&root, cx, "ctrl-tab");
        assert_eq!(open(&root, cx).0, Some(OTHER), "Ctrl+Tab out of the read-only channel");

        press(&root, cx, "ctrl-shift-tab");
        assert_eq!(open(&root, cx).0, Some(READ_ONLY));

        press(&root, cx, "ctrl-2");
        assert_eq!(open(&root, cx).0, Some(WRITABLE), "Ctrl+2 out of the read-only channel");

        press(&root, cx, "ctrl-3");
        press(&root, cx, "ctrl-4");
        assert_eq!(open(&root, cx).0, Some(OTHER));
        let typed = cx.update(|window, cx| {
            window.focus(&composer, cx);
            composer.is_focused(window)
        });
        assert!(typed, "the composer takes focus again in a writable channel");
        cx.simulate_input("hi");
        let text = cx.update(|_, cx| root.read(cx).composer.read(cx).text().to_owned());
        assert_eq!(text, "hi");
    }
}
