//! The host side of the Embedded App SDK's wire protocol (module 596339 `bG`/`bB`, 223769, 440454, 818348), without
//! a webview: messages come in as the relay page reports them (the sender's origin vouched for by the browser) and
//! actions come out for the caller to post, close, or answer later (a command that needs the network or the user).
//!
//! Every message is `[opcode, payload]` with HANDSHAKE 0, FRAME 1, CLOSE 2, HELLO 3. Replies go to the origin seen at
//! the handshake, never `"*"` (the caller passes [`Bridge::origin`] to the relay).

use serde_json::{Value, json};
use std::collections::BTreeSet;

const HANDSHAKE: u64 = 0;
const FRAME: u64 = 1;
const CLOSE: u64 = 2;
const HELLO: u64 = 3;

/// `Lw6`, the error codes of a reply (818348 `em`).
pub mod code {
    pub const INVALID_PAYLOAD: u32 = 4000;
    pub const INVALID_COMMAND: u32 = 4002;
    pub const INVALID_EVENT: u32 = 4004;
    pub const INVALID_PERMISSIONS: u32 = 4006;
    pub const INVALID_CLIENTID: u32 = 4007;
    pub const INVALID_TOKEN: u32 = 4009;
    pub const OAUTH2_ERROR: u32 = 5000;
    pub const UNKNOWN_ERROR: u32 = 1000;
    /// The close codes (`eT`).
    pub const CLOSE_NORMAL: u32 = 1000;
    pub const CLOSE_UNSUPPORTED: u32 = 1003;
    pub const INVALID_ORIGIN: u32 = 4001;
}

/// What the bridge needs to know about the activity and the account; the caller refreshes it as the world changes.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub application_id: String,
    /// The application's name: the `name` of a `SET_ACTIVITY` that leaves it out.
    pub application_name: String,
    /// The two party privacy settings (friends, voice channel) an embedded activity's flags carry (182892 `o`).
    pub party_privacy: (bool, bool),
    /// Whether the application's bot is a member of the activity's guild, which grants the `bot` scope: `None` when
    /// that cannot be told.
    pub bot_member: Option<bool>,
    /// `https://{app}.discordsays.com`, the only origin that may talk.
    pub origin: String,
    pub frame_id: String,
    /// The `user` of READY (639621): id, username, discriminator, global_name, avatar, flags, ...
    pub user: Value,
    pub channel_id: Option<String>,
    pub guild_id: Option<String>,
    /// The users in the instance, as objects.
    pub participants: Vec<Value>,
    pub locale: String,
    pub cdn_host: String,
    pub api_endpoint: String,
    pub custom_id: Option<String>,
    pub referrer_id: Option<String>,
    /// Current channel metadata for `GET_CHANNEL`.
    pub channel: Option<Value>,
    /// Current guild metadata for `GET_GUILD`.
    pub guild: Option<Value>,
    /// Channels in the current guild for `GET_CHANNELS`.
    pub guild_channels: Vec<Value>,
    /// Serialized channel permission bitmask string for `GET_CHANNEL_PERMISSIONS`.
    pub channel_permissions: String,
    /// Current user's guild member object for `GET_CURRENT_USER_GUILD_MEMBER`.
    pub current_guild_member: Option<Value>,
    /// Known guild member objects for `GET_GUILD_MEMBER`.
    pub guild_members: Vec<Value>,
    /// Relationships list for `GET_RELATIONSHIPS`.
    pub relationships: Vec<Value>,
}

/// A command that cannot be answered from local state.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// `AUTHORIZE`: the user decides (the consent UI), then the code comes back.
    Authorize { nonce: String, args: Value },
    /// `AUTHENTICATE`: the app's own access token, checked at `GET /oauth2/@me` with that token as Bearer.
    Authenticate { nonce: String, token: String },
    /// `OPEN_EXTERNAL_LINK`.
    OpenExternalLink { nonce: String, url: String },
    /// `REQUEST_PROXY_TICKET_REFRESH`.
    ProxyTicket { nonce: String },
    /// `ENCOURAGE_HW_ACCELERATION`: the host may ask the user to turn hardware acceleration on, then answers
    /// `{enabled}` with the setting as it is.
    EncourageHardwareAcceleration { nonce: String },
    /// `SHARE_LINK` (module 529999 / 342384): open the Activity share modal with a generated activity link.
    ShareLink {
        nonce: String,
        message: String,
        custom_id: Option<String>,
        link_id: Option<String>,
    },
    /// `SHARE_CONTENT` (module 529999): open the Activity share modal with custom title/subtitle/media.
    ShareContent { nonce: String, args: Value },
    /// `OPEN_SHARE_MOMENT_DIALOG` (module 190930): open the Activity Share Moment modal for a Discord CDN media URL.
    ShareMoment { nonce: String, media_url: String },
    /// `GET_ENTITLEMENTS` / `GET_ENTITLEMENTS_EMBEDDED`.
    GetEntitlements { nonce: String, cmd: String },
    /// `GET_SKUS` / `GET_SKUS_EMBEDDED`.
    GetSkus { nonce: String, cmd: String },
    /// `OPEN_INVITE_DIALOG`.
    OpenInviteDialog { nonce: String },
    /// `GET_QUEST_ENROLLMENT_STATUS` (module 596339 `LX`).
    GetQuestEnrollmentStatus { nonce: String, quest_id: String },
    /// `QUEST_START_TIMER` (module 596339 `LX`).
    QuestStartTimer { nonce: String, quest_id: String },
    /// `GET_QUEST` (module 596339 `LX`).
    GetQuest { nonce: String },
    /// `SUBSCRIBE` to `QUEST_ENROLLMENT_STATUS_UPDATE` (module 596339 `yk`): the host checks the quest belongs to the
    /// activity, then answers with [`Bridge::quest_subscribed`] or an error.
    QuestEnrollmentSubscribe { nonce: String, quest_id: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A message for the page (to [`Bridge::origin`]).
    Post(Value),
    /// A CLOSE the page should get, after which the connection is over.
    Close { code: u32, message: String },
    /// Needs an answer later through [`Bridge::answer`].
    Ask(Ask),
    /// The page asked for something this host does not do; logged by the caller at debug.
    Unhandled(String),
    /// The page closed the connection (the activity is left unless the code is normal, then an error shows).
    Disconnected { code: u32 },
}

#[derive(Debug, Default)]
pub struct Bridge {
    origin: Option<String>,
    authenticated: bool,
    /// An AUTHORIZE waits for the user (`authorization.authing`).
    authing: bool,
    /// The page sits in the picture-in-picture window.
    pip: bool,
    scopes: BTreeSet<String>,
    subscriptions: BTreeSet<String>,
    /// The `quest_id` arguments of the `QUEST_ENROLLMENT_STATUS_UPDATE` subscriptions.
    quest_subscriptions: BTreeSet<String>,
}

fn error(cmd: &str, nonce: &str, code: u32, message: &str) -> Value {
    json!([FRAME, {"cmd": cmd, "data": {"code": code, "message": message}, "evt": "ERROR", "nonce": nonce}])
}

fn reply(cmd: &str, nonce: &str, data: Value) -> Value {
    json!([FRAME, {"cmd": cmd, "data": data, "evt": null, "nonce": nonce}])
}

fn dispatch(evt: &str, data: Value) -> Value {
    json!([FRAME, {"cmd": "DISPATCH", "data": data, "evt": evt, "nonce": null}])
}

/// Who may run a command or subscribe to an event: the `scope` of its handler in module 596339.
#[derive(Debug, Clone, Copy)]
enum Scope {
    /// No scope, or `RPC_EMBEDDED_APP_SCOPE`, which every page has from its handshake on.
    Open,
    /// `RPC_AUTHENTICATED_SCOPE`, given by a successful `AUTHENTICATE`.
    Authenticated,
    /// `$any`: one of these OAuth2 scopes of the authenticated token.
    Any(&'static [&'static str]),
    /// `$all`: every one of them.
    All(&'static [&'static str]),
}

/// The events a page may subscribe to from here, with their scopes.
const EVENTS: &[(&str, Scope)] = &[
    ("ACTIVITY_LAYOUT_MODE_UPDATE", Scope::Open),
    ("ACTIVITY_PIP_MODE_UPDATE", Scope::Open),
    ("ORIENTATION_UPDATE", Scope::Authenticated),
    ("THERMAL_STATE_UPDATE", Scope::Authenticated),
    (
        "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE",
        Scope::Authenticated,
    ),
    ("CURRENT_USER_UPDATE", Scope::Any(&["identify"])),
    (
        "CURRENT_GUILD_MEMBER_UPDATE",
        Scope::All(&["identify", "guilds.members.read"]),
    ),
    ("RELATIONSHIP_UPDATE", Scope::Any(&["relationships.read"])),
    ("ENTITLEMENT_CREATE", Scope::Authenticated),
    ("QUEST_ENROLLMENT_STATUS_UPDATE", Scope::Any(&["identify"])),
];

