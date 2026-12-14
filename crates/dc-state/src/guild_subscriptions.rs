//! What the client asks the gateway to send about each guild (op 37 `GUILD_SUBSCRIPTIONS_BULK`). Port of the
//! subscription manager of `GuildSubscriptionsStore` (module 661670: guild features, member list channels and the
//! reconnect paths), its per-guild channel ranges (module 36124), the member list's range maths (module 361610 `NJ`)
//! and the bulk sender (module 868 `updateGuildSubscriptions`).

use crate::Id;
use serde_json::{Map, Value, json};

/// A member list range, first and last row.
pub type Range = [u64; 2];

/// 36124 `L`: the ranges a channel starts with.
pub const DEFAULT_RANGES: [Range; 1] = [[0, 99]];

/// 36124: the channels a guild keeps ranges for (an LRU cache of `max: 5`).
const MAX_CHANNELS: usize = 5;

/// 868 `updateGuildSubscriptions`: a bulk send holds at most this many characters of `[guild, subscription]`.
const BULK_LIMIT: usize = 15360;

/// 361610 `NJ`: the 100-row ranges a member list asks for when its scroller is `y` down and `height` tall with
/// `row_height` rows. Half a screen of rows is kept on each side; the first range is always there.
pub fn ranges_for(y: f32, height: f32, row_height: f32) -> Vec<Range> {
    if row_height <= 0. || !y.is_finite() || !height.is_finite() {
        return DEFAULT_RANGES.to_vec();
    }
    let rows = |pixels: f32, extra: i64| -> u64 {
        ((f64::from(pixels) / f64::from(row_height)).ceil() as i64 + extra).max(0) as u64
    };
    let mut ranges = Vec::new();
    let mut push = |start: u64| {
        let end = start + 99;
        ranges.push([start, end]);
        end + 1
    };
    let around = rows(0.5 * height, 0) as i64;
    let mut start = rows(y, -around);
    let end = rows(y + height, around);
    if start > 0 {
        start = push(0).max(start);
    }
    start = 100 * (start / 100);
    while start <= end {
        start = push(start);
    }
    ranges
}

/// One guild's subscription state.
#[derive(Clone, Debug, Default)]
struct Guild {
    id: Id,
    /// Member list channels and their ranges, the most recently used first (36124).
    channels: Vec<(Id, Vec<Range>)>,
    /// Refcounted explicit member presence subscriptions `(user_id, count)` (op 37 `"members"`).
    members: Vec<(Id, usize)>,
    typing: bool,
    activities: bool,
    threads: bool,
    /// Sent at least once (661670 `_subscribed`).
    subscribed: bool,
}

impl Guild {
    /// 661670 `get`: the guild's whole subscription.
    fn whole(&self) -> Value {
        json!({
            "typing": self.typing,
            "threads": self.threads,
            "activities": self.activities,
            "members": self.members_value(),
            "member_updates": false,
            "channels": self.channels_value(),
            "thread_member_lists": [],
        })
    }

    fn members_value(&self) -> Value {
        Value::Array(
            self.members
                .iter()
                .map(|(user, _)| Value::String(user.to_string()))
                .collect(),
        )
    }

    fn channels_value(&self) -> Value {
        let mut channels = Map::new();
        for (channel, ranges) in &self.channels {
            channels.insert(channel.to_string(), json!(ranges));
        }
        Value::Object(channels)
    }
}

/// 661670 `U`: the subscriptions of every guild and the changes not sent yet.
#[derive(Clone, Debug, Default)]
pub struct GuildSubscriptions {
    guilds: Vec<Guild>,
    pending: Map<String, Value>,
}

impl GuildSubscriptions {
    fn guild_mut(&mut self, guild: Id) -> &mut Guild {
        if let Some(index) = self.guilds.iter().position(|known| known.id == guild) {
            return &mut self.guilds[index];
        }
        self.guilds.push(Guild {
            id: guild,
            ..Guild::default()
        });
        self.guilds.last_mut().expect("just pushed")
    }

    fn enqueue(&mut self, guild: Id, field: &str, value: Value) {
        let entry = self
            .pending
            .entry(guild.to_string())
            .or_insert_with(|| json!({}));
        entry[field] = value;
    }

    /// `subscribeToGuild`: typing, activities and threads, each sent the first time.
    pub fn subscribe_guild(&mut self, guild: Id) {
        let known = self.guild_mut(guild);
        let wanted = [
            ("typing", !std::mem::replace(&mut known.typing, true)),
            (
                "activities",
                !std::mem::replace(&mut known.activities, true),
            ),
            ("threads", !std::mem::replace(&mut known.threads, true)),
        ];
        for (field, new) in wanted {
            if new {
                self.enqueue(guild, field, json!(true));
            }
        }
    }

