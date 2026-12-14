//! What the open server's member list asks the gateway for: the guild's subscription when a channel is selected
//! (661670 `CHANNEL_SELECT`), the 100-row ranges around the scrolled view (289287 `updateSubscription`, 361610
//! `NJ`), and the whole subscription again on a new session or a resume (661670 `k`). The list the channel reads
//! is its member list id (963307 `D`).

use super::{Root, member_window};
use dc_state::guild_subscriptions::{self, DEFAULT_RANGES, Range};
use dc_state::{Id, member_list};
use gpui::Context;

/// 289287: `updateSubscription` is a lodash `debounce` of 50 ms.
const RANGE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(50);

/// The channel whose member list a view of `channel` shows and subscribes (661670 `x`): the channel itself; for a
/// thread, its parent. The official lists an announcement thread's parent; another thread has a thread member list
/// there, which is not ported (the panel of a thread reads the guild's list), so its parent's list stands in.
fn list_channel(guild: &dc_state::Guild, channel: Id) -> Option<&dc_state::Channel> {
    let parent = guild
        .threads
        .iter()
        .find(|thread| thread.id == channel)
        .map(|thread| thread.parent_id);
    let known = guild
        .channels
        .iter()
        .find(|known| known.id == parent.unwrap_or(channel))?;
    match (parent, known.kind.as_u64()) {
        (None, 10..=12) => known
            .parent_id
            .and_then(|parent| guild.channels.iter().find(|known| known.id == parent)),
        _ => Some(known),
    }
}

impl Root {
    /// The member list id the open channel reads (963307 `D`): "everyone" when no channel is open.
    fn open_list_id(&self) -> Option<(Id, String)> {
        let guild_id = self.guild?;
        let Some(guild) = self.stores.guild(guild_id) else {
            return Some((guild_id, member_list::EVERYONE.to_owned()));
        };
        let Some(channel) = self
            .channel
            .and_then(|channel| list_channel(guild, channel))
        else {
            return Some((guild_id, member_list::EVERYONE.to_owned()));
        };
        Some((guild_id, member_list::list_id(guild, channel, None)))
    }

    /// Shared guild whose member presence subscription backs an active non-friend Listen Along host.
    fn syncing_host_guild(&self) -> Option<Id> {
        self.stores
            .spotify
            .syncing_with()
            .and_then(|sync| sync.host_guild_id)
            .or_else(|| self.spotify_actions.subscribed_member.map(|(guild, _)| guild))
    }

    /// The guilds a dropped or new connection keeps subscribed (661670 `w`): the open one, the voice call's
    /// (`RTCConnectionStore`, module 495867), and the active Listen Along host's shared guild.
    fn kept_guilds(&self) -> Vec<Id> {
        let mut kept: Vec<Id> = self
            .guild
            .into_iter()
            .chain(self.call.as_ref().map(|call| call.guild))
            .chain(self.syncing_host_guild())
            .filter(|guild| *guild != 0)
            .collect();
        kept.sort_unstable();
        kept.dedup();
        kept
    }

    /// Finds a shared guild where `user` is known so op 37 `"members"` delivers live Spotify presence updates
    /// when `user` is not a friend (`relationships.get(&user) != Some(&1)`).
    fn find_shared_guild_for(&self, user: Id, preferred: Option<Id>) -> Option<Id> {
        if let Some(guild) = preferred
            && self.stores.guild(guild).is_some()
        {
            return Some(guild);
        }
        if let Some(guild) = self.guild
            && self.stores.guild(guild).is_some()
            && (self.stores.members.get(guild, user).is_some()
                || self.stores.presence.get(user, Some(guild)).is_some())
        {
            return Some(guild);
        }
        for guild in self.stores.presence.user_scopes(user) {
            if self.stores.guild(guild).is_some() {
                return Some(guild);
            }
        }
        if let Some(guild) = self
            .stores
            .guilds
            .iter()
            .find(|guild| self.stores.members.get(guild.id, user).is_some())
            .map(|guild| guild.id)
        {
            return Some(guild);
        }
        self.stores.voice_states.iter().find_map(|(&guild, list)| {
            (guild != 0
                && self.stores.guild(guild).is_some()
                && list.iter().any(|state| state.user_id == user))
            .then_some(guild)
        })
    }

