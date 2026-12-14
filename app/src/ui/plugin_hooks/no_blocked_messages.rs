//! NoBlockedMessages (Vencord `src/plugins/noBlockedMessages`, as Equicord carries it, GPL-3.0-or-later): messages of
//! blocked (and, with `alsoHideIgnoredUsers`, ignored) people leave the chat instead of folding into "N blocked
//! messages". Not part of the pinned client.
//!
//! `isSuppressed`: the author, the person who ran the command a reply answers (`interaction.user`), or the author of
//! the message a bot's reply points to (a prefix command) is blocked, or ignored with `alsoHideIgnoredUsers`. `hide`
//! is `keepSuppressedMessage`: with `defaultHideUsers` every such message is hidden but those of `overrideUsers`
//! (which fold as the client does); without it they fold and those of `overrideUsers` are hidden.
//! `hideBlockedUserReplies` applies the same to a reply to such a message. AutoMod's messages (type 24) stay with
//! `allowAutoModMessages`. `filterStream` drops the hidden messages and any date or "new" divider left last;
//! `disableNotification` drops a new message (`MESSAGE_CREATE` in the MessageStore and ReadStateStore) that is hidden,
//! or suppressed with `disableNotifications`, so it neither shows nor counts as unread.
//!
//! A message BlockKeywords blocks with `ignoreBlockedMessages` counts as one by a blocked author (`blockedContent`).
//!
//! GAP: the thread starter message's regrouping.

use super::super::Root;
use crate::plugins::State;
use dc_state::{Id, Message};
use serde_json::Value;
use std::collections::HashSet;

const ID: &str = "NoBlockedMessages";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    hide_ignored: bool,
    disable_notifications: bool,
    allow_automod: bool,
    hide_replies: bool,
    default_hide: bool,
    overrides: Vec<String>,
}

impl Settings {
    pub(super) fn read(state: &State) -> Option<Self> {
        if !state.is_on(ID) {
            return None;
        }
        let flag = |key| state.value(ID, key) == Value::Bool(true);
        Some(Self {
            hide_ignored: flag("alsoHideIgnoredUsers"),
            disable_notifications: flag("disableNotifications"),
            allow_automod: flag("allowAutoModMessages"),
            hide_replies: flag("hideBlockedUserReplies"),
            default_hide: flag("defaultHideUsers"),
            overrides: state
                .value(ID, "overrideUsers")
                .as_str()
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect(),
        })
    }

    /// `keepSuppressedMessage`: true folds the message, false hides it.
    fn keep(&self, user: Id) -> bool {
        let listed = self.overrides.contains(&user.to_string());
        if self.default_hide { listed } else { !listed }
    }
}

/// A person a message involves and how this account relates to them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Person {
    pub id: Id,
    pub blocked: bool,
    pub ignored: bool,
}

/// What `isSuppressed` reads of one message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    pub author: Person,
    pub interaction: Option<Person>,
    pub prefix_command: Option<Person>,
}

/// `isSuppressed`: `(suppressed, hide)`.
pub(super) fn suppressed(settings: &Settings, facts: &Facts) -> (bool, bool) {
    let bad = |person: &Person| person.blocked || (person.ignored && settings.hide_ignored);
    let suppressed = bad(&facts.author)
        || facts.interaction.as_ref().is_some_and(bad)
        || facts.prefix_command.as_ref().is_some_and(bad);
    let hide = !settings.keep(facts.author.id)
        || facts
            .interaction
            .is_some_and(|person| !settings.keep(person.id))
        || facts
            .prefix_command
            .is_some_and(|person| !settings.keep(person.id));
    (suppressed, hide)
}

/// `shouldKeepMessage`: `(visible, suppressed)`; `reply` is the replied message's facts with `hideBlockedUserReplies`.
pub(super) fn should_keep(
    settings: &Settings,
    kind: u64,
    facts: &Facts,
    reply: Option<&Facts>,
) -> (bool, bool) {
    let (is, hide) = suppressed(settings, facts);
    if kind == 24 && settings.allow_automod {
        return (true, is);
    }
    if is {
        return (!hide, true);
    }
    if settings.hide_replies
        && let Some(reply) = reply
    {
        let (is, hide) = suppressed(settings, reply);
        if is {
            return (!hide, true);
        }
    }
    (true, false)
}

/// `disableNotification`: a new message is dropped.
pub(super) fn drops(settings: &Settings, keep: (bool, bool)) -> bool {
    !keep.0 || (keep.1 && settings.disable_notifications)
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(Settings::read)
}

/// The plugin is on (the message list then filters and drops trailing dividers).
pub(in crate::ui) fn on() -> bool {
    current().is_some()
}

impl Root {
    fn blocked_and_ignored(&self) -> (HashSet<Id>, HashSet<Id>) {
        let blocked = self
            .stores
            .relationships
            .iter()
            .filter(|(_, kind)| **kind == 2)
            .map(|(user, _)| *user)
            .collect();
        let ignored = self.stores.ignored.iter().copied().collect();
        (blocked, ignored)
    }

    fn known_message(&self, channel: Id, id: Id) -> Option<&Message> {
        self.stores
            .messages
            .get(&channel)
            .and_then(|list| list.iter().find(|known| known.id == id))
    }