    /// `subscribeChannel` (36124 `subscribe`): the channel's member list ranges. Looking the channel up makes it the
    /// most recently used; nothing is sent when its ranges are already these, or when `only_if_new` and it has some.
    /// A sixth channel pushes out the least recently used. True when the guild's channels changed.
    pub fn subscribe_channel(
        &mut self,
        guild: Id,
        channel: Id,
        ranges: &[Range],
        only_if_new: bool,
    ) -> bool {
        let known = self.guild_mut(guild);
        let existing = known
            .channels
            .iter()
            .position(|(id, _)| *id == channel)
            .map(|index| known.channels.remove(index));
        if let Some(existing) = existing {
            let unchanged = only_if_new || existing.1 == ranges;
            known.channels.insert(0, existing);
            if unchanged {
                return false;
            }
            known.channels[0].1 = ranges.to_vec();
        } else {
            known.channels.insert(0, (channel, ranges.to_vec()));
            known.channels.truncate(MAX_CHANNELS);
        }
        let channels = known.channels_value();
        self.enqueue(guild, "channels", channels);
        true
    }

    /// The ranges kept for a channel's member list.
    pub fn ranges(&self, guild: Id, channel: Id) -> Option<&[Range]> {
        let known = self.guilds.iter().find(|known| known.id == guild)?;
        known
            .channels
            .iter()
            .find(|(id, _)| *id == channel)
            .map(|(_, ranges)| ranges.as_slice())
    }

    /// Refcounted member presence subscription (`"members": [...]` in op 37).
    /// Returns `true` when `user` was newly added and queued for sending.
    pub fn subscribe_member(&mut self, guild: Id, user: Id) -> bool {
        let known = self.guild_mut(guild);
        if let Some((_, count)) = known.members.iter_mut().find(|(id, _)| *id == user) {
            *count = count.saturating_add(1);
            return false;
        }
        known.members.push((user, 1));
        let members = known.members_value();
        self.enqueue(guild, "members", members);
        true
    }

    /// Decrements a refcounted member presence subscription.
    /// Returns `true` when the last reference was dropped and queued for sending.
    pub fn unsubscribe_member(&mut self, guild: Id, user: Id) -> bool {
        let Some(known) = self.guilds.iter_mut().find(|known| known.id == guild) else {
            return false;
        };
        let Some(index) = known.members.iter().position(|(id, _)| *id == user) else {
            return false;
        };
        if known.members[index].1 > 1 {
            known.members[index].1 -= 1;
            return false;
        }
        known.members.remove(index);
        let members = known.members_value();
        self.enqueue(guild, "members", members);
        true
    }

    /// Member IDs currently subscribed in `guild`.
    pub fn subscribed_members(&self, guild: Id) -> Vec<Id> {
        self.guilds
            .iter()
            .find(|known| known.id == guild)
            .map(|known| known.members.iter().map(|(id, _)| *id).collect())
            .unwrap_or_default()
    }

    /// Drops the member list ranges of every channel `keep(guild, channel)` refuses and enqueues each changed
    /// guild's `channels` map, so the gateway stops pushing `GUILD_MEMBER_LIST_UPDATE` for lists the client no
    /// longer keeps, and selecting such a channel again subscribes it from the start.
    ///
    /// The gateway answers a dropped channel with `INVALIDATE` of its ranges on that channel's member list, even
    /// when another subscribed channel reads the same list. So `keep` must keep every channel whose list is still
    /// shown, and refuse exactly the channels whose list the store drops: a dropped list whose channel stays
    /// subscribed is never sent whole again (its ranges look unchanged), and only its group headers come back.
    /// Returns `true` when at least one pending gateway update was enqueued.
    pub fn retain_member_list_channels(&mut self, mut keep: impl FnMut(Id, Id) -> bool) -> bool {
        let mut updates: Vec<(Id, Value)> = Vec::new();
        let mut drop_pending_channels: Vec<Id> = Vec::new();
        for known in &mut self.guilds {
            if known.channels.is_empty() {
                continue;
            }
            let guild = known.id;
            let before = known.channels.len();
            known.channels.retain(|(channel, _)| keep(guild, *channel));
            if known.channels.len() == before {
                continue;
            }
            if !known.subscribed && known.channels.is_empty() {
                drop_pending_channels.push(guild);
            } else {
                updates.push((guild, known.channels_value()));
            }
        }
        for guild in drop_pending_channels {
            let key = guild.to_string();
            let remove_guild =
                if let Some(obj) = self.pending.get_mut(&key).and_then(Value::as_object_mut) {
                    obj.remove("channels");
                    obj.is_empty()
                } else {
                    false
                };
            if remove_guild {
                self.pending.remove(&key);
            }
        }
        let changed = !updates.is_empty();
        for (guild, channels) in updates {
            self.enqueue(guild, "channels", channels);
        }
        changed
    }

