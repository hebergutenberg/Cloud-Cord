//! What the gateway brought, in this run, to the channels whose page is kept on disk (`page_shelf`) and not loaded, so
//! a kept page is drawn with all of it or not at all.
//!
//! A message created in such a channel goes in the stores like any other (`receive_message`); an edit, a deletion
//! or a reaction of a message that is not in memory changes nothing there, so it is kept here, at most
//! [`MAX_EVENTS`] events or [`MAX_BYTES`] per channel, and applied over the kept page before its first frame. A
//! channel past those bounds, or one whose events a new session of the gateway may have missed (a second READY), has
//! a gap: its kept page is not drawn and the open waits for the server's page, as with no kept page.
//!
//! A page kept in this run is the channel as it was then: drawn again from disk (after the stores let the channel go)
//! only while no message event of the channel came since. The first one removes its file, so neither this run nor a
//! later one draws it.

use dc_state::{Id, Stores};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Events kept per channel: created messages and changes together.
pub(crate) const MAX_EVENTS: usize = 50;
/// Bytes of changes kept per channel, as their JSON.
pub(crate) const MAX_BYTES: usize = 64 * 1024;

fn id(value: &Value) -> Option<Id> {
    value.as_str().and_then(|id| id.parse().ok())
}

/// One channel's arrivals since READY.
#[derive(Debug, Default)]
pub(crate) struct Tail {
    /// The messages created, still there: each must be in the stores when the page is drawn.
    created: Vec<Id>,
    /// The changes the stores could not apply, in order.
    changes: Vec<(String, Value)>,
    bytes: usize,
    gap: bool,
}

impl Tail {
    fn lose(&mut self) {
        *self = Self {
            gap: true,
            ..Self::default()
        };
    }

    fn full(&self) -> bool {
        self.created.len() + self.changes.len() > MAX_EVENTS || self.bytes > MAX_BYTES
    }
}

#[derive(Debug, Default)]
pub(crate) struct PageTails {
    ready: bool,
    tails: HashMap<Id, Tail>,
    /// Channels whose page was kept in this run.
    kept_now: HashSet<Id>,
    /// Of those, the ones that changed since, whose file has been removed.
    removed: HashSet<Id>,
}

/// The arrivals of a page kept in this run and unchanged since: none.
static UNCHANGED: Tail = Tail {
    created: Vec::new(),
    changes: Vec::new(),
    bytes: 0,
    gap: false,
};

/// What a gateway event asks of the kept pages.
#[derive(Debug, PartialEq)]
pub(crate) enum Noted {
    Nothing,
    /// The page kept of this channel in this run is out of date: its file goes.
    Remove(Id),
}

impl PageTails {
    /// READY: the first starts keeping the arrivals of the `kept` channels; a later one is a new gateway session,
    /// which may have missed some. Returns the channels whose page kept in this run goes for that.
    pub(crate) fn ready(&mut self, kept: impl IntoIterator<Item = Id>) -> Vec<Id> {
        if self.ready {
            for tail in self.tails.values_mut() {
                tail.lose();
            }
            let stale: Vec<Id> = self
                .kept_now
                .iter()
                .copied()
                .filter(|channel| !self.removed.contains(channel))
                .collect();
            self.removed.extend(stale.iter().copied());
            return stale;
        }
        self.ready = true;
        for channel in kept {
            if !self.kept_now.contains(&channel) {
                self.tails.entry(channel).or_default();
            }
        }
        Vec::new()
    }

    /// The newest page of `channel` came, and the stores took it: what the channel takes from now on lives in memory,
    /// and is not kept here. Returns whether the page is the channel as the stores hold it, so that it may be kept;
    /// a message that came while the page was asked for is in memory and not in the page, and the page is not.
    pub(crate) fn kept(&mut self, stores: &Stores, channel: Id, page: &Value) -> bool {
        self.tails.remove(&channel);
        self.kept_now.insert(channel);
        let newest = page_newest(page).unwrap_or(0);
        let newer = stores
            .messages
            .get(&channel)
            .is_some_and(|list| list.iter().any(|message| message.id > newest));
        if newer {
            self.removed.insert(channel);
        } else {
            self.removed.remove(&channel);
        }
        !newer
    }