/// The scope of a command's handler (module 596339). `bot` is held while the application's bot is a member of the
/// guild ([`Context::bot_member`]).
fn command_scope(cmd: &str) -> Scope {
    match cmd {
        "USER_SETTINGS_GET_LOCALE"
        | "GET_QUEST_ENROLLMENT_STATUS"
        | "QUEST_START_TIMER"
        | "GET_QUEST" => Scope::Any(&["identify"]),
        "GET_CHANNEL" => Scope::Any(&[
            "rpc",
            "guilds",
            "guilds.channels.read",
            "bot",
            "sdk.social_layer",
        ]),
        "GET_CHANNELS" => Scope::Any(&["rpc", "bot", "sdk.social_layer"]),
        "GET_GUILD" => Scope::Any(&["rpc", "bot"]),
        "GET_CHANNEL_PERMISSIONS" => {
            Scope::Any(&["guilds.members.read", "guilds.channels.read", "bot"])
        }
        "GET_CURRENT_USER_GUILD_MEMBER" => Scope::Any(&["guilds.members.read", "bot"]),
        "GET_RELATIONSHIPS" => Scope::Any(&["relationships.read"]),
        "GET_GUILD_MEMBER" => Scope::Any(&["bot"]),
        "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS"
        | "REQUEST_PROXY_TICKET_REFRESH"
        | "SET_CONFIG"
        | "GET_ENTITLEMENTS"
        | "GET_ENTITLEMENTS_EMBEDDED"
        | "GET_SKUS"
        | "GET_SKUS_EMBEDDED"
        | "OPEN_INVITE_DIALOG"
        | "OPEN_EXTERNAL_LINK"
        | "SHARE_LINK"
        | "OPEN_SHARE_MOMENT_DIALOG" => Scope::Authenticated,
        _ => Scope::Open,
    }
}

/// The user as READY carries it to a page (223769 `handleConnect`): without `avatar` when there is none, since the
/// SDK's READY schema takes a string or nothing there and drops a READY with `null`.
fn ready_user(user: &Value) -> Value {
    let mut user = user.clone();
    if let Some(fields) = user.as_object_mut()
        && fields.get("avatar").is_some_and(Value::is_null)
    {
        fields.remove("avatar");
    }
    user
}

/// The participant list (596339 `Rb`): `nickname` only for a participant who has one (`r ?? void 0`).
fn participants(ctx: &Context) -> Value {
    let list: Vec<Value> = ctx
        .participants
        .iter()
        .map(|participant| {
            let mut participant = participant.clone();
            if let Some(fields) = participant.as_object_mut()
                && fields.get("nickname").is_some_and(Value::is_null)
            {
                fields.remove("nickname");
            }
            participant
        })
        .collect();
    json!({ "participants": list })
}

/// `ActivityFlags` (module 652215).
mod activity_flags {
    pub const INSTANCE: u64 = 1;
    pub const JOIN: u64 = 2;
    pub const PARTY_PRIVACY_FRIENDS: u64 = 64;
    pub const PARTY_PRIVACY_VOICE_CHANNEL: u64 = 128;
    pub const EMBEDDED: u64 = 256;
}

/// `INVALID_ACTIVITY_SECRET` of `Lw6`.
const INVALID_ACTIVITY_SECRET: u32 = 5005;

/// Applications whose secrets may equal the party id (`LZ`).
const SECRETS_MAY_MATCH_PARTY: &[&str] = &["1402418171662569542"];