    /// Synchronizes the refcounted op 37 member presence subscription with the current Listen Along host.
    pub(super) fn update_spotify_member_subscription(&mut self) {
        let desired = if let Some(sync) = self.stores.spotify.syncing_with() {
            let user = sync.user_id;
            let preferred = sync.host_guild_id;
            let is_friend = self.stores.relationships.get(&user) == Some(&1);
            if is_friend {
                None
            } else {
                let guild = self.find_shared_guild_for(user, preferred);
                if guild != preferred {
                    self.stores.spotify.set_sync_host_guild(guild);
                }
                guild.map(|g| (g, user))
            }
        } else {
            None
        };
        if self.spotify_actions.subscribed_member == desired {
            return;
        }
        if let Some((old_guild, old_user)) = self.spotify_actions.subscribed_member.take() {
            self.guild_subscriptions
                .unsubscribe_member(old_guild, old_user);
        }
        if let Some((new_guild, new_user)) = desired {
            self.guild_subscriptions
                .subscribe_member(new_guild, new_user);
            self.spotify_actions.subscribed_member = Some((new_guild, new_user));
        }
        self.flush_guild_subscriptions();
    }

    /// Sends the subscription changes not sent yet (661670 `flush` and `GUILD_SUBSCRIPTIONS_FLUSH`, which leaves out
    /// a guild the client no longer has).
    pub(super) fn flush_guild_subscriptions(&mut self) {
        let Some(mut pending) = self.guild_subscriptions.take_pending() else {
            return;
        };
        pending.retain(|guild, _| {
            guild
                .parse::<Id>()
                .is_ok_and(|guild| self.stores.guild(guild).is_some())
        });
        #[cfg(feature = "capture")]
        self.member_sim_answer(&mut pending);
        if !pending.is_empty() {
            let _ = self.requests.send(crate::net::Request::Subscribe {
                subscriptions: pending,
            });
        }
    }

    /// 661670 `G` on `CHANNEL_SELECT`: the guild's typing, activities and threads, and the channel's member list with
    /// its first hundred rows when the channel has no ranges yet. The official asks only while the members section is
    /// open, which it is by default; that section's store is not ported (F-0081), so the list is asked for always.
    pub(super) fn subscribe_selected_channel(&mut self, guild: Id, channel: Id) {
        self.guild_subscriptions.subscribe_guild(guild);
        if let Some(list) = self
            .stores
            .guild(guild)
            .and_then(|known| list_channel(known, channel))
            .map(|list| list.id)
        {
            self.guild_subscriptions
                .subscribe_channel(guild, list, &DEFAULT_RANGES, true);
        }
        self.flush_guild_subscriptions();
    }

    /// 661670 `k` on `CONNECTION_OPEN`: a new session keeps the open guild's subscription and sends it whole; the
    /// member lists start over (the store dropped them on `READY`).
    pub(super) fn guild_subscriptions_connection_open(&mut self) {
        let keep = self.kept_guilds();
        let stores = &self.stores;
        if let Some(whole) = self
            .guild_subscriptions
            .connection_open(&keep, |guild| stores.guild(guild).is_some())
        {
            let _ = self.requests.send(crate::net::Request::Subscribe {
                subscriptions: whole,
            });
        }
        // The next look at the member list asks for its ranges again.
        self.member_window.seen = None;
    }

    /// 661670 `k` on `CONNECTION_RESUMED`: every subscribed guild's whole subscription goes again.
    pub(super) fn guild_subscriptions_resumed(&mut self) {
        let stores = &self.stores;
        if let Some(whole) = self
            .guild_subscriptions
            .connection_resumed(|guild| stores.guild(guild).is_some())
        {
            let _ = self.requests.send(crate::net::Request::Subscribe {
                subscriptions: whole,
            });
        }
    }

    /// 661670 `CONNECTION_CLOSED`: the other guilds' subscriptions are dropped without a send.
    pub(super) fn guild_subscriptions_closed(&mut self) {
        let keep = self.kept_guilds();
        self.guild_subscriptions.connection_closed(&keep);
    }

    /// The heights the member list draws its rows at, in order.
    pub(super) fn member_row_heights(&self, list: Option<&member_list::MemberList>) -> Vec<f32> {
        let Some(list) = list else {
            return Vec::new();
        };
        let hide_headers = super::plugin_hooks::no_role_headers::is_enabled();
        let mut heights = vec![42.; list.rows.len()];
        if hide_headers {
            for (index, height) in heights.iter_mut().enumerate() {
                if list.group_at(index).is_some() {
                    *height = 0.;
                }
            }
        }
        for (&index, row) in list.rows.populated() {
            if index >= heights.len() {
                break;
            }
            if hide_headers && matches!(row, member_list::Row::Group { .. }) {
                heights[index] = 0.;
            } else if let member_list::Row::Member { user, .. } = row
                && list.group_at(index).is_none()
                && self.has_presence_line(user, self.guild)
            {
                heights[index] = 44.;
            }
        }
        heights
    }