    /// Notes a gateway event, before the stores take it.
    pub(crate) fn note(&mut self, stores: &Stores, name: &str, data: &Value) -> Noted {
        if !name.starts_with("MESSAGE_") || name == "MESSAGE_ACK" {
            return Noted::Nothing;
        }
        let Some(channel) = id(&data["channel_id"]) else {
            return Noted::Nothing;
        };
        if self.kept_now.contains(&channel) {
            return if self.removed.insert(channel) {
                Noted::Remove(channel)
            } else {
                Noted::Nothing
            };
        }
        let Some(tail) = self.tails.get_mut(&channel) else {
            return Noted::Nothing;
        };
        if tail.gap {
            return Noted::Nothing;
        }
        let in_memory = |message: Id| {
            stores
                .messages
                .get(&channel)
                .is_some_and(|list| list.iter().any(|known| known.id == message))
        };
        let targets: Vec<Id> = match name {
            "MESSAGE_CREATE" => {
                if let Some(message) = id(&data["id"]) {
                    tail.created.push(message);
                }
                Vec::new()
            }
            "MESSAGE_DELETE" => id(&data["id"]).into_iter().collect(),
            "MESSAGE_DELETE_BULK" => data["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(id)
                .collect(),
            "MESSAGE_UPDATE" => id(&data["id"]).into_iter().collect(),
            "MESSAGE_REACTION_ADD"
            | "MESSAGE_REACTION_REMOVE"
            | "MESSAGE_REACTION_ADD_MANY"
            | "MESSAGE_REACTION_REMOVE_ALL"
            | "MESSAGE_REACTION_REMOVE_EMOJI" => id(&data["message_id"]).into_iter().collect(),
            // Polls and the rest of a message not in memory: nothing here applies them.
            _ => {
                if id(&data["message_id"])
                    .or_else(|| id(&data["id"]))
                    .is_some_and(|message| !in_memory(message))
                {
                    tail.lose();
                }
                return Noted::Nothing;
            }
        };
        if name.starts_with("MESSAGE_DELETE") {
            tail.created.retain(|message| !targets.contains(message));
        }
        if !targets.is_empty() && targets.iter().any(|message| !in_memory(*message)) {
            tail.bytes += data.to_string().len();
            tail.changes.push((name.to_owned(), data.clone()));
        }
        if tail.full() {
            tail.lose();
        }
        Noted::Nothing
    }

    /// The arrivals to draw `channel`'s kept page with; `None` when it may not be drawn.
    pub(crate) fn usable(&self, channel: Id) -> Option<&Tail> {
        if !self.ready {
            return None;
        }
        if self.kept_now.contains(&channel) {
            return (!self.removed.contains(&channel)).then_some(&UNCHANGED);
        }
        self.tails.get(&channel).filter(|tail| !tail.gap)
    }
}

/// The newest message the server has said `channel` holds (READY, the guild's channels, a channel update), not moved
/// by the messages created since. `None` when unknown.
pub(crate) fn server_newest(stores: &Stores, channel: Id) -> Option<Id> {
    if let Some(private) = stores
        .private_channels
        .iter()
        .find(|known| known.id == channel)
    {
        return (private.last_message_id > 0).then_some(private.last_message_id);
    }
    stores.guilds.iter().find_map(|guild| {
        guild
            .channels
            .iter()
            .find(|known| known.id == channel)
            .map(|known| known.last_message_id)
            .or_else(|| {
                guild
                    .threads
                    .iter()
                    .find(|known| known.id == channel)
                    .map(|known| known.last_message_id)
            })
            .flatten()
    })
}

/// The newest message id of a page as the server answers it.
pub(crate) fn page_newest(page: &Value) -> Option<Id> {
    page.as_array()?
        .iter()
        .filter_map(|message| id(&message["id"]))
        .max()
}

/// Puts `page` and `tail` in the stores as `channel`'s messages when together they are all the channel holds: the
/// server knew of no message newer than the page, and every message created since is in memory. Otherwise the stores
/// are left as they were and `false` returned.
pub(crate) fn draw(stores: &mut Stores, channel: Id, page: &Value, tail: &Tail) -> bool {
    let (Some(newest), Some(server)) = (page_newest(page), server_newest(stores, channel)) else {
        return false;
    };
    if server > newest {
        return false;
    }
    let before = stores.messages.get(&channel).cloned();
    let window = stores.windows.get(&channel).cloned();
    super::page_shelf::apply_kept_page(stores, channel, page);
    for (name, data) in &tail.changes {
        stores.apply_unseen_message_event(name, data);
    }
    let complete = stores.messages.get(&channel).is_some_and(|list| {
        tail.created
            .iter()
            .all(|created| list.iter().any(|known| known.id == *created))
    });
    if !complete {
        match before {
            Some(list) => {
                stores.messages.insert(channel, list);
            }
            None => {
                stores.messages.remove(&channel);
            }
        }
        match window {
            Some(window) => {
                stores.windows.insert(channel, window);
            }
            None => {
                stores.windows.remove(&channel);
            }
        }
    }
    complete
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DM: Id = 40;

    fn message(id: u64) -> Value {
        json!({
            "id": id.to_string(), "channel_id": DM.to_string(), "content": format!("m{id}"), "type": 0,
            "timestamp": "2026-11-11T12:00:00.000000+00:00",
            "author": {"id": "7", "username": "a", "discriminator": "0"},
        })
    }

    /// A page as the server answers it, newest first.
    fn page(ids: std::ops::RangeInclusive<u64>) -> Value {
        Value::Array(ids.rev().map(message).collect())
    }

    /// The stores after READY with one DM whose newest message the server says is `newest`.
    fn stores(newest: u64) -> Stores {
        let mut stores = Stores::default();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "10", "username": "me", "discriminator": "0"},
                "private_channels": [{"id": DM.to_string(), "type": 1, "recipient_ids": ["7"],
                                      "last_message_id": newest.to_string()}],
                "guilds": [], "users": [{"id": "7", "username": "a", "discriminator": "0"}],
            }),
        );
        stores
    }

    fn ready_tails() -> PageTails {
        let mut tails = PageTails::default();
        assert!(tails.ready([DM]).is_empty());
        tails
    }

    fn arrive(tails: &mut PageTails, stores: &mut Stores, name: &str, data: Value) {
        assert_eq!(tails.note(stores, name, &data), Noted::Nothing);
        stores.dispatch(name, &data);
    }

    fn ids(stores: &Stores) -> Vec<Id> {
        stores.messages[&DM].iter().map(|known| known.id).collect()
    }

    #[test]
    fn a_dm_never_opened_shows_the_message_it_got_in_this_run_with_its_kept_page() {
        let mut stores = stores(105);
        let mut tails = ready_tails();
        arrive(&mut tails, &mut stores, "MESSAGE_CREATE", message(106));
        let tail = tails.usable(DM).expect("kept");
        assert!(draw(&mut stores, DM, &page(101..=105), tail));
        assert_eq!(ids(&stores), vec![101, 102, 103, 104, 105, 106]);
        assert!(!stores.window(DM).ready, "the open still asks the server");
    }

    #[test]
    fn a_page_older_than_what_the_server_knew_at_ready_is_not_drawn() {
        // Message 106 came while the app was closed: the kept page stops at 105.
        let mut stores = stores(106);
        let tails = ready_tails();
        assert!(!draw(
            &mut stores,
            DM,
            &page(101..=105),
            tails.usable(DM).unwrap()
        ));
        assert!(stores.messages.get(&DM).is_none_or(Vec::is_empty));
        assert!(server_newest(&stores, DM) == Some(106));
    }

    #[test]
    fn edits_deletions_and_reactions_of_kept_messages_are_on_the_first_frame() {
        let mut stores = stores(105);
        let mut tails = ready_tails();
        arrive(
            &mut tails,
            &mut stores,
            "MESSAGE_UPDATE",
            json!({"id": "104", "channel_id": DM.to_string(), "content": "edited",
                   "edited_timestamp": "2026-11-11T12:05:00.000000+00:00"}),
        );
        arrive(
            &mut tails,
            &mut stores,
            "MESSAGE_DELETE",
            json!({"id": "103", "channel_id": DM.to_string()}),
        );
        let react = json!({"channel_id": DM.to_string(), "message_id": "105", "user_id": "7",
                           "emoji": {"name": "a", "id": null}});
        arrive(&mut tails, &mut stores, "MESSAGE_REACTION_ADD", react);
        // A message created and reacted to in this run is in memory: the stores took the reaction already.
        arrive(&mut tails, &mut stores, "MESSAGE_CREATE", message(106));
        let on_new = json!({"channel_id": DM.to_string(), "message_id": "106", "user_id": "7",
                            "emoji": {"name": "b", "id": null}});
        arrive(&mut tails, &mut stores, "MESSAGE_REACTION_ADD", on_new);
        assert!(draw(
            &mut stores,
            DM,
            &page(101..=105),
            tails.usable(DM).unwrap()
        ));
        assert_eq!(ids(&stores), vec![101, 102, 104, 105, 106]);
        let list = &stores.messages[&DM];
        assert_eq!(list[2].content, "edited");
        assert_eq!(list[3].reactions.len(), 1);
        assert_eq!(
            (list[4].reactions.len(), list[4].reactions[0].count),
            (1, 1)
        );
    }

    #[test]
    fn a_message_created_then_deleted_leaves_no_gap() {
        let mut stores = stores(105);
        let mut tails = ready_tails();
        arrive(&mut tails, &mut stores, "MESSAGE_CREATE", message(106));
        arrive(
            &mut tails,
            &mut stores,
            "MESSAGE_DELETE",
            json!({"id": "106", "channel_id": DM.to_string()}),
        );
        assert!(draw(
            &mut stores,
            DM,
            &page(101..=105),
            tails.usable(DM).unwrap()
        ));
        assert_eq!(ids(&stores), vec![101, 102, 103, 104, 105]);
    }

    #[test]
    fn a_created_message_gone_from_memory_keeps_the_page_off_screen() {
        let mut stores = stores(105);
        let mut tails = ready_tails();
        arrive(&mut tails, &mut stores, "MESSAGE_CREATE", message(106));
        arrive(&mut tails, &mut stores, "MESSAGE_CREATE", message(107));
        // Trimmed away, as a budget or the window's bound would.
        stores
            .messages
            .get_mut(&DM)
            .unwrap()
            .retain(|known| known.id != 106);
        assert!(!draw(
            &mut stores,
            DM,
            &page(101..=105),
            tails.usable(DM).unwrap()
        ));
        assert_eq!(ids(&stores), vec![107], "the stores are as they were");
    }

    #[test]
    fn too_many_arrivals_or_a_second_ready_leave_a_gap() {
        let mut stores = stores(105);
        let mut tails = ready_tails();
        for at in 0..=MAX_EVENTS as u64 {
            arrive(&mut tails, &mut stores, "MESSAGE_CREATE", message(200 + at));
        }
        assert!(tails.usable(DM).is_none());
        let mut tails = ready_tails();
        let edit =
            json!({"id": "104", "channel_id": DM.to_string(), "content": "x".repeat(MAX_BYTES)});
        arrive(&mut tails, &mut stores, "MESSAGE_UPDATE", edit);
        assert!(tails.usable(DM).is_none());
        let mut tails = ready_tails();
        assert!(tails.usable(DM).is_some());
        tails.ready([DM]);
        assert!(tails.usable(DM).is_none());
        // A poll vote on a kept message: nothing here applies it.
        let mut tails = ready_tails();
        arrive(
            &mut tails,
            &mut stores,
            "MESSAGE_POLL_VOTE_ADD",
            json!({"channel_id": DM.to_string(), "message_id": "104", "user_id": "7", "answer_id": 1}),
        );
        assert!(tails.usable(DM).is_none());
    }

    #[test]
    fn a_page_kept_in_this_run_is_drawn_again_until_its_channel_changes() {
        let mut stores = stores(105);
        let mut tails = ready_tails();
        let kept_page = page(101..=105);
        stores.load_messages(DM, &kept_page);
        assert!(tails.kept(&stores, DM, &kept_page));
        // The stores let the channel go; opening it again draws the page at once.
        stores.clear_messages(DM);
        let tail = tails.usable(DM).expect("unchanged since kept");
        assert!(draw(&mut stores, DM, &kept_page, tail));
        assert_eq!(ids(&stores), vec![101, 102, 103, 104, 105]);
        let create = message(106);
        assert_eq!(
            tails.note(&stores, "MESSAGE_CREATE", &create),
            Noted::Remove(DM)
        );
        stores.dispatch("MESSAGE_CREATE", &create);
        assert_eq!(
            tails.note(&stores, "MESSAGE_CREATE", &message(107)),
            Noted::Nothing
        );
        assert!(tails.usable(DM).is_none());
        // A message that came while the page was asked for is in memory and not in the page.
        assert!(!tails.kept(&stores, DM, &kept_page));
        assert!(tails.usable(DM).is_none());
        assert!(tails.kept(&stores, DM, &page(101..=106)));
        assert!(tails.usable(DM).is_some());
        // A new gateway session may have missed some of its changes.
        assert_eq!(tails.ready([DM]), vec![DM]);
        assert!(tails.usable(DM).is_none());
        assert!(tails.ready([DM]).is_empty());
        // Another channel's events, or ones before READY, are not kept.
        let mut fresh = PageTails::default();
        fresh.note(&stores, "MESSAGE_CREATE", &message(108));
        fresh.ready([DM]);
        assert!(fresh.usable(DM).unwrap().created.is_empty());
    }
}
