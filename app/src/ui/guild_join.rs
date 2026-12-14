//! Server joins as the official client sends them, and their captcha.
//!
//! - An invite accepted (`acceptInvite` of module 574332): `POST /invites/{code}` with `{session_id,
//!   invite_instance_id}` and `X-Context-Properties` naming where it was accepted. The invite dialog (module 972387)
//!   and Join a Server (module 109766) send `getInviteContext` of module 574332 with "Desktop Invite Modal" and "Join
//!   Guild"; an invite card sends `getAcceptInviteContext` of module 679636 with "Invite Button Embed" (the message's
//!   channel, guild and id, and `invite_instance_id`). `invite_guild_scheduled_event_id` follows them when the invite
//!   carries an event.
//! - A server joined (`joinGuild` of module 778858): `PUT /guilds/{id}/members/@me` with `{}` and the context
//!   `{source}`.
//! - A 400 with `captcha_key` opens the captcha modal and sends the same request again, with the same context, under
//!   the same key, with the solved token (`interceptResponse` of module 596339). Closing the modal unsolved rejects the
//!   request without a body: the join fails as an answer with no error code.

use super::Root;
use super::rest_captcha::{CaptchaContext, PendingRestRequest};
use crate::net::Request;
use dc_state::Id;
use gpui::Context;
use serde_json::{Map, Value, json};

/// The `location` of each place an invite is accepted from.
pub(super) mod location {
    /// Module 972387: the invite dialog.
    pub const DESKTOP_INVITE_MODAL: &str = "Desktop Invite Modal";
    /// Module 109766: Join a Server of the Add a Server dialog.
    pub const JOIN_GUILD: &str = "Join Guild";
    /// Module 679636: an invite card's button.
    pub const INVITE_BUTTON_EMBED: &str = "Invite Button Embed";
}

/// The `source` of each place a lurked server is joined from (`Q4z` of module 652215).
pub(super) mod source {
    /// `CHAT_INPUT_BLOCKER`: the lurker popout over the composer (module 698405).
    pub const CHAT_INPUT_BLOCKER: &str = "Chat Input Blocker - Lurker Mode";
    /// `NOTICE_BAR`: the lurker notice (module 596339).
    pub const NOTICE_BAR: &str = "Notice - Lurker Mode";
}

/// The key of a lurked server's join: `lurker:join:{guild}`.
pub(super) const LURKER_JOIN_KEY: &str = "lurker:join:";
/// The key of a Discovery card's lurk (`joinGuild` with `lurker: true`): `discover:lurk:{guild}`.
pub(super) const LURK_KEY: &str = "discover:lurk:";

/// A join on its way, kept for its captcha retry.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingJoin {
    pub method: reqwest::Method,
    pub route: String,
    pub body: Value,
    /// What goes in `X-Context-Properties`; nothing for a request that never sent one.
    pub context: Option<Value>,
}

/// The request of a pending join.
pub(super) fn request(key: &str, pending: &PendingJoin) -> Request {
    match &pending.context {
        Some(context) => Request::RestWithContext {
            key: Some(key.to_owned()),
            method: pending.method.clone(),
            route: pending.route.clone(),
            body: Some(pending.body.clone()),
            context: context.clone(),
        },
        None => Request::Rest {
            key: Some(key.to_owned()),
            method: pending.method.clone(),
            route: pending.route.clone(),
            body: Some(pending.body.clone()),
        },
    }
}

/// What the captcha modal keeps to send the join again.
pub(super) fn captcha_request(key: &str, pending: &PendingJoin) -> PendingRestRequest {
    PendingRestRequest {
        key: key.to_owned(),
        method: pending.method.clone(),
        route: pending.route.clone(),
        body: Some(pending.body.clone()),
        rest_context: pending.context.clone(),
        context: CaptchaContext::GuildJoin {
            key: key.to_owned(),
        },
    }
}