    /// `flush`: the changes to send (guild id to subscription), and the guilds now count as subscribed.
    pub fn take_pending(&mut self) -> Option<Map<String, Value>> {
        if self.pending.is_empty() {
            return None;
        }
        let pending = std::mem::take(&mut self.pending);
        for guild in pending.keys() {
            if let Ok(id) = guild.parse::<Id>() {
                self.guild_mut(id).subscribed = true;
            }
        }
        Some(pending)
    }

    /// `clearWithoutFlushing`: the guild's channels and features go without telling the gateway. Without
    /// `with_threads` it keeps its threads subscription (and so stays subscribed when it has one).
    fn clear_without_flushing(&mut self, guild: Id, with_threads: bool) {
        self.pending.remove(&guild.to_string());
        let Some(index) = self.guilds.iter().position(|known| known.id == guild) else {
            return;
        };
        let known = &mut self.guilds[index];
        known.channels.clear();
        known.members.clear();
        known.typing = false;
        known.activities = false;
        if with_threads {
            known.threads = false;
        }
        if with_threads || !known.threads {
            known.subscribed = false;
        }
        if !known.subscribed && !known.threads {
            self.guilds.remove(index);
        }
    }

    /// 661670 `w`: every subscribed guild but those in `keep` (the open guild) is cleared.
    fn clear_others(&mut self, keep: &[Id], with_threads: bool) {
        let others: Vec<Id> = self
            .guilds
            .iter()
            .filter(|known| known.subscribed && !keep.contains(&known.id))
            .map(|known| known.id)
            .collect();
        for guild in others {
            self.clear_without_flushing(guild, with_threads);
        }
    }

    /// `CONNECTION_OPEN` (`k` after `w(true)`): a new session. The guilds other than `keep` are dropped, and the
    /// whole subscription of each guild still subscribed (and still `known`) is sent again, member list ranges and all.
    pub fn connection_open(
        &mut self,
        keep: &[Id],
        known: impl Fn(Id) -> bool,
    ) -> Option<Map<String, Value>> {
        self.clear_others(keep, true);
        self.resend(known)
    }

    /// `CONNECTION_RESUMED` (`k`): the whole subscription of every subscribed guild is sent again.
    pub fn connection_resumed(&mut self, known: impl Fn(Id) -> bool) -> Option<Map<String, Value>> {
        self.resend(known)
    }

    /// `CONNECTION_CLOSED` (`w(false)`): the guilds other than `keep` are cleared without telling the gateway, each
    /// keeping its threads subscription.
    pub fn connection_closed(&mut self, keep: &[Id]) {
        self.clear_others(keep, false);
    }

    fn resend(&mut self, known: impl Fn(Id) -> bool) -> Option<Map<String, Value>> {
        let gone: Vec<Id> = self
            .guilds
            .iter()
            .filter(|guild| guild.subscribed && !known(guild.id))
            .map(|guild| guild.id)
            .collect();
        for guild in gone {
            self.clear_without_flushing(guild, true);
        }
        let mut whole = Map::new();
        for guild in self.guilds.iter().filter(|guild| guild.subscribed) {
            whole.insert(guild.id.to_string(), guild.whole());
        }
        (!whole.is_empty()).then_some(whole)
    }

