//! Accepting a friend request the way module 393426 does it (`maybeConfirmFriendRequestAccept`, used by the friends
//! list, the request notice and the profile's buttons through module 390848).
//!
//! - Someone this client already knows is no stranger is accepted at once with `confirm_stranger_request: true`.
//! - Someone known to be a stranger first gets "Accept friend request?" (module 691464: "This may be someone you
//!   don't know..." with Cancel and Accept); Accept sends the request with `confirm_stranger_request: true`.
//! - Anyone else is accepted with `confirm_stranger_request: false`. When the answer is
//!   `RELATIONSHIP_INVALID_NO_CONFIRMATION` (80013) the person is marked a stranger (`UPDATE_STRANGER_STATUS`) and the
//!   dialog asks; any other success marks them no stranger.
//!
//! `isStranger` of `RelationshipStore` (module 994500) keeps each answer for five minutes. The request itself, its
//! context, captcha and failures are `relationship_write.rs`'s.

use super::Root;
use super::chat_notices::{Alert, AlertButton, Then};
use super::modal::Tone;
use dc_state::Id;
use gpui::Context;
use serde_json::{Value, json};

/// The key of an accept's answer: `friend-accept:{user}`.
pub(super) const KEY_PREFIX: &str = "friend-accept:";

/// `UPDATE_STRANGER_STATUS` keeps its answer this long (`expiry: Date.now() + 3e5`).
const STRANGER_TTL_MS: i64 = 300_000;

/// `addRelationship` of module 49229 for an accept: no `type`, no `from_friend_suggestion`, the confirmation flag.
pub(super) fn accept_body(confirm: bool) -> Value {
    json!({ "confirm_stranger_request": confirm })
}

/// `isStranger` of module 994500: the kept answer, dropped once expired.
pub(super) fn stranger_status(kept: Option<(bool, i64)>, now_ms: i64) -> Option<bool> {
    let (stranger, expiry) = kept?;
    (expiry >= now_ms).then_some(stranger)
}

/// Module 691464 on the dialog of 189213; its Accept sends from the same place.
pub(super) fn stranger_alert(user: Id, location: &'static str) -> Alert {
    Alert {
        id: "friend-request-stranger",
        title: dc_intl::t("eJzSDT").to_owned(),
        subtitle: Some(vec![(dc_intl::t("GB4jUw").to_owned(), false)]),
        content: None,
        buttons: vec![
            AlertButton {
                id: "friend-request-stranger-cancel",
                label: dc_intl::t("ETE/oC").to_owned(),
                tone: Tone::Secondary,
                then: Then::Close,
            },
            AlertButton {
                id: "friend-request-stranger-accept",
                label: dc_intl::t("MMlhsr").to_owned(),
                tone: Tone::Primary,
                then: Then::AcceptStranger { user, location },
            },
        ],
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

impl Root {
    /// `maybeConfirmFriendRequestAccept` of module 393426 for a friend request, from `location` (game friend
    /// requests take their own route and never ask).
    pub(super) fn accept_friend_request(&mut self, user: Id, location: &'static str, cx: &mut Context<Self>) {
        let kept = self.chat_extra.strangers.get(&user).copied();
        match stranger_status(kept, now_ms()) {
            Some(false) => self.send_friend_accept(user, true, location),
            Some(true) => self.chat_extra.alert = Some(stranger_alert(user, location)),
            None => self.send_friend_accept(user, false, location),
        }
        cx.notify();
    }

    /// Accept of module 691464.
    pub(super) fn accept_stranger(&mut self, user: Id, location: &'static str, cx: &mut Context<Self>) {
        self.send_friend_accept(user, true, location);
        cx.notify();
    }

    /// `PUT /users/@me/relationships/{user}`; the request turns into a friend at once (put back if the accept fails or
    /// the server asks for the confirmation).
    fn send_friend_accept(&mut self, user: Id, confirm: bool, location: &'static str) {
        let previous = self.stores.relationships.get(&user).copied();
        let optimistic = previous == Some(super::friends::RELATIONSHIP_INCOMING);
        let tag = self.stores.users.get(&user).map(super::dm_user_tag);
        self.send_relationship_write(
            format!("{KEY_PREFIX}{user}"),
            super::relationship_write::put_write(user, accept_body(confirm), location, optimistic.then_some(previous), tag),
        );
        if optimistic {
            self.stores
                .relationships
                .insert(user, super::friends::RELATIONSHIP_FRIEND);
        }
        self.stores.clear_relationship_request_flags(user);
        self.rebuild_rows();
    }

    /// An accept went through: the person is no stranger.
    pub(super) fn friend_accept_succeeded(&mut self, user: Id) {
        self.chat_extra
            .strangers
            .insert(user, (false, now_ms() + STRANGER_TTL_MS));
    }

    /// An accept answered 80013 (`N` of module 393426): the person is a stranger and the dialog asks (the request is
    /// already put back).
    pub(super) fn friend_accept_needs_confirmation(&mut self, user: Id, location: &'static str) {
        self.chat_extra
            .strangers
            .insert(user, (true, now_ms() + STRANGER_TTL_MS));
        self.chat_extra.alert = Some(stranger_alert(user, location));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_accept_carries_the_confirmation_flag() {
        assert_eq!(
            accept_body(false),
            json!({"confirm_stranger_request": false})
        );
        assert_eq!(accept_body(true), json!({"confirm_stranger_request": true}));
    }

    #[test]
    fn the_stranger_answer_lasts_five_minutes() {
        assert_eq!(stranger_status(None, 10), None);
        assert_eq!(stranger_status(Some((true, 1_000)), 999), Some(true));
        assert_eq!(stranger_status(Some((false, 1_000)), 1_000), Some(false));
        assert_eq!(stranger_status(Some((true, 1_000)), 1_001), None);
    }

    #[test]
    fn the_dialog_offers_cancel_and_accept() {
        let alert = stranger_alert(7, "Friends");
        assert_eq!(alert.title, "Accept friend request?");
        assert_eq!(alert.buttons.len(), 2);
        assert!(matches!(
            alert.buttons[1].then,
            Then::AcceptStranger {
                user: 7,
                location: "Friends"
            }
        ));
    }
}
