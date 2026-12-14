//! Friend requests and accepts as module 49229 sends them, and what their answers show.
//!
//! - Add Friend (module 237309 on module 596339's page): `POST /users/@me/relationships`
//!   `{username, discriminator, note}` (`discriminator` is `parseInt` of what follows `#`, `null` without one; `note`
//!   left out when empty), after the username check of module 395422 `Ty` and the 120 character note limit.
//! - A request to someone known (`addRelationship`): `PUT /users/@me/relationships/{id}` with `{}`; an accept (module
//!   393426) adds `confirm_stranger_request`.
//! - Every one carries `X-Context-Properties`, the base64 JSON `{location}` of the place it was made (module 620632
//!   `context`): the strings of [`location`].
//! - A 400 with `captcha_key` opens the captcha modal and sends the same request again with the solved token
//!   (`interceptResponse` of module 596339); closing the modal unsolved fails the request.
//! - A failure goes through `R` of module 49229: "WAY TOO SPICY" for a 429, the claim prompt for an unverified
//!   account, the limited access modal for a quarantined one, nothing for limited access (the request interceptor
//!   shows it) or for 80013 (the accept asks instead), and "Friend request failed" with module 395422 `vU`'s reason
//!   for anything else. Add Friend also shows that reason under its field.

use super::Root;
use super::chat_notices::{Alert, Then};
use super::friends::{
    FRIEND_REQUEST_KEY, FriendRequestError, RELATIONSHIP_FRIEND, RELATIONSHIP_INCOMING,
    RELATIONSHIP_OUTGOING,
};
use super::rest_captcha::{CaptchaContext, PendingRestRequest};
use crate::net::Request;
use dc_auth::CaptchaChallenge;
use dc_state::Id;
use gpui::Context;
use serde_json::{Value, json};

/// The `location` each place sends in its context.
pub(super) mod location {
    /// The Add Friend page (module 596339).
    pub const ADD_FRIEND: &str = "Add Friend";
    /// The default `location` of module 803664's "Add Friend" item, which every user context menu uses.
    pub const CONTEXT_MENU: &str = "ContextMenu";
    /// `USER_PROFILE_POPOUT` of module 793574: the popout's `newestAnalyticsLocation` (modules 348434, 193738).
    pub const USER_PROFILE_POPOUT: &str = "user profile popout";
    /// `USER_PROFILE_MODAL_V2`: the full profile's (module 927071 `tG`).
    pub const USER_PROFILE_MODAL_V2: &str = "user profile modal v2";
    /// `USER_PROFILE_SIDEBAR`: the DM profile panel's (module 289287).
    pub const USER_PROFILE_SIDEBAR: &str = "user profile sidebar";
    /// `liQ.DM_CHANNEL` of module 652215: the DM's own buttons (module 891522).
    pub const DM_CHANNEL: &str = "DM Channel";
    /// The "not friends" prompt of a call (module 387755).
    pub const CALL: &str = "Call";
    /// The Friends list's pending rows (module 596339 `Am`).
    pub const FRIENDS: &str = "Friends";
    /// The title bar Friends popout (module 824042).
    pub const FRIENDS_POPOUT: &str = "friends-popout";

    /// The place of a profile button by its anchor probe: the full profile's, the popout's, or the DM panel's.
    pub fn profile(anchor: &str) -> &'static str {
        if anchor.starts_with("full-profile") {
            USER_PROFILE_MODAL_V2
        } else if anchor.starts_with("popout") {
            USER_PROFILE_POPOUT
        } else {
            USER_PROFILE_SIDEBAR
        }
    }
}

/// The key of a `PUT` request to someone: `friend-add:{user}`.
pub(super) const ADD_KEY: &str = "friend-add:";