/// `getInviteContext(location, invite)` of module 574332: the place, then the invite's guild and channel. Fields the
/// invite lacks are left out, as `JSON.stringify` drops `undefined`.
pub(super) fn invite_context(location: &str, invite: &Value) -> Value {
    let mut context = Map::new();
    context.insert("location".to_owned(), json!(location));
    if let Some(guild) = invite["guild"]["id"].as_str() {
        context.insert("location_guild_id".to_owned(), json!(guild));
    }
    if let Some(channel) = invite["channel"].as_object() {
        if let Some(id) = channel.get("id").filter(|id| !id.is_null()) {
            context.insert("location_channel_id".to_owned(), id.clone());
        }
        if let Some(kind) = channel.get("type").filter(|kind| !kind.is_null()) {
            context.insert("location_channel_type".to_owned(), kind.clone());
        }
    }
    Value::Object(context)
}

/// Where an invite card sits: the message's channel, its guild (none in a DM) and type, and the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CardPlace {
    pub guild: Option<Id>,
    pub channel: Id,
    pub channel_type: Option<u64>,
    pub message: Id,
}

/// `_U` of module 21599: `{message}:{base code}`.
pub(super) fn invite_instance_id(code: &str, message: Id) -> String {
    let base = dc_state::coded_links::split_invite_key(code).base_code;
    format!("{message}:{base}")
}

/// `getAcceptInviteContext("Invite Button Embed", code)` of module 679636. `getGuildId()` is `null` in a DM, which is
/// sent.
pub(super) fn card_context(place: CardPlace, code: &str) -> Value {
    let mut context = Map::new();
    context.insert("location".to_owned(), json!(location::INVITE_BUTTON_EMBED));
    context.insert(
        "location_guild_id".to_owned(),
        place
            .guild
            .map_or(Value::Null, |guild| json!(guild.to_string())),
    );
    context.insert(
        "location_channel_id".to_owned(),
        json!(place.channel.to_string()),
    );
    if let Some(kind) = place.channel_type {
        context.insert("location_channel_type".to_owned(), json!(kind));
    }
    context.insert(
        "location_message_id".to_owned(),
        json!(place.message.to_string()),
    );
    context.insert(
        "invite_instance_id".to_owned(),
        json!(invite_instance_id(code, place.message)),
    );
    Value::Object(context)
}

/// The event `acceptInvite` names: the resolved invite's `guild_scheduled_event`, else the key's `?event=`.
pub(super) fn invite_event(code: &str, invite: Option<&Value>) -> Option<String> {
    invite
        .and_then(|invite| invite["guild_scheduled_event"]["id"].as_str())
        .map(str::to_owned)
        .or_else(|| dc_state::coded_links::split_invite_key(code).event)
}

/// `{...context, invite_guild_scheduled_event_id}` of `acceptInvite`: last, and only with an event.
pub(super) fn with_event(mut context: Value, event: Option<String>) -> Value {
    if let (Some(event), Some(map)) = (event, context.as_object_mut()) {
        map.insert("invite_guild_scheduled_event_id".to_owned(), json!(event));
    }
    context
}

/// `acceptInvite`'s request for `code` (an invite key: the route takes its base code): `{session_id,
/// invite_instance_id}` with the context's `invite_instance_id`.
pub(super) fn accept_write(code: &str, context: Value, session: Option<&str>) -> PendingJoin {
    let base = dc_state::coded_links::split_invite_key(code).base_code;
    let mut body = Map::new();
    if let Some(session) = session {
        body.insert("session_id".to_owned(), json!(session));
    }
    if let Some(instance) = context.get("invite_instance_id").filter(|id| !id.is_null()) {
        body.insert("invite_instance_id".to_owned(), instance.clone());
    }
    PendingJoin {
        method: reqwest::Method::POST,
        route: format!("/invites/{base}"),
        body: Value::Object(body),
        context: Some(context),
    }
}

/// `joinGuild(guild, {source})` of a lurked server: `PUT /guilds/{guild}/members/@me?lurker=false` (the other query
/// fields are null and left out).
pub(super) fn lurker_join_write(guild: Id, source: &str) -> (String, PendingJoin) {
    (
        format!("{LURKER_JOIN_KEY}{guild}"),
        PendingJoin {
            method: reqwest::Method::PUT,
            route: format!("/guilds/{guild}/members/@me?lurker=false"),
            body: json!({}),
            context: Some(json!({ "source": source })),
        },
    )
}

