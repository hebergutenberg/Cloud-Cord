//! The counts beside a forum's row in the channel list (module 616740 `sg`).
//!
//! "N New" is `ActiveJoinedThreadsStore.getNewThreadCount` (module 863005 `v`): the active posts the account is not
//! in, made after the forum was last read and never opened. While the forum is the selected channel a post counts
//! by `ReadStateStore.isNewForumThread` (module 218461) instead, against the forum's ack when it was selected. The
//! plain count is module 435470 `L`: the active unread posts with messages past the forum's ack. Both are zero for
//! any channel that is not a forum or media channel; a thread in a text channel only makes its parent unread.

use crate::read_state::{snowflake_at, snowflake_ms};
use crate::thread_list::Standing;
use crate::{Guild, Id, Stores};
use chrono::{DateTime, Utc};

/// `eF` of module 218461: when the account joined the guild, or now when that is not known.
pub fn joined_or_now_ms(guild: &Guild, now_ms: u64) -> u64 {
    chrono::DateTime::parse_from_rfc3339(&guild.joined_at)
        .map(|time| time.timestamp_millis().max(0) as u64)
        .unwrap_or(now_ms)
}

fn forum_like(guild: &Guild, channel: Id) -> bool {
    guild
        .channels
        .iter()
        .any(|known| known.id == channel && known.kind.is_forum_like())
}

impl Stores {
    /// `getNewThreadCount(guild, parent)`. `selected` is the open channel (`SelectedChannelStore.getChannelId()`).
    pub fn new_thread_count(
        &self,
        guild: Id,
        parent: Id,
        selected: Option<Id>,
        now_ms: u64,
    ) -> u64 {
        let Some(guild) = self.guild(guild) else {
            return 0;
        };
        if !forum_like(guild, parent) {
            return 0;
        }
        let joined = joined_or_now_ms(guild, now_ms);
        let unjoined = guild
            .threads
            .iter()
            .filter(|thread| thread.parent_id == parent && !thread.archived && !thread.joined);
        if selected == Some(parent) {
            return unjoined
                .filter(|thread| self.is_new_forum_thread(thread.id, parent, joined))
                .count() as u64;
        }
        // The forum's own ack, else the moment the account joined.
        let line = self
            .read_states
            .tracked_ack(parent)
            .unwrap_or_else(|| snowflake_at(joined));
        unjoined
            .filter(|thread| thread.id > line && !self.read_states.has_opened(thread.id))
            .count() as u64
    }

    /// `isNewForumThread(thread, parent, guild)`: never opened, past the forum's ack when it was selected, and made
    /// after the account joined (`joined_ms`).
    pub fn is_new_forum_thread(&self, thread: Id, parent: Id, joined_ms: u64) -> bool {
        !self.read_states.has_opened(thread)
            && self
                .read_states
                .ack_at_select
                .get(&parent)
                .is_some_and(|at| thread > *at)
            && snowflake_ms(thread) > joined_ms
    }

    /// Module 435470 `L`: the forum's active unread posts (joined ones by `isUnread` of module 863005 `k`, the others
    /// by `isForumPostUnread`) whose newest message is past the forum's ack. Zero while the forum was never acked.
    pub fn forum_unread_post_count(&self, guild: Id, forum: Id, now: DateTime<Utc>) -> u64 {
        let Some(guild) = self.guild(guild) else {
            return 0;
        };
        if !forum_like(guild, forum) {
            return 0;
        }
        let Some(acked) = self.read_states.tracked_ack(forum) else {
            return 0;
        };
        let joined = guild.joined_snowflake();
        guild
            .threads
            .iter()
            .filter(|thread| thread.parent_id == forum && !thread.archived)
            .filter(|thread| {
                let has_unread = self.read_states.is_unread(thread.id, joined);
                if thread.joined {
                    let standing = Standing {
                        has_unread,
                        mentions: self.read_states.mentions(thread.id),
                        in_voice: false,
                    };
                    thread.is_unread_for_list(standing, now)
                } else {
                    has_unread
                }
            })
            .filter(|thread| {
                self.read_states
                    .latest
                    .get(&thread.id)
                    .is_some_and(|latest| *latest > acked)
            })
            .count() as u64
    }