/// `EMAIL_VERIFICATION_REQUIRED`, `USER_QUARANTINED`, `RELATIONSHIP_INVALID_NO_CONFIRMATION` and the
/// `USER_LIMITED_ACCESS_DEFAULT..=USER_LIMITED_ACCESS_MAX` range of module 652215.
const EMAIL_VERIFICATION_REQUIRED: u64 = 40_002;
const USER_QUARANTINED: u64 = 40_068;
pub(super) const NO_CONFIRMATION: u64 = 80_013;
const USER_LIMITED_ACCESS: std::ops::RangeInclusive<u64> = 340_000..=349_999;
/// `INVALID_FORM_BODY`: with `oldFormErrors` the body becomes its fields and loses its code.
const INVALID_FORM_BODY: u64 = 50_035;
/// Module 237309: a longer note is refused before anything is sent.
const NOTE_LIMIT: usize = 120;

/// A write on its way, kept for its captcha retry and its failure.
#[derive(Clone, Debug)]
pub(crate) struct PendingWrite {
    pub method: reqwest::Method,
    pub route: String,
    pub body: Value,
    pub location: &'static str,
    /// The person, for a `PUT`.
    pub user: Option<Id>,
    /// What the store held for the person before the write changed it at once, put back when the write fails.
    pub previous: Option<Option<u64>>,
    /// The tag an error names: `getUserTag` of the person, or what was typed on Add Friend.
    pub tag: Option<String>,
}

/// The context sent as `X-Context-Properties`.
pub(super) fn context(location: &str) -> Value {
    json!({ "location": location })
}

/// The request of a pending write.
pub(super) fn request(key: &str, pending: &PendingWrite) -> Request {
    Request::RestWithContext {
        key: Some(key.to_owned()),
        method: pending.method.clone(),
        route: pending.route.clone(),
        body: Some(pending.body.clone()),
        context: context(pending.location),
    }
}

/// What the store shows at once for a `PUT` to someone: a friend when they asked first, else an outgoing request.
fn optimistic(previous: Option<u64>) -> u64 {
    if previous == Some(RELATIONSHIP_INCOMING) {
        RELATIONSHIP_FRIEND
    } else {
        RELATIONSHIP_OUTGOING
    }
}

/// What a failed `PUT` puts back: what the store held before it, unless the store has moved on from what the write
/// showed (a gateway event came in between).
fn put_back(previous: Option<u64>, now: Option<u64>) -> Option<Option<u64>> {
    (now == Some(optimistic(previous))).then_some(previous)
}

/// `PUT /users/@me/relationships/{user}` with `body`.
pub(super) fn put_write(
    user: Id,
    body: Value,
    location: &'static str,
    previous: Option<Option<u64>>,
    tag: Option<String>,
) -> PendingWrite {
    PendingWrite {
        method: reqwest::Method::PUT,
        route: format!("/users/@me/relationships/{user}"),
        body,
        location,
        user: Some(user),
        previous,
        tag,
    }
}

/// An Add Friend request ready to go: the body and the tag its answer names.
#[derive(Debug, PartialEq)]
pub(super) struct AddFriendRequest {
    pub body: Value,
    pub tag: String,
}

/// Module 395422 `Ty`: a plain username (`/^[a-zA-Z0-9_\\.]+$/`), or, with a `#` in it, something shaped like an
/// email address or a legacy tag (`/^(.+?@.+?\..+?|.+?#\d{4})$/`).
fn valid_tag(tag: &str) -> bool {
    let plain = !tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\\' | '.'));
    plain || (tag.contains('#') && (email_like(tag) || legacy_tag(tag)))
}

/// `.+?@.+?\..+?`: something, `@`, something, `.`, something.
fn email_like(text: &str) -> bool {
    text.char_indices().any(|(at, c)| {
        c == '@' && at > 0 && {
            let rest = &text[at + 1..];
            rest.char_indices()
                .any(|(dot, c)| c == '.' && dot > 0 && dot + 1 < rest.len())
        }
    })
}

/// `.+?#\d{4}`: something, `#` and four digits at the end.
fn legacy_tag(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 6
        && bytes[bytes.len() - 4..].iter().all(u8::is_ascii_digit)
        && bytes[bytes.len() - 5] == b'#'
}

/// `parseInt`: the leading digits (after spaces and a sign), or nothing (`NaN`, sent as `null`).
fn parse_int(text: &str) -> Option<i64> {
    let text = text.trim_start();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<i64>().ok().map(|value| sign * value)
}