/// What module 778858 shows when a join is refused: the server limit (`TOO_MANY_USER_GUILDS`) and a full server
/// (`GUILD_AT_CAPACITY`) have their own alert; anything else is rethrown to the caller.
pub(super) fn join_refusal_alert(
    code: Option<u64>,
    increased_cap: bool,
) -> Option<super::chat_notices::Alert> {
    use super::chat_notices::{Alert, Then};
    let (id, title, body) = match code? {
        TOO_MANY_USER_GUILDS => (
            "guild-join-too-many",
            dc_intl::t("cTaRxF").to_owned(),
            dc_intl::format(
                "VSd+Aj",
                &[(
                    "quantity",
                    dc_intl::Arg::Num(if increased_cap { 200. } else { 100. }),
                )],
            ),
        ),
        GUILD_AT_CAPACITY => (
            "guild-join-full",
            dc_intl::t("ZZlox4").to_owned(),
            dc_intl::t("ZUEGFn").to_owned(),
        ),
        _ => return None,
    };
    Some(Alert::show(id, title, Some(body), None, None, Then::Close))
}

/// `TOO_MANY_USER_GUILDS` and `GUILD_AT_CAPACITY` of module 652215.
pub(super) const TOO_MANY_USER_GUILDS: u64 = 30_001;
pub(super) const GUILD_AT_CAPACITY: u64 = 30_019;

/// The answer a join gets when its captcha modal closes unsolved: no status, no body.
pub(super) fn cancelled_answer() -> Value {
    json!({"ok": false, "status": 0, "body": null})
}

impl Root {
    /// Sends a join and keeps it until its answer.
    pub(super) fn send_guild_join(&mut self, key: String, pending: PendingJoin) {
        let _ = self.requests.send(request(&key, &pending));
        self.chat_extra.guild_joins.insert(key, pending);
    }

    /// The answer to a join of this file: a captcha opens the modal and keeps the join for its retry (true: nothing
    /// else reads this answer); any other answer lets the join go and is read by its own handler (false).
    pub(super) fn guild_join_answered(
        &mut self,
        key: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.chat_extra.guild_joins.get(key).cloned() else {
            return false;
        };
        if let Some((challenge, invalid)) = super::rest_captcha::parse_captcha_response(report) {
            self.open_rest_captcha(
                challenge,
                captcha_request(key, &pending),
                super::rest_captcha::invalid_retry_note(invalid),
                cx,
            );
            return true;
        }
        self.chat_extra.guild_joins.remove(key);
        false
    }

    /// The captcha modal of `key` closed unsolved: the join fails where it was made.
    pub(super) fn guild_join_cancelled(&mut self, key: &str) {
        if self.chat_extra.guild_joins.remove(key).is_none() {
            return;
        }
        let answer = cancelled_answer();
        if let Some(code) = key.strip_prefix(super::invite_embed::ACCEPT_KEY) {
            self.invite_join_failed(code, &answer);
        } else if key.starts_with(super::accept_invite::ACCEPT_KEY_PREFIX) {
            self.accept_invite_failed(key, &Value::Null);
        } else if let Some(guild) = key
            .strip_prefix(LURKER_JOIN_KEY)
            .and_then(|guild| guild.parse::<Id>().ok())
        {
            // Module 698405 catches the failure and only stops its spinner.
            self.lurker_join_reset(guild);
        } else if let Some(guild) = key
            .strip_prefix(LURK_KEY)
            .and_then(|guild| guild.parse::<u64>().ok())
        {
            self.servers_lurk_failed(guild, None);
        }
    }

    /// A lurked server's join ended without the server: it is no longer lurked here and the popout's button comes back.
    pub(super) fn lurker_join_reset(&mut self, guild: Id) {
        self.discover.servers.lurked.retain(|id| *id != guild);
        if let Some(pop) = self.lurker_popout.as_mut()
            && pop.guild_id == guild
        {
            pop.submitting = false;
        }
    }