    /// The ranges the member list's scrolled view wants (289287 `getDimensions`, less what sits above the rows as
    /// `getContentFeedAdjustedDimensions` takes the content feed off, then 361610 `NJ`).
    fn member_ranges_in_view(&self) -> Vec<Range> {
        let guild = self.guild;
        let list = guild.and_then(|guild| self.stores.member_lists.get(&guild));
        let heights = self.member_row_heights(list);
        let scroll = &self.member_window.scroll;
        let laid_out = f32::from(scroll.bounds().size.height);
        let view = if laid_out > 0. {
            laid_out
        } else {
            self.viewport.1
        };
        let rows_total: f32 = heights.iter().sum();
        let before = if laid_out > 0. {
            (f32::from(scroll.max_offset().y) + view - rows_total).max(0.)
        } else {
            0.
        };
        let top = -f32::from(scroll.offset().y);
        let y = (top - before).max(0.);
        let height = (view - (before - top).max(0.)).max(0.);
        let first = member_window::official_offset(&heights, y);
        let last = member_window::official_offset(&heights, y + height);
        guild_subscriptions::ranges_for(first, last - first, member_window::OFFICIAL_ROW)
    }

    /// Each member list frame: the open guild shows its channel's list, and a changed scroll position or channel
    /// (289287 `componentDidMount`, `componentDidUpdate`, `handleScroll`) asks for the ranges in view 50 ms after
    /// the last change.
    pub(super) fn member_list_frame(&mut self, cx: &mut Context<Self>) {
        let Some((guild, list)) = self.open_list_id() else {
            return;
        };
        self.stores.member_lists.show(guild, &list);
        let Some(channel) = self.channel.and_then(|channel| {
            self.stores
                .guild(guild)
                .and_then(|known| list_channel(known, channel))
                .map(|list| list.id)
        }) else {
            return;
        };
        if !self.show_members {
            return;
        }
        let scroll = &self.member_window.scroll;
        let seen = (
            guild,
            channel,
            f32::from(scroll.offset().y),
            f32::from(scroll.bounds().size.height),
        );
        // A channel whose ranges were dropped (by the trim while another route was open) asks again even when the
        // view is where it was.
        if self.member_window.seen == Some(seen)
            && (self.member_window.due.is_some()
                || self.guild_subscriptions.ranges(guild, channel).is_some())
        {
            return;
        }
        self.member_window.seen = Some(seen);
        self.member_window.due = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RANGE_DEBOUNCE).await;
            let _ = this.update(cx, |this, _| this.member_ranges_due(guild, channel));
        }));
    }

    /// The debounced `updateSubscription`: 361610 `GUILD_SUBSCRIPTIONS_CHANNEL` with the ranges in view, sent when
    /// they differ from the channel's own.
    fn member_ranges_due(&mut self, guild: Id, channel: Id) {
        self.member_window.due = None;
        if self.guild != Some(guild) || !self.show_members {
            return;
        }
        let ranges = self.member_ranges_in_view();
        if self
            .guild_subscriptions
            .subscribe_channel(guild, channel, &ranges, false)
        {
            self.flush_guild_subscriptions();
        }
    }

    /// The memory trim of the member lists (`dc_state::guild_subscriptions::trim_member_lists`): the open guild
    /// keeps its open channel's list and the guild of any channel shown in `SidebarChat` keeps the list it shows. A
    /// channel of a guild with a kept list stays subscribed exactly when it reads that list, so a channel that reads
    /// the shown list (any channel @everyone sees, beside the open one) keeps its ranges and no `INVALIDATE` reaches
    /// the shown rows. A guild's channels are never all dropped, and the other lists stay while they hold rows.
    pub(super) fn prune_inactive_member_lists(&mut self) {
        let mut keep_lists = std::collections::HashMap::new();
        if let Some((guild_id, list_id)) = self.open_list_id() {
            keep_lists.insert(guild_id, list_id);
        }
        for channel in super::plugin_hooks::sidebar_chat::shown_channels() {
            if let Some(guild) = self.stores.guild_of_channel(channel) {
                keep_lists
                    .entry(guild.id)
                    .or_insert_with(|| self.stores.member_lists.shown_id(guild.id).to_owned());
            }
        }
        #[cfg(feature = "capture")]
        if crate::perf::legacy("member_prune") {
            // The earlier trim, for before-and-after captures: every list but the kept ones goes, rows and all, and
            // the open guild keeps the open channel's ranges alone, whatever list its other channels read.
            self.stores.member_lists.retain_active(&keep_lists);
            let active = self.guild.zip(self.channel.and_then(|channel| {
                let guild = self.stores.guild(self.guild?)?;
                list_channel(guild, channel).map(|list| list.id)
            }));
            if self
                .guild_subscriptions
                .retain_member_list_channels(|guild, channel| match active {
                    Some((open, kept)) if open == guild => channel == kept,
                    _ => keep_lists.contains_key(&guild),
                })
            {
                self.flush_guild_subscriptions();
            }
            return;
        }
        let stores = &mut self.stores;
        let guilds = &stores.guilds;
        let changed = guild_subscriptions::trim_member_lists(
            &mut stores.member_lists,
            &mut self.guild_subscriptions,
            &keep_lists,
            |guild, channel| subscribed_list(guilds, guild, channel),
        );
        if changed {
            self.flush_guild_subscriptions();
        }
    }

    /// Capture only: `members sim <guild> <members>` answers that guild's member list subscriptions from now on with
    /// a stand-in gateway (`dc_state::member_list_sim`) instead of sending them, and starts the guild's lists and
    /// subscription over. Nothing is sent anywhere.
    #[cfg(feature = "capture")]
    pub(crate) fn script_members(&mut self, words: &[&str]) -> String {
        let ["sim", guild, members] = words else {
            return "members: usage `members sim <guild id> <member count>`".to_owned();
        };
        let (Ok(guild), Ok(members)) = (guild.parse::<Id>(), members.parse::<u64>()) else {
            return "members: usage `members sim <guild id> <member count>`".to_owned();
        };
        self.member_window.sim = Some(dc_state::member_list_sim::MemberListSim::new(
            guild, members,
        ));
        self.stores.member_lists.remove(&guild);
        if self
            .guild_subscriptions
            .retain_member_list_channels(|known, _| known != guild)
        {
            self.flush_guild_subscriptions();
        }
        self.member_window.seen = None;
        format!("members: sim {guild} with {members} members")
    }

    /// Capture only: the stand-in gateway's answer to the part of `pending` for its guild, which is not sent.
    #[cfg(feature = "capture")]
    fn member_sim_answer(&mut self, pending: &mut serde_json::Map<String, serde_json::Value>) {
        let Some(sim) = self.member_window.sim.as_mut() else {
            return;
        };
        let guild = sim.guild();
        let Some(subscription) = pending.remove(&guild.to_string()) else {
            return;
        };
        let stores = &self.stores;
        let list_of = |channel: Id| {
            stores
                .guild(guild)
                .and_then(|known| {
                    let channel = known.channels.iter().find(|one| one.id == channel)?;
                    Some(member_list::list_id(known, channel, None))
                })
                .unwrap_or_else(|| member_list::EVERYONE.to_owned())
        };
        let mut only = serde_json::Map::new();
        only.insert(guild.to_string(), subscription);
        let updates = sim.answer(&only, list_of);
        for update in updates {
            self.stores.dispatch("GUILD_MEMBER_LIST_UPDATE", &update);
        }
        self.request_member_images();
    }
}