/// What the `SET_ACTIVITY` handler (module 596339) makes of an embedded page's activity and answers with: `name` and
/// `type` filled in, the application and the `embedded` platform, `instance` and the party's privacy turned into
/// flags, buttons split into labels and `metadata.button_urls`, second timestamps made milliseconds. `None` for a
/// `null` activity. Image keys go out as sent; the official client swaps them for the application's asset ids.
fn embedded_activity(
    ctx: &Context,
    activity: &Value,
    now_ms: u64,
) -> Result<Option<Value>, (u32, String)> {
    let Some(sent) = activity.as_object() else {
        return Ok(None);
    };
    let mut activity = sent.clone();
    let buttons = activity.remove("buttons");
    if activity.get("name").is_none_or(Value::is_null) {
        activity.insert("name".into(), json!(ctx.application_name));
    }
    if activity.get("type").is_none_or(Value::is_null) {
        activity.insert("type".into(), json!(0));
    }
    activity.insert("application_id".into(), json!(ctx.application_id));
    activity.insert("platform".into(), json!("embedded"));
    let instance = activity
        .remove("instance")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if let Some(party) = activity.get_mut("party").and_then(Value::as_object_mut) {
        party.remove("privacy");
    }
    let has_join = activity
        .get("secrets")
        .is_some_and(|secrets| !secrets["join"].is_null());
    // 182892 `E` for an embedded page: `EMBEDDED` and both privacy settings, whatever the party's privacy.
    let mut flags = activity_flags::EMBEDDED;
    if instance {
        flags |= activity_flags::INSTANCE;
    }
    if has_join {
        flags |= activity_flags::JOIN;
    }
    if ctx.party_privacy.0 {
        flags |= activity_flags::PARTY_PRIVACY_FRIENDS;
    }
    if ctx.party_privacy.1 {
        flags |= activity_flags::PARTY_PRIVACY_VOICE_CHANNEL;
    }
    activity.insert("flags".into(), json!(flags));
    if let Some(secrets) = activity.get("secrets").and_then(Value::as_object) {
        let values: Vec<&str> = secrets
            .values()
            .filter_map(Value::as_str)
            .filter(|value| !value.is_empty())
            .collect();
        let party_id = activity.get("party").and_then(|party| party["id"].as_str());
        let exempt = SECRETS_MAY_MATCH_PARTY.contains(&ctx.application_id.as_str());
        if party_id.is_some_and(|id| values.contains(&id)) && !exempt {
            return Err((
                INVALID_ACTIVITY_SECRET,
                "secrets cannot match the party id".to_owned(),
            ));
        }
        let mut unique = values.clone();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() < values.len() {
            return Err((INVALID_ACTIVITY_SECRET, "secrets must be unique".to_owned()));
        }
        if buttons.is_some() {
            return Err((
                INVALID_ACTIVITY_SECRET,
                "secrets cannot currently be sent with buttons".to_owned(),
            ));
        }
    }
    let mut metadata = serde_json::Map::new();
    if let Some(buttons) = &buttons {
        let list = buttons.as_array().cloned().unwrap_or_default();
        metadata.insert(
            "button_urls".into(),
            Value::Array(list.iter().map(|button| button["url"].clone()).collect()),
        );
        activity.insert(
            "buttons".into(),
            Value::Array(list.iter().map(|button| button["label"].clone()).collect()),
        );
    }
    activity.insert("metadata".into(), Value::Object(metadata));
    // A number more than two digits shorter than the clock is in seconds.
    let clock_digits = now_ms.to_string().len() as i64;
    if let Some(stamps) = activity
        .get_mut("timestamps")
        .and_then(Value::as_object_mut)
    {
        for key in ["start", "end"] {
            let Some(stamp) = stamps.get(key).filter(|stamp| stamp.is_number()) else {
                continue;
            };
            let digits = match stamp.as_i64() {
                Some(whole) => whole.to_string().len(),
                None => stamp.as_f64().unwrap_or(0.0).to_string().len(),
            } as i64;
            if clock_digits - digits > 2 {
                let millis = (stamp.as_f64().unwrap_or(0.0) * 1000.0).floor();
                stamps.insert(key.into(), json!(millis as u64));
            }
        }
    }
    Ok(Some(Value::Object(activity)))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

impl Bridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// The origin the page has to be addressed at, once it has shaken hands.
    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    pub fn authenticated(&self) -> bool {
        self.authenticated
    }

    /// Whether the connection holds the OAuth2 scope `name`. `bot` is the official client's own grant while the
    /// application's bot is a member of the guild, given from the handshake on (596339 `handleHandshake`); when the
    /// membership is not known it counts as held, so nothing the official client would allow is refused.
    fn holds(&self, name: &str, ctx: &Context) -> bool {
        self.scopes.contains(name) || (name == "bot" && ctx.bot_member != Some(false))
    }

    /// Whether the connection holds `scope` (722306 `A`).
    fn permits(&self, scope: Scope, ctx: &Context) -> bool {
        match scope {
            Scope::Open => true,
            Scope::Authenticated => self.authenticated,
            Scope::Any(list) => list.iter().any(|name| self.holds(name, ctx)),
            Scope::All(list) => list.iter().all(|name| self.holds(name, ctx)),
        }
    }

    /// `layout_mode` of `ACTIVITY_LAYOUT_MODE_UPDATE` (596339 `ys`): `PIP` 1 in the picture-in-picture window, else
    /// `FOCUSED` 0.
    fn layout_mode(&self) -> u8 {
        u8::from(self.pip)
    }

    /// What the host posts when the frame has loaded (358415 `em`): the query parameters and the frame id.
    pub fn hello(ctx: &Context, query: &Value) -> Value {
        let mut payload = query.clone();
        payload["frame_id"] = json!(ctx.frame_id);
        payload["platform"] = json!("desktop");
        payload["discord_shim"] = json!("1");
        json!([HELLO, payload])
    }

    /// One message of the page. `origin` is the sender's origin as the browser reports it.
    pub fn handle(&mut self, origin: &str, data: &Value, ctx: &Context) -> Vec<Action> {
        let Some(list) = data.as_array() else {
            return vec![Action::Close {
                code: code::CLOSE_UNSUPPORTED,
                message: "Payload not recognized encoding".to_owned(),
            }];
        };
        let (Some(op), Some(payload)) = (list.first().and_then(Value::as_u64), list.get(1)) else {
            return vec![Action::Close {
                code: code::CLOSE_UNSUPPORTED,
                message: "Payload not recognized encoding".to_owned(),
            }];
        };
        match op {
            HANDSHAKE => self.handshake(origin, payload, ctx),
            FRAME => self.frame(origin, payload, ctx),
            CLOSE => {
                self.origin = None;
                let code = payload["code"].as_u64().unwrap_or(1000) as u32;
                vec![
                    Action::Close {
                        code,
                        message: payload["message"].as_str().unwrap_or_default().to_owned(),
                    },
                    Action::Disconnected { code },
                ]
            }
            _ => vec![Action::Close {
                code: code::CLOSE_UNSUPPORTED,
                message: "Payload not recognized encoding".to_owned(),
            }],
        }
    }

    fn handshake(&mut self, origin: &str, payload: &Value, ctx: &Context) -> Vec<Action> {
        let close = |message: &str| {
            vec![Action::Close {
                code: code::CLOSE_UNSUPPORTED,
                message: message.to_owned(),
            }]
        };
        if self.origin.is_some() {
            return close("Already connected");
        }
        // `v` 1 only, `encoding` json only, `client_id` and `frame_id` strings.
        if payload["v"].as_u64() != Some(1) {
            return vec![Action::Close {
                code: 4004,
                message: "Invalid version".to_owned(),
            }];
        }
        if payload["encoding"].as_str().is_some_and(|e| e != "json") {
            return vec![Action::Close {
                code: 4005,
                message: "Erlpack cannot be used on this client".to_owned(),
            }];
        }
        let (Some(client_id), Some(frame_id)) =
            (payload["client_id"].as_str(), payload["frame_id"].as_str())
        else {
            return close("Invalid handshake");
        };
        if frame_id != ctx.frame_id {
            return close("Unrecognized iframe ID");
        }
        if client_id.is_empty() {
            return vec![Action::Close {
                code: 4000,
                message: "No Client ID Specified".to_owned(),
            }];
        }
        // The page must come from the activity's own origin and name its own application.
        if origin != ctx.origin || client_id != ctx.application_id {
            return vec![Action::Close {
                code: code::INVALID_ORIGIN,
                message: "Invalid Origin".to_owned(),
            }];
        }
        self.origin = Some(origin.to_owned());
        vec![Action::Post(json!([FRAME, {
            "cmd": "DISPATCH",
            "evt": "READY",
            "nonce": null,
            "data": {
                "v": 1,
                "config": {
                    "cdn_host": ctx.cdn_host,
                    "api_endpoint": ctx.api_endpoint,
                    "environment": "production",
                },
                "user": ready_user(&ctx.user),
            }
        }]))]
    }

    fn frame(&mut self, origin: &str, payload: &Value, ctx: &Context) -> Vec<Action> {
        let Some(known) = self.origin.clone() else {
            return vec![Action::Close {
                code: code::CLOSE_UNSUPPORTED,
                message: "Not connected".to_owned(),
            }];
        };
        if origin != known {
            self.origin = None;
            return vec![Action::Close {
                code: code::INVALID_ORIGIN,
                message: "Origin has changed".to_owned(),
            }];
        }
        // A frame may also arrive as a JSON string.
        let parsed;
        let payload = if let Some(text) = payload.as_str() {
            match serde_json::from_str::<Value>(text) {
                Ok(value) => {
                    parsed = value;
                    &parsed
                }
                Err(_) => {
                    return vec![Action::Close {
                        code: code::CLOSE_UNSUPPORTED,
                        message: "Payload not recognized encoding".to_owned(),
                    }];
                }
            }
        } else {
            payload
        };
        let cmd = payload["cmd"].as_str().unwrap_or_default();
        let nonce = payload["nonce"].as_str().unwrap_or_default();
        if nonce.is_empty() {
            return vec![Action::Post(error(
                cmd,
                nonce,
                code::INVALID_PAYLOAD,
                "Payload requires a nonce",
            ))];
        }
        let args = &payload["args"];
        let post = |value: Value| vec![Action::Post(value)];
        if !self.permits(command_scope(cmd), ctx) {
            return post(error(
                cmd,
                nonce,
                code::INVALID_PERMISSIONS,
                "Not authenticated or invalid scope",
            ));
        }
        match cmd {
            "AUTHORIZE" => {
                // Module 596339 `[AUTHORIZE]` handler, in its order.
                let client = args["client_id"].as_str().unwrap_or_default();
                if client.is_empty() {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_CLIENTID,
                        "No client id provided",
                    ));
                }
                if self.authenticated {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_COMMAND,
                        "Already authenticated",
                    ));
                }
                if self.authing {
                    return post(error(cmd, nonce, code::INVALID_COMMAND, "Already authing"));
                }
                if args["response_type"].as_str() == Some("token") {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_COMMAND,
                        "Authorization response_type \"token\" is not supported",
                    ));
                }
                if client != ctx.application_id {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_CLIENTID,
                        "Application does not match the connection's",
                    ));
                }
                self.authing = true;
                vec![Action::Ask(Ask::Authorize {
                    nonce: nonce.to_owned(),
                    args: args.clone(),
                })]
            }
            "AUTHENTICATE" => {
                let Some(token) = args["access_token"].as_str().filter(|t| !t.is_empty()) else {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_TOKEN,
                        "No access token provided",
                    ));
                };
                if self.authenticated {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_COMMAND,
                        "Already authenticated",
                    ));
                }
                vec![Action::Ask(Ask::Authenticate {
                    nonce: nonce.to_owned(),
                    token: token.to_owned(),
                })]
            }
            "GET_CONTEXT" => post(reply(
                cmd,
                nonce,
                json!({
                    "surface": {"type": 0, "channel_id": ctx.channel_id, "guild_id": ctx.guild_id},
                    "launch": {
                        "custom_id": ctx.custom_id,
                        "referrer_id": ctx.referrer_id,
                        "interaction_id": null,
                    },
                    "platform": "desktop",
                }),
            )),
            "GET_CURRENT_USER" => post(reply(cmd, nonce, ctx.user.clone())),
            "GET_USER" => {
                let id = args["id"].as_str().unwrap_or_default();
                let found = std::iter::once(&ctx.user)
                    .chain(ctx.participants.iter())
                    .find(|user| user["id"].as_str() == Some(id))
                    .cloned()
                    .unwrap_or(Value::Null);
                post(reply(cmd, nonce, found))
            }
            "GET_PLATFORM_BEHAVIORS" => {
                post(reply(cmd, nonce, json!({"iosKeyboardResizesView": true})))
            }
            "USER_SETTINGS_GET_LOCALE" => post(reply(cmd, nonce, json!({"locale": ctx.locale}))),
            "ENCOURAGE_HW_ACCELERATION" => vec![Action::Ask(Ask::EncourageHardwareAcceleration {
                nonce: nonce.to_owned(),
            })],
            "CAPTURE_LOG" | "SEND_ANALYTICS_EVENT" => post(reply(cmd, nonce, Value::Null)),
            "SET_ORIENTATION_LOCK_STATE" => post(reply(cmd, nonce, Value::Null)),
            "SET_CONFIG" => post(reply(
                cmd,
                nonce,
                json!({"use_interactive_pip": args["use_interactive_pip"].as_bool().unwrap_or(false)}),
            )),
            "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS" => {
                post(reply(cmd, nonce, participants(ctx)))
            }
            "GET_CHANNEL" => {
                let requested = args["channel_id"].as_str().or(ctx.channel_id.as_deref());
                let Some(wanted_id) = requested else {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_PAYLOAD,
                        "No channel_id provided",
                    ));
                };
                if let Some(channel) = ctx
                    .channel
                    .as_ref()
                    .filter(|c| c["id"].as_str() == Some(wanted_id))
                {
                    post(reply(cmd, nonce, channel.clone()))
                } else if let Some(found) = ctx
                    .guild_channels
                    .iter()
                    .find(|c| c["id"].as_str() == Some(wanted_id))
                {
                    // A channel of the list carries only its id, name and type; the SDK's channel schema also
                    // wants its guild and the voice state and message arrays.
                    let mut channel = found.clone();
                    if let Some(fields) = channel.as_object_mut() {
                        fields
                            .entry("guild_id")
                            .or_insert_with(|| json!(ctx.guild_id));
                        fields.entry("voice_states").or_insert_with(|| json!([]));
                        fields.entry("messages").or_insert_with(|| json!([]));
                    }
                    post(reply(cmd, nonce, channel))
                } else {
                    post(reply(
                        cmd,
                        nonce,
                        json!({
                            "id": wanted_id,
                            "guild_id": ctx.guild_id,
                            "type": 0,
                            "voice_states": [],
                            "messages": [],
                        }),
                    ))
                }
            }
            "GET_CHANNEL_PERMISSIONS" => {
                let perms = if ctx.channel_permissions.is_empty() {
                    "0"
                } else {
                    ctx.channel_permissions.as_str()
                };
                post(reply(cmd, nonce, json!({ "permissions": perms })))
            }
            "GET_GUILD" => post(reply(cmd, nonce, ctx.guild.clone().unwrap_or(Value::Null))),
            "GET_CHANNELS" => post(reply(cmd, nonce, json!({ "channels": ctx.guild_channels }))),
            "GET_CURRENT_USER_GUILD_MEMBER" => post(reply(
                cmd,
                nonce,
                ctx.current_guild_member.clone().unwrap_or(Value::Null),
            )),
            "GET_GUILD_MEMBER" => {
                let user_id = args["user_id"]
                    .as_str()
                    .or_else(|| args["id"].as_str())
                    .unwrap_or_default();
                let found = ctx
                    .guild_members
                    .iter()
                    .find(|m| m["user"]["id"].as_str() == Some(user_id))
                    .cloned()
                    .or_else(|| {
                        ctx.current_guild_member
                            .as_ref()
                            .filter(|_| ctx.user["id"].as_str() == Some(user_id))
                            .cloned()
                    })
                    .unwrap_or(Value::Null);
                post(reply(cmd, nonce, found))
            }
            "GET_RELATIONSHIPS" => post(reply(
                cmd,
                nonce,
                json!({ "relationships": ctx.relationships }),
            )),
            "GET_ENTITLEMENTS" | "GET_ENTITLEMENTS_EMBEDDED" => {
                vec![Action::Ask(Ask::GetEntitlements {
                    nonce: nonce.to_owned(),
                    cmd: cmd.to_owned(),
                })]
            }
            "GET_SKUS" | "GET_SKUS_EMBEDDED" => {
                vec![Action::Ask(Ask::GetSkus {
                    nonce: nonce.to_owned(),
                    cmd: cmd.to_owned(),
                })]
            }
            "OPEN_INVITE_DIALOG" => {
                vec![Action::Ask(Ask::OpenInviteDialog {
                    nonce: nonce.to_owned(),
                })]
            }
            "GET_QUEST_ENROLLMENT_STATUS" => {
                let Some(quest_id) = args["quest_id"].as_str().filter(|s| !s.is_empty()) else {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_PAYLOAD,
                        "quest_id is required",
                    ));
                };
                vec![Action::Ask(Ask::GetQuestEnrollmentStatus {
                    nonce: nonce.to_owned(),
                    quest_id: quest_id.to_owned(),
                })]
            }
            "QUEST_START_TIMER" => {
                let Some(quest_id) = args["quest_id"].as_str().filter(|s| !s.is_empty()) else {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_PAYLOAD,
                        "quest_id is required",
                    ));
                };
                vec![Action::Ask(Ask::QuestStartTimer {
                    nonce: nonce.to_owned(),
                    quest_id: quest_id.to_owned(),
                })]
            }
            "GET_QUEST" => vec![Action::Ask(Ask::GetQuest {
                nonce: nonce.to_owned(),
            })],
            // The activity's presence is answered as the official client answers; this client does not publish it.
            "SET_ACTIVITY" => match embedded_activity(ctx, &args["activity"], now_ms()) {
                Ok(activity) => post(reply(cmd, nonce, activity.unwrap_or(Value::Null))),
                Err((code, message)) => post(error(cmd, nonce, code, &message)),
            },
            "REQUEST_PROXY_TICKET_REFRESH" => {
                vec![Action::Ask(Ask::ProxyTicket {
                    nonce: nonce.to_owned(),
                })]
            }
            "OPEN_EXTERNAL_LINK" => {
                let url = args["url"].as_str().unwrap_or_default();
                if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() > 8000
                {
                    return post(reply(cmd, nonce, json!({"opened": false})));
                }
                vec![Action::Ask(Ask::OpenExternalLink {
                    nonce: nonce.to_owned(),
                    url: url.to_owned(),
                })]
            }
            "SHARE_LINK" => {
                vec![Action::Ask(Ask::ShareLink {
                    nonce: nonce.to_owned(),
                    message: args["message"].as_str().unwrap_or_default().to_owned(),
                    custom_id: args["custom_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    link_id: args["link_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                })]
            }
            "SHARE_CONTENT" => {
                vec![Action::Ask(Ask::ShareContent {
                    nonce: nonce.to_owned(),
                    args: args.clone(),
                })]
            }
            "OPEN_SHARE_MOMENT_DIALOG" => {
                let media_url = args["mediaUrl"]
                    .as_str()
                    .or_else(|| args["media_url"].as_str())
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let is_cdn = media_url.starts_with("https://cdn.discordapp.com/")
                    || media_url.starts_with("https://media.discordapp.net/");
                if !is_cdn {
                    return vec![Action::Post(error(
                        cmd,
                        nonce,
                        code::INVALID_PAYLOAD,
                        "mediaUrl must be a Discord CDN URL",
                    ))];
                }
                vec![Action::Ask(Ask::ShareMoment {
                    nonce: nonce.to_owned(),
                    media_url,
                })]
            }
            "SUBSCRIBE" | "UNSUBSCRIBE" => {
                let evt = payload["evt"].as_str().unwrap_or_default();
                let Some(&(_, scope)) = EVENTS.iter().find(|(name, _)| *name == evt) else {
                    return vec![
                        Action::Post(error(
                            cmd,
                            nonce,
                            code::INVALID_EVENT,
                            &format!("Invalid event: {evt}"),
                        )),
                        Action::Unhandled(format!("{cmd} {evt}")),
                    ];
                };
                if !self.permits(scope, ctx) {
                    return post(error(
                        cmd,
                        nonce,
                        code::INVALID_PERMISSIONS,
                        "Not authenticated or invalid scope",
                    ));
                }
                if evt == "QUEST_ENROLLMENT_STATUS_UPDATE" {
                    let Some(quest_id) = args["quest_id"].as_str().filter(|s| !s.is_empty()) else {
                        return post(error(
                            cmd,
                            nonce,
                            code::INVALID_PAYLOAD,
                            "quest_id is required",
                        ));
                    };
                    if cmd == "SUBSCRIBE" {
                        return vec![Action::Ask(Ask::QuestEnrollmentSubscribe {
                            nonce: nonce.to_owned(),
                            quest_id: quest_id.to_owned(),
                        })];
                    }
                    self.quest_subscriptions.remove(quest_id);
                    if self.quest_subscriptions.is_empty() {
                        self.subscriptions.remove(evt);
                    }
                    return post(reply(cmd, nonce, json!({"evt": evt})));
                }
                let mut out = vec![Action::Post(reply(cmd, nonce, json!({"evt": evt})))];
                if cmd == "SUBSCRIBE" {
                    self.subscriptions.insert(evt.to_owned());
                    // The state is pushed at once for these (596339 `yd.SUBSCRIBE` and the first run of the
                    // participants and current user handlers). A desktop has no thermal state and no screen
                    // orientation to tell, so those two wait for a change that never comes.
                    match evt {
                        "ACTIVITY_LAYOUT_MODE_UPDATE" => out.push(Action::Post(dispatch(
                            evt,
                            json!({"layout_mode": self.layout_mode()}),
                        ))),
                        "ACTIVITY_PIP_MODE_UPDATE" => out.push(Action::Post(dispatch(
                            evt,
                            json!({"is_pip_mode": self.pip}),
                        ))),
                        "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE" => {
                            out.push(Action::Post(dispatch(evt, participants(ctx))))
                        }
                        "CURRENT_USER_UPDATE" => {
                            out.push(Action::Post(dispatch(evt, ctx.user.clone())))
                        }
                        _ => {}
                    }
                } else {
                    self.subscriptions.remove(evt);
                }
                out
            }
            other => vec![
                Action::Post(error(
                    other,
                    nonce,
                    code::INVALID_COMMAND,
                    &format!("Invalid command: {other}"),
                )),
                Action::Unhandled(other.to_owned()),
            ],
        }
    }

    /// The answer to an [`Ask`]. `Ok` carries the command's `data`; `Err` the error code and message.
    pub fn answer(
        &mut self,
        cmd: &str,
        nonce: &str,
        result: Result<Value, (u32, String)>,
    ) -> Action {
        if cmd == "AUTHORIZE" {
            self.authing = false;
        }
        match result {
            Ok(data) => {
                if cmd == "AUTHENTICATE" {
                    self.authenticated = true;
                    for scope in data["scopes"].as_array().into_iter().flatten() {
                        if let Some(scope) = scope.as_str() {
                            self.scopes.insert(scope.to_owned());
                        }
                    }
                }
                Action::Post(reply(cmd, nonce, data))
            }
            Err((code, message)) => Action::Post(error(cmd, nonce, code, &message)),
        }
    }

    /// The page moved into or out of the picture-in-picture window: subscribers are told.
    pub fn set_pip(&mut self, pip: bool) -> Vec<Action> {
        if self.pip == pip {
            return Vec::new();
        }
        self.pip = pip;
        let mut out = Vec::new();
        if self.subscriptions.contains("ACTIVITY_PIP_MODE_UPDATE") {
            out.push(Action::Post(dispatch(
                "ACTIVITY_PIP_MODE_UPDATE",
                json!({"is_pip_mode": pip}),
            )));
        }
        // 449571 dispatches `ACTIVITY_LAYOUT_MODE_UPDATE` (PIP or FOCUSED) whenever the frame moves.
        if self.subscriptions.contains("ACTIVITY_LAYOUT_MODE_UPDATE") {
            out.push(Action::Post(dispatch(
                "ACTIVITY_LAYOUT_MODE_UPDATE",
                json!({"layout_mode": self.layout_mode()}),
            )));
        }
        out
    }

    /// Pushes the participant list to a page that subscribed to it.
    pub fn participants_changed(&self, ctx: &Context) -> Vec<Action> {
        if self
            .subscriptions
            .contains("ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE")
        {
            vec![Action::Post(dispatch(
                "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE",
                participants(ctx),
            ))]
        } else {
            Vec::new()
        }
    }

    /// The host found the quest of a `QUEST_ENROLLMENT_STATUS_UPDATE` subscription: the subscription is answered, then
    /// the current status is pushed (module 596339 replies `{evt}` and dispatches the first payload right after).
    pub fn quest_subscribed(&mut self, nonce: &str, quest_id: &str, payload: Value) -> Vec<Action> {
        let evt = "QUEST_ENROLLMENT_STATUS_UPDATE";
        self.subscriptions.insert(evt.to_owned());
        self.quest_subscriptions.insert(quest_id.to_owned());
        vec![
            Action::Post(reply("SUBSCRIBE", nonce, json!({"evt": evt}))),
            Action::Post(dispatch(evt, payload)),
        ]
    }

    /// Pushes `QUEST_ENROLLMENT_STATUS_UPDATE` to a page subscribed to that quest (module 596339).
    pub fn quest_enrollment_status(&self, quest_id: &str, payload: Value) -> Vec<Action> {
        if self.quest_subscriptions.contains(quest_id) {
            vec![Action::Post(dispatch(
                "QUEST_ENROLLMENT_STATUS_UPDATE",
                payload,
            ))]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context {
        Context {
            application_id: "880".into(),
            origin: "https://880.discordsays.com".into(),
            frame_id: "frame-1".into(),
            user: json!({"id": "9", "username": "me"}),
            channel_id: Some("55".into()),
            guild_id: Some("44".into()),
            participants: vec![json!({"id": "9", "username": "me"})],
            locale: "en-US".into(),
            cdn_host: "cdn.discordapp.com".into(),
            api_endpoint: "//discord.com/api".into(),
            ..Default::default()
        }
    }

    const ORIGIN: &str = "https://880.discordsays.com";

    fn shaken() -> (Bridge, Context) {
        let mut bridge = Bridge::new();
        let ctx = ctx();
        let out = bridge.handle(
            ORIGIN,
            &json!([0, {"v": 1, "encoding": "json", "client_id": "880", "frame_id": "frame-1"}]),
            &ctx,
        );
        assert_eq!(out.len(), 1);
        (bridge, ctx)
    }

    fn command(bridge: &mut Bridge, ctx: &Context, cmd: &str, args: Value) -> Vec<Action> {
        bridge.handle(
            ORIGIN,
            &json!([1, {"cmd": cmd, "args": args, "nonce": "n1"}]),
            ctx,
        )
    }

    #[test]
    fn the_handshake_answers_ready_with_the_user_and_the_config() {
        let mut bridge = Bridge::new();
        let out = bridge.handle(
            ORIGIN,
            &json!([0, {"v": 1, "encoding": "json", "client_id": "880", "frame_id": "frame-1"}]),
            &ctx(),
        );
        let Action::Post(message) = &out[0] else {
            panic!("expected READY");
        };
        assert_eq!(message[0], 1);
        assert_eq!(message[1]["evt"], "READY");
        assert_eq!(message[1]["data"]["v"], 1);
        assert_eq!(message[1]["data"]["user"]["id"], "9");
        assert_eq!(message[1]["data"]["config"]["environment"], "production");
        assert_eq!(bridge.origin(), Some(ORIGIN));
    }

    #[test]
    fn a_handshake_from_the_wrong_place_is_closed() {
        let good =
            json!([0, {"v": 1, "encoding": "json", "client_id": "880", "frame_id": "frame-1"}]);
        let closed = |out: Vec<Action>, expected: u32| {
            assert_eq!(out.len(), 1);
            let Action::Close { code, .. } = &out[0] else {
                panic!("expected a close, got {out:?}");
            };
            assert_eq!(*code, expected);
        };
        // The origin must be the activity's own.
        closed(
            Bridge::new().handle("https://evil.example", &good, &ctx()),
            4001,
        );
        // The frame id must be the one the host registered.
        let wrong_frame = json!([0, {"v": 1, "client_id": "880", "frame_id": "other"}]);
        closed(Bridge::new().handle(ORIGIN, &wrong_frame, &ctx()), 1003);
        // The page may not name another application.
        let wrong_app = json!([0, {"v": 1, "client_id": "1", "frame_id": "frame-1"}]);
        closed(Bridge::new().handle(ORIGIN, &wrong_app, &ctx()), 4001);
        // Erlpack is refused, other versions too.
        let etf =
            json!([0, {"v": 1, "encoding": "etf", "client_id": "880", "frame_id": "frame-1"}]);
        closed(Bridge::new().handle(ORIGIN, &etf, &ctx()), 4005);
        let v2 = json!([0, {"v": 2, "client_id": "880", "frame_id": "frame-1"}]);
        closed(Bridge::new().handle(ORIGIN, &v2, &ctx()), 4004);
        // A second handshake is refused.
        let (mut bridge, ctx) = shaken();
        closed(bridge.handle(ORIGIN, &good, &ctx), 1003);
        // Anything that is not an array is not a message.
        closed(Bridge::new().handle(ORIGIN, &json!({"a": 1}), &ctx), 1003);
    }

    #[test]
    fn frames_need_a_nonce_and_a_known_command() {
        let (mut bridge, ctx) = shaken();
        let out = bridge.handle(
            ORIGIN,
            &json!([1, {"cmd": "GET_CONTEXT", "args": {}}]),
            &ctx,
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4000);
        let out = command(&mut bridge, &ctx, "SELECT_VOICE_CHANNEL", json!({}));
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4002);
        assert_eq!(message[1]["evt"], "ERROR");
        assert_eq!(out[1], Action::Unhandled("SELECT_VOICE_CHANNEL".into()));
    }

    #[test]
    fn a_frame_from_another_origin_closes_the_connection() {
        let (mut bridge, ctx) = shaken();
        let out = bridge.handle(
            "https://other.example",
            &json!([1, {"cmd": "GET_CONTEXT", "nonce": "n"}]),
            &ctx,
        );
        assert!(matches!(out[0], Action::Close { code: 4001, .. }));
        assert_eq!(bridge.origin(), None);
    }

    #[test]
    fn local_state_commands_answer_from_the_context() {
        let (mut bridge, ctx) = shaken();
        let Action::Post(message) = &command(&mut bridge, &ctx, "GET_CONTEXT", json!({}))[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["surface"]["channel_id"], "55");
        assert_eq!(message[1]["data"]["surface"]["type"], 0);
        assert_eq!(message[1]["data"]["platform"], "desktop");
        assert_eq!(message[1]["nonce"], "n1");
        let Action::Post(message) = &command(&mut bridge, &ctx, "GET_USER", json!({"id": "9"}))[0]
        else {
            panic!()
        };
        assert_eq!(message[1]["data"]["username"], "me");
        let Action::Post(message) = &command(&mut bridge, &ctx, "GET_USER", json!({"id": "77"}))[0]
        else {
            panic!()
        };
        assert!(message[1]["data"].is_null());
        let Action::Post(message) =
            &command(&mut bridge, &ctx, "GET_PLATFORM_BEHAVIORS", json!({}))[0]
        else {
            panic!()
        };
        assert_eq!(message[1]["data"]["iosKeyboardResizesView"], true);
    }

    #[test]
    fn authenticated_commands_refuse_until_authenticate_succeeds() {
        let (mut bridge, ctx) = shaken();
        let out = command(
            &mut bridge,
            &ctx,
            "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS",
            json!({}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4006);
        // AUTHENTICATE asks the host, which checks the token; only a success unlocks the rest.
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHENTICATE",
            json!({"access_token": "tok"}),
        );
        assert_eq!(
            out[0],
            Action::Ask(Ask::Authenticate {
                nonce: "n1".into(),
                token: "tok".into()
            })
        );
        let done = bridge.answer(
            "AUTHENTICATE",
            "n1",
            Ok(json!({"scopes": ["identify"], "user": {"id": "9"}})),
        );
        assert!(matches!(done, Action::Post(_)));
        assert!(bridge.authenticated());
        let out = command(
            &mut bridge,
            &ctx,
            "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS",
            json!({}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["participants"][0]["id"], "9");
    }

    #[test]
    fn authenticate_without_a_token_is_invalid_token() {
        let (mut bridge, ctx) = shaken();
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHENTICATE",
            json!({"access_token": null}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4009);
    }

    #[test]
    fn authorize_must_name_this_application_and_goes_to_the_user() {
        let (mut bridge, ctx) = shaken();
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHORIZE",
            json!({"client_id": "1", "scope": ["identify"]}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4007);
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHORIZE",
            json!({"client_id": "880", "scope": ["identify"], "response_type": "token"}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4002);
        assert_eq!(
            message[1]["data"]["message"],
            "Authorization response_type \"token\" is not supported"
        );
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHORIZE",
            json!({"client_id": "880", "scope": ["identify"], "response_type": "code"}),
        );
        assert!(matches!(&out[0], Action::Ask(Ask::Authorize { nonce, .. }) if nonce == "n1"));
        // Until the user has answered, a second AUTHORIZE is refused; the answer frees it.
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHORIZE",
            json!({"client_id": "880", "scope": ["identify"], "response_type": "code"}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["message"], "Already authing");
        bridge.answer(
            "AUTHORIZE",
            "n1",
            Err((
                code::OAUTH2_ERROR,
                "User cancelled authorization".to_owned(),
            )),
        );
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHORIZE",
            json!({"client_id": "880", "scope": ["identify"], "response_type": "code"}),
        );
        assert!(matches!(&out[0], Action::Ask(Ask::Authorize { .. })));
    }

    #[test]
    fn the_pip_state_is_pushed_to_subscribers_when_it_changes() {
        let (mut bridge, ctx) = shaken();
        assert!(bridge.set_pip(true).is_empty());
        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "ACTIVITY_PIP_MODE_UPDATE");
        let Action::Post(pushed) = &out[1] else {
            panic!()
        };
        assert_eq!(pushed[1]["data"]["is_pip_mode"], true);
        assert!(bridge.set_pip(true).is_empty());
        let out = bridge.set_pip(false);
        let Action::Post(pushed) = &out[0] else {
            panic!()
        };
        assert_eq!(pushed[1]["data"]["is_pip_mode"], false);
    }

    #[test]
    fn subscribe_pushes_the_state_and_unknown_events_are_invalid() {
        let (mut bridge, ctx) = shaken();
        let out = command_evt(
            &mut bridge,
            &ctx,
            "SUBSCRIBE",
            "ACTIVITY_LAYOUT_MODE_UPDATE",
        );
        assert_eq!(out.len(), 2);
        let Action::Post(pushed) = &out[1] else {
            panic!()
        };
        assert_eq!(pushed[1]["evt"], "ACTIVITY_LAYOUT_MODE_UPDATE");
        assert_eq!(pushed[1]["data"]["layout_mode"], 0);
        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "MESSAGE_CREATE");
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4004);
        // The participants event needs authentication.
        let out = command_evt(
            &mut bridge,
            &ctx,
            "SUBSCRIBE",
            "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE",
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["code"], 4006);
        // Only a subscribed page hears about participants.
        assert!(bridge.participants_changed(&ctx).is_empty());
    }

    fn command_evt(bridge: &mut Bridge, ctx: &Context, cmd: &str, evt: &str) -> Vec<Action> {
        bridge.handle(
            ORIGIN,
            &json!([1, {"cmd": cmd, "evt": evt, "args": {}, "nonce": "n1"}]),
            ctx,
        )
    }

    #[test]
    fn a_page_close_is_echoed_and_reported() {
        let (mut bridge, ctx) = shaken();
        let out = bridge.handle(ORIGIN, &json!([2, {"code": 1000}]), &ctx);
        assert!(matches!(out[0], Action::Close { code: 1000, .. }));
        assert_eq!(out[1], Action::Disconnected { code: 1000 });
        assert_eq!(bridge.origin(), None);
    }

    #[test]
    fn hello_carries_the_frame_id_and_the_platform() {
        let hello = Bridge::hello(&ctx(), &json!({"instance_id": "C1"}));
        assert_eq!(hello[0], 3);
        assert_eq!(hello[1]["frame_id"], "frame-1");
        assert_eq!(hello[1]["platform"], "desktop");
        assert_eq!(hello[1]["instance_id"], "C1");
    }

    #[test]
    fn external_links_must_be_http() {
        let (mut bridge, ctx) = shaken();
        bridge.answer("AUTHENTICATE", "a", Ok(json!({"scopes": ["identify"]})));
        let out = command(
            &mut bridge,
            &ctx,
            "OPEN_EXTERNAL_LINK",
            json!({"url": "file:///c:/x"}),
        );
        let Action::Post(message) = &out[0] else {
            panic!()
        };
        assert_eq!(message[1]["data"]["opened"], false);
        let out = command(
            &mut bridge,
            &ctx,
            "OPEN_EXTERNAL_LINK",
            json!({"url": "https://example.com"}),
        );
        assert!(matches!(&out[0], Action::Ask(Ask::OpenExternalLink { .. })));
    }

    #[test]
    fn authenticated_activity_sdk_commands_and_subscriptions_succeed() {
        let (mut bridge, mut ctx) = shaken();
        ctx.channel = Some(json!({"id": "55", "guild_id": "44", "name": "general", "type": 0}));
        ctx.channel_permissions = "1024".into();
        ctx.current_guild_member = Some(json!({"user": {"id": "9"}, "nick": "MeNick"}));
        ctx.relationships = vec![json!({"type": 1, "user": {"id": "77", "username": "pal"}})];

        bridge.answer(
            "AUTHENTICATE",
            "auth1",
            Ok(json!({"scopes": ["identify", "guilds", "guilds.members.read", "relationships.read"]})),
        );

        let out = command(
            &mut bridge,
            &ctx,
            "GET_CHANNEL",
            json!({"channel_id": "55"}),
        );
        let Action::Post(ch) = &out[0] else { panic!() };
        assert_eq!(ch[1]["data"]["name"], "general");

        let out = command(&mut bridge, &ctx, "GET_CHANNEL_PERMISSIONS", json!({}));
        let Action::Post(perms) = &out[0] else {
            panic!()
        };
        assert_eq!(perms[1]["data"]["permissions"], "1024");

        let out = command(
            &mut bridge,
            &ctx,
            "GET_CURRENT_USER_GUILD_MEMBER",
            json!({}),
        );
        let Action::Post(member) = &out[0] else {
            panic!()
        };
        assert_eq!(member[1]["data"]["nick"], "MeNick");

        let out = command(&mut bridge, &ctx, "GET_RELATIONSHIPS", json!({}));
        let Action::Post(rels) = &out[0] else {
            panic!()
        };
        assert_eq!(rels[1]["data"]["relationships"][0]["user"]["id"], "77");

        let out = command(&mut bridge, &ctx, "GET_ENTITLEMENTS_EMBEDDED", json!({}));
        assert!(matches!(
            &out[0],
            Action::Ask(Ask::GetEntitlements { cmd, .. }) if cmd == "GET_ENTITLEMENTS_EMBEDDED"
        ));

        let out = command(&mut bridge, &ctx, "GET_SKUS_EMBEDDED", json!({}));
        assert!(matches!(
            &out[0],
            Action::Ask(Ask::GetSkus { cmd, .. }) if cmd == "GET_SKUS_EMBEDDED"
        ));

        // A desktop has neither a thermal state nor a screen orientation: the subscription is answered, nothing is
        // pushed (596339 `OY` is UNHANDLED, ORIENTATION_UPDATE is for the phone lens preview only).
        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "THERMAL_STATE_UPDATE");
        assert_eq!(out.len(), 1);
        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "ORIENTATION_UPDATE");
        assert_eq!(out.len(), 1);
        let Action::Post(answer) = &out[0] else {
            panic!()
        };
        assert_eq!(answer[1]["data"]["evt"], "ORIENTATION_UPDATE");

        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "CURRENT_USER_UPDATE");
        let Action::Post(user_evt) = &out[1] else {
            panic!()
        };
        assert_eq!(user_evt[1]["data"]["id"], "9");

        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "RELATIONSHIP_UPDATE");
        assert_eq!(out.len(), 1);
    }

    fn post_of(out: &[Action]) -> &Value {
        match out.first() {
            Some(Action::Post(message)) => message,
            other => panic!("expected a post, got {other:?}"),
        }
    }

    #[test]
    fn ready_leaves_out_an_avatar_the_user_does_not_have() {
        // The SDK's READY schema has `avatar: string().optional()`: a null there and the page never sees READY.
        let mut ctx = ctx();
        ctx.user = json!({"id": "9", "username": "me", "discriminator": "0", "avatar": null, "global_name": null});
        let out = Bridge::new().handle(
            ORIGIN,
            &json!([0, {"v": 1, "encoding": "json", "client_id": "880", "frame_id": "frame-1", "sdk_version": "1.7.0"}]),
            &ctx,
        );
        let ready = post_of(&out);
        assert_eq!(
            ready[1],
            json!({
                "cmd": "DISPATCH",
                "evt": "READY",
                "nonce": null,
                "data": {
                    "v": 1,
                    "config": {
                        "cdn_host": "cdn.discordapp.com",
                        "api_endpoint": "//discord.com/api",
                        "environment": "production",
                    },
                    "user": {"id": "9", "username": "me", "discriminator": "0", "global_name": null},
                }
            })
        );
        ctx.user["avatar"] = json!("a_1");
        let out = Bridge::new().handle(
            ORIGIN,
            &json!([0, {"v": 1, "client_id": "880", "frame_id": "frame-1"}]),
            &ctx,
        );
        assert_eq!(post_of(&out)[1]["data"]["user"]["avatar"], "a_1");
        // GET_CURRENT_USER keeps the null, as 639621 makes it.
        ctx.user["avatar"] = Value::Null;
        let (mut bridge, _) = shaken();
        let out = command(&mut bridge, &ctx, "GET_CURRENT_USER", json!({}));
        assert_eq!(post_of(&out)[1]["data"].get("avatar"), Some(&Value::Null));
    }

    #[test]
    fn participants_carry_a_nickname_only_when_there_is_one() {
        let (mut bridge, mut ctx) = shaken();
        ctx.participants = vec![
            json!({"id": "9", "username": "me", "discriminator": "0", "flags": 0, "bot": false, "nickname": null}),
            json!({"id": "7", "username": "pal", "discriminator": "0", "flags": 0, "bot": false, "nickname": "Pal"}),
        ];
        bridge.answer("AUTHENTICATE", "a", Ok(json!({"scopes": ["identify"]})));
        let out = command(
            &mut bridge,
            &ctx,
            "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS",
            json!({}),
        );
        let list = &post_of(&out)[1]["data"]["participants"];
        assert!(list[0].get("nickname").is_none());
        assert_eq!(list[1]["nickname"], "Pal");
        let out = command_evt(
            &mut bridge,
            &ctx,
            "SUBSCRIBE",
            "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE",
        );
        let Action::Post(pushed) = &out[1] else {
            panic!()
        };
        assert!(
            pushed[1]["data"]["participants"][0]
                .get("nickname")
                .is_none()
        );
        let Action::Post(changed) = &bridge.participants_changed(&ctx)[0] else {
            panic!()
        };
        assert!(
            changed[1]["data"]["participants"][0]
                .get("nickname")
                .is_none()
        );
        assert_eq!(changed[1]["data"]["participants"][1]["nickname"], "Pal");
    }

    #[test]
    fn set_activity_answers_the_activity_the_official_handler_makes() {
        let (mut bridge, mut ctx) = shaken();
        ctx.application_name = "Wordle".into();
        ctx.party_privacy = (true, false);
        // What an embedded game sends: no name, no type, a join secret and a private party.
        let out = command(
            &mut bridge,
            &ctx,
            "SET_ACTIVITY",
            json!({"activity": {
                "state": "Playing",
                "timestamps": {"start": 1_700_000_000},
                "assets": {"large_image": "servericon"},
                "secrets": {"join": "inst-1"},
                "party": {"id": "party-1", "privacy": 1, "size": [1, 4]},
                "instance": true,
            }}),
        );
        let answer = post_of(&out);
        assert_eq!(answer[1]["cmd"], "SET_ACTIVITY");
        assert!(answer[1]["evt"].is_null());
        let activity = &answer[1]["data"];
        assert_eq!(activity["name"], "Wordle");
        assert_eq!(activity["type"], 0);
        assert_eq!(activity["application_id"], "880");
        assert_eq!(activity["platform"], "embedded");
        assert_eq!(activity["state"], "Playing");
        assert_eq!(activity["timestamps"]["start"], 1_700_000_000_000u64);
        assert!(activity.get("instance").is_none());
        assert!(activity["party"].get("privacy").is_none());
        assert_eq!(activity["party"]["size"], json!([1, 4]));
        // EMBEDDED | INSTANCE | JOIN | PARTY_PRIVACY_FRIENDS.
        assert_eq!(activity["flags"], 256 + 1 + 2 + 64);
        assert_eq!(activity["metadata"], json!({}));
        // A name and a type of its own are kept; buttons become labels and urls.
        let out = command(
            &mut bridge,
            &ctx,
            "SET_ACTIVITY",
            json!({"activity": {"name": "Own", "type": 3, "buttons": [{"label": "Go", "url": "https://x.example"}]}}),
        );
        let activity = &post_of(&out)[1]["data"];
        assert_eq!(activity["name"], "Own");
        assert_eq!(activity["type"], 3);
        assert_eq!(activity["buttons"], json!(["Go"]));
        assert_eq!(
            activity["metadata"]["button_urls"],
            json!(["https://x.example"])
        );
        // A null activity clears it and answers null.
        let out = command(&mut bridge, &ctx, "SET_ACTIVITY", json!({"activity": null}));
        assert!(post_of(&out)[1]["data"].is_null());
        // Secrets must differ from the party id.
        let out = command(
            &mut bridge,
            &ctx,
            "SET_ACTIVITY",
            json!({"activity": {"secrets": {"join": "p"}, "party": {"id": "p"}}}),
        );
        assert_eq!(post_of(&out)[1]["data"]["code"], 5005);
    }

    #[test]
    fn commands_need_the_scopes_their_handlers_name() {
        let (mut bridge, mut ctx) = shaken();
        // An application without a bot in the guild.
        ctx.bot_member = Some(false);
        ctx.channel = Some(
            json!({"id": "55", "guild_id": "44", "name": "general", "type": 0, "voice_states": [], "messages": []}),
        );
        // The scopes an embedded game such as Wordle authorizes.
        bridge.answer(
            "AUTHENTICATE",
            "a",
            Ok(json!({"scopes": ["identify", "rpc.activities.write", "guilds.members.read", "applications.commands"]})),
        );
        let locale = command(&mut bridge, &ctx, "USER_SETTINGS_GET_LOCALE", json!({}));
        assert_eq!(post_of(&locale)[1]["data"], json!({"locale": "en-US"}));
        let perms = command(&mut bridge, &ctx, "GET_CHANNEL_PERMISSIONS", json!({}));
        assert_eq!(post_of(&perms)[1]["data"]["permissions"], "0");
        // GET_CHANNEL wants rpc, guilds, guilds.channels.read, bot or sdk.social_layer.
        let channel = command(
            &mut bridge,
            &ctx,
            "GET_CHANNEL",
            json!({"channel_id": "55"}),
        );
        assert_eq!(post_of(&channel)[1]["evt"], "ERROR");
        assert_eq!(post_of(&channel)[1]["data"]["code"], 4006);
        let relationships = command(&mut bridge, &ctx, "GET_RELATIONSHIPS", json!({}));
        assert_eq!(post_of(&relationships)[1]["data"]["code"], 4006);
        // Before AUTHENTICATE even an `identify` command is refused; the embedded scope commands are not.
        let (mut fresh, _) = shaken();
        let locale = command(&mut fresh, &ctx, "USER_SETTINGS_GET_LOCALE", json!({}));
        assert_eq!(post_of(&locale)[1]["data"]["code"], 4006);
        let activity = command(&mut fresh, &ctx, "SET_ACTIVITY", json!({"activity": null}));
        assert!(post_of(&activity)[1]["evt"].is_null());
        let link = command(
            &mut fresh,
            &ctx,
            "OPEN_EXTERNAL_LINK",
            json!({"url": "https://example.com"}),
        );
        assert_eq!(post_of(&link)[1]["data"]["code"], 4006);
        // With `guilds` the channel comes back in the SDK's shape.
        let (mut wider, _) = shaken();
        wider.answer(
            "AUTHENTICATE",
            "a",
            Ok(json!({"scopes": ["identify", "guilds"]})),
        );
        let channel = command(&mut wider, &ctx, "GET_CHANNEL", json!({"channel_id": "55"}));
        assert_eq!(post_of(&channel)[1]["data"]["name"], "general");
        // Another channel of the guild comes back with the arrays the SDK's channel schema requires.
        ctx.guild_channels = vec![json!({"id": "56", "name": "voice", "type": 2})];
        let channel = command(&mut wider, &ctx, "GET_CHANNEL", json!({"channel_id": "56"}));
        assert_eq!(
            post_of(&channel)[1]["data"],
            json!({"id": "56", "name": "voice", "type": 2, "guild_id": "44", "voice_states": [], "messages": []})
        );
    }

    #[test]
    fn the_bot_scope_follows_the_bot_s_membership_and_is_held_when_unknown() {
        let bot_commands = [
            "GET_CHANNEL",
            "GET_CHANNELS",
            "GET_GUILD",
            "GET_CHANNEL_PERMISSIONS",
            "GET_CURRENT_USER_GUILD_MEMBER",
            "GET_GUILD_MEMBER",
        ];
        let refused = |bridge: &mut Bridge, ctx: &Context, cmd: &str| {
            let out = command(
                bridge,
                ctx,
                cmd,
                json!({"channel_id": "55", "user_id": "9"}),
            );
            post_of(&out)[1]["data"]["code"] == 4006
        };
        // Only `identify`: every one of these is refused when the bot is known not to be in the guild.
        let (mut bridge, mut ctx) = shaken();
        bridge.answer("AUTHENTICATE", "a", Ok(json!({"scopes": ["identify"]})));
        ctx.bot_member = Some(false);
        for cmd in bot_commands {
            assert!(refused(&mut bridge, &ctx, cmd), "{cmd} should be refused");
        }
        // A bot in the guild grants them, before AUTHENTICATE too, as the official handshake does.
        ctx.bot_member = Some(true);
        let (mut fresh, _) = shaken();
        for cmd in bot_commands {
            assert!(!refused(&mut bridge, &ctx, cmd), "{cmd} should be allowed");
            assert!(!refused(&mut fresh, &ctx, cmd), "{cmd} should be allowed");
        }
        // When the membership cannot be told, nothing the official client might allow is refused.
        ctx.bot_member = None;
        for cmd in bot_commands {
            assert!(!refused(&mut bridge, &ctx, cmd), "{cmd} should be allowed");
        }
        // Commands that never take `bot` are unaffected.
        let (mut fresh, _) = shaken();
        assert!(refused(&mut fresh, &ctx, "GET_RELATIONSHIPS"));
        assert!(refused(&mut fresh, &ctx, "USER_SETTINGS_GET_LOCALE"));
    }

    #[test]
    fn a_second_authenticate_is_an_invalid_command() {
        let (mut bridge, ctx) = shaken();
        bridge.answer("AUTHENTICATE", "a", Ok(json!({"scopes": ["identify"]})));
        let out = command(
            &mut bridge,
            &ctx,
            "AUTHENTICATE",
            json!({"access_token": "t"}),
        );
        assert_eq!(post_of(&out)[1]["data"]["code"], 4002);
        assert_eq!(post_of(&out)[1]["data"]["message"], "Already authenticated");
    }

    #[test]
    fn the_layout_mode_follows_the_picture_in_picture_window() {
        let (mut bridge, ctx) = shaken();
        let out = command_evt(
            &mut bridge,
            &ctx,
            "SUBSCRIBE",
            "ACTIVITY_LAYOUT_MODE_UPDATE",
        );
        let Action::Post(pushed) = &out[1] else {
            panic!()
        };
        assert_eq!(pushed[1]["data"], json!({"layout_mode": 0}));
        let out = bridge.set_pip(true);
        assert_eq!(out.len(), 1);
        let Action::Post(pushed) = &out[0] else {
            panic!()
        };
        assert_eq!(pushed[1]["evt"], "ACTIVITY_LAYOUT_MODE_UPDATE");
        assert_eq!(pushed[1]["data"], json!({"layout_mode": 1}));
        let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", "ACTIVITY_PIP_MODE_UPDATE");
        let Action::Post(pushed) = &out[1] else {
            panic!()
        };
        assert_eq!(pushed[1]["data"], json!({"is_pip_mode": true}));
        // Both subscribers hear the way back.
        assert_eq!(bridge.set_pip(false).len(), 2);
    }

    #[test]
    fn orientation_and_thermal_state_need_authentication() {
        let (mut bridge, ctx) = shaken();
        for evt in ["ORIENTATION_UPDATE", "THERMAL_STATE_UPDATE"] {
            let out = command_evt(&mut bridge, &ctx, "SUBSCRIBE", evt);
            assert_eq!(post_of(&out)[1]["data"]["code"], 4006);
        }
    }

    #[test]
    fn quest_commands_and_enrollment_event_require_identify_and_forward_to_host() {
        let (mut bridge, ctx) = shaken();
        // Before `identify`, quest commands are refused with INVALID_PERMISSIONS (4006).
        let out = command(&mut bridge, &ctx, "GET_QUEST", json!({}));
        assert_eq!(post_of(&out)[1]["data"]["code"], 4006);
        let out = command(
            &mut bridge,
            &ctx,
            "QUEST_START_TIMER",
            json!({"quest_id": "q1"}),
        );
        assert_eq!(post_of(&out)[1]["data"]["code"], 4006);

        // After `identify`, all three commands ask the host.
        bridge.answer("AUTHENTICATE", "a", Ok(json!({"scopes": ["identify"]})));
        assert_eq!(
            command(&mut bridge, &ctx, "GET_QUEST", json!({})),
            vec![Action::Ask(Ask::GetQuest {
                nonce: "n1".to_owned(),
            })]
        );
        assert_eq!(
            command(
                &mut bridge,
                &ctx,
                "GET_QUEST_ENROLLMENT_STATUS",
                json!({"quest_id": "q1"}),
            ),
            vec![Action::Ask(Ask::GetQuestEnrollmentStatus {
                nonce: "n1".to_owned(),
                quest_id: "q1".to_owned(),
            })]
        );
        assert_eq!(
            command(
                &mut bridge,
                &ctx,
                "QUEST_START_TIMER",
                json!({"quest_id": "q1"}),
            ),
            vec![Action::Ask(Ask::QuestStartTimer {
                nonce: "n1".to_owned(),
                quest_id: "q1".to_owned(),
            })]
        );

        // Subscribing to QUEST_ENROLLMENT_STATUS_UPDATE waits for the host: nothing is answered until it checks
        // the quest (module 596339 `yk` throws "Quest not found" for a quest of another application).
        let subscribe = |bridge: &mut Bridge, quest_id: Value| {
            bridge.handle(
                &ctx.origin,
                &json!([FRAME, {
                    "cmd": "SUBSCRIBE",
                    "evt": "QUEST_ENROLLMENT_STATUS_UPDATE",
                    "args": {"quest_id": quest_id},
                    "nonce": "s1",
                }]),
                &ctx,
            )
        };
        let missing = subscribe(&mut bridge, Value::Null);
        assert_eq!(post_of(&missing)[1]["evt"], "ERROR");
        let sub = subscribe(&mut bridge, json!("q1"));
        assert_eq!(
            sub,
            vec![Action::Ask(Ask::QuestEnrollmentSubscribe {
                nonce: "s1".to_owned(),
                quest_id: "q1".to_owned(),
            })]
        );
        let payload = json!({
            "quest_id": "q1",
            "is_enrolled": true,
            "enrolled_at": "2026-12-09T00:00:00Z",
        });
        // Before the host confirms, no push reaches the page.
        assert!(
            bridge
                .quest_enrollment_status("q1", payload.clone())
                .is_empty()
        );
        let confirmed = bridge.quest_subscribed("s1", "q1", payload.clone());
        assert_eq!(confirmed.len(), 2);
        let (Action::Post(ack), Action::Post(first)) = (&confirmed[0], &confirmed[1]) else {
            panic!()
        };
        assert_eq!(ack[1]["cmd"], "SUBSCRIBE");
        assert_eq!(ack[1]["nonce"], "s1");
        assert_eq!(ack[1]["data"]["evt"], "QUEST_ENROLLMENT_STATUS_UPDATE");
        assert_eq!(first[1]["evt"], "QUEST_ENROLLMENT_STATUS_UPDATE");
        assert_eq!(first[1]["data"]["is_enrolled"], true);
        // Later pushes only reach the subscribed quest.
        assert_eq!(
            bridge.quest_enrollment_status("q1", payload.clone()).len(),
            1
        );
        assert!(
            bridge
                .quest_enrollment_status("q2", payload.clone())
                .is_empty()
        );
        let unsub = bridge.handle(
            &ctx.origin,
            &json!([FRAME, {
                "cmd": "UNSUBSCRIBE",
                "evt": "QUEST_ENROLLMENT_STATUS_UPDATE",
                "args": {"quest_id": "q1"},
                "nonce": "u1",
            }]),
            &ctx,
        );
        assert_eq!(
            post_of(&unsub)[1]["data"]["evt"],
            "QUEST_ENROLLMENT_STATUS_UPDATE"
        );
        assert!(bridge.quest_enrollment_status("q1", payload).is_empty());
    }
}