    /// `canUseIncreasedGuildCap` or staff (module 4274).
    pub(super) fn increased_guild_cap(&self) -> bool {
        let staff = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|user| user.has_flag(dc_state::USER_FLAG_STAFF));
        staff
            || self
                .account_premium()
                .has(dc_state::premium::Feature::IncreasedGuildLimit)
    }

    /// The place of an invite card in `message`'s channel.
    pub(super) fn card_place(&self, channel: Id, message: Id) -> CardPlace {
        let guild = self.stores.guild_of_channel(channel);
        let channel_type = match guild {
            Some(guild) => guild
                .channels
                .iter()
                .find(|known| known.id == channel)
                .map(|known| super::context_menu::channel_type_number(known.kind))
                .or_else(|| {
                    guild
                        .threads
                        .iter()
                        .find(|known| known.id == channel)
                        .map(|thread| thread.kind)
                }),
            None => self
                .stores
                .private_channels
                .iter()
                .find(|known| known.id == channel)
                .map(|known| known.kind),
        };
        CardPlace {
            guild: guild.map(|guild| guild.id),
            channel,
            channel_type,
            message,
        }
    }
}

#[cfg(feature = "capture")]
impl Root {
    /// `invite-join <card|dialog|join-guild|lurker|lurk> <code or guild id> <answer>`: the join of that place sent as it
    /// would be, answered with `<answer>` (an envelope as `net` reports one: `{"ok", "status", "body"}`) instead of the
    /// network. The join itself is never sent (the dialog still resolves its invite with a `GET`).
    pub(crate) fn script_invite_join(&mut self, args: &[&str], cx: &mut Context<Self>) -> String {
        let [place, target, answer @ ..] = args else {
            return "usage: invite-join <card|dialog|join-guild|lurker|lurk> <code|guild> <answer json>"
                .into();
        };
        let Ok(report) = serde_json::from_str::<Value>(&answer.join(" ")) else {
            return "not json".into();
        };
        let (key, pending) = match *place {
            "card" => {
                let channel = self.channel.unwrap_or_default();
                let place = self.card_place(channel, 1);
                let context = with_event(card_context(place, target), invite_event(target, None));
                let session = self.stores.session_id.clone();
                (
                    format!("{}{target}", super::invite_embed::ACCEPT_KEY),
                    accept_write(target, context, session.as_deref()),
                )
            }
            "dialog" | "join-guild" => {
                let location = if *place == "dialog" {
                    location::DESKTOP_INVITE_MODAL
                } else {
                    location::JOIN_GUILD
                };
                self.open_invite_accept((*target).to_owned(), location, cx);
                if let Some(modal) = self.invite_accept.as_mut() {
                    modal.target = super::invite_accept::InviteTarget::Guild {
                        guild_id: self.guild,
                        guild_name: "cloudcord fixture".to_owned(),
                        inviter_name: None,
                        online: Some(18),
                        total: Some(64),
                        target_type: None,
                        target_user_name: None,
                        target_app_name: None,
                        is_nickname_changeable: true,
                        is_guest: false,
                        roles: Vec::new(),
                    };
                }
                match self.begin_invite_accept() {
                    Some(prepared) => prepared,
                    None => return "the dialog did not start a join".into(),
                }
            }
            "lurker" => {
                let Ok(guild) = target.parse::<Id>() else {
                    return "not a guild id".into();
                };
                lurker_join_write(guild, source::CHAT_INPUT_BLOCKER)
            }
            "lurk" => {
                let Ok(guild) = target.parse::<u64>() else {
                    return "not a guild id".into();
                };
                self.servers_lurk_write(guild)
            }
            _ => return format!("unknown place {place}"),
        };
        self.chat_extra.guild_joins.insert(key.clone(), pending);
        self.apply_update(
            crate::net::Update::Fetched {
                key: key.clone(),
                body: report,
            },
            cx,
        );
        format!(
            "{key} answered (captcha open: {}, join kept: {}, alert: {:?})",
            self.rest_captcha.is_some(),
            self.chat_extra.guild_joins.contains_key(&key),
            self.chat_extra.alert.as_ref().map(|alert| alert.id)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn header(context: &Value) -> Value {
        serde_json::from_slice(
            &base64::engine::general_purpose::STANDARD
                .decode(dc_http::context_properties(context))
                .unwrap(),
        )
        .unwrap()
    }

    fn captcha_answer() -> Value {
        json!({"ok": false, "status": 400, "body": {
            "captcha_key": ["captcha-required"],
            "captcha_sitekey": "sitekey",
            "captcha_service": "hcaptcha",
            "captcha_rqdata": "rqdata",
            "captcha_rqtoken": "rqtoken",
            "captcha_session_id": "session",
        }})
    }

    #[test]
    fn a_card_accepts_with_its_message_context_and_instance() {
        let place = CardPlace {
            guild: Some(5),
            channel: 7,
            channel_type: Some(0),
            message: 9,
        };
        let context = with_event(card_context(place, "abc?event=11"), None);
        let pending = accept_write("abc?event=11", context, Some("sess"));
        assert_eq!(pending.method, reqwest::Method::POST);
        assert_eq!(pending.route, "/invites/abc");
        assert_eq!(
            serde_json::to_string(&pending.body).unwrap(),
            r#"{"session_id":"sess","invite_instance_id":"9:abc"}"#
        );
        assert_eq!(
            serde_json::to_string(&header(pending.context.as_ref().unwrap())).unwrap(),
            r#"{"location":"Invite Button Embed","location_guild_id":"5","location_channel_id":"7","location_channel_type":0,"location_message_id":"9","invite_instance_id":"9:abc"}"#
        );
    }

    #[test]
    fn a_card_in_a_dm_sends_a_null_guild_and_the_event_last() {
        let place = CardPlace {
            guild: None,
            channel: 7,
            channel_type: Some(1),
            message: 9,
        };
        let event = invite_event("abc?event=11", None);
        assert_eq!(event.as_deref(), Some("11"));
        let context = with_event(card_context(place, "abc?event=11"), event);
        assert_eq!(
            serde_json::to_string(&header(&context)).unwrap(),
            r#"{"location":"Invite Button Embed","location_guild_id":null,"location_channel_id":"7","location_channel_type":1,"location_message_id":"9","invite_instance_id":"9:abc","invite_guild_scheduled_event_id":"11"}"#
        );
        // The resolved invite's event comes before the key's.
        let resolved = json!({"guild_scheduled_event": {"id": "12"}});
        assert_eq!(
            invite_event("abc?event=11", Some(&resolved)).as_deref(),
            Some("12")
        );
    }

    #[test]
    fn the_dialogs_send_get_invite_context() {
        let invite = json!({
            "code": "abc",
            "guild": {"id": "5", "name": "x"},
            "channel": {"id": "7", "type": 0, "name": "general"},
        });
        let context = with_event(
            invite_context(location::DESKTOP_INVITE_MODAL, &invite),
            None,
        );
        assert_eq!(
            serde_json::to_string(&header(&context)).unwrap(),
            r#"{"location":"Desktop Invite Modal","location_guild_id":"5","location_channel_id":"7","location_channel_type":0}"#
        );
        let pending = accept_write("abc", context, Some("sess"));
        assert_eq!(pending.body, json!({"session_id": "sess"}));
        // A group DM invite has no guild: the field is left out.
        let group = json!({"code": "g", "channel": {"id": "8", "type": 3}});
        assert_eq!(
            serde_json::to_string(&invite_context(location::JOIN_GUILD, &group)).unwrap(),
            r#"{"location":"Join Guild","location_channel_id":"8","location_channel_type":3}"#
        );
    }

    #[test]
    fn a_lurked_server_is_joined_with_its_source() {
        let (key, pending) = lurker_join_write(42, source::NOTICE_BAR);
        assert_eq!(key, "lurker:join:42");
        assert_eq!(pending.method, reqwest::Method::PUT);
        assert_eq!(pending.route, "/guilds/42/members/@me?lurker=false");
        assert_eq!(pending.body, json!({}));
        assert_eq!(
            header(pending.context.as_ref().unwrap()),
            json!({"source": "Notice - Lurker Mode"})
        );
    }

    #[test]
    fn a_captcha_is_retried_with_the_same_request_context_and_the_captcha_headers() {
        let place = CardPlace {
            guild: Some(5),
            channel: 7,
            channel_type: Some(0),
            message: 9,
        };
        let pending = accept_write("abc", card_context(place, "abc"), Some("sess"));
        let key = "invite-accept:abc";
        let (challenge, invalid) =
            super::super::rest_captcha::parse_captcha_response(&captcha_answer()).unwrap();
        assert!(!invalid);
        assert_eq!(challenge.rqdata.as_deref(), Some("rqdata"));
        let retry = super::super::rest_captcha::retry_request(
            challenge,
            captcha_request(key, &pending),
            "SOLVED".to_owned(),
        );
        let Request::RestWithCaptcha {
            key: retry_key,
            method,
            route,
            body,
            captcha,
            context,
        } = retry
        else {
            panic!("not a captcha retry");
        };
        assert_eq!(retry_key.as_deref(), Some(key));
        assert_eq!(method, pending.method);
        assert_eq!(route, "/invites/abc");
        assert_eq!(body.as_ref(), Some(&pending.body));
        assert_eq!(context, pending.context);
        assert_eq!(captcha.key, "SOLVED");
        assert_eq!(captcha.rqtoken.as_deref(), Some("rqtoken"));
        assert_eq!(captcha.session_id.as_deref(), Some("session"));
    }

    #[test]
    fn the_first_request_carries_its_context() {
        let (key, pending) = lurker_join_write(42, source::CHAT_INPUT_BLOCKER);
        let Request::RestWithContext {
            key: sent_key,
            route,
            context,
            ..
        } = request(&key, &pending)
        else {
            panic!("not a request with a context");
        };
        assert_eq!(sent_key.as_deref(), Some("lurker:join:42"));
        assert_eq!(route, "/guilds/42/members/@me?lurker=false");
        assert_eq!(
            context,
            json!({"source": "Chat Input Blocker - Lurker Mode"})
        );
        // A lurk keeps the request it always sent, without a context.
        let lurk = PendingJoin {
            method: reqwest::Method::PUT,
            route: "/guilds/1/members/@me?lurker=true".to_owned(),
            body: json!({}),
            context: None,
        };
        assert!(matches!(
            request("discover:lurk:1", &lurk),
            Request::Rest { .. }
        ));
    }

    #[test]
    fn a_captcha_closed_unsolved_fails_like_an_answer_without_a_code() {
        use crate::ui::invite_embed::{InviteAcceptError, card_error_lines};
        let cancelled = InviteAcceptError::from_answer(&cancelled_answer());
        assert_eq!(cancelled.code, None);
        assert_eq!(cancelled.message, None);
        // The card: "Invalid Invite" with no description.
        let (_, title, detail) = card_error_lines(false, &cancelled, false);
        assert_eq!(title, dc_intl::t("Jhx/ud"));
        assert_eq!(detail, "");
        // The dialogs: `s` of module 4274's default.
        assert_eq!(
            crate::ui::accept_invite::accept_error_message(None),
            dc_intl::t("dDZRdy")
        );
        // The lurker join: no alert, only the reset.
        assert!(join_refusal_alert(None, false).is_none());
    }

    #[test]
    fn join_refusals_have_module_778858s_alerts() {
        let alert = join_refusal_alert(Some(TOO_MANY_USER_GUILDS), false).unwrap();
        assert_eq!(alert.title, dc_intl::t("cTaRxF"));
        let body: String = alert
            .subtitle
            .unwrap_or_default()
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(body.contains("100"), "{body}");
        let increased = join_refusal_alert(Some(TOO_MANY_USER_GUILDS), true).unwrap();
        let body: String = increased
            .subtitle
            .unwrap_or_default()
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(body.contains("200"), "{body}");
        let full = join_refusal_alert(Some(GUILD_AT_CAPACITY), false).unwrap();
        assert_eq!(full.title, dc_intl::t("ZZlox4"));
        assert!(join_refusal_alert(Some(10_006), false).is_none());
        assert!(join_refusal_alert(None, false).is_none());
    }
}