    /// `isForumPost`: a thread whose parent is a forum or media channel.
    pub fn is_forum_post(&self, channel: Id) -> bool {
        self.guilds.iter().any(|guild| {
            guild
                .threads
                .iter()
                .find(|thread| thread.id == channel)
                .is_some_and(|thread| forum_like(guild, thread.parent_id))
        })
    }

    /// After `post` is acked (module 218461 `ack`, `ACK_FORUM_CHANNEL_NO_UNREAD_POSTS`): its forum, when every active
    /// post there is opened or older than the forum's ack, so the forum is acked too. `None` for anything but a forum
    /// post, or while a post is still new.
    pub fn forum_to_ack_after(&self, post: Id) -> Option<Id> {
        let guild = self
            .guilds
            .iter()
            .find(|guild| guild.threads.iter().any(|thread| thread.id == post))?;
        let parent = guild
            .threads
            .iter()
            .find(|thread| thread.id == post)?
            .parent_id;
        if !forum_like(guild, parent) {
            return None;
        }
        let acked = self.read_states.tracked_ack(parent);
        guild
            .threads
            .iter()
            .filter(|thread| thread.parent_id == parent && !thread.archived)
            .all(|thread| {
                self.read_states.has_opened(thread.id) || acked.is_some_and(|at| thread.id < at)
            })
            .then_some(parent)
    }
}

#[cfg(test)]
mod tests {
    use crate::Stores;
    use crate::read_state::snowflake_at;
    use chrono::{DateTime, Utc};
    use serde_json::{Value, json};

    const GUILD: u64 = 10;
    const FORUM: u64 = 20;
    const TEXT: u64 = 21;

    fn ms(time: &str) -> u64 {
        DateTime::parse_from_rfc3339(time)
            .unwrap()
            .timestamp_millis() as u64
    }