/// Module 237309 with module 596339's arguments: the typed tag trimmed (a leading `@` dropped unless there is a
/// `#`), checked, the note checked and cleaned, and the body of `sendRequest` (module 49229). A refusal is the reason
/// shown under the field; nothing is sent then.
pub(super) fn add_friend_request(
    raw: &str,
    note: &str,
) -> Result<AddFriendRequest, FriendRequestError> {
    let mut tag = raw.trim();
    if !tag.contains('#') {
        tag = tag.strip_prefix('@').unwrap_or(tag);
    }
    if !valid_tag(tag) {
        return Err(FriendRequestError::Generic);
    }
    // 596339 passes the note only when something was typed; 237309 measures it before cleaning it.
    let note = if note.is_empty() {
        None
    } else if note.encode_utf16().count() > NOTE_LIMIT {
        return Err(FriendRequestError::InvalidNote);
    } else {
        Some(note.replace('\n', " ").trim().to_owned()).filter(|note| !note.is_empty())
    };
    let mut parts = tag.split('#');
    let username = parts.next().unwrap_or_default();
    let discriminator = parts.next().and_then(parse_int);
    let mut body = json!({ "username": username, "discriminator": discriminator });
    if let Some(note) = note {
        body["note"] = json!(note);
    }
    Ok(AddFriendRequest {
        body,
        tag: tag.to_owned(),
    })
}

/// A failed write: its status (429 for a rate limit), its error code, and whether the note was refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Failure {
    pub status: u64,
    pub code: Option<u64>,
    pub note: bool,
}

/// What an answer to a write says.
#[derive(Debug)]
pub(super) enum Answer {
    Done,
    Captcha(CaptchaChallenge, bool),
    Failed(Failure),
}

/// Reads `Request::Rest`'s envelope.
pub(super) fn answer(report: &Value) -> Answer {
    if report["ok"] == true {
        return Answer::Done;
    }
    if let Some((challenge, invalid)) = super::rest_captcha::parse_captcha_response(report) {
        return Answer::Captcha(challenge, invalid);
    }
    let body = &report["body"];
    let status = if report["rate_limited"] == true {
        429
    } else {
        report["status"].as_u64().unwrap_or(0)
    };
    let form = body["code"].as_u64() == Some(INVALID_FORM_BODY);
    Answer::Failed(Failure {
        status,
        code: body["code"].as_u64().filter(|_| !form),
        note: !body["note"].is_null() || (form && !body["errors"]["note"].is_null()),
    })
}

/// Module 395422 `vU`: the reason an error code gives, naming `tag`.
pub(super) fn reason(code: Option<u64>, tag: &str) -> FriendRequestError {
    match code {
        Some(80_000) => FriendRequestError::IncomingDisabled(tag.to_owned()),
        Some(30_002) => FriendRequestError::TooManyFriends,
        Some(80_007) => FriendRequestError::AlreadyFriends,
        Some(USER_QUARANTINED | 340_007) => FriendRequestError::LimitedAccess,
        Some(30_059) => FriendRequestError::TooManyBlocked,
        Some(30_078) => FriendRequestError::TooManyPending,
        _ => FriendRequestError::Generic,
    }
}

/// The reason as runs of text, the bold ones `$b` of the message.
pub(super) fn reason_runs(reason: &FriendRequestError) -> Vec<(String, bool)> {
    let key = match reason {
        FriendRequestError::IncomingDisabled(tag) => {
            return dc_intl::format_runs("Oxe6Ur", &[("discordTag", tag.as_str().into())])
                .into_iter()
                .map(|(text, tag)| (text, tag.as_deref() == Some("$b")))
                .collect();
        }
        FriendRequestError::TooManyFriends => "tnBalD",
        FriendRequestError::AlreadyFriends => "VNLneq",
        FriendRequestError::LimitedAccess => "EouHwv",
        FriendRequestError::TooManyBlocked => "sIGo1i",
        FriendRequestError::TooManyPending => "k1K15p",
        FriendRequestError::InvalidNote => "ckHwck",
        FriendRequestError::Generic => "paDJBM",
    };
    vec![(dc_intl::t(key).to_owned(), false)]
}

