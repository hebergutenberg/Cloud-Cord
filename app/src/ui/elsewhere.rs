//! A message that arrives in a server other than the open one shows in one place: that server's unread mark and
//! mention badge in the server rail. This decides what such a message leaves to draw again, from what it changed:
//! nothing when the rail already shows the server as it is now, the rail alone when its mark or badge changed, and
//! the whole window whenever the message did anything else that a view could show.

use super::{Root, regions};
use dc_state::{Id, Stores, unread};
use serde_json::Value;

/// What of the window an event leaves to draw again.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Redraw {
    /// Everything, as a notify of the main view does.
    All,
    /// The main view's own drawing and these regions.
    Regions(Vec<regions::Kind>),
    /// Nothing: no frame.
    Nothing,
}

/// Everything a message outside the open server can change that a view shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shown {
    /// The server's unread mark and mention counts.
    pub counts: unread::Counts,
    /// `Stores::users_revision` and `GuildMembers::revision`: the author, the mentioned and the author's member.
    pub users: u64,
    pub members: u64,
    /// `plugins::acted`: a plugin whose gate answered yes may have drawn or kept something.
    pub plugins: u64,
    /// The urgent-message dialog.
    pub urgent: bool,
}

/// A message that may leave the window as it is, and what the window showed before the stores took it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Elsewhere {
    pub guild: Id,
    pub before: Shown,
}

/// The server and channel of a message that only its server's mark in the rail can show: a message of someone
/// else in a channel (not a thread or post, whose counts the forum and the thread lists show) of a known server
/// other than `open_guild`.
pub(super) fn server_message(
    stores: &Stores,
    data: &Value,
    open_guild: Option<Id>,
) -> Option<(Id, Id)> {
    let id = |value: &Value| value.as_str().and_then(|id| id.parse::<Id>().ok());
    let guild = id(&data["guild_id"])?;
    let channel = id(&data["channel_id"])?;
    let author = id(&data["author"]["id"])?;
    let me = stores.current_user.as_ref().map(|user| user.id)?;
    if Some(guild) == open_guild || author == me || data["state"].as_str() == Some("SENDING") {
        return None;
    }
    stores
        .guild(guild)?
        .channels
        .iter()
        .any(|known| known.id == channel)
        .then_some((guild, channel))
}

/// The server's counts as the rail shows them.
pub(super) fn counts(stores: &Stores, guild: Id) -> Option<unread::Counts> {
    let guild = stores.guild(guild)?;
    Some(unread::guild_counts(stores, guild, chrono::Utc::now()))
}

/// What is left to draw after the message: `announced` is a notification, sound or flash of it.
pub(super) fn redraw(before: Shown, after: Shown, announced: bool) -> Redraw {
    let rail_only = Shown {
        counts: before.counts,
        ..after
    };
    if announced || rail_only != before {
        why(if announced {
            "message_announced"
        } else if after.users != before.users {
            "message_user"
        } else if after.members != before.members {
            "message_member"
        } else if after.plugins != before.plugins {
            "message_plugin"
        } else {
            "message_urgent"
        });
        Redraw::All
    } else if after.counts != before.counts {
        why("message_rail");
        Redraw::Regions(vec![regions::Kind::Rail])
    } else {
        why("message_nothing");
        Redraw::Nothing
    }
}

/// Counts why an event drew what it drew, for `perf ticks` of a capture build.
pub(super) fn why(_name: &'static str) {
    #[cfg(feature = "capture")]
    crate::perf::tally(_name);
}

/// What a member list update of a server that is not open can change outside that server's own member list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListShown {
    /// `Stores::users_revision` and `GuildMembers::revision`.
    pub users: u64,
    pub members: u64,
    /// The server's member and online counts, which cards of the server show.
    pub counts: (Option<u64>, Option<u64>),
}

/// A member list update of a server that is not open: who reads the presences it carries
/// (`PresenceStore::asked_by`), and what showed before the stores took it.
#[derive(Clone, Copy, Debug)]
pub(super) struct ListElsewhere {
    pub guild: Id,
    pub readers: u32,
    pub before: ListShown,
}