    fn at(time: &str) -> u64 {
        snowflake_at(ms(time))
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-11T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn now_ms() -> u64 {
        now().timestamp_millis() as u64
    }

    /// The account (1) in guild 10 since November, with forum 20 and text channel 21 both read on 1 December.
    fn setup() -> Stores {
        let read = at("2026-12-01T00:00:00Z");
        let mut stores = Stores::default();
        stores.dispatch(
            "READY",
            &json!({
                "user":{"id":"1","username":"me"}, "users":[{"id":"2","username":"other"}],
                "guilds":[{"id":"10","joined_at":"2026-11-01T00:00:00+00:00",
                    "properties":{"name":"Fixture"},
                    "channels":[
                        {"id":"20","name":"forum","type":15,"last_message_id":read.to_string()},
                        {"id":"21","name":"chat","type":0,"last_message_id":read.to_string()}],
                    "roles":[]}],
                "read_state":{"entries":[
                    {"id":"20","last_message_id":read.to_string(),"mention_count":0},
                    {"id":"21","last_message_id":read.to_string(),"mention_count":0}]}
            }),
        );
        stores
    }

    /// A THREAD_CREATE under `parent` by `owner`; the account's own thread carries its member.
    fn thread_create(stores: &mut Stores, id: u64, parent: u64, owner: &str) {
        let mut data = json!({"id":id.to_string(),"guild_id":"10","parent_id":parent.to_string(),"type":11,
            "name":"post","owner_id":owner,"last_message_id":id.to_string(),"message_count":0,
            "thread_metadata":{"archived":false,"locked":false,"auto_archive_duration":4320}});
        if owner == "1" {
            data["newly_created"] = Value::Bool(true);
            data["member"] = json!({"id":id.to_string(),"user_id":"1",
                "join_timestamp":"2026-12-02T00:00:00+00:00","flags":1});
        }
        stores.dispatch("THREAD_CREATE", &data);
    }

    fn ack(stores: &mut Stores, channel: u64, message: u64) {
        stores.dispatch(
            "MESSAGE_ACK",
            &json!({"channel_id":channel.to_string(),"message_id":message.to_string(),"version":1}),
        );
    }

    #[test]
    fn a_post_by_someone_else_makes_the_forum_unread_with_a_count() {
        let mut stores = setup();
        assert!(!stores.is_unread(FORUM));
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 0);
        let post = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, post, FORUM, "2");
        assert!(stores.is_unread(FORUM));
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 1);
        thread_create(&mut stores, post + 1, FORUM, "2");
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 2);
    }

    #[test]
    fn an_own_post_is_neither_unread_nor_counted() {
        let mut stores = setup();
        let post = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, post, FORUM, "1");
        assert!(!stores.is_unread(FORUM));
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 0);
        assert!(stores.read_states.has_opened(post));
        // Someone else's post after it still counts.
        thread_create(&mut stores, post + 1, FORUM, "2");
        assert!(stores.is_unread(FORUM));
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 1);
    }

    #[test]
    fn acking_the_forum_clears_the_highlight_and_the_count() {
        let mut stores = setup();
        let post = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, post, FORUM, "2");
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 1);
        // The forum view acks at the current moment (module 334738 `hS`).
        ack(&mut stores, FORUM, snowflake_at(now_ms()));
        assert!(!stores.is_unread(FORUM));
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 0);
    }

    #[test]
    fn opening_a_post_takes_it_out_of_the_count() {
        let mut stores = setup();
        let post = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, post, FORUM, "2");
        thread_create(&mut stores, post + 1, FORUM, "2");
        assert!(stores.is_forum_post(post));
        assert!(!stores.is_forum_post(FORUM));
        stores.read_states.ack_local(post, post, false);
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 1);
        // One post is still new: the forum is not acked after it.
        assert_eq!(stores.forum_to_ack_after(post), None);
        stores.read_states.ack_local(post + 1, post + 1, false);
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 0);
        // Every post is opened: acking the last one acks the forum.
        assert_eq!(stores.forum_to_ack_after(post + 1), Some(FORUM));
    }

    #[test]
    fn the_selected_forum_counts_against_its_ack_when_selected() {
        let mut stores = setup();
        let post = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, post, FORUM, "2");
        let joined = stores.guild(GUILD).unwrap().joined_snowflake();
        stores.read_states.channel_selected(FORUM, joined);
        ack(&mut stores, FORUM, snowflake_at(now_ms()));
        // While the forum is open the post stays new; once another channel is open the newer ack hides it.
        assert_eq!(
            stores.new_thread_count(GUILD, FORUM, Some(FORUM), now_ms()),
            1
        );
        assert_eq!(
            stores.new_thread_count(GUILD, FORUM, Some(TEXT), now_ms()),
            0
        );
    }

    #[test]
    fn a_thread_in_a_text_channel_makes_it_unread_without_a_count() {
        let mut stores = setup();
        let thread = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, thread, TEXT, "2");
        assert!(stores.is_unread(TEXT));
        assert_eq!(stores.new_thread_count(GUILD, TEXT, None, now_ms()), 0);
        // The account's own thread acks the channel locally.
        thread_create(&mut stores, thread + 1, TEXT, "1");
        assert!(!stores.is_unread(TEXT));
    }

    #[test]
    fn a_thread_list_sync_moves_the_forums_newest_post() {
        let mut stores = setup();
        let post = at("2026-12-03T00:00:00Z");
        stores.dispatch(
            "THREAD_LIST_SYNC",
            &json!({"guild_id":"10","threads":[{"id":post.to_string(),"guild_id":"10","parent_id":"20",
                "type":11,"name":"post","owner_id":"2","last_message_id":post.to_string(),
                "thread_metadata":{"archived":false}}],"members":[]}),
        );
        assert!(stores.is_unread(FORUM));
        assert_eq!(stores.new_thread_count(GUILD, FORUM, None, now_ms()), 1);
    }

    #[test]
    fn unread_posts_past_the_forums_ack_are_counted() {
        let mut stores = setup();
        let post = at("2026-12-02T00:00:00Z");
        thread_create(&mut stores, post, FORUM, "2");
        ack(&mut stores, FORUM, at("2026-12-04T00:00:00Z"));
        assert_eq!(stores.forum_unread_post_count(GUILD, FORUM, now()), 0);
        stores.dispatch(
            "MESSAGE_CREATE",
            &json!({"id":at("2026-12-05T00:00:00Z").to_string(),"channel_id":post.to_string(),
                "guild_id":"10","type":0,"author":{"id":"2","username":"other"},"content":"reply",
                "timestamp":"2026-12-05T00:00:00+00:00",
                "mentions":[],"mention_roles":[],"mention_everyone":false}),
        );
        assert_eq!(stores.forum_unread_post_count(GUILD, FORUM, now()), 1);
        assert_eq!(stores.forum_unread_post_count(GUILD, TEXT, now()), 0);
    }
}