    fn no_blocked_facts(&self, message: &Message, sets: &(HashSet<Id>, HashSet<Id>)) -> WithReply {
        let person = |id: Id| Person {
            id,
            blocked: sets.0.contains(&id),
            ignored: sets.1.contains(&id),
        };
        let referenced = |message: &Message| {
            message
                .referenced
                .as_deref()
                .map(|known| known.author.id)
                .or_else(|| {
                    let id = message.reference_id?;
                    let channel = message.reference_channel_id.unwrap_or(message.channel_id);
                    self.known_message(channel, id).map(|known| known.author.id)
                })
        };
        let mut author = person(message.author.id);
        author.blocked |= super::block_keywords::suppresses(message);
        Facts {
            author,
            interaction: message
                .extra
                .interaction
                .as_ref()
                .map(|(_, user)| person(user.id)),
            prefix_command: message
                .author
                .bot
                .then(|| {
                    let id = message.reference_id?;
                    let channel = message.reference_channel_id.unwrap_or(message.channel_id);
                    self.known_message(channel, id)
                        .map(|known| person(known.author.id))
                })
                .flatten(),
        }
        .with_reply(referenced(message).map(person))
    }

    /// `filterStream` for one message: false when the plugin hides it.
    pub(in crate::ui) fn no_blocked_messages_shows(&self, message: &Message) -> bool {
        let Some(settings) = current() else {
            return true;
        };
        let sets = self.blocked_and_ignored();
        let (facts, reply) = self.no_blocked_facts(message, &sets).split();
        should_keep(&settings, message.kind, &facts, reply.as_ref()).0
    }

    /// The interceptor for `MESSAGE_CREATE`: true drops the event (`disableNotification`).
    pub(in crate::ui) fn no_blocked_messages_drops(&self, name: &str, data: &Value) -> bool {
        if name != "MESSAGE_CREATE" {
            return false;
        }
        let Some(settings) = current() else {
            return false;
        };
        let Some(message) = Message::from_value(data) else {
            return false;
        };
        let sets = self.blocked_and_ignored();
        let (facts, reply) = self.no_blocked_facts(&message, &sets).split();
        drops(
            &settings,
            should_keep(&settings, message.kind, &facts, reply.as_ref()),
        )
    }
}

/// Facts with the replied message's author, for `isReplyToSuppressed`.
pub(super) struct WithReply(Facts, Option<Person>);

impl Facts {
    fn with_reply(self, reply: Option<Person>) -> WithReply {
        WithReply(self, reply)
    }
}

impl WithReply {
    fn split(self) -> (Facts, Option<Facts>) {
        let reply = self.1.map(|author| Facts {
            author,
            ..Facts::default()
        });
        (self.0, reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn on(change: impl FnOnce(&mut State)) -> Settings {
        let mut state = State::default();
        state.set_enabled(ID, true);
        change(&mut state);
        Settings::read(&state).unwrap()
    }

    fn blocked(id: Id) -> Person {
        Person {
            id,
            blocked: true,
            ignored: false,
        }
    }

    fn ignored(id: Id) -> Person {
        Person {
            id,
            blocked: false,
            ignored: true,
        }
    }

    fn by(author: Person) -> Facts {
        Facts {
            author,
            ..Facts::default()
        }
    }

    #[test]
    fn blocked_and_ignored_messages_are_hidden_but_the_overrides_fold() {
        assert!(Settings::read(&State::default()).is_none());
        let plain = on(|_| {});
        assert_eq!(should_keep(&plain, 0, &by(blocked(5)), None), (false, true));
        assert_eq!(should_keep(&plain, 0, &by(ignored(5)), None), (false, true));
        assert_eq!(
            should_keep(
                &plain,
                0,
                &by(Person {
                    id: 5,
                    ..Person::default()
                }),
                None
            ),
            (true, false)
        );
        let shown_ignored = on(|state| {
            state.set_value(ID, "alsoHideIgnoredUsers", &json!(false));
        });
        assert_eq!(
            should_keep(&shown_ignored, 0, &by(ignored(5)), None),
            (true, false)
        );
        let overridden = on(|state| {
            state.set_value(ID, "overrideUsers", &json!("5, 6"));
        });
        assert_eq!(
            should_keep(&overridden, 0, &by(blocked(5)), None),
            (true, true)
        );
        let collapse = on(|state| {
            state.set_value(ID, "defaultHideUsers", &json!(false));
            state.set_value(ID, "overrideUsers", &json!("6"));
        });
        assert_eq!(
            should_keep(&collapse, 0, &by(blocked(5)), None),
            (true, true)
        );
        assert_eq!(
            should_keep(&collapse, 0, &by(blocked(6)), None),
            (false, true)
        );
    }

    #[test]
    fn commands_automod_and_replies_follow_their_settings() {
        let plain = on(|_| {});
        let command = Facts {
            author: Person {
                id: 9,
                ..Person::default()
            },
            interaction: Some(blocked(5)),
            prefix_command: None,
        };
        assert_eq!(should_keep(&plain, 0, &command, None), (false, true));
        assert_eq!(should_keep(&plain, 24, &by(blocked(5)), None), (true, true));
        let reply = by(blocked(5));
        let mine = by(Person {
            id: 1,
            ..Person::default()
        });
        assert_eq!(should_keep(&plain, 19, &mine, Some(&reply)), (true, false));
        let replies = on(|state| {
            state.set_value(ID, "hideBlockedUserReplies", &json!(true));
        });
        assert_eq!(
            should_keep(&replies, 19, &mine, Some(&reply)),
            (false, true)
        );
        assert!(drops(&plain, (false, true)));
        assert!(!drops(&plain, (true, true)));
        let quiet = on(|state| {
            state.set_value(ID, "disableNotifications", &json!(true));
        });
        assert!(drops(&quiet, (true, true)));
    }
}