/// What `R` of module 49229 shows for a failure.
#[derive(Debug)]
pub(super) enum FailureUx {
    Alert(Alert),
    /// Module 700241: the limited access modal.
    LimitedAccess,
    Nothing,
}

/// `R` of module 49229 with `SHOW_ALWAYS` (every caller here).
pub(super) fn failure_ux(failure: &Failure, tag: Option<&str>) -> FailureUx {
    if failure.status == 429 {
        return FailureUx::Alert(Alert::show(
            "friend-request-rate-limited",
            dc_intl::t("3D5eox"),
            Some(dc_intl::t("TuJriJ").to_owned()),
            None,
            Some(dc_intl::t("DppXIx").to_owned()),
            Then::Close,
        ));
    }
    if failure.status == 403 && failure.code == Some(EMAIL_VERIFICATION_REQUIRED) {
        return FailureUx::Alert(Alert::show(
            "friend-request-verify",
            dc_intl::t("Gqf33E"),
            Some(dc_intl::t("GHOBdx").to_owned()),
            None,
            Some(dc_intl::t("HbTSE6").to_owned()),
            Then::ClaimAccount,
        ));
    }
    match failure.code {
        Some(USER_QUARANTINED) => FailureUx::LimitedAccess,
        Some(code)
            if (400..500).contains(&failure.status) && USER_LIMITED_ACCESS.contains(&code) =>
        {
            FailureUx::Nothing
        }
        Some(NO_CONFIRMATION) => FailureUx::Nothing,
        code => {
            let mut alert = Alert::show(
                "friend-request-failed",
                dc_intl::t("6moJ8s"),
                None,
                None,
                Some(dc_intl::t("BddRzS").to_owned()),
                Then::Close,
            );
            alert.subtitle = Some(match tag {
                Some(tag) => reason_runs(&reason(code, tag)),
                None => vec![(dc_intl::t("paDJBM").to_owned(), false)],
            });
            FailureUx::Alert(alert)
        }
    }
}

impl Root {
    /// Sends a write and keeps it until its answer.
    pub(super) fn send_relationship_write(&mut self, key: String, pending: PendingWrite) {
        let _ = self.requests.send(request(&key, &pending));
        self.chat_extra.relationship_writes.insert(key, pending);
    }

    /// "Add Friend" on a person (`addRelationship` without a type); accepting their request goes through
    /// `maybeConfirmFriendRequestAccept` (module 393426).
    pub(super) fn add_friend(&mut self, user: Id, location: &'static str, cx: &mut Context<Self>) {
        if self.stores.relationships.get(&user) == Some(&RELATIONSHIP_INCOMING) {
            self.accept_friend_request(user, location, cx);
            return;
        }
        self.put_relationship(user, location);
        cx.notify();
    }

    /// `addRelationship({userId, context})` as it is, `PUT {}`: the store shows the outcome at once and the gateway's
    /// RELATIONSHIP events confirm it.
    pub(super) fn put_relationship(&mut self, user: Id, location: &'static str) {
        let (key, pending) = self.begin_put_relationship(user, location);
        let _ = self.requests.send(request(&key, &pending));
    }

    /// The store side of [`Root::put_relationship`]: the write kept under its key, the outcome shown.
    fn begin_put_relationship(&mut self, user: Id, location: &'static str) -> (String, PendingWrite) {
        let previous = self.stores.relationships.get(&user).copied();
        let tag = self.stores.users.get(&user).map(super::dm_user_tag);
        let key = format!("{ADD_KEY}{user}");
        let pending = put_write(user, json!({}), location, Some(previous), tag);
        self.chat_extra
            .relationship_writes
            .insert(key.clone(), pending.clone());
        self.stores.relationships.insert(user, optimistic(previous));
        self.stores.clear_relationship_request_flags(user);
        self.rebuild_rows();
        (key, pending)
    }