/// The readers of every presence a member list update carries.
pub(super) fn list_presence_readers(stores: &Stores, data: &Value) -> u32 {
    let mut readers = 0;
    for op in data["ops"].as_array().into_iter().flatten() {
        let items = op["items"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(std::iter::once(&op["item"]));
        for item in items {
            let member = &item["member"];
            if member.get("presence").is_some()
                && let Some(user) = member["user"]["id"]
                    .as_str()
                    .and_then(|id| id.parse::<Id>().ok())
            {
                readers |= stores.presence.asked_by(user);
            }
        }
    }
    readers
}

pub(super) fn list_shown(stores: &Stores, guild: Id) -> ListShown {
    ListShown {
        users: stores.users_revision(),
        members: stores.members.revision(),
        counts: (
            stores.member_counts.get_member_count(guild),
            stores.member_counts.get_online_count(guild),
        ),
    }
}

/// What is left to draw after the update: the regions that read its presences, under the main view's own drawing;
/// everything when a user, a member or the server's counts changed, since any view may show those.
pub(super) fn list_redraw(readers: u32, before: ListShown, after: ListShown) -> Redraw {
    if before != after || readers & dc_state::presence::ANY_READER != 0 {
        why(if before.users != after.users {
            "list_user"
        } else if before.members != after.members {
            "list_member"
        } else if before.counts != after.counts {
            "list_counts"
        } else {
            "list_presence_anywhere"
        });
        return Redraw::All;
    }
    why(if readers == 0 {
        "list_main"
    } else {
        "list_regions"
    });
    Redraw::Regions(regions::kinds_of(readers))
}

impl Root {
    /// Before the stores take `GUILD_MEMBER_LIST_UPDATE`: whether it is the list of a server that is not open.
    /// That server's member list is not on screen; the main view draws again in any case, and with it whatever
    /// dialog lists the server's members.
    pub(super) fn member_list_elsewhere(&self, name: &str, data: &Value) -> Option<ListElsewhere> {
        if name != "GUILD_MEMBER_LIST_UPDATE" {
            return None;
        }
        #[cfg(feature = "capture")]
        if crate::perf::legacy("lists") {
            return None;
        }
        let guild = data["guild_id"]
            .as_str()
            .and_then(|id| id.parse::<Id>().ok())?;
        // A settings screen of any server lists that server's members.
        if Some(guild) == self.guild
            || self.server_settings.is_some()
            || self.channel_settings.is_some()
        {
            why("list_here");
            return None;
        }
        Some(ListElsewhere {
            guild,
            readers: list_presence_readers(&self.stores, data),
            before: list_shown(&self.stores, guild),
        })
    }

    /// After the stores took the update.
    pub(super) fn member_list_elsewhere_redraw(&self, list: &ListElsewhere) -> Redraw {
        list_redraw(
            list.readers,
            list.before,
            list_shown(&self.stores, list.guild),
        )
    }

    fn shown_elsewhere(&self, guild: Id, plugins: u64) -> Option<Shown> {
        Some(Shown {
            counts: counts(&self.stores, guild)?,
            users: self.stores.users_revision(),
            members: self.stores.members.revision(),
            plugins,
            urgent: self.chat_extra.urgent_shown,
        })
    }

    /// Before the stores take `MESSAGE_CREATE`: whether it is a message that only the rail can show, and what the
    /// window shows now, `plugins_acted` being `plugins::acted` before the event's first hook. `None` draws everything
    /// again, as every other event does.
    pub(super) fn message_elsewhere(
        &self,
        name: &str,
        data: &Value,
        plugins_acted: u64,
    ) -> Option<Elsewhere> {
        if name != "MESSAGE_CREATE" {
            return None;
        }
        #[cfg(feature = "capture")]
        if crate::perf::legacy("elsewhere") {
            return None;
        }
        let Some((guild, channel)) = server_message(&self.stores, data, self.guild) else {
            why("message_here");
            return None;
        };
        // The Favorites list holds channels of any server, and the inbox lists unread messages of all of them.
        if self.in_favorites() || self.inbox.is_some() {
            why("message_listed");
            return None;
        }
        // The reply to a command of this client settles the command's row.
        if data["nonce"].as_str().is_some_and(|nonce| {
            self.interaction_ui.locals.contains_key(nonce)
                || self.stores.interactions.get(nonce).is_some()
        }) {
            why("message_command");
            return None;
        }
        // A channel shown beside the open one (a thread split, a docked chat, a thread card) draws its messages.
        if self.pinned_channel_set().contains(&channel) {
            why("message_shown");
            return None;
        }
        // The message ends its author's typing notice where one shows.
        let author = data["author"]["id"]
            .as_str()
            .and_then(|id| id.parse::<Id>().ok());
        if self.stores.typing_was_asked(channel)
            && self
                .stores
                .typing
                .get(&channel)
                .is_some_and(|typing| typing.iter().any(|(user, _)| Some(*user) == author))
        {
            why("message_typing");
            return None;
        }
        let Some(before) = self.shown_elsewhere(guild, plugins_acted) else {
            why("message_uncounted");
            return None;
        };
        Some(Elsewhere { guild, before })
    }

    /// After the stores and every hook took the message.
    pub(super) fn message_elsewhere_redraw(
        &self,
        elsewhere: &Elsewhere,
        announced: bool,
    ) -> Redraw {
        match self.shown_elsewhere(elsewhere.guild, crate::plugins::acted()) {
            Some(after) => redraw(elsewhere.before, after, announced),
            None => {
                why("message_uncounted");
                Redraw::All
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_member_list_of_another_server_redraws_who_reads_its_presences() {
        let mut stores = stores();
        let update = |status: &str, online: u64| {
            json!({
                "guild_id": "100", "id": "everyone", "member_count": 9, "online_count": online,
                "groups": [{"id": "online", "count": online}],
                "ops": [{"op": "UPDATE", "index": 1, "item": {"member": {
                    "user": {"id": "7", "username": "user7"}, "roles": [],
                    "presence": {"user": {"id": "7"}, "status": status, "activities": []},
                }}}],
            })
        };
        stores.dispatch("GUILD_MEMBER_LIST_UPDATE", &update("online", 3));
        // Nobody asked for the member's presence and nothing else changed: the main view alone.
        let before = list_shown(&stores, 100);
        let readers = list_presence_readers(&stores, &update("idle", 3));
        assert_eq!(readers, 0);
        stores.dispatch("GUILD_MEMBER_LIST_UPDATE", &update("idle", 3));
        let after = list_shown(&stores, 100);
        assert_eq!(list_redraw(readers, before, after), Redraw::Regions(vec![]));

        // The DM list read it: that region.
        {
            let _sidebar = dc_state::presence::reading(regions::reader_bit(regions::Kind::Sidebar));
            stores.presence.get(7, None);
        }
        let readers = list_presence_readers(&stores, &update("dnd", 3));
        stores.dispatch("GUILD_MEMBER_LIST_UPDATE", &update("dnd", 3));
        assert_eq!(
            list_redraw(readers, after, list_shown(&stores, 100)),
            Redraw::Regions(vec![regions::Kind::Sidebar])
        );

        // The server's counts changed, which cards of the server show anywhere: everything.
        stores.dispatch("GUILD_MEMBER_LIST_UPDATE", &update("dnd", 4));
        let changed = list_shown(&stores, 100);
        assert_eq!(list_redraw(readers, after, changed), Redraw::All);

        // A reader that named no region, or a changed user: everything.
        stores.presence.get(7, None);
        let readers = list_presence_readers(&stores, &update("dnd", 4));
        assert_eq!(list_redraw(readers, changed, changed), Redraw::All);
        let renamed = json!({
            "guild_id": "100", "id": "everyone",
            "ops": [{"op": "UPDATE", "index": 1, "item": {"member": {
                "user": {"id": "7", "username": "renamed"}, "roles": [],
            }}}],
        });
        stores.dispatch("GUILD_MEMBER_LIST_UPDATE", &renamed);
        assert_eq!(
            list_redraw(0, changed, list_shown(&stores, 100)),
            Redraw::All
        );
    }

    fn stores() -> Stores {
        let mut stores = Stores::default();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "1", "username": "me"},
                "guilds": [
                    {"id": "100", "properties": {"id": "100", "name": "a"}, "joined_at": "2020-01-01T00:00:00Z",
                     "channels": [{"id": "101", "type": 0, "name": "general"}],
                     "threads": [{"id": "150", "type": 11, "parent_id": "101", "name": "t"}],
                     "roles": [{"id": "100", "name": "@everyone", "permissions": "1024"}]},
                    {"id": "200", "properties": {"id": "200", "name": "b"}, "joined_at": "2020-01-01T00:00:00Z",
                     "channels": [{"id": "201", "type": 0, "name": "general"}],
                     "roles": [{"id": "200", "name": "@everyone", "permissions": "1024"}]}
                ],
                "read_state": {"entries": []},
            }),
        );
        stores
    }

    fn message(id: u64, channel: &str, guild: &str, author: &str) -> Value {
        json!({
            "id": id.to_string(), "channel_id": channel, "guild_id": guild, "type": 0, "content": "hi",
            "timestamp": "2026-01-01T00:00:00Z",
            "author": {"id": author, "username": format!("user{author}")},
            "member": {"roles": []}, "mentions": [],
        })
    }

    fn shown(stores: &Stores, guild: Id) -> Shown {
        Shown {
            counts: counts(stores, guild).unwrap(),
            users: stores.users_revision(),
            members: stores.members.revision(),
            plugins: 0,
            urgent: false,
        }
    }

    #[test]
    fn only_a_message_of_someone_else_in_a_channel_of_another_server_can_leave_the_window_alone() {
        let stores = stores();
        let other = message(1 << 40, "101", "100", "7");
        assert_eq!(server_message(&stores, &other, Some(200)), Some((100, 101)));
        assert_eq!(server_message(&stores, &other, None), Some((100, 101)));
        // The open server's channel list shows it.
        assert_eq!(server_message(&stores, &other, Some(100)), None);
        // This account's own message from another device.
        assert_eq!(
            server_message(&stores, &message(1 << 40, "101", "100", "1"), Some(200)),
            None
        );
        // A thread's message count shows in thread lists.
        assert_eq!(
            server_message(&stores, &message(1 << 40, "150", "100", "7"), Some(200)),
            None
        );
        // A direct message orders the DM list.
        let mut direct = message(1 << 40, "900", "100", "7");
        direct.as_object_mut().unwrap().remove("guild_id");
        assert_eq!(server_message(&stores, &direct, Some(200)), None);
    }

    #[test]
    fn a_message_elsewhere_draws_the_rail_once_and_then_nothing() {
        let mut stores = stores();
        let first = 1u64 << 60;
        // The first message from an author something showed as unknown adds the author: everything is drawn.
        assert!(stores.users.get(&7).is_none());
        let before = shown(&stores, 100);
        stores.dispatch("MESSAGE_CREATE", &message(first, "101", "100", "7"));
        let after = shown(&stores, 100);
        assert_eq!(redraw(before, after, false), Redraw::All);
        assert!(after.counts.unread);

        // Read it, then the same author writes again: only the server's unread mark changes.
        stores.dispatch(
            "MESSAGE_ACK",
            &json!({"channel_id": "101", "message_id": first.to_string()}),
        );
        let before = shown(&stores, 100);
        assert!(!before.counts.unread);
        stores.dispatch("MESSAGE_CREATE", &message(first + 1, "101", "100", "7"));
        let after = shown(&stores, 100);
        assert_eq!(
            redraw(before, after, false),
            Redraw::Regions(vec![regions::Kind::Rail])
        );

        // One more in the server that is unread already: nothing on screen changes.
        let before = after;
        stores.dispatch("MESSAGE_CREATE", &message(first + 2, "101", "100", "7"));
        let after = shown(&stores, 100);
        assert_eq!(redraw(before, after, false), Redraw::Nothing);
        // ... unless it was announced, or a plugin acted on it.
        assert_eq!(redraw(before, after, true), Redraw::All);
        assert_eq!(
            redraw(
                before,
                Shown {
                    plugins: 1,
                    ..after
                },
                false
            ),
            Redraw::All
        );
    }
}