/// The member list `channel` reads, for a channel a member list is subscribed for (so never a thread); none when
/// the guild or the channel is not known.
fn subscribed_list(guilds: &[dc_state::Guild], guild: Id, channel: Id) -> Option<String> {
    let known = guilds.iter().find(|known| known.id == guild)?;
    let channel = known.channels.iter().find(|known| known.id == channel)?;
    Some(member_list::list_id(known, channel, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A server whose channels 101 and 102 @everyone sees and whose channel 103 only role 300 sees.
    fn stores() -> dc_state::Stores {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "1", "username": "me"},
                "guilds": [
                    {"id": "100", "properties": {"id": "100", "name": "a"}, "joined_at": "2020-01-01T00:00:00Z",
                     "channels": [
                        {"id": "101", "type": 0, "name": "general"},
                        {"id": "102", "type": 0, "name": "memes"},
                        {"id": "103", "type": 0, "name": "staff", "permission_overwrites": [
                            {"id": "100", "type": 0, "allow": "0", "deny": "1024"},
                            {"id": "300", "type": 0, "allow": "1024", "deny": "0"}
                        ]}
                     ],
                     "roles": [{"id": "100", "name": "@everyone", "permissions": "1024"}]}
                ],
                "read_state": {"entries": []},
            }),
        );
        stores
    }

    #[test]
    fn a_subscribed_channel_reads_the_list_its_overwrites_name() {
        let stores = stores();
        let guilds = &stores.guilds;
        // Beside the open channel, another channel @everyone sees reads the same list: the trim keeps both.
        assert_eq!(
            subscribed_list(guilds, 100, 101).as_deref(),
            Some(member_list::EVERYONE)
        );
        assert_eq!(
            subscribed_list(guilds, 100, 102).as_deref(),
            Some(member_list::EVERYONE)
        );
        // The staff channel reads its own list.
        let guild = stores.guild(100).unwrap();
        let staff = guild
            .channels
            .iter()
            .find(|channel| channel.id == 103)
            .unwrap();
        let staff_list = member_list::list_id(guild, staff, None);
        assert_ne!(staff_list, member_list::EVERYONE);
        assert_eq!(subscribed_list(guilds, 100, 103), Some(staff_list));
        // A server, or a channel, that is not known reads no list.
        assert!(subscribed_list(guilds, 200, 201).is_none());
        assert!(subscribed_list(guilds, 100, 999).is_none());
    }
}