    /// The answer to a write of this file; true when `key` was one.
    pub(super) fn relationship_write_answered(
        &mut self,
        key: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.chat_extra.relationship_writes.get(key).cloned() else {
            return false;
        };
        match answer(report) {
            Answer::Captcha(challenge, invalid) => {
                // The write stays kept: the retry answers under the same key.
                let request = PendingRestRequest {
                    key: key.to_owned(),
                    method: pending.method.clone(),
                    route: pending.route.clone(),
                    body: Some(pending.body.clone()),
                    rest_context: Some(context(pending.location)),
                    context: CaptchaContext::Relationship {
                        key: key.to_owned(),
                    },
                };
                self.open_rest_captcha(
                    challenge,
                    request,
                    super::rest_captcha::invalid_retry_note(invalid),
                    cx,
                );
            }
            Answer::Done => {
                self.chat_extra.relationship_writes.remove(key);
                if key.starts_with(FRIEND_REQUEST_KEY) {
                    self.friend_request_answered(Ok(pending.tag.unwrap_or_default()), cx);
                } else if let Some(user) = pending
                    .user
                    .filter(|_| key.starts_with(super::friend_accept::KEY_PREFIX))
                {
                    self.friend_accept_succeeded(user);
                }
            }
            Answer::Failed(failure) => {
                self.chat_extra.relationship_writes.remove(key);
                if self.relationship_write_failed(key, &pending, &failure) {
                    self.limited_access_alert(cx);
                }
            }
        }
        cx.notify();
        true
    }

    /// The captcha modal of `key` closed unsolved: the write fails as a request with no answer does.
    pub(super) fn relationship_write_cancelled(&mut self, key: &str) {
        if let Some(pending) = self.chat_extra.relationship_writes.remove(key) {
            self.relationship_write_failed(key, &pending, &Failure::default());
        }
    }

    /// A failed write: the store put back, Add Friend's reason, and `R`'s dialog. True when the limited access
    /// modal is to open.
    fn relationship_write_failed(
        &mut self,
        key: &str,
        pending: &PendingWrite,
        failure: &Failure,
    ) -> bool {
        if let (Some(user), Some(previous)) = (pending.user, pending.previous)
            && let Some(previous) = put_back(previous, self.stores.relationships.get(&user).copied())
        {
            match previous {
                Some(kind) => self.stores.relationships.insert(user, kind),
                None => self.stores.relationships.remove(&user),
            };
            self.rebuild_rows();
        }
        if let Some(user) = pending
            .user
            .filter(|_| key.starts_with(super::friend_accept::KEY_PREFIX))
            && failure.code == Some(NO_CONFIRMATION)
        {
            self.friend_accept_needs_confirmation(user, pending.location);
            return false;
        }
        let tag = pending.tag.as_deref();
        if key.starts_with(FRIEND_REQUEST_KEY) {
            let reason = if failure.note {
                FriendRequestError::InvalidNote
            } else {
                reason(failure.code, tag.unwrap_or_default())
            };
            self.friend_request_failed(reason);
        }
        match failure_ux(failure, tag) {
            FailureUx::Alert(alert) => {
                self.chat_extra.alert = Some(alert);
                false
            }
            FailureUx::LimitedAccess => true,
            FailureUx::Nothing => false,
        }
    }
}