    /// `LOGOUT`.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The memory trim of the member lists and their ranges (the official keeps every list of every guild). For each
/// guild, `keep` names the one list that stays whatever it holds: the open channel's, or the one a guild shown
/// elsewhere reads. In such a guild a channel stays subscribed exactly when `list_of(guild, channel)` is that list,
/// so a channel beside the open one that reads the shown list keeps its ranges, and the others are unsubscribed.
///
/// A guild's channels are never all dropped, as 661670 drops them only when the connection closes or goes idle: how
/// the gateway takes an emptied `channels` map is not recorded, and if it keeps the channels it held, opening the
/// guild again would send a map without the channels beside the open one, whose INVALIDATE blanks the open list
/// while the open channel's own ranges look unchanged. So a guild with no kept list, or with no channel that reads
/// it, keeps its channels and its lists.
///
/// Every list that is not kept stays while it holds a row, until the gateway's INVALIDATE takes the rows back.
/// Returns true when subscription changes wait to be sent.
pub fn trim_member_lists(
    lists: &mut crate::member_list::MemberLists,
    subscriptions: &mut GuildSubscriptions,
    keep: &std::collections::HashMap<Id, String>,
    list_of: impl Fn(Id, Id) -> Option<String>,
) -> bool {
    lists.retain_kept_or_sent(keep);
    let reads_kept = |guild: Id, channel: Id| {
        keep.get(&guild)
            .is_some_and(|kept| list_of(guild, channel).as_deref() == Some(kept.as_str()))
    };
    let whole: std::collections::HashSet<Id> = subscriptions
        .guilds
        .iter()
        .filter(|known| {
            !known
                .channels
                .iter()
                .any(|(channel, _)| reads_kept(known.id, *channel))
        })
        .map(|known| known.id)
        .collect();
    subscriptions.retain_member_list_channels(|guild, channel| {
        whole.contains(&guild) || reads_kept(guild, channel)
    })
}

/// 868 `updateGuildSubscriptions`: the op 37 payloads for `subscriptions`, a new one each time the next guild's
/// `[guild, subscription]` would take the current one past 15360 characters.
pub fn bulk_payloads(subscriptions: &Map<String, Value>) -> Vec<Value> {
    let mut payloads = Vec::new();
    let mut batch = Map::new();
    let mut size = 0;
    for (guild, subscription) in subscriptions {
        let length = json!([guild, subscription]).to_string().chars().count();
        if size + length > BULK_LIMIT {
            payloads.push(json!({ "subscriptions": std::mem::take(&mut batch) }));
            size = 0;
        }
        batch.insert(guild.clone(), subscription.clone());
        size += length;
    }
    if size > 0 {
        payloads.push(json!({ "subscriptions": batch }));
    }
    payloads
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_screen_asks_for_the_first_hundred() {
        // A 900px member list at the top: rows 0..22 with half a screen below.
        assert_eq!(ranges_for(0., 900., 42.), vec![[0, 99]]);
        assert_eq!(ranges_for(1000., 900., 42.), vec![[0, 99]]);
    }

    #[test]
    fn scrolling_asks_for_the_windows_around_the_view_and_keeps_the_first() {
        // 4000px down (row 96): rows 85..129 are wanted, so the second hundred joins.
        assert_eq!(ranges_for(4000., 900., 42.), vec![[0, 99], [100, 199]]);
        // Row 238 at the top: rows 227..271 sit in the third hundred only; the first stays.
        assert_eq!(ranges_for(10000., 900., 42.), vec![[0, 99], [200, 299]]);
        // Across a hundred boundary both hundreds come.
        assert_eq!(
            ranges_for(8000., 900., 42.),
            vec![[0, 99], [100, 199], [200, 299]]
        );
        assert_eq!(ranges_for(0., 0., 0.), vec![[0, 99]]);
    }

    fn sent(subscriptions: &mut GuildSubscriptions) -> Value {
        Value::Object(subscriptions.take_pending().unwrap_or_default())
    }

    #[test]
    fn a_channel_select_sends_the_features_once_and_the_first_range() {
        let mut subscriptions = GuildSubscriptions::default();
        subscriptions.subscribe_guild(1);
        subscriptions.subscribe_channel(1, 10, &DEFAULT_RANGES, true);
        assert_eq!(
            sent(&mut subscriptions),
            json!({"1": {"typing": true, "activities": true, "threads": true, "channels": {"10": [[0, 99]]}}})
        );
        // Selecting it again sends nothing.
        subscriptions.subscribe_guild(1);
        subscriptions.subscribe_channel(1, 10, &DEFAULT_RANGES, true);
        assert!(subscriptions.take_pending().is_none());
        // The recorded official send for a second channel of a subscribed guild: the channels alone.
        subscriptions.subscribe_channel(1, 11, &DEFAULT_RANGES, true);
        assert_eq!(
            sent(&mut subscriptions),
            json!({"1": {"channels": {"11": [[0, 99]], "10": [[0, 99]]}}})
        );
    }

    #[test]
    fn scrolled_ranges_replace_the_channels_own_and_five_channels_are_kept() {
        let mut subscriptions = GuildSubscriptions::default();
        for channel in 10..16 {
            subscriptions.subscribe_channel(1, channel, &DEFAULT_RANGES, true);
        }
        subscriptions.take_pending();
        assert!(subscriptions.ranges(1, 10).is_none());
        assert!(!subscriptions.subscribe_channel(1, 15, &[[0, 99]], false));
        assert!(subscriptions.subscribe_channel(1, 15, &[[0, 99], [100, 199]], false));
        assert_eq!(
            sent(&mut subscriptions)["1"]["channels"],
            json!({"15": [[0, 99], [100, 199]], "14": [[0, 99]], "13": [[0, 99]], "12": [[0, 99]], "11": [[0, 99]]})
        );
        // A channel select keeps the scrolled ranges.
        assert!(!subscriptions.subscribe_channel(1, 15, &DEFAULT_RANGES, true));
        assert_eq!(
            subscriptions.ranges(1, 15),
            Some(&[[0, 99], [100, 199]][..])
        );
    }

    #[test]
    fn a_new_session_resends_the_open_guild_whole_and_drops_the_others() {
        let mut subscriptions = GuildSubscriptions::default();
        for guild in [1, 2] {
            subscriptions.subscribe_guild(guild);
            subscriptions.subscribe_channel(guild, guild * 10, &DEFAULT_RANGES, true);
        }
        subscriptions.subscribe_channel(1, 10, &[[0, 99], [300, 399]], false);
        subscriptions.take_pending();
        let whole = subscriptions.connection_open(&[1], |_| true).unwrap();
        assert_eq!(
            Value::Object(whole),
            json!({"1": {"typing": true, "threads": true, "activities": true, "members": [], "member_updates": false, "channels": {"10": [[0, 99], [300, 399]]}, "thread_member_lists": []}})
        );
        assert!(subscriptions.ranges(2, 20).is_none());
        // Opening the other guild again subscribes it from the start.
        subscriptions.subscribe_guild(2);
        assert_eq!(
            sent(&mut subscriptions),
            json!({"2": {"typing": true, "activities": true, "threads": true}})
        );
    }

    #[test]
    fn a_resume_resends_every_subscribed_guild() {
        let mut subscriptions = GuildSubscriptions::default();
        assert!(subscriptions.connection_resumed(|_| true).is_none());
        for guild in [1, 2] {
            subscriptions.subscribe_guild(guild);
            subscriptions.subscribe_channel(guild, guild * 10, &DEFAULT_RANGES, true);
        }
        // Not sent yet: nothing to resend.
        assert!(subscriptions.connection_resumed(|_| true).is_none());
        subscriptions.take_pending();
        let whole = subscriptions
            .connection_resumed(|guild| guild != 2)
            .unwrap();
        assert_eq!(whole.keys().collect::<Vec<_>>(), ["1"]);
        assert_eq!(whole["1"]["channels"], json!({"10": [[0, 99]]}));
    }

    #[test]
    fn a_closed_connection_keeps_only_the_threads_of_other_guilds() {
        let mut subscriptions = GuildSubscriptions::default();
        for guild in [1, 2] {
            subscriptions.subscribe_guild(guild);
            subscriptions.subscribe_channel(guild, guild * 10, &DEFAULT_RANGES, true);
        }
        subscriptions.take_pending();
        subscriptions.connection_closed(&[1]);
        let whole = subscriptions.connection_resumed(|_| true).unwrap();
        assert_eq!(whole["1"]["channels"], json!({"10": [[0, 99]]}));
        assert_eq!(
            whole["2"],
            json!({"typing": false, "threads": true, "activities": false, "members": [], "member_updates": false, "channels": {}, "thread_member_lists": []})
        );
    }

    #[test]
    fn bulk_sends_split_past_the_size_limit() {
        let mut subscriptions = Map::new();
        subscriptions.insert("1".into(), json!({"typing": true}));
        assert_eq!(
            bulk_payloads(&subscriptions),
            vec![json!({"subscriptions": {"1": {"typing": true}}})]
        );
        let big: Vec<Range> = (0..2000).map(|n| [n * 100, n * 100 + 99]).collect();
        subscriptions.insert("2".into(), json!({"channels": {"3": big}}));
        let payloads = bulk_payloads(&subscriptions);
        assert_eq!(payloads.len(), 2);
        assert!(payloads[0]["subscriptions"].get("1").is_some());
        assert!(payloads[1]["subscriptions"].get("2").is_some());
    }

    #[test]
    fn member_subscriptions_are_refcounted_flushed_and_kept_across_reconnect() {
        let mut subscriptions = GuildSubscriptions::default();
        assert!(subscriptions.subscribe_member(1, 42));
        // Duplicate subscribe bumps refcount without queuing another diff.
        assert!(!subscriptions.subscribe_member(1, 42));
        assert!(subscriptions.subscribe_member(1, 99));
        assert_eq!(subscriptions.subscribed_members(1), vec![42, 99]);
        assert_eq!(
            sent(&mut subscriptions),
            json!({"1": {"members": ["42", "99"]}})
        );
        // Kept guild retains member subscriptions on reconnect and resends them in `whole()`.
        let whole = subscriptions.connection_open(&[1], |_| true).unwrap();
        assert_eq!(whole["1"]["members"], json!(["42", "99"]));

        // First unsubscribe of 42 keeps it subscribed (refcount 2 -> 1).
        assert!(!subscriptions.unsubscribe_member(1, 42));
        assert!(subscriptions.take_pending().is_none());
        // Second unsubscribe removes 42 and flushes the updated array.
        assert!(subscriptions.unsubscribe_member(1, 42));
        assert_eq!(sent(&mut subscriptions), json!({"1": {"members": ["99"]}}));
        // Unsubscribing an unknown user is a no-op.
        assert!(!subscriptions.unsubscribe_member(1, 777));
        // Non-kept guild clears its members on new session.
        assert!(subscriptions.connection_open(&[], |_| true).is_none());
        assert!(subscriptions.subscribed_members(1).is_empty());
    }

    #[test]
    fn retain_member_list_channels_unsubscribes_inactive_guilds_and_channels() {
        let mut subscriptions = GuildSubscriptions::default();
        subscriptions.subscribe_guild(1);
        subscriptions.subscribe_channel(1, 10, &DEFAULT_RANGES, true);
        subscriptions.subscribe_channel(1, 11, &DEFAULT_RANGES, true);
        subscriptions.subscribe_guild(2);
        subscriptions.subscribe_channel(2, 20, &DEFAULT_RANGES, true);
        assert!(subscriptions.take_pending().is_some());

        // Nothing refused: nothing to send.
        assert!(!subscriptions.retain_member_list_channels(|_, _| true));
        assert!(subscriptions.take_pending().is_none());
        assert!(
            subscriptions
                .retain_member_list_channels(|guild, channel| { guild == 1 && channel == 11 })
        );
        let pending = subscriptions.take_pending().expect("pending prune");
        assert_eq!(pending["1"]["channels"], json!({"11": [[0, 99]]}));
        assert_eq!(pending["2"]["channels"], json!({}));
        assert!(subscriptions.ranges(1, 10).is_none());
        assert_eq!(subscriptions.ranges(1, 11), Some(&DEFAULT_RANGES[..]));
        assert!(subscriptions.ranges(2, 20).is_none());

        // Returning to guild 2 re-subscribes cleanly even with `only_if_new = true`.
        assert!(subscriptions.subscribe_channel(2, 20, &DEFAULT_RANGES, true));
    }

    /// The member list each channel of a replayed guild reads: in guild 1, channels 10 and 11 are seen by @everyone
    /// and channel 12 by a role only; every channel of guild 2 is seen by @everyone.
    fn list_of(guild: Id, channel: Id) -> String {
        if guild == 1 && channel == 12 {
            "777"
        } else {
            "everyone"
        }
        .to_owned()
    }

    use crate::member_list_sim::{Channels, MemberListSim, Ops};

    /// The client half of a replay: subscriptions and member lists, against a simulated gateway per guild. What the
    /// gateway answers waits on the wire until delivered, so replies can land after later switches and trims.
    struct Client {
        subscriptions: GuildSubscriptions,
        lists: crate::member_list::MemberLists,
        gateways: Vec<MemberListSim>,
        wire: Vec<(Id, Value)>,
        /// The open guild and channel, and how far its member list is scrolled.
        open: Option<(Id, Id)>,
        scrolled: f32,
    }

    impl Client {
        fn new(channels: Channels, ops: Ops) -> Self {
            Self {
                subscriptions: GuildSubscriptions::default(),
                lists: crate::member_list::MemberLists::default(),
                gateways: vec![
                    MemberListSim::with_model(1, 1000, channels, ops),
                    MemberListSim::with_model(2, 600, channels, ops),
                ],
                wire: Vec::new(),
                open: None,
                scrolled: 0.,
            }
        }

        /// The gateway's replies to what waits to be sent, left on the wire.
        fn send(&mut self) {
            let Some(pending) = self.subscriptions.take_pending() else {
                return;
            };
            for gateway in &mut self.gateways {
                let guild = gateway.guild();
                for update in gateway.answer(&pending, |channel| list_of(guild, channel)) {
                    self.wire.push((guild, update));
                }
            }
        }

        /// Everything on the wire, applied in order.
        fn deliver(&mut self) {
            for (guild, update) in std::mem::take(&mut self.wire) {
                self.lists.apply(guild, &update);
            }
        }

        fn flush(&mut self) {
            self.send();
            self.deliver();
        }

        /// A presence change in every list the guild's gateway sends, left on the wire.
        fn presence_change(&mut self, guild: Id) {
            let gateway = self
                .gateways
                .iter()
                .find(|gateway| gateway.guild() == guild)
                .expect("a simulated guild");
            for update in gateway.presence_change(|channel| list_of(guild, channel)) {
                self.wire.push((guild, update));
            }
        }

        /// Opening a channel: the route change trims the lists of what is no longer open, then the channel is
        /// subscribed with its first hundred rows when it has no ranges, and the member list's next frame asks for
        /// the ranges around where it is scrolled (the scroller is the same for every channel).
        fn open(&mut self, guild: Id, channel: Id) {
            self.open = Some((guild, channel));
            self.trim();
            self.subscriptions.subscribe_guild(guild);
            self.subscriptions
                .subscribe_channel(guild, channel, &DEFAULT_RANGES, true);
            self.lists.show(guild, &list_of(guild, channel));
            self.send();
            self.scroll(self.scrolled);
        }

        fn scroll(&mut self, y: f32) {
            self.scrolled = y;
            let (guild, channel) = self.open.expect("an open channel");
            let ranges = ranges_for(y, 900., 42.);
            self.subscriptions
                .subscribe_channel(guild, channel, &ranges, false);
            self.send();
        }

        /// The memory trim: the open channel's list is kept, and with it the channels that read it.
        fn trim(&mut self) {
            let keep: std::collections::HashMap<Id, String> = self
                .open
                .map(|(guild, channel)| (guild, list_of(guild, channel)))
                .into_iter()
                .collect();
            trim_member_lists(
                &mut self.lists,
                &mut self.subscriptions,
                &keep,
                |guild, channel| Some(list_of(guild, channel)),
            );
            self.send();
        }

        /// The rows of `first..=last` in the list `guild` shows that are not sent.
        fn unsent_in(&self, guild: Id, first: usize, last: usize) -> Vec<usize> {
            let Some(list) = self.lists.get(&guild) else {
                return (first..=last).collect();
            };
            if list.rows.is_empty() {
                return (first..=last).collect();
            }
            (first..=last.min(list.rows.len() - 1))
                .filter(|&index| list.rows[index] == crate::member_list::Row::Unknown)
                .collect()
        }

        fn unsent(&self, first: usize, last: usize) -> Vec<usize> {
            self.unsent_in(1, first, last)
        }

        /// The rows of the open list that are on screen (900px of 42px rows from where it is scrolled) and not sent.
        fn unsent_in_view(&self) -> Vec<usize> {
            let (guild, _) = self.open.expect("an open channel");
            let first = (self.scrolled / 42.) as usize;
            self.unsent_in(guild, first, first + 900 / 42)
        }

        // The single-guild steps of the first replay tests: delivered at once, channels of guild 1.
        fn select(&mut self, channel: Id) {
            self.subscriptions.subscribe_guild(1);
            self.subscriptions
                .subscribe_channel(1, channel, &DEFAULT_RANGES, true);
            self.lists.show(1, &list_of(1, channel));
            self.open = Some((1, channel));
            self.flush();
        }

        fn scroll_now(&mut self, channel: Id, y: f32) {
            self.open = Some((1, channel));
            self.scroll(y);
            self.deliver();
        }

        fn trim_now(&mut self) {
            self.trim();
            self.deliver();
        }
    }

    fn client() -> Client {
        Client::new(Channels::Replace, Ops::PerChannel)
    }

    #[test]
    fn scrolling_down_up_and_down_after_a_trim_keeps_every_row_in_view() {
        let mut client = client();
        client.select(10);
        client.select(11);
        client.select(12);
        client.select(10);
        assert!(client.unsent(0, 99).is_empty());
        // Down to row 238, back to the top, down again.
        client.scroll_now(10, 10000.);
        assert!(client.unsent(200, 299).is_empty());
        client.scroll_now(10, 0.);
        client.scroll_now(10, 10000.);
        assert!(client.unsent(200, 299).is_empty());
        // The periodic trim while the list is scrolled: channel 11 reads the shown list and stays subscribed,
        // channel 12's list does not and its channel goes.
        client.trim_now();
        assert_eq!(
            client.subscriptions.ranges(1, 11),
            Some(&DEFAULT_RANGES[..])
        );
        assert!(client.subscriptions.ranges(1, 12).is_none());
        // The INVALIDATE that answers the dropped channel leaves its list without a row.
        assert_eq!(
            client
                .lists
                .list(1, "777")
                .map_or(0, |list| list.rows.populated_len()),
            0
        );
        // Up, down and up again: every row in view is sent each time.
        client.scroll_now(10, 0.);
        assert!(client.unsent(0, 99).is_empty());
        client.scroll_now(10, 10000.);
        assert!(client.unsent(0, 99).is_empty());
        assert!(client.unsent(200, 299).is_empty());
        client.scroll_now(10, 0.);
        assert!(client.unsent(0, 99).is_empty());
        // Back to channel 12: subscribed from the start, so its list is sent whole.
        client.select(12);
        assert!(client.unsent(0, 99).is_empty());
    }

    #[test]
    fn unsubscribing_a_channel_that_reads_the_shown_list_blanks_its_rows() {
        // What the trim did when it kept only the open channel: channel 11's INVALIDATE reaches the list channel 10
        // shows, and channel 10's own ranges are unchanged, so nothing sends those rows again.
        let mut client = client();
        client.select(11);
        client.select(10);
        assert!(
            client
                .subscriptions
                .retain_member_list_channels(|_, channel| channel == 10)
        );
        client.flush();
        assert_eq!(client.unsent(1, 99).len(), 99);
        client.scroll_now(10, 10000.);
        client.scroll_now(10, 0.);
        assert_eq!(client.unsent(1, 99).len(), 99);
    }

    #[test]
    fn a_trimmed_channel_is_subscribed_from_the_start_when_opened_again() {
        // No channel open in the server but one that reads the @everyone list: channel 12 goes with its rows (the
        // gateway invalidates them), and opening it again asks for its first hundred rows.
        let mut client = client();
        client.select(12);
        client.select(10);
        client.trim_now();
        assert!(client.subscriptions.ranges(1, 12).is_none());
        client.presence_change(1);
        client.deliver();
        client.select(12);
        assert!(client.unsent(0, 99).is_empty());
    }

    /// Switching between two servers and scrolling, with each reply landing after the next step, every way the
    /// gateway may answer. The rows on screen are sent once the wire is quiet.
    #[test]
    fn switching_servers_and_scrolling_keeps_every_row_in_view() {
        for channels in [
            Channels::Replace,
            Channels::Merge,
            Channels::ReplaceUnlessEmpty,
        ] {
            for ops in [Ops::PerChannel, Ops::PerList] {
                let model = format!("{channels:?}/{ops:?}");
                let mut client = Client::new(channels, ops);
                client.open(1, 10);
                client.deliver();
                assert!(client.unsent_in_view().is_empty(), "{model}: first open");
                client.open(1, 11);
                client.scroll(10000.);
                client.deliver();
                assert!(client.unsent_in_view().is_empty(), "{model}: sibling");
                for round in 0..4 {
                    // To the other server while the first one's updates are still on their way.
                    client.presence_change(1);
                    client.open(2, 20);
                    client.presence_change(1);
                    client.deliver();
                    assert!(
                        client.unsent_in_view().is_empty(),
                        "{model}: round {round}, other server"
                    );
                    client.scroll(0.);
                    client.scroll(4000.);
                    // The periodic trim, and the first server's late updates.
                    client.trim();
                    client.presence_change(1);
                    client.presence_change(2);
                    client.deliver();
                    assert!(
                        client.unsent_in_view().is_empty(),
                        "{model}: round {round}, other server scrolled"
                    );
                    // Back, with the other server's updates on their way.
                    client.presence_change(2);
                    client.open(1, if round % 2 == 0 { 10 } else { 11 });
                    client.presence_change(1);
                    client.deliver();
                    assert!(
                        client.unsent_in_view().is_empty(),
                        "{model}: round {round}, back"
                    );
                    // Up, down and up again, with a trim and an update between.
                    for y in [0., 10000., 0., 6000.] {
                        client.scroll(y);
                        client.deliver();
                        assert!(
                            client.unsent_in_view().is_empty(),
                            "{model}: round {round}, scrolled to {y}"
                        );
                    }
                    client.trim();
                    client.presence_change(1);
                    client.deliver();
                    assert!(
                        client.unsent_in_view().is_empty(),
                        "{model}: round {round}, trimmed"
                    );
                    // The role channel and back: another list of the same server.
                    client.open(1, 12);
                    client.deliver();
                    assert!(
                        client.unsent_in_view().is_empty(),
                        "{model}: round {round}, role channel"
                    );
                    client.open(1, 10);
                    client.deliver();
                    assert!(
                        client.unsent_in_view().is_empty(),
                        "{model}: round {round}, back from the role channel"
                    );
                }
            }
        }
    }
}