#[cfg(feature = "capture")]
impl Root {
    /// `friend-request <answer>`: Add Friend's Send with what its fields hold, answered with `<answer>` (an envelope as
    /// `net` reports one: `{"ok", "status", "body"}`) instead of the network. Nothing is sent.
    pub(crate) fn script_friend_request(&mut self, answer: &str, cx: &mut Context<Self>) -> String {
        let Ok(report) = serde_json::from_str::<Value>(answer) else {
            return "not json".into();
        };
        let Some(form) = self.add_friend.as_ref() else {
            return "Add Friend is not open".into();
        };
        let raw = form.name.read(cx).text().to_owned();
        let note = form.note.read(cx).text().to_owned();
        let prepared = match add_friend_request(&raw, &note) {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.friend_request_failed(reason);
                cx.notify();
                return "refused before sending".into();
            }
        };
        let key = format!("{FRIEND_REQUEST_KEY}{}", prepared.tag);
        self.chat_extra.relationship_writes.insert(
            key.clone(),
            PendingWrite {
                method: reqwest::Method::POST,
                route: "/users/@me/relationships".to_owned(),
                body: prepared.body,
                location: location::ADD_FRIEND,
                user: None,
                previous: None,
                tag: Some(prepared.tag),
            },
        );
        self.relationship_write_answered(&key, &report, cx);
        format!("{key} answered")
    }

    /// `friend-add <user> <answer>`: "Add Friend" from a user context menu on `<user>`, answered with `<answer>`
    /// instead of the network. Nothing is sent.
    pub(crate) fn script_friend_add(&mut self, user: &str, answer: &str, cx: &mut Context<Self>) -> String {
        let (Ok(user), Ok(report)) = (user.parse::<Id>(), serde_json::from_str::<Value>(answer)) else {
            return "usage: friend-add <user id> <answer json>".into();
        };
        let (key, _) = self.begin_put_relationship(user, location::CONTEXT_MENU);
        self.relationship_write_answered(&key, &report, cx);
        format!("{key} answered")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn decoded(request: &Request) -> (String, String, Value, Value) {
        let Request::RestWithContext {
            method,
            route,
            body,
            context,
            ..
        } = request
        else {
            panic!("not a request with a context");
        };
        let header = dc_http::context_properties(context);
        let decoded: Value = serde_json::from_slice(
            &base64::engine::general_purpose::STANDARD
                .decode(header)
                .unwrap(),
        )
        .unwrap();
        (
            method.to_string(),
            route.clone(),
            body.clone().unwrap_or(Value::Null),
            decoded,
        )
    }

    #[test]
    fn add_friend_posts_the_username_with_its_location() {
        let prepared = add_friend_request("  @wumpus ", "").unwrap();
        assert_eq!(prepared.tag, "wumpus");
        let pending = PendingWrite {
            method: reqwest::Method::POST,
            route: "/users/@me/relationships".to_owned(),
            body: prepared.body,
            location: location::ADD_FRIEND,
            user: None,
            previous: None,
            tag: Some(prepared.tag),
        };
        let (method, route, body, context) = decoded(&request("friend-request:wumpus", &pending));
        assert_eq!(method, "POST");
        assert_eq!(route, "/users/@me/relationships");
        assert_eq!(
            serde_json::to_string(&body).unwrap(),
            r#"{"username":"wumpus","discriminator":null}"#
        );
        assert_eq!(context, json!({"location": "Add Friend"}));
    }

    #[test]
    fn add_friend_keeps_a_legacy_tag_and_a_cleaned_note() {
        let prepared = add_friend_request("Wump#0001", "hi\nthere ").unwrap();
        assert_eq!(prepared.tag, "Wump#0001");
        assert_eq!(
            prepared.body,
            json!({"username": "Wump", "discriminator": 1, "note": "hi there"})
        );
        // A `#` keeps the leading `@` (module 237309).
        assert_eq!(
            add_friend_request("@a#1234", "").unwrap().body["username"],
            "@a"
        );
    }

    #[test]
    fn add_friend_refuses_before_sending() {
        assert_eq!(
            add_friend_request("not a name", ""),
            Err(FriendRequestError::Generic)
        );
        assert_eq!(
            add_friend_request("someone@example.com", ""),
            Err(FriendRequestError::Generic)
        );
        assert_eq!(
            add_friend_request("wumpus#12", ""),
            Err(FriendRequestError::Generic)
        );
        assert_eq!(
            add_friend_request("wumpus", &"x".repeat(121)),
            Err(FriendRequestError::InvalidNote)
        );
        assert!(add_friend_request("wumpus", &"x".repeat(120)).is_ok());
        assert!(add_friend_request("a.b_c", "").is_ok());
    }

    #[test]
    fn each_place_puts_with_its_own_location() {
        for (place, expected) in [
            (location::CONTEXT_MENU, "ContextMenu"),
            (location::USER_PROFILE_POPOUT, "user profile popout"),
            (location::USER_PROFILE_MODAL_V2, "user profile modal v2"),
            (location::USER_PROFILE_SIDEBAR, "user profile sidebar"),
            (location::DM_CHANNEL, "DM Channel"),
            (location::CALL, "Call"),
            (location::FRIENDS_POPOUT, "friends-popout"),
        ] {
            let pending = put_write(41, json!({}), place, Some(None), None);
            let (method, route, body, context) = decoded(&request("friend-add:41", &pending));
            assert_eq!(method, "PUT");
            assert_eq!(route, "/users/@me/relationships/41");
            assert_eq!(body, json!({}));
            assert_eq!(context, json!({"location": expected}));
        }
    }

    #[test]
    fn an_accept_carries_its_confirmation_and_location() {
        let pending = put_write(
            41,
            super::super::friend_accept::accept_body(false),
            location::FRIENDS,
            Some(Some(RELATIONSHIP_INCOMING)),
            None,
        );
        let (method, route, body, context) = decoded(&request("friend-accept:41", &pending));
        assert_eq!(method, "PUT");
        assert_eq!(route, "/users/@me/relationships/41");
        assert_eq!(body, json!({"confirm_stranger_request": false}));
        assert_eq!(context, json!({"location": "Friends"}));
    }

    #[test]
    fn a_failed_request_puts_the_store_back() {
        // A request to a stranger showed an outgoing request; an accept showed a friend.
        assert_eq!(put_back(None, Some(RELATIONSHIP_OUTGOING)), Some(None));
        assert_eq!(
            put_back(Some(RELATIONSHIP_INCOMING), Some(RELATIONSHIP_FRIEND)),
            Some(Some(RELATIONSHIP_INCOMING))
        );
        // The gateway said otherwise in between: its word stays.
        assert_eq!(put_back(None, Some(RELATIONSHIP_FRIEND)), None);
        assert_eq!(put_back(Some(RELATIONSHIP_INCOMING), None), None);
    }

    #[test]
    fn a_profile_button_sends_its_surface() {
        assert_eq!(location::profile("full-profile-friend"), "user profile modal v2");
        assert_eq!(location::profile("popout-friend"), "user profile popout");
        assert_eq!(location::profile("dm-profile-friend"), "user profile sidebar");
    }

    #[test]
    fn a_success_is_done() {
        assert!(matches!(
            answer(&json!({"ok": true, "status": 200, "body": null})),
            Answer::Done
        ));
    }

    #[test]
    fn a_captcha_is_retried_with_the_same_request_and_location() {
        let report = json!({"ok": false, "status": 400, "body": {
            "captcha_key": ["captcha-required"],
            "captcha_sitekey": "sitekey",
            "captcha_service": "hcaptcha",
            "captcha_rqtoken": "rqtoken",
            "captcha_session_id": "session",
        }});
        let Answer::Captcha(challenge, invalid) = answer(&report) else {
            panic!("not a captcha");
        };
        assert!(!invalid);
        let pending = PendingRestRequest {
            key: "friend-add:41".to_owned(),
            method: reqwest::Method::PUT,
            route: "/users/@me/relationships/41".to_owned(),
            body: Some(json!({})),
            rest_context: Some(context(location::CONTEXT_MENU)),
            context: CaptchaContext::Relationship {
                key: "friend-add:41".to_owned(),
            },
        };
        let retry =
            super::super::rest_captcha::retry_request(challenge, pending, "SOLVED".to_owned());
        let Request::RestWithCaptcha {
            key,
            method,
            route,
            body,
            captcha,
            context,
        } = retry
        else {
            panic!("not a captcha retry");
        };
        assert_eq!(key.as_deref(), Some("friend-add:41"));
        assert_eq!(method, reqwest::Method::PUT);
        assert_eq!(route, "/users/@me/relationships/41");
        assert_eq!(body, Some(json!({})));
        assert_eq!(context, Some(json!({"location": "ContextMenu"})));
        assert_eq!(captcha.key, "SOLVED");
        assert_eq!(captcha.rqtoken.as_deref(), Some("rqtoken"));
        assert_eq!(captcha.session_id.as_deref(), Some("session"));
    }

    fn failed(report: Value) -> Failure {
        match answer(&report) {
            Answer::Failed(failure) => failure,
            other => panic!("not a failure: {other:?}"),
        }
    }

    fn alert_text(ux: FailureUx) -> (String, String) {
        let FailureUx::Alert(alert) = ux else {
            panic!("no alert: {ux:?}");
        };
        let body = alert
            .subtitle
            .unwrap_or_default()
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        (alert.title, body)
    }

    #[test]
    fn an_unknown_user_is_the_generic_reason() {
        let failure = failed(json!({"ok": false, "status": 400, "body": {
            "code": 80004, "message": "No users with DiscordTag exist"
        }}));
        assert_eq!(failure.code, Some(80004));
        assert_eq!(reason(failure.code, "nobody"), FriendRequestError::Generic);
        assert_eq!(
            alert_text(failure_ux(&failure, Some("nobody"))),
            (
                "Friend request failed".to_owned(),
                dc_intl::t("paDJBM").to_owned()
            )
        );
    }

    #[test]
    fn already_friends_says_so_under_the_field_and_in_the_dialog() {
        let failure = failed(json!({"ok": false, "status": 400, "body": {"code": 80007}}));
        assert_eq!(
            reason(failure.code, "wumpus"),
            FriendRequestError::AlreadyFriends
        );
        assert_eq!(
            alert_text(failure_ux(&failure, Some("wumpus"))),
            (
                "Friend request failed".to_owned(),
                "You're already friends with that user!".to_owned()
            )
        );
    }

    #[test]
    fn a_closed_request_names_the_person_in_bold() {
        let runs = reason_runs(&reason(Some(80000), "wumpus"));
        assert_eq!(runs.first(), Some(&("wumpus".to_owned(), true)));
    }

    #[test]
    fn a_rate_limit_is_way_too_spicy() {
        let failure = failed(json!({"ok": false, "status": 0, "body": null, "rate_limited": true}));
        assert_eq!(failure.status, 429);
        assert_eq!(
            alert_text(failure_ux(&failure, Some("wumpus"))),
            (
                "WOAH THERE. WAY TOO SPICY".to_owned(),
                "You're sending friend requests too quickly!".to_owned()
            )
        );
    }

    #[test]
    fn some_failures_show_no_failed_dialog() {
        let quarantined = failed(json!({"ok": false, "status": 403, "body": {"code": 40068}}));
        assert!(matches!(
            failure_ux(&quarantined, None),
            FailureUx::LimitedAccess
        ));
        let limited = failed(json!({"ok": false, "status": 403, "body": {"code": 340007}}));
        assert!(matches!(failure_ux(&limited, None), FailureUx::Nothing));
        let stranger = failed(json!({"ok": false, "status": 400, "body": {"code": 80013}}));
        assert!(matches!(failure_ux(&stranger, None), FailureUx::Nothing));
        let unverified = failed(json!({"ok": false, "status": 403, "body": {"code": 40002}}));
        let FailureUx::Alert(alert) = failure_ux(&unverified, None) else {
            panic!("no alert");
        };
        assert_eq!(alert.title, "HOLD UP JUST A SEC.");
        assert!(matches!(alert.buttons[0].then, Then::ClaimAccount));
    }

    #[test]
    fn a_refused_note_is_a_note_error() {
        let failure = failed(json!({"ok": false, "status": 400, "body": {
            "code": 50035, "errors": {"note": {"_errors": [{"code": "BASE_TYPE_MAX_LENGTH", "message": "x"}]}}
        }}));
        assert!(failure.note);
        assert_eq!(failure.code, None);
    }

    #[test]
    fn a_closed_captcha_fails_with_the_generic_dialog() {
        assert_eq!(
            alert_text(failure_ux(&Failure::default(), Some("wumpus"))).1,
            dc_intl::t("paDJBM")
        );
    }
}
