//! The OAuth2 consent modal an Embedded App SDK `AUTHORIZE` opens (modules 610056, 716965, 596339 `DI`, 647053, 123677).
//!
//! The official order (`DI` in 596339): the request is parsed, the application's integration types decide GUILD or
//! USER install, then `GET /oauth2/authorize?...` and `GET /applications/{id}/disclosures` run together. When the
//! request is `prompt=none` and the GET says `authorized` with every disclosure acknowledged, the grant is renewed
//! without a modal (`POST /oauth2/authorize` with `authorize: true`). Otherwise the modal shows; Cancel posts
//! `authorize: false` and the SDK is told what the returned `location` says, the close button and Escape tell it
//! "User cancelled authorization", Authorize posts `authorize: true`, then the disclosures are acknowledged and the
//! `code` of the returned `location` goes back to the page.
//!
//! Granting is the user's decision: a capture build (`--features capture`, the parity and test harness) never
//! sends an `authorize: true` POST, and does not post the Cancel button's `authorize: false` either; it answers the
//! page as the close button does. `CLOUDCORD_ALLOW_AUTHORIZE` lifts that for a deliberate run.

use super::oauth_spec::{self as spec, P};
use super::{Root, avatar_source, color, icon};
use crate::net::Request;
use crate::parity::Parity;
use crate::ui::motion::Posed as _;
use dc_webhost::sdk;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, HighlightStyle, InteractiveText, IntoElement,
    ScrollHandle, SharedString, StyledText, Window, canvas, deferred, div, img, prelude::*, px,
    rgba,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

pub(super) const GUILD_INSTALL: u64 = 0;
/// The nonce of a grant the client asks for itself, with a redirect URI, whose answered location goes back to the one
/// who asked (610056's `callback`) instead of an activity: `caller-<who>`.
pub(super) const CALLER: &str = "caller-";
/// The nonce prefix of a flow opened from a clicked link (`next_link_nonce`).
const LINK: &str = "link-";
pub(super) const USER_INSTALL: u64 = 1;
/// `APPLICATIONS_COMMANDS` and `BOT`, the scopes that need a server chosen in a guild install.
const COMMANDS: &str = "applications.commands";
const BOT: &str = "bot";
const WEBHOOK: &str = "webhook.incoming";
/// Application flag bit 33, `PARENT`: the application's terms apply to all its games (`G.t`).
const PARENT_FLAG: u64 = 1 << 33;
/// Application flag bit 30, `PARTNER`: the install type step labels the application Partner (`b7` of 735991).
const PARTNER_FLAG: u64 = 1 << 30;
/// The sentinel at the end of the content counts as seen this close to the end of the scroll (measured: the sentinel
/// sits 701px into the content of the golden's 739px, whose viewport is 445px; 294 - 256 = 38, one pixel is the
/// sentinel's own height).
const END_SLACK: f32 = 37.;

/// What a request to authorize carries (`DI`'s destructured argument).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Args {
    pub client_id: String,
    pub response_type: String,
    /// The console link's consent (module 910316) passes one for PlayStation; the SDK flow refuses any.
    pub redirect_uri: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub state: Option<String>,
    pub nonce: Option<String>,
    pub scopes: Vec<String>,
    pub permissions: u64,
    pub guild_id: Option<String>,
    pub channel_id: Option<String>,
    pub prompt: Option<String>,
    pub integration_type: Option<u64>,
    /// `disable_guild_select`: a link that names its server can lock the server select on it.
    pub disable_guild_select: bool,
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// `DI`'s first checks, in its order; the `scopes` field wins over `scope` when it is not empty (`AUTHORIZE`).
pub(super) fn parse_args(args: &Value) -> Result<Args, (u32, String)> {
    let client_id = text_of(&args["client_id"])
        .ok_or((sdk::code::OAUTH2_ERROR, "No Client ID provided".to_owned()))?;
    if !args["redirect_uri"].is_null() {
        return Err((
            sdk::code::OAUTH2_ERROR,
            "Redirect URI cannot be used in the RPC OAuth2 Authorization flow".to_owned(),
        ));
    }
    let raw = match &args["scopes"] {
        Value::String(text) if !text.is_empty() => &args["scopes"],
        Value::Array(items) if !items.is_empty() => &args["scopes"],
        _ => &args["scope"],
    };
    let scopes = match raw {
        Value::String(text) => text
            .split(' ')
            .filter(|scope| !scope.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };
    Ok(Args {
        client_id,
        response_type: text_of(&args["response_type"]).unwrap_or_else(|| "code".to_owned()),
        redirect_uri: None,
        code_challenge: text_of(&args["code_challenge"]),
        code_challenge_method: text_of(&args["code_challenge_method"]),
        state: text_of(&args["state"]),
        nonce: text_of(&args["nonce"]),
        scopes,
        permissions: text_of(&args["permissions"])
            .and_then(|text| text.parse().ok())
            .unwrap_or(0),
        guild_id: text_of(&args["guild_id"]),
        channel_id: text_of(&args["channel_id"]),
        prompt: text_of(&args["prompt"]),
        integration_type: text_of(&args["integration_type"]).and_then(|text| text.parse().ok()),
        disable_guild_select: false,
    })
}

/// `J.e` (123677): `rpc.api` is dropped, and `bot` brings `applications.commands` along.
pub(super) fn requested_scopes(raw: &[String]) -> Vec<String> {
    let mut scopes: Vec<String> = raw
        .iter()
        .filter(|scope| !spec::HIDDEN.contains(&scope.as_str()))
        .cloned()
        .collect();
    if scopes.iter().any(|scope| scope == BOT) && !scopes.iter().any(|scope| scope == COMMANDS) {
        scopes.push(COMMANDS.to_owned());
    }
    scopes
}

/// `k$` filtered by the request: what the modal lists, in the modal's order.
pub(super) fn account_scopes(requested: &[String]) -> Vec<&'static str> {
    spec::ORDER
        .iter()
        .copied()
        .filter(|scope| requested.iter().any(|asked| asked == scope))
        .collect()
}

/// The error the modal shows for a request it cannot grant.
pub(super) fn scope_error(requested: &[String]) -> Option<String> {
    if requested.is_empty() {
        return Some("No scopes were provided.".to_owned());
    }
    requested
        .iter()
        .find(|scope| {
            !spec::ORDER.contains(&scope.as_str())
                && !spec::ACCEPTED_EXTRA.contains(&scope.as_str())
        })
        .map(|scope| format!("Invalid scope: {scope}"))
}

/// A query value, percent-encoded outside the unreserved set; a space is `%20`.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn query(pairs: &[(&str, Option<String>)]) -> String {
    pairs
        .iter()
        .filter_map(|(name, value)| Some(format!("{name}={}", encode(value.as_deref()?))))
        .collect::<Vec<_>>()
        .join("&")
}

/// The `response_type` of a request, left out when it has none: a link without one (a bot invite) sends none, as
/// `qY` and `Gq` leave an undefined one out of the query. `code` without a `redirect_uri` is refused ("Missing
/// \"redirect_uri\" in request.").
fn response_type(args: &Args) -> Option<String> {
    Some(args.response_type.clone()).filter(|kind| !kind.is_empty())
}

/// `qY` (716965): the GET the modal's data comes from. `scopes` are the request's, unfiltered.
pub(super) fn authorize_get_route(args: &Args, integration: u64) -> String {
    format!(
        "/oauth2/authorize?{}",
        query(&[
            ("client_id", Some(args.client_id.clone())),
            ("response_type", response_type(args)),
            ("redirect_uri", args.redirect_uri.clone()),
            ("code_challenge", args.code_challenge.clone()),
            ("code_challenge_method", args.code_challenge_method.clone()),
            ("scope", Some(args.scopes.join(" "))),
            ("state", args.state.clone()),
            ("integration_type", Some(integration.to_string())),
            ("nonce", args.nonce.clone()),
        ])
    )
}

/// `Gq` (716965): the POST's route, with the filtered scopes.
pub(super) fn authorize_post_route(args: &Args, requested: &[String]) -> String {
    format!(
        "/oauth2/authorize?{}",
        query(&[
            ("client_id", Some(args.client_id.clone())),
            ("response_type", response_type(args)),
            ("redirect_uri", args.redirect_uri.clone()),
            ("code_challenge", args.code_challenge.clone()),
            ("code_challenge_method", args.code_challenge_method.clone()),
            ("scope", Some(requested.join(" "))),
            ("state", args.state.clone()),
            ("nonce", args.nonce.clone()),
        ])
    )
}

/// Where the user was when the grant was asked for (`location_context`): `"10000"` and type 10000 when unknown.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Location {
    pub guild_id: Option<String>,
    pub channel_id: Option<String>,
    pub channel_type: Option<u64>,
}

/// `Gq`'s body. `guild` is the server picked for a guild install.
pub(super) fn post_body(
    authorize: bool,
    integration: u64,
    permissions: u64,
    guild: Option<&str>,
    location: &Location,
) -> Value {
    let guild = guild.filter(|_| integration == GUILD_INSTALL);
    let mut body = json!({
        "permissions": permissions.to_string(),
        "authorize": authorize,
        "integration_type": integration,
        "location_context": {
            "guild_id": location.guild_id.clone().unwrap_or_else(|| "10000".to_owned()),
            "channel_id": location.channel_id.clone().unwrap_or_else(|| "10000".to_owned()),
            "channel_type": location.channel_type.unwrap_or(10000),
        },
    });
    if let Some(guild) = guild {
        body["guild_id"] = json!(guild);
    }
    body
}

/// What the SDK is told once `location` is known (the `AUTHORIZE` handler's `.then`).
pub(super) fn reply_from_location(location: &str) -> Result<Value, (u32, String)> {
    let params = location_params(location);
    let get = |name: &str| {
        params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    if let Some(error) = get("error").filter(|error| !error.is_empty()) {
        let description = get("error_description").unwrap_or("unknown error");
        return Err((
            sdk::code::OAUTH2_ERROR,
            format!("OAuth2 Error: {error}: {description}"),
        ));
    }
    match get("code") {
        Some(code) => Ok(json!({ "code": code })),
        None => Err((
            sdk::code::OAUTH2_ERROR,
            "OAuth2 Error: Unable to find auth code".to_owned(),
        )),
    }
}

/// Where a POST's `location` takes a flow opened from a link (`tt` of 610056).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum After {
    /// A Discord `/oauth2/authorized` page: the success view.
    Authorized,
    /// A Discord `/oauth2/error` page: its `error_description`, else its `error`, else the generic message (`None`).
    Error(Option<String>),
    /// A Discord error page after Cancel: nothing to show.
    Closed,
    /// Any other `http`/`https` location: it opens in the browser.
    Browser(String),
    /// Anything else (another scheme): never opened, shown as an error in the modal. An application can register any
    /// `redirect_uri`.
    Refused,
}

/// The scheme, host and path of a URL; the host without its user info or port, lowercase.
fn url_parts(url: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = host
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let path = tail.split(['?', '#']).next().unwrap_or_default();
    let path = if path.is_empty() { "/" } else { path };
    Some((scheme.to_ascii_lowercase(), host, path.to_owned()))
}

/// `isDiscordHostname`: discord.com, discordapp.com and any of their subdomains (not discordmerch.com).
pub(super) fn is_discord_host(host: &str) -> bool {
    ["discord.com", "discordapp.com"].iter().any(|root| {
        host == *root
            || host
                .strip_suffix(root)
                .is_some_and(|sub| sub.ends_with('.'))
    })
}

/// `tt` of 610056: what a link's flow does with the `location` its POST answered, `canceled` after Cancel.
pub(super) fn after_post(location: &str, canceled: bool) -> After {
    let Some((scheme, host, path)) = url_parts(location) else {
        return After::Refused;
    };
    if scheme != "http" && scheme != "https" {
        return After::Refused;
    }
    if is_discord_host(&host) {
        if path == "/oauth2/authorized" {
            return After::Authorized;
        }
        if path.starts_with("/oauth2/error") {
            if canceled {
                return After::Closed;
            }
            let params = location_params(location);
            let get = |name: &str| {
                params
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
            };
            return After::Error(get("error_description").or_else(|| get("error")));
        }
    }
    After::Browser(location.to_owned())
}

/// What the close button, Escape and a dismissed error tell the SDK (`onCloseCallback` in `Dm`).
pub(super) fn cancel_reply() -> Result<Value, (u32, String)> {
    Err((
        sdk::code::OAUTH2_ERROR,
        "User cancelled authorization".to_owned(),
    ))
}

/// Whether an activity's `AUTHORIZE` may use `nonce`: never the prefix of a flow the client opens itself (a link's
/// `link-`, a caller's `caller-`), so a late POST answer of that flow can never be routed to the activity, nor the
/// activity's answer to a caller.
pub(super) fn activity_nonce_allowed(nonce: &str) -> bool {
    !nonce.starts_with(LINK) && !nonce.starts_with(CALLER)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' if at + 3 <= bytes.len() => {
                let hex = std::str::from_utf8(&bytes[at + 1..at + 3])
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                match hex {
                    Some(byte) => {
                        out.push(byte);
                        at += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            other => out.push(other),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The query (and fragment) parameters of a URL, decoded.
pub(super) fn location_params(location: &str) -> Vec<(String, String)> {
    let rest = location.split_once('?').map_or("", |(_, rest)| rest);
    rest.split('#')
        .flat_map(|part| part.split('&'))
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (percent_decode(name), percent_decode(value)))
        .collect()
}

/// A clicked `oauth2/authorize` link (`tr` of 610056: a path starting `/oauth2/authorize` or `/api/oauth2/authorize`
/// on a Discord host), as the arguments of the consent flow; `None` for any other link. A link with a `redirect_uri`
/// is one too: what its POST answers opens in the browser. A link with only its `client_id` is the default install
/// link (`is_default_install`).
pub(super) fn oauth_link_args(url: &str) -> Option<Args> {
    let (scheme, host, path) = url_parts(url)?;
    if scheme != "http" && scheme != "https" || !is_discord_host(&host) {
        return None;
    }
    if !path.starts_with("/oauth2/authorize") && !path.starts_with("/api/oauth2/authorize") {
        return None;
    }
    let params = location_params(url);
    let get = |name: &str| {
        params
            .iter()
            .find(|(key, value)| key == name && !value.is_empty())
            .map(|(_, value)| value.clone())
    };
    let client_id = get("client_id").filter(|id| id.bytes().all(|byte| byte.is_ascii_digit()))?;
    let scopes: Vec<String> = get("scope")
        .unwrap_or_default()
        .split(' ')
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
        .collect();
    let integration_type = get("integration_type").and_then(|text| text.parse().ok());
    Some(Args {
        client_id,
        // Only the link's own: a bot invite has none.
        response_type: get("response_type").unwrap_or_default(),
        redirect_uri: get("redirect_uri"),
        code_challenge: get("code_challenge"),
        code_challenge_method: get("code_challenge_method"),
        state: get("state"),
        nonce: get("nonce"),
        scopes,
        permissions: get("permissions")
            .and_then(|text| text.parse().ok())
            .unwrap_or(0),
        guild_id: get("guild_id"),
        channel_id: get("channel_id"),
        prompt: get("prompt"),
        integration_type,
        disable_guild_select: get("disable_guild_select").as_deref() == Some("true"),
    })
}

/// `e$` of 610056: a link with no scopes, no `integration_type` and no `redirect_uri` is the application's default
/// install link, whose scopes and permissions come from its install params.
pub(super) fn is_default_install(args: &Args) -> bool {
    args.scopes.is_empty() && args.integration_type.is_none() && args.redirect_uri.is_none()
}

/// `tl` of 610056: the install types the application configures install params for, in the order module 991054
/// lists them: the user install first, then the server install.
pub(super) fn install_types(public: &Value) -> Vec<u64> {
    [USER_INSTALL, GUILD_INSTALL]
        .into_iter()
        .filter(|kind| {
            public["integration_types_config"][kind.to_string()]["oauth2_install_params"]
                .is_object()
        })
        .collect()
}

/// The title and subtitle strings and the icon of an install type's row (`h` of module 991054).
pub(super) fn install_type_row(integration: u64) -> (&'static str, &'static str, &'static str) {
    if integration == USER_INSTALL {
        ("aCg60P", "YeiIUZ", "user_plus")
    } else {
        ("E64YCz", "bbtoKm", "plugin_server")
    }
}

/// The scopes and permissions the default install link asks for: only the application's
/// `integration_types_config[integration].oauth2_install_params` (`eq` of 610056), never its `install_params`.
pub(super) fn install_params(public: &Value, integration: u64) -> (Vec<String>, u64) {
    let params =
        &public["integration_types_config"][integration.to_string()]["oauth2_install_params"];
    let scopes = params["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|scope| scope.as_str().map(str::to_owned))
        .collect();
    let permissions = text_of(&params["permissions"])
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    (scopes, permissions)
}

/// A server the account may add the application to (the authorize GET's `guilds`, those it can manage).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PickableGuild {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    /// The account's own permissions there: it can only grant what it has.
    pub permissions: u64,
}

/// The servers of the authorize GET the account can add to: those where it has Manage Server (`eV`).
pub(super) fn pickable_guilds(get: &Value) -> Vec<PickableGuild> {
    let mut guilds: Vec<PickableGuild> = get["guilds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|guild| {
            Some(PickableGuild {
                id: guild["id"].as_str()?.to_owned(),
                name: guild["name"].as_str().unwrap_or_default().to_owned(),
                icon: guild["icon"].as_str().map(str::to_owned),
                permissions: text_of(&guild["permissions"])
                    .and_then(|text| text.parse().ok())
                    .unwrap_or(0),
            })
        })
        .filter(|guild| guild.permissions & dc_state::permissions::MANAGE_GUILD != 0)
        .collect();
    // `tm`: by name, case left aside.
    guilds.sort_by_key(|guild| guild.name.to_lowercase());
    guilds
}

/// A guild install of `bot` asking for permissions has a second step that lists them (`Continue`, then `Authorize`).
pub(super) fn has_permissions_step(
    requested: &[String],
    integration: u64,
    permissions: u64,
) -> bool {
    integration == GUILD_INSTALL && permissions != 0 && requested.iter().any(|scope| scope == BOT)
}

/// `Q` and `hx` of module 376092: the permissions the consent modal lists, in its order, with the string of each
/// (bit, message). Not the server's role page: its own labels ("Create Invite", "Video") and flags the page leaves out
/// (Request to Speak, View Server Insights).
const OAUTH_PERMISSIONS: &[(u32, &str)] = &[
    (3, "PGvZqX"),  // ADMINISTRATOR
    (5, "QZRcfO"),  // MANAGE_GUILD
    (28, "C8d+oG"), // MANAGE_ROLES
    (4, "9qLtWs"),  // MANAGE_CHANNELS
    (1, "pBNv6i"),  // KICK_MEMBERS
    (2, "oTBA7N"),  // BAN_MEMBERS
    (0, "zJrgTG"),  // CREATE_INSTANT_INVITE
    (27, "t+Ct5x"), // MANAGE_NICKNAMES
    (26, "dilOF6"), // CHANGE_NICKNAME
    (30, "bbuXIn"), // MANAGE_GUILD_EXPRESSIONS
    (43, "HarVuP"), // CREATE_GUILD_EXPRESSIONS
    (29, "/ADKmM"), // MANAGE_WEBHOOKS
    (7, "fZgLpA"),  // VIEW_AUDIT_LOG
    (10, "uV83yi"), // VIEW_CHANNEL
    (33, "HIgA5a"), // MANAGE_EVENTS
    (44, "qyjZua"), // CREATE_EVENTS
    (40, "7DgVBr"), // MODERATE_MEMBERS
    (19, "rQJBE/"), // VIEW_GUILD_ANALYTICS
    (41, "0lTLTv"), // VIEW_CREATOR_MONETIZATION_ANALYTICS
    (50, "TtA5rK"), // USE_EXTERNAL_APPS
    (11, "T32rkC"), // SEND_MESSAGES
    (38, "fTE74g"), // SEND_MESSAGES_IN_THREADS
    (35, "25rKnX"), // CREATE_PUBLIC_THREADS
    (36, "QwbTSa"), // CREATE_PRIVATE_THREADS
    (12, "Mg7bku"), // SEND_TTS_MESSAGES
    (13, "6lU9xM"), // MANAGE_MESSAGES
    (34, "kEqgr7"), // MANAGE_THREADS
    (14, "969dEL"), // EMBED_LINKS
    (15, "3AS4UM"), // ATTACH_FILES
    (16, "l9ufaR"), // READ_MESSAGE_HISTORY
    (17, "Y78KGC"), // MENTION_EVERYONE
    (6, "yEoJAr"),  // ADD_REACTIONS
    (18, "BpBGZU"), // USE_EXTERNAL_EMOJIS
    (37, "UeRs+b"), // USE_EXTERNAL_STICKERS
    (31, "shbR1a"), // USE_APPLICATION_COMMANDS
    (46, "+8GStU"), // SEND_VOICE_MESSAGES
    (49, "UMQ7Ww"), // SEND_POLLS
    (51, "Y5BI39"), // PIN_MESSAGES
    (52, "kqcjeV"), // BYPASS_SLOWMODE
    (53, "Aj9ruN"), // MANAGE_OFFICIAL_MESSAGES
    (20, "S0W8Z5"), // CONNECT
    (21, "8w1tIR"), // SPEAK
    (22, "8EI30/"), // MUTE_MEMBERS
    (23, "9L47Fr"), // DEAFEN_MEMBERS
    (24, "YtjJPQ"), // MOVE_MEMBERS
    (25, "08zAV7"), // USE_VAD
    (8, "BVK71i"),  // PRIORITY_SPEAKER
    (32, "5kicT2"), // REQUEST_TO_SPEAK
    (9, "FlNoSV"),  // STREAM
    (39, "rLSGeh"), // USE_EMBEDDED_ACTIVITIES
    (42, "Bco7NG"), // USE_SOUNDBOARD
    (45, "pwaVJ6"), // USE_EXTERNAL_SOUNDS
    (48, "VBwkUf"), // SET_VOICE_CHANNEL_STATUS
];

/// `N !== NONE || !t.authorized || tt || tr(true)` of 610056: a page asking with `prompt=none` for a grant it already
/// has, every disclosure acknowledged, is answered without the modal. A flow opened from a link never is: Authorize
/// always takes a click there, whatever its `prompt`.
pub(super) fn silent_renewal(
    standalone: bool,
    prompt: Option<&str>,
    authorized: bool,
    all_acked: bool,
) -> bool {
    !standalone && prompt == Some("none") && authorized && all_acked
}

/// What a bot install grants (`E.TF(e2, ew)` of 610056): the requested bits minus those unchecked on the permissions
/// step, so a requested bit outside the listed flags still goes.
pub(super) fn granted_permissions(requested: u64, denied: u64) -> u64 {
    requested & !denied
}

/// `s(!1, E.pb(n, o))` with `o = E.B8(guild.permissions)` in `ek` of 610056: the requested bits the account does not
/// hold on the server, which join the denied set as the permissions step mounts.
pub(super) fn ungrantable(requested: u64, held: u64) -> u64 {
    requested & !held
}

/// What the POST grants: the requested bits minus those unchecked, and never one the account lacks on the chosen
/// server (`held`, `None` without one).
pub(super) fn posted_permissions(requested: u64, denied: u64, held: Option<u64>) -> u64 {
    let lacking = held.map_or(0, |held| ungrantable(requested, held));
    granted_permissions(requested, denied | lacking)
}

/// The asked-for permissions in the consent modal's order (`ek` of module 610056): those the account can grant on
/// the server, which it holds there itself, and those it cannot. There is no administrator shortcut: each is compared
/// with its own permissions on that server.
pub(super) fn permission_split(requested: u64, held: u64) -> (Vec<u64>, Vec<u64>) {
    let (mut grantable, mut not) = (Vec::new(), Vec::new());
    for (bit, _) in OAUTH_PERMISSIONS {
        let flag = 1u64 << bit;
        if requested & flag == 0 {
            continue;
        }
        if held & flag == flag {
            grantable.push(flag);
        } else {
            not.push(flag);
        }
    }
    (grantable, not)
}

/// The label of a permission flag in the consent modal (`hx` of module 376092).
pub(super) fn permission_title(flag: u64) -> &'static str {
    OAUTH_PERMISSIONS
        .iter()
        .find(|(bit, _)| 1u64 << bit == flag)
        .map_or("", |(_, message)| dc_intl::t(message))
}

/// The sentinel at the end of the content is in view (the `intObserver`): the list does not scroll, or the scroll is
/// at its end.
pub(super) fn at_end(max_scroll: f32, scrolled: f32) -> bool {
    max_scroll <= 0. || max_scroll - scrolled <= END_SLACK
}

/// Whether the account's own `Authorize` and the Cancel button's deny may be posted from this build.
pub(super) fn grants_allowed() -> bool {
    !cfg!(feature = "capture") || std::env::var_os("CLOUDCORD_ALLOW_AUTHORIZE").is_some()
}

// --- the messages ------------------------------------------------------------------------------------------------

/// A message as the modal draws it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Seg {
    Text(String),
    Bold(String),
    Link(String, String),
}

fn flatten(parts: &[P], vars: &[(&str, String)]) -> String {
    parts
        .iter()
        .map(|part| match part {
            P::Text(text) => (*text).to_owned(),
            P::Var(name) | P::Number(name) | P::Date(name) => vars
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap_or_default(),
            P::Bold(inner) | P::Link(inner, _) => flatten(inner, vars),
        })
        .collect()
}

/// An ICU message with its variables, as runs of plain, bold and link text.
pub(super) fn segs(parts: &[P], vars: &[(&str, String)]) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    let mut push = |seg: Seg| match (out.last_mut(), &seg) {
        (Some(Seg::Text(last)), Seg::Text(more)) => last.push_str(more),
        _ => out.push(seg),
    };
    for part in parts {
        match part {
            P::Bold(inner) => push(Seg::Bold(flatten(inner, vars))),
            P::Link(inner, url) => {
                let url = vars
                    .iter()
                    .find(|(key, _)| key == url)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default();
                push(Seg::Link(flatten(inner, vars), url));
            }
            other => push(Seg::Text(flatten(std::slice::from_ref(other), vars))),
        }
    }
    out
}

pub(super) fn plain(parts: &[P], vars: &[(&str, String)]) -> String {
    flatten(parts, vars)
}

/// `rY` (647053): the lines one scope is listed as.
pub(super) fn scope_lines(scope: &str, scopes: &[&str]) -> Vec<String> {
    let lines =
        |parts: &[&[P]]| -> Vec<String> { parts.iter().map(|part| plain(part, &[])).collect() };
    match scope {
        "guilds.members.read" => {
            if scopes.contains(&"voice") {
                lines(&[spec::MEMBERS_VOICE])
            } else {
                lines(&[spec::MEMBERS])
            }
        }
        "sdk.social_layer_presence" | "sdk.social_layer" => {
            let mut out = if scope == "sdk.social_layer" {
                lines(&[
                    spec::SOCIAL_MANAGE_FRIENDS,
                    spec::SOCIAL_MEMBERSHIP,
                    spec::SOCIAL_FRIENDS_STATUS,
                    spec::SOCIAL_UPDATE_ACTIVITY,
                    spec::SOCIAL_MESSAGES,
                ])
            } else {
                lines(&[
                    spec::SOCIAL_MANAGE_FRIENDS,
                    spec::SOCIAL_FRIENDS_STATUS,
                    spec::SOCIAL_UPDATE_ACTIVITY,
                    spec::SOCIAL_GAME_INVITES,
                ])
            };
            if !scopes.contains(&"application_identities.write") {
                out.push(plain(spec::IDENTITIES_WRITE, &[]));
            }
            out
        }
        other => vec![
            spec::SIMPLE
                .iter()
                .find(|(name, _)| *name == other)
                .map_or_else(|| other.to_owned(), |(_, text)| (*text).to_owned()),
        ],
    }
}

/// One row of the list: the words, and whether it is the made-up "Not allowed" line.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ScopeRow {
    pub text: String,
    pub fake: bool,
}

/// `eU`: every account scope's lines, the direct-message line of a user install that creates commands, then the
/// made-up one. Empty when nothing is requested that the modal lists.
pub(super) fn scope_rows(
    accounts: &[&str],
    requested: &[String],
    integration: u64,
    fake: usize,
) -> Vec<ScopeRow> {
    if accounts.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<ScopeRow> = accounts
        .iter()
        .flat_map(|scope| scope_lines(scope, accounts))
        .map(|text| ScopeRow { text, fake: false })
        .collect();
    if integration == USER_INSTALL && requested.iter().any(|scope| scope == COMMANDS) {
        rows.push(ScopeRow {
            text: plain(spec::SEND_DMS, &[]),
            fake: false,
        });
    }
    rows.push(ScopeRow {
        text: spec::FAKE[fake % spec::FAKE.len()].to_owned(),
        fake: true,
    });
    rows
}

/// `eU`'s heading, `1Hz+Sl` (the developer of ...) or `PZpY9c` for an application Discord's own name is trusted for.
pub(super) fn scopes_heading(application: &str, trusted: bool) -> String {
    let message = if trusted {
        spec::ALLOW_TRUSTED
    } else {
        spec::ALLOW_DEVELOPER
    };
    plain(message, &[("application", application.to_owned())])
}

/// `i4`: what the application can do with messages.
pub(super) fn messages_line(requested: &[String]) -> &'static [P] {
    if requested
        .iter()
        .any(|scope| scope == "dm_channels.messages.write" || scope == "sdk.social_layer")
    {
        spec::CAN_READ_SEND
    } else if requested
        .iter()
        .any(|scope| spec::CAN_READ_MESSAGES.contains(&scope.as_str()))
    {
        spec::CAN_READ
    } else {
        spec::CANNOT_READ
    }
}

/// One line of the details under the scopes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub icon: &'static str,
    pub segs: Vec<Seg>,
}

fn flags_of(application: &Value) -> u64 {
    application["flags_new"]
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| application["flags_new"].as_u64())
        .or_else(|| application["flags"].as_u64())
        .unwrap_or(0)
}

/// A snowflake's creation time as `Feb 27, 2024` (`Intl` `date` default, en-US) in the time zone `zone`.
fn snowflake_date_in<Z: chrono::TimeZone>(id: &str, zone: &Z) -> String
where
    Z::Offset: std::fmt::Display,
{
    let millis = (id.parse::<u64>().unwrap_or(0) >> 22) as i64 + 1_420_070_400_000;
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|time| time.with_timezone(zone).format("%b %-d, %Y").to_string())
        .unwrap_or_default()
}

/// `em`: the details under the scopes. `disclosures` are the ids the application declared (1 IP, 2 advertisements).
pub(super) fn details(
    application: &Value,
    requested: &[String],
    disclosures: &[u64],
    guild_count: Option<u64>,
) -> Vec<Entry> {
    let name = application["name"].as_str().unwrap_or_default().to_owned();
    let url = |key: &str| application[key].as_str().map(str::to_owned);
    let (policy, terms) = (url("privacy_policy_url"), url("terms_of_service_url"));
    let parent = flags_of(application) & PARENT_FLAG != 0;
    let mut vars: Vec<(&str, String)> = vec![
        ("application", name.clone()),
        (
            "discordPrivacyPolicyURL",
            "https://discord.com/privacy".to_owned(),
        ),
    ];
    if let Some(policy) = &policy {
        vars.push(("privacyPolicyURL", policy.clone()));
    }
    if let Some(terms) = &terms {
        vars.push(("termsOfServiceURL", terms.clone()));
    }
    let privacy = match (&policy, &terms, parent) {
        (Some(_), Some(_), true) => spec::PRIVACY_BOTH_PARENT,
        (Some(_), Some(_), false) => spec::PRIVACY_BOTH,
        (Some(_), None, true) => spec::PRIVACY_POLICY_PARENT,
        (Some(_), None, false) => spec::PRIVACY_POLICY,
        (None, Some(_), true) => spec::PRIVACY_TERMS_PARENT,
        (None, Some(_), false) => spec::PRIVACY_TERMS,
        (None, None, true) => spec::PRIVACY_NONE_PARENT,
        (None, None, false) => spec::PRIVACY_NONE,
    };
    let created = snowflake_date_in(
        application["id"].as_str().unwrap_or_default(),
        &chrono::Local,
    );
    let mut out = vec![
        Entry {
            icon: "oauth_entry_lock",
            segs: segs(privacy, &vars),
        },
        Entry {
            icon: "oauth_entry_clock",
            segs: segs(spec::ACTIVE_SINCE, &[("date", created)]),
        },
    ];
    if let Some(count) = guild_count.filter(|_| requested.iter().any(|scope| scope == BOT)) {
        out.push(Entry {
            icon: "oauth_entry_robot",
            segs: segs(spec::USED_IN, &[("guildCount", group_digits(count))]),
        });
    }
    out.push(Entry {
        icon: "oauth_entry_shield",
        segs: segs(messages_line(requested), &[]),
    });
    for disclosure in disclosures {
        match disclosure {
            1 => out.push(Entry {
                icon: "oauth_entry_globe",
                segs: segs(spec::IP_LOCATION, &[]),
            }),
            2 => out.push(Entry {
                icon: "oauth_entry_embed",
                segs: segs(spec::ADVERTISEMENTS, &[]),
            }),
            _ => {}
        }
    }
    out
}

fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The message of a failed request (`t.message`, else `key: value` of the first field).
pub(super) fn failure_message(body: &Value) -> Option<String> {
    let body = &body["body"];
    if let Some(message) = body["message"].as_str().filter(|text| !text.is_empty()) {
        return Some(message.to_owned());
    }
    let (key, value) = body.as_object()?.iter().next()?;
    Some(format!(
        "{key}: {}",
        value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned)
    ))
}

/// A guild install of `bot` or `applications.commands` needs a server chosen (`tg`), a webhook one more channel.
pub(super) fn needs_guild(requested: &[String], integration: u64) -> bool {
    integration == GUILD_INSTALL
        && requested
            .iter()
            .any(|scope| scope == BOT || scope == COMMANDS || scope == WEBHOOK)
}

/// Which made-up line ends the scope list: random in the official client (`es.O_[Math.floor(Math.random() * n)]`),
/// the golden's in the capture harness.
pub(super) fn fake_index() -> usize {
    if cfg!(feature = "capture") {
        6
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.subsec_nanos() as usize)
    }
}

/// The ids of `GET /applications/{id}/disclosures` (`disclosures`).
pub(super) fn disclosure_ids(body: Option<&Value>) -> Vec<u64> {
    body.and_then(|body| body["disclosures"].as_array())
        .map(|items| items.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default()
}

/// What the consent parts are drawn from: the authorize GET, the disclosures and the request.
pub(super) struct ConsentData {
    pub get: Value,
    pub disclosures: Vec<u64>,
    pub requested: Vec<String>,
    pub integration: u64,
    pub fake: usize,
    /// `isTrustedName` of the hook: the console link's consent passes true.
    pub trusted_name: bool,
}

// --- the flow -----------------------------------------------------------------------------------------------------

/// OAuth2 Authorized Success state (module 595244 `dR` / `P` / `Sm` / `xb`).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AuthorizedSuccess {
    pub app_id: Option<String>,
    pub app_name: Option<String>,
    pub guild_id: Option<dc_state::Id>,
    pub guild_name: Option<String>,
    pub shows_close_window_text: bool,
}

/// Formats the Authorized Success subtitle (`P` of module 595244).
pub(super) fn authorized_success_subtext(
    app_name: Option<&str>,
    guild_name: Option<&str>,
) -> String {
    match (app_name, guild_name) {
        (Some(app), Some(guild)) => {
            dc_intl::t!("IlF6IY", installedApplicationName = app, guildName = guild)
        }
        (Some(app), None) => dc_intl::t!("vTVC5T", installedApplicationName = app),
        (None, _) => dc_intl::t("Dp+rgP").to_owned(),
    }
}

/// Formats the "Go to {guildName}" primary button label (`dR` of module 595244: > 30 chars falls back to "Go to Server").
pub(super) fn authorized_guild_button_label(guild_name: &str) -> String {
    if guild_name.chars().count() > 30 {
        dc_intl::t("M35zFB").to_owned()
    } else {
        dc_intl::t!("UdYYP3", guildName = guild_name)
    }
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub(super) enum View {
    /// Requests are out; the modal is not shown yet.
    Loading,
    /// `SELECT_INSTALL_TYPE`: a default install link of an application with more than one install type asks which.
    SelectInstall,
    Consent,
    /// An error the modal shows (`title: Error`, the message as the subtitle, a Close button).
    Failed(String),
    /// Authorized success page (`dR` / `P` / `i8` of module 595244).
    Authorized(AuthorizedSuccess),
    /// External browser connection handoff (`Sm` of module 595244: "Connect to {appName}").
    ExternalConnect {
        app_name: String,
    },
    /// External browser connection error (`xb` / `bc` of module 595244).
    ExternalError {
        message: Option<String>,
        shows_close_window_text: bool,
    },
}

/// What a POST of `/oauth2/authorize` is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Posting {
    Authorize,
    Deny,
    /// Renewal of a grant without a modal.
    Silent,
}

pub(crate) struct Flow {
    /// Tells this flow's answers from a closed one's: the SDK command's, the caller's, or a link's own.
    nonce: String,
    /// Opened from a clicked link: no page waits for an answer, and Authorize always takes a click.
    standalone: bool,
    /// `e$`: the application's default install link.
    default_install: bool,
    /// The application's public record (`/applications/{id}/public`) of a default install link.
    public: Option<Value>,
    /// `tl`: the install types a default install link can pick from.
    install_types: Vec<u64>,
    args: Args,
    requested: Vec<String>,
    integration: Option<u64>,
    get: Option<Value>,
    disclosures: Option<Value>,
    pub(super) view: View,
    posting: Option<Posting>,
    /// The `location` of a granted POST, kept while the disclosures are acknowledged.
    location: Option<String>,
    pub(super) scroll: ScrollHandle,
    reached: Rc<Cell<bool>>,
    fake: usize,
    /// The second step of a bot install: the permissions to grant.
    on_permissions: bool,
    /// `ew`: the asked-for permissions unchecked on that step.
    denied: u64,
    /// The install type step's description is expanded (Show More), and whether its collapsed text was cut at three
    /// lines (module 991054's `lineCount > 3`).
    description_expanded: bool,
    description_cut: Rc<Cell<bool>>,
}

impl Flow {
    fn new(nonce: String, args: Args) -> Self {
        let requested = requested_scopes(&args.scopes);
        let fake = fake_index();
        Self {
            nonce,
            standalone: false,
            default_install: false,
            public: None,
            install_types: Vec::new(),
            args,
            requested,
            integration: None,
            get: None,
            disclosures: None,
            view: View::Loading,
            posting: None,
            location: None,
            scroll: ScrollHandle::new(),
            reached: Rc::new(Cell::new(false)),
            fake,
            on_permissions: false,
            denied: 0,
            description_expanded: false,
            description_cut: Rc::new(Cell::new(false)),
        }
    }

    /// The account's permissions on the server a guild install goes to, when one is chosen and listed.
    fn chosen_guild_permissions(&self) -> Option<u64> {
        if self.integration.unwrap_or(GUILD_INSTALL) != GUILD_INSTALL {
            return None;
        }
        let id = self.args.guild_id.as_deref()?;
        pickable_guilds(self.get.as_ref()?)
            .into_iter()
            .find(|guild| guild.id == id)
            .map(|guild| guild.permissions)
    }

    pub(super) fn consent_open(&self) -> bool {
        matches!(
            self.view,
            View::Consent
                | View::SelectInstall
                | View::Failed(_)
                | View::Authorized(_)
                | View::ExternalConnect { .. }
                | View::ExternalError { .. }
        )
    }

    #[cfg(feature = "capture")]
    pub(super) fn describe(&self) -> String {
        format!(
            "view={:?} reached={} posting={:?}",
            self.view,
            self.reached.get(),
            self.posting
        )
    }
}

/// A nonce of its own for each flow opened from a link, so an answer to a closed one never reaches the next.
fn next_link_nonce() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "{LINK}{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

impl Root {
    pub(super) fn oauth_location(&self) -> Location {
        let dm = self
            .stores
            .private_channels
            .iter()
            .find(|known| Some(known.id) == self.channel);
        let guild_channel = self.current_channel_for_oauth();
        Location {
            guild_id: self.guild.map(|guild| guild.to_string()),
            channel_id: self.channel.map(|channel| channel.to_string()),
            channel_type: dm.map(|dm| dm.kind).or(guild_channel),
        }
    }

    fn current_channel_for_oauth(&self) -> Option<u64> {
        let guild = self.stores.guild(self.guild?)?;
        let channel = guild
            .channels
            .iter()
            .find(|channel| Some(channel.id) == self.channel)?;
        Some(match channel.kind {
            dc_state::ChannelKind::Text => 0,
            dc_state::ChannelKind::Voice => 2,
            dc_state::ChannelKind::Category => 4,
            dc_state::ChannelKind::Other(kind) => kind,
        })
    }

    /// The SDK's `AUTHORIZE`: start the flow, or answer it at once when the request is unusable.
    pub(super) fn oauth_begin(&mut self, nonce: String, args: &Value, cx: &mut Context<Self>) {
        if !activity_nonce_allowed(&nonce) {
            tracing::info!("activity authorize refused: a nonce of the client's own flows");
            self.activity_reply(
                "AUTHORIZE",
                &nonce,
                Err((sdk::code::INVALID_PAYLOAD, "Invalid nonce".to_owned())),
                cx,
            );
            return;
        }
        let args = match parse_args(args) {
            Ok(args) => args,
            Err(error) => {
                self.activity_reply("AUTHORIZE", &nonce, Err(error), cx);
                return;
            }
        };
        tracing::info!(
            scopes = args.scopes.len(),
            prompt = args.prompt.as_deref().unwrap_or("-"),
            "activity asked to authorize"
        );
        let client = args.client_id.clone();
        let known = args.integration_type;
        let mut flow = Flow::new(nonce.clone(), args);
        flow.integration = known;
        self.activities.oauth = Some(flow);
        match known {
            Some(integration) => self.oauth_send_gets(integration),
            None => {
                let _ = self.requests.send(Request::Rest {
                    key: Some(format!("activity:oauth-public:{nonce}")),
                    method: reqwest::Method::GET,
                    route: format!("/applications/{client}/public"),
                    body: None,
                });
            }
        }
        cx.notify();
    }

    /// A grant asked for by the client itself (610056 with a `callback`): the application's install type decides the
    /// GETs as for an activity, then the modal shows; the answered location's code goes back to `caller`
    /// (`oauth_finish`).
    pub(super) fn oauth_begin_caller(
        &mut self,
        caller: &str,
        client_id: String,
        redirect_uri: String,
        scopes: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let nonce = format!("{CALLER}{caller}");
        tracing::info!(
            caller,
            "a grant asked for by the client: the application's install type first"
        );
        let args = Args {
            client_id: client_id.clone(),
            response_type: "code".to_owned(),
            redirect_uri: Some(redirect_uri),
            code_challenge: None,
            code_challenge_method: None,
            state: None,
            nonce: None,
            scopes,
            permissions: 0,
            guild_id: None,
            channel_id: None,
            prompt: None,
            integration_type: None,
            disable_guild_select: false,
        };
        self.activities.oauth = Some(Flow::new(nonce.clone(), args));
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("activity:oauth-public:{nonce}")),
            method: reqwest::Method::GET,
            route: format!("/applications/{client_id}/public"),
            body: None,
        });
        cx.notify();
    }

    fn oauth_send_gets(&mut self, integration: u64) {
        let Some(flow) = self.activities.oauth.as_mut() else {
            return;
        };
        flow.integration = Some(integration);
        let nonce = flow.nonce.clone();
        let route = authorize_get_route(&flow.args, integration);
        let client = flow.args.client_id.clone();
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("activity:oauth-get:{nonce}")),
            method: reqwest::Method::GET,
            route,
            body: None,
        });
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("activity:oauth-disc:{nonce}")),
            method: reqwest::Method::GET,
            route: format!("/applications/{client}/disclosures"),
            body: None,
        });
    }

    /// The network answers of the flow. `nonce` is the SDK command's.
    pub(super) fn oauth_fetched(
        &mut self,
        step: &str,
        nonce: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        if self
            .activities
            .oauth
            .as_ref()
            .is_none_or(|flow| flow.nonce != nonce)
        {
            return;
        }
        let ok = body["ok"].as_bool() == Some(true);
        match step {
            "oauth-public" => {
                if !ok {
                    self.oauth_finish(
                        Err((
                            sdk::code::OAUTH2_ERROR,
                            "OAuth2 Authorization Error: Unknown Error".to_owned(),
                        )),
                        cx,
                    );
                    return;
                }
                let config = &body["body"]["integration_types_config"];
                let default_install = self
                    .activities
                    .oauth
                    .as_ref()
                    .is_some_and(|flow| flow.default_install);
                if default_install {
                    // `tl`: more than one install type asks which first (`SELECT_INSTALL_TYPE`); one is taken as it
                    // is; none is a server install.
                    let types = install_types(&body["body"]);
                    // The install type step shows the application's icon before any authorize GET.
                    if let (Some(id), Some(hash)) =
                        (body["body"]["id"].as_str(), body["body"]["icon"].as_str())
                    {
                        self.request_image(
                            format!("shelf-icon:{id}"),
                            format!(
                                "https://cdn.discordapp.com/app-icons/{id}/{hash}.png?size=128"
                            ),
                        );
                    }
                    let Some(flow) = self.activities.oauth.as_mut() else {
                        return;
                    };
                    flow.public = Some(body["body"].clone());
                    flow.install_types = types.clone();
                    if types.len() > 1 {
                        flow.view = View::SelectInstall;
                        cx.notify();
                        return;
                    }
                    let integration = types.first().copied().unwrap_or(GUILD_INSTALL);
                    self.oauth_choose_install(integration, cx);
                    return;
                }
                let user = !config[USER_INSTALL.to_string()].is_null();
                self.oauth_send_gets(if user { USER_INSTALL } else { GUILD_INSTALL });
            }
            "oauth-get" | "oauth-disc" => {
                if !ok {
                    let why = failure_message(body).unwrap_or_else(|| "Unknown Error".to_owned());
                    self.oauth_finish(
                        Err((
                            sdk::code::OAUTH2_ERROR,
                            format!("OAuth2 Authorization Error: {why}"),
                        )),
                        cx,
                    );
                    return;
                }
                if let Some(flow) = self.activities.oauth.as_mut() {
                    if step == "oauth-get" {
                        let bot = body["body"]["bot"]["id"]
                            .as_str()
                            .and_then(|id| id.parse::<dc_state::Id>().ok());
                        self.activities
                            .bot_users
                            .insert(flow.args.client_id.clone(), bot);
                        flow.get = Some(body["body"].clone());
                    } else {
                        flow.disclosures = Some(body["body"].clone());
                    }
                }
                self.oauth_ready(cx);
            }
            "oauth-post" => self.oauth_posted(body, cx),
            "oauth-ack" => {
                // The acknowledgement's answer does not matter to the page.
                let location = self
                    .activities
                    .oauth
                    .as_mut()
                    .and_then(|flow| flow.location.take());
                if let Some(location) = location {
                    let standalone = self
                        .activities
                        .oauth
                        .as_ref()
                        .is_some_and(|flow| flow.standalone);
                    if standalone {
                        self.oauth_after(&location, false, cx);
                    } else {
                        self.oauth_finish(reply_from_location(&location), cx);
                    }
                }
            }
            _ => {}
        }
    }

    /// Both GETs are in: the silent renewal, or the modal.
    fn oauth_ready(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.activities.oauth.as_mut() else {
            return;
        };
        let (Some(get), Some(disclosures)) = (flow.get.clone(), flow.disclosures.clone()) else {
            return;
        };
        if flow.view != View::Loading {
            return;
        }
        let application = &get["application"];
        if let (Some(id), Some(hash)) = (application["id"].as_str(), application["icon"].as_str()) {
            let (id, hash) = (id.to_owned(), hash.to_owned());
            self.request_image(
                format!("shelf-icon:{id}"),
                format!("https://cdn.discordapp.com/app-icons/{id}/{hash}.png?size=128"),
            );
        }
        let Some(flow) = self.activities.oauth.as_mut() else {
            return;
        };
        let renew = silent_renewal(
            flow.standalone,
            flow.args.prompt.as_deref(),
            get["authorized"].as_bool() == Some(true),
            disclosures["all_acked"].as_bool() == Some(true),
        );
        if renew && grants_allowed() {
            flow.posting = Some(Posting::Silent);
            self.oauth_post(true, cx);
            return;
        }
        if renew {
            tracing::debug!("silent renewal not sent from a capture build; the modal is shown");
        }
        flow.view = match scope_error(&flow.requested) {
            Some(message) => View::Failed(message),
            None => View::Consent,
        };
        cx.notify();
    }

    fn oauth_post(&mut self, authorize: bool, cx: &mut Context<Self>) {
        let location = self.oauth_location();
        let Some(flow) = self.activities.oauth.as_mut() else {
            return;
        };
        let integration = flow.integration.unwrap_or(GUILD_INSTALL);
        let guild = flow.args.guild_id.clone();
        let held = flow.chosen_guild_permissions();
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("activity:oauth-post:{}", flow.nonce)),
            method: reqwest::Method::POST,
            route: authorize_post_route(&flow.args, &flow.requested),
            body: Some(post_body(
                authorize,
                integration,
                // The requested permissions minus those unchecked on a bot install's permissions step (`E.TF`) and
                // those the account does not hold on the chosen server (`E.pb` of `ek`).
                posted_permissions(flow.args.permissions, flow.denied, held),
                guild.as_deref(),
                &location,
            )),
        });
        cx.notify();
    }

    fn oauth_posted(&mut self, body: &Value, cx: &mut Context<Self>) {
        let ok = body["ok"].as_bool() == Some(true);
        let Some(flow) = self.activities.oauth.as_mut() else {
            return;
        };
        let posting = flow.posting.take();
        let location = body["body"]["location"].as_str().map(str::to_owned);
        match (ok, location, posting) {
            (true, Some(location), Some(Posting::Authorize | Posting::Silent)) => {
                // The disclosures are acknowledged after a grant (`Yx`), then the page gets its code.
                let ids: Vec<Value> = flow
                    .disclosures
                    .as_ref()
                    .and_then(|body| body["disclosures"].as_array().cloned())
                    .unwrap_or_default();
                flow.location = Some(location);
                let (nonce, client) = (flow.nonce.clone(), flow.args.client_id.clone());
                let _ = self.requests.send(Request::Rest {
                    key: Some(format!("activity:oauth-ack:{nonce}")),
                    method: reqwest::Method::POST,
                    route: format!("/applications/{client}/disclosures"),
                    body: Some(json!({ "disclosures": ids })),
                });
            }
            (true, Some(location), posting) if flow.standalone => {
                // A link's Cancel: its location decides, as after Authorize (`tt`).
                self.oauth_after(&location, posting == Some(Posting::Deny), cx);
            }
            (true, Some(location), _) => self.oauth_finish(reply_from_location(&location), cx),
            // A link's modal closes once its POST is answered (`eo` after the callback); with no location there is
            // nothing more.
            (true, None, _) if flow.standalone => {
                self.activities.oauth = None;
                self.drop_combobox();
                cx.notify();
            }
            (true, None, _) => self.oauth_finish(
                Err((
                    sdk::code::OAUTH2_ERROR,
                    "OAuth2 Error: No location provided".to_owned(),
                )),
                cx,
            ),
            (false, _, Some(Posting::Silent)) => {
                let why = failure_message(body).unwrap_or_else(|| "Unknown Error".to_owned());
                self.oauth_finish(
                    Err((
                        sdk::code::OAUTH2_ERROR,
                        format!("OAuth2 Authorize Error: {why}"),
                    )),
                    cx,
                );
            }
            (false, _, _) => {
                // The modal stays, with the error in place of its body.
                flow.view = View::Failed(
                    failure_message(body).unwrap_or_else(|| plain(spec::ERROR_GENERIC, &[])),
                );
                cx.notify();
            }
        }
    }

    /// Ends the flow with the SDK's answer, or transitions a standalone grant to the Authorized Success page (595244).
    fn oauth_finish(&mut self, result: Result<Value, (u32, String)>, cx: &mut Context<Self>) {
        self.oauth_end(result, false, cx);
    }

    /// Ends the flow as the user cancelled it: the close button, Escape, a dismissed error, a capture build's Cancel.
    fn oauth_cancelled(&mut self, cx: &mut Context<Self>) {
        self.oauth_end(cancel_reply(), true, cx);
    }

    fn oauth_end(
        &mut self,
        result: Result<Value, (u32, String)>,
        canceled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut flow) = self.activities.oauth.take() else {
            return;
        };
        // The server select goes with the modal.
        self.drop_combobox();
        // A flow opened from a link has no page to answer: a cancel just closes, and an error stays on screen as the
        // modal's own error.
        if flow.standalone {
            if let Err((_, message)) = &result
                && !canceled
            {
                flow.view = View::Failed(message.clone());
                self.activities.oauth = Some(flow);
            }
            cx.notify();
            return;
        }
        if let Some(caller) = flow.nonce.strip_prefix(CALLER) {
            // Not in the pinned client: a plugin's sign-in to its service (`plugin_hooks/service_auth.rs`).
            self.service_auth_answered(caller, result, cx);
            cx.notify();
            return;
        }
        match &result {
            Ok(_) => tracing::info!("authorization answered: code handed to the activity"),
            Err((code, message)) => {
                tracing::info!(code, message = %message, "authorization answered: error")
            }
        }
        self.activity_reply("AUTHORIZE", &flow.nonce, result, cx);
        cx.notify();
    }

    /// A link's POST answered with `location` (`tt` of 610056): the success view for Discord's authorized page, the
    /// error of its error page (nothing after Cancel), and any other `http`/`https` location in the browser. Another
    /// scheme is never opened: the modal shows an error.
    fn oauth_after(&mut self, location: &str, canceled: bool, cx: &mut Context<Self>) {
        self.drop_combobox();
        match after_post(location, canceled) {
            After::Authorized => self.oauth_authorized(cx),
            After::Error(message) => {
                if let Some(flow) = self.activities.oauth.as_mut() {
                    flow.posting = None;
                    flow.view =
                        View::Failed(message.unwrap_or_else(|| dc_intl::t("mqn873").to_owned()));
                }
            }
            After::Closed => self.activities.oauth = None,
            After::Browser(url) => {
                self.activities.oauth = None;
                cx.open_url(&url);
            }
            After::Refused => {
                tracing::info!("authorize: a location that is not http(s) is not opened");
                if let Some(flow) = self.activities.oauth.as_mut() {
                    flow.posting = None;
                    flow.view = View::Failed(dc_intl::t("mqn873").to_owned());
                }
            }
        }
        cx.notify();
    }

    /// Discord's authorized page: the success view (`dR` of 595244), naming the server the install went to.
    fn oauth_authorized(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.activities.oauth.take() else {
            return;
        };
        {
            let app_id = flow
                .get
                .as_ref()
                .and_then(|g| g["application"]["id"].as_str())
                .map(str::to_owned);
            let app_name = flow
                .get
                .as_ref()
                .and_then(|g| g["application"]["name"].as_str())
                .map(str::to_owned);
            let guild_id = flow
                .args
                .guild_id
                .as_deref()
                .and_then(|s| s.parse::<dc_state::Id>().ok());
            let guild_name = guild_id
                .and_then(|gid| self.stores.guild(gid))
                .map(|g| g.name.clone());
            self.open_oauth_authorized_view(
                View::Authorized(AuthorizedSuccess {
                    app_id,
                    app_name,
                    guild_id,
                    guild_name,
                    shows_close_window_text: false,
                }),
                cx,
            );
        }
    }

    /// The close button, the scrim and Escape.
    pub(super) fn oauth_close(&mut self, cx: &mut Context<Self>) {
        if self.activities.oauth.is_some() {
            self.oauth_cancelled(cx);
        }
    }

    /// Escape: true when the flow was open.
    pub(super) fn oauth_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .activities
            .oauth
            .as_ref()
            .is_some_and(Flow::consent_open)
        {
            self.oauth_close(cx);
            return true;
        }
        false
    }

    /// The Cancel button: the deny is posted and the page told what comes back; a capture build answers as the close
    /// button does.
    pub(super) fn oauth_cancel(&mut self, cx: &mut Context<Self>) {
        if !grants_allowed() {
            tracing::info!("cancel: the deny is not posted from a capture build");
            self.oauth_cancelled(cx);
            return;
        }
        if let Some(flow) = self.activities.oauth.as_mut() {
            flow.posting = Some(Posting::Deny);
        }
        self.oauth_post(false, cx);
    }

    /// The Authorize button, only ever by the user's own click.
    pub(super) fn oauth_authorize(&mut self, cx: &mut Context<Self>) {
        if !grants_allowed() {
            tracing::info!("authorize: nothing is posted from a capture build");
            return;
        }
        if let Some(flow) = self.activities.oauth.as_mut() {
            if flow.posting.is_some() {
                return;
            }
            flow.posting = Some(Posting::Authorize);
        }
        self.oauth_post(true, cx);
    }

    /// Whether the consent modal (or its error) is on screen.
    pub(super) fn oauth_open(&self) -> bool {
        self.activities
            .oauth
            .as_ref()
            .is_some_and(Flow::consent_open)
    }

    /// A clicked `oauth2/authorize` link opens the consent modal in the app, as the official client does, instead of
    /// a browser. True when the link was one.
    pub(super) fn open_oauth_link(&mut self, url: &str, cx: &mut Context<Self>) -> bool {
        let Some(args) = oauth_link_args(url) else {
            return false;
        };
        if self.activities.oauth.is_some() {
            // One consent at a time: the open one stays.
            return true;
        }
        tracing::info!("authorize link opened in the app");
        let client = args.client_id.clone();
        let default_install = is_default_install(&args);
        let mut flow = Flow::new(next_link_nonce(), args);
        flow.standalone = true;
        flow.default_install = default_install;
        // Without a `guild_id`: the server of the link's `channel_id`, else the one open in the app, when the account
        // may manage it.
        if flow.args.guild_id.is_none() {
            let of_channel = flow
                .args
                .channel_id
                .as_deref()
                .and_then(|id| id.parse().ok())
                .and_then(|channel| self.guild_of_channel(channel));
            flow.args.guild_id = of_channel.or(self.guild).map(|guild| guild.to_string());
        }
        let nonce = flow.nonce.clone();
        let integration = flow.args.integration_type.unwrap_or(GUILD_INSTALL);
        self.activities.oauth = Some(flow);
        if default_install {
            // The application's install params name the scopes, and maybe more than one install type.
            let _ = self.requests.send(Request::Rest {
                key: Some(format!("activity:oauth-public:{nonce}")),
                method: reqwest::Method::GET,
                route: format!("/applications/{client}/public"),
                body: None,
            });
        } else {
            self.oauth_send_gets(integration);
        }
        cx.notify();
        true
    }

    /// The install type of a default install link, picked or the only one: its install params become the request
    /// and the authorize GETs go out for it (`AUTHORIZE_SCOPES`).
    fn oauth_choose_install(&mut self, integration: u64, cx: &mut Context<Self>) {
        let Some(flow) = self.activities.oauth.as_mut() else {
            return;
        };
        let (scopes, permissions) = flow
            .public
            .as_ref()
            .map(|public| install_params(public, integration))
            .unwrap_or_default();
        flow.requested = requested_scopes(&scopes);
        flow.args.scopes = scopes;
        flow.args.permissions = permissions;
        flow.denied = 0;
        flow.on_permissions = false;
        flow.get = None;
        flow.disclosures = None;
        flow.view = View::Loading;
        flow.reached.set(false);
        flow.scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.oauth_send_gets(integration);
        cx.notify();
    }

    /// Back from the scopes of a default install link to its install types.
    fn oauth_back_to_install(&mut self, cx: &mut Context<Self>) {
        self.drop_combobox();
        if let Some(flow) = self.activities.oauth.as_mut() {
            flow.view = View::SelectInstall;
            flow.get = None;
            flow.disclosures = None;
            flow.on_permissions = false;
        }
        cx.notify();
    }

    /// A server is picked from the list: the install goes there.
    fn oauth_pick_guild(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(flow) = self.activities.oauth.as_mut() {
            flow.args.guild_id = Some(id);
            flow.on_permissions = false;
        }
        cx.notify();
    }

    /// Continue: the permissions step, every asked-for permission the account holds checked until the person
    /// unchecks it; those it lacks join the denied set as the step mounts (`ek`'s effect).
    fn oauth_to_permissions(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.activities.oauth.as_mut() {
            if let Some(held) = flow.chosen_guild_permissions() {
                flow.denied |= ungrantable(flow.args.permissions, held);
            }
            flow.on_permissions = true;
            flow.scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        cx.notify();
    }

    /// Back: from the permissions to the server and the scopes.
    fn oauth_back_to_scopes(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.activities.oauth.as_mut() {
            flow.on_permissions = false;
            flow.scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        cx.notify();
    }

    /// A permission's box on the permissions step.
    fn oauth_toggle_permission(&mut self, flag: u64, cx: &mut Context<Self>) {
        if let Some(flow) = self.activities.oauth.as_mut() {
            flow.denied ^= flag;
        }
        cx.notify();
    }
}

// --- the modal -----------------------------------------------------------------------------------------------------

fn rich(
    id: &'static str,
    segs: &[Seg],
    link_color: gpui::Hsla,
    cx: &mut Context<Root>,
) -> AnyElement {
    let mut text = String::new();
    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(std::ops::Range<usize>, String, String)> = Vec::new();
    for seg in segs {
        let start = text.len();
        match seg {
            Seg::Text(more) => text.push_str(more),
            Seg::Bold(more) => {
                text.push_str(more);
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        font_weight: Some(FontWeight(600.)),
                        ..Default::default()
                    },
                ));
            }
            Seg::Link(more, url) => {
                text.push_str(more);
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        color: Some(link_color),
                        ..Default::default()
                    },
                ));
                links.push((start..text.len(), url.clone(), more.clone()));
            }
        }
    }
    let ranges: Vec<_> = links.iter().map(|(range, _, _)| range.clone()).collect();
    let root = cx.entity().downgrade();
    InteractiveText::new(id, StyledText::new(text).with_highlights(highlights))
        .on_click(ranges, move |at, _, cx| {
            if let Some((_, url, label)) = links.get(at) {
                let (url, label) = (url.clone(), label.clone());
                let _ = root.update(cx, |this, cx| this.follow_link(&url, &label, cx));
            }
        })
        .into_any_element()
}

impl Root {
    /// "Add to server:" over the server select and the Manage Server note (`eV` of 610056): the design system's
    /// combobox (890497) in single selection, `maxOptionsVisible` 5, with the label, helper text and placeholder.
    fn oauth_server_picker(
        &self,
        guilds: &[PickableGuild],
        chosen: Option<&PickableGuild>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = guilds
            .iter()
            .filter_map(|guild| {
                Some(super::ds::combobox::ComboOption {
                    id: guild.id.parse().ok()?,
                    label: guild.name.clone(),
                    leading: None,
                    trailing: None,
                })
            })
            .collect();
        let selected = chosen
            .and_then(|guild| guild.id.parse::<dc_state::Id>().ok())
            .into_iter()
            .collect();
        let select = self.combobox(
            super::ds::combobox::Spec {
                key: "oauth-guild".into(),
                options,
                selected,
                required: true,
                single: true,
                placeholder: Some(plain(spec::SELECT_SERVER, &[]).into()),
                on_change: Rc::new(|this, next, cx| {
                    if let Some(guild) = next.first() {
                        this.oauth_pick_guild(guild.to_string(), cx);
                    }
                }),
            },
            cx,
        );
        // `disabled` of `eV`: a link's `disable_guild_select` with its server named keeps the select on it.
        let select = if locked {
            div()
                .relative()
                .opacity(0.5)
                .child(select)
                .child(
                    div()
                        .id("oauth-guild-locked")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(gpui::CursorStyle::OperationNotAllowed),
                )
                .into_any_element()
        } else {
            select
        };
        div()
            .parity("oauth-server-picker")
            .mt(px(16.))
            .flex()
            .flex_col()
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(plain(spec::ADD_TO_SERVER, &[])),
            )
            .child(select)
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(color("--text-muted"))
                    .child(rich(
                        "oauth-manage-server",
                        &segs(spec::NEEDS_MANAGE_SERVER, &[]),
                        color("--text-link").into(),
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// The permissions step of a bot install: what the bot is given on `guild`, each with its box, then what was asked
    /// for that the account cannot grant there.
    fn oauth_permissions(
        &self,
        application: &str,
        guild: &PickableGuild,
        asked: u64,
        denied: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // `ek` of module 610056 with the stylesheet of 526342: `botPermissions` (a column, 24 between its groups), each
        // group a `body-sm/medium` heading over `permissionsList` (12 apart), each `permission` 16 down, medium.
        let (grantable, not) = permission_split(asked, guild.permissions);
        let vars = [
            ("applicationName", application.to_owned()),
            ("guildName", guild.name.clone()),
        ];
        let heading = |id: &'static str, parts: &[P], cx: &mut Context<Self>| {
            div()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-default"))
                .child(rich(
                    id,
                    &segs(parts, &vars),
                    color("--text-link").into(),
                    cx,
                ))
        };
        let row = || {
            div()
                .mt(px(16.))
                .flex()
                .items_center()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-default"))
        };
        let mut groups = div()
            .parity("oauth-permissions")
            .flex()
            .flex_col()
            .gap(px(24.));
        if !grantable.is_empty() {
            // Each with the design system's checkbox: checked unless the person takes it out.
            let rows = grantable.into_iter().map(|flag| {
                let checked = denied & flag == 0;
                row()
                    .id(("oauth-permission", flag.trailing_zeros() as usize))
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.oauth_toggle_permission(flag, cx);
                    }))
                    .child(super::server_onboarding::checkbox(checked, false))
                    .child(permission_title(flag))
                    .into_any_element()
            });
            let rows: Vec<AnyElement> = rows.collect();
            groups = groups.child(
                div()
                    .child(heading(
                        "oauth-grant-permissions",
                        spec::GRANT_PERMISSIONS,
                        cx,
                    ))
                    .child(div().flex().flex_col().gap(px(12.)).children(rows)),
            );
        }
        if !not.is_empty() {
            // `disabledPermissionIcon`: an 18px box in `--background-feedback-mod-critical`, 10% round, 8 before the
            // label, holding the white XSmall icon; the label in `body-md/normal`.
            let rows: Vec<AnyElement> = not
                .into_iter()
                .map(|flag| {
                    row()
                        .font_weight(FontWeight(400.))
                        .child(
                            div()
                                .size(px(18.))
                                .flex_none()
                                .mr(px(8.))
                                .rounded(px(1.8))
                                .bg(color("--background-feedback-mod-critical"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("x_small", 18., "--white")),
                        )
                        .child(permission_title(flag))
                        .into_any_element()
                })
                .collect();
            groups = groups.child(
                div()
                    .child(heading("oauth-cannot-grant", spec::CANNOT_GRANT, cx))
                    .child(div().flex().flex_col().gap(px(12.)).children(rows)),
            );
        }
        groups.into_any_element()
    }
}

fn footer_button(
    id: &'static str,
    label: SharedString,
    primary: bool,
    disabled: bool,
    lead: Option<&'static str>,
    cx: &mut Context<Root>,
    run: impl Fn(&mut Root, &mut Context<Root>) + 'static,
) -> AnyElement {
    let (background, border, text) = if primary {
        (
            color("--control-primary-background-default"),
            color("--control-primary-border-default"),
            color("--white"),
        )
    } else {
        (
            color("--control-secondary-background-default"),
            color("--border-muted"),
            color("--control-secondary-text-default"),
        )
    };
    div()
        .id(id)
        .when(disabled, |this| this.opacity(0.5))
        .flex_1()
        .h(px(40.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .when(!disabled, |this| this.cursor_pointer())
        .text_size(px(16.))
        .line_height(px(20.))
        .font_weight(FontWeight(500.))
        .text_color(text)
        .children(lead.map(|name| icon(name, 20., "--white")))
        .child(label)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if !disabled {
                run(this, cx);
            }
            cx.notify();
        }))
        .into_any_element()
}

impl Root {
    /// The header (`eZ`), scope list (`eU`) and details (`em`) the OAuth2 hook 610056 returns as `header`, `body` and
    /// `appDetails`: drawn by the consent modal in its content box and by the console link's consent slide (910316).
    pub(super) fn oauth_consent_parts(
        &self,
        data: &ConsentData,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement, AnyElement) {
        let get = &data.get;
        let application = get["application"].clone();
        let name = application["name"].as_str().unwrap_or_default().to_owned();
        let (integration, requested, disclosures) =
            (data.integration, &data.requested, &data.disclosures);
        let accounts = account_scopes(requested);
        let rows = scope_rows(&accounts, requested, integration, data.fake);
        // `isTrustedName: H || ej`.
        let trusted = data.trusted_name || flags_of(&application) & PARENT_FLAG != 0;
        let guild_count = application["approximate_guild_count"]
            .as_u64()
            .or_else(|| get["bot"]["approximate_guild_count"].as_u64());
        let entries = details(&application, requested, disclosures, guild_count);
        let has_scopes = !rows.is_empty();

        let app_id = application["id"].as_str().unwrap_or_default().to_owned();
        let app_icon = self.images.get(&format!("shelf-icon:{app_id}")).cloned();
        let me_avatar = self
            .stores
            .current_user
            .as_ref()
            .and_then(|user| self.images.get(&avatar_source(user).0).cloned());
        let avatar = |picture: Option<std::sync::Arc<gpui::Image>>| {
            div()
                .size(px(82.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(80.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(color("--background-mod-subtle"))
                        .children(picture.map(|picture| img(picture).size(px(80.)).rounded_full())),
                )
        };
        let dots = div()
            .w(px(24.))
            .h(px(4.))
            .mx(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .children((0..3).map(|_| {
                div()
                    .size(px(4.))
                    .rounded_full()
                    .bg(color("--channels-default"))
            }));
        let head_inner = div()
            .parity("oauth-header")
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .mb(px(16.))
                    .flex()
                    .items_center()
                    .child(avatar(app_icon))
                    .child(dots)
                    .child(avatar(me_avatar)),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(name.clone()),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(if has_scopes {
                        plain(spec::WANTS_ACCESS, &[])
                    } else {
                        plain(spec::CONNECT_TO_DISCORD, &[])
                    }),
            );
        let head = div().w_full().flex().justify_center().child(head_inner);
        let scope_list = div()
            .parity("oauth-scopes")
            .w_full()
            .flex()
            .flex_col()
            // `border-bottom: 1px var(--border-subtle)` under 24px of padding: the line above the server select.
            .pb(px(24.))
            .border_b_1()
            .border_color(color("--border-subtle"))
            .children(has_scopes.then(|| {
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-default"))
                    .child(scopes_heading(&name, trusted))
            }))
            .children(rows.into_iter().map(|row| {
                div()
                    .mt(px(16.))
                    .flex()
                    .gap(px(12.))
                    .child(icon(
                        if row.fake {
                            "oauth_fake_x"
                        } else {
                            "circle_check"
                        },
                        20.,
                        "--text-muted",
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color(if row.fake {
                                "--text-muted"
                            } else {
                                "--text-default"
                            }))
                            .child(row.text),
                    )
            }));
        let link_color: gpui::Hsla = color("--text-link").into();
        let detail_list = div()
            .parity("oauth-details")
            .w_full()
            .pt(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(entries.into_iter().enumerate().map(|(at, entry)| {
                const IDS: [&str; 8] = [
                    "oauth-entry-0",
                    "oauth-entry-1",
                    "oauth-entry-2",
                    "oauth-entry-3",
                    "oauth-entry-4",
                    "oauth-entry-5",
                    "oauth-entry-6",
                    "oauth-entry-7",
                ];
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(entry.icon, 16., "--text-muted"))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(rich(IDS[at.min(7)], &entry.segs, link_color, cx)),
                    )
            }));
        (
            head.into_any_element(),
            scope_list.into_any_element(),
            detail_list.into_any_element(),
        )
    }
}

impl Root {
    /// `SELECT_INSTALL_TYPE` of 610056 for a default install link: module 991054 (`container_PVs2Ok`) in the consent
    /// modal with no header, no application details and no actions, its content box without padding or background.
    /// The header has the application's 80px icon, its name (with the Partner label) and its description; under it
    /// one row per install type, the user install first, each picked into its scopes step.
    fn oauth_install_types(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(flow) = self.activities.oauth.as_ref() else {
            return div().into_any_element();
        };
        let public = flow.public.clone().unwrap_or(Value::Null);
        let types = flow.install_types.clone();
        let (expanded, cut) = (flow.description_expanded, flow.description_cut.clone());
        let name = public["name"].as_str().unwrap_or_default().to_owned();
        let description = public["description"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let partner = flags_of(&public) & PARTNER_FLAG != 0;
        let app_icon = public["id"]
            .as_str()
            .and_then(|id| self.images.get(&format!("shelf-icon:{id}")).cloned());

        // `appIcon_PVs2Ok`: 80px, `--radius-xl` (24px).
        let app_icon = div()
            .size(px(80.))
            .flex_none()
            .rounded(px(24.))
            .overflow_hidden()
            .bg(color("--background-mod-subtle"))
            .children(app_icon.map(|picture| img(picture).size(px(80.)).rounded(px(24.))));
        // `titleContainer_PVs2Ok`: the name in `heading-xl/semibold` on one line, then the Partner label
        // (`partnerLabelContainer_PVs2Ok`, `body-xs/medium` `text-default`).
        let title = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .line_clamp(1)
                    .child(name),
            )
            .when(partner, |title| {
                title.child(
                    div()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(16.))
                        .bg(color("--interactive-background-active"))
                        .flex()
                        .justify_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-default"))
                        .child(dc_intl::t("LO4f0P")),
                )
            });
        // `E`: `detailsContainer_PVs2Ok` > `overviewContainerNoVideo_PVs2Ok` > `descriptionContainer_PVs2Ok`, the
        // description's markup in `body-sm/medium` clamped to three lines, Show More / Show Less once it is longer.
        let details = (!description.is_empty()).then(|| {
            let was_cut = cut.get();
            let shows_toggle = expanded || was_cut;
            // The cut is known only once the text is laid out: draw again when it changes, so Show More appears.
            let watched = cut.clone();
            let sensor = canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    if watched.get() != was_cut {
                        window.refresh();
                    }
                },
            )
            .absolute()
            .size_0();
            div()
                .relative()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(sensor)
                .child(
                    div()
                        .p(px(12.))
                        .rounded(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().overflow_hidden().child(self.oauth_description(
                                    &description,
                                    (!expanded).then_some(3),
                                    cut.clone(),
                                    cx,
                                )))
                                .when(shows_toggle, |container| {
                                    container.child(
                                        div()
                                            .id("oauth-install-description-toggle")
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.))
                                            .cursor_pointer()
                                            .text_size(px(14.))
                                            .line_height(px(18.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-brand"))
                                            .child(if expanded {
                                                dc_intl::t("u4YJ8g")
                                            } else {
                                                dc_intl::t("N/tajD")
                                            })
                                            .child(icon("chevron_down", 18., "--text-brand").when(
                                                expanded,
                                                |chevron| {
                                                    chevron.with_transformation(
                                                        gpui::Transformation::rotate(
                                                            gpui::percentage(0.5),
                                                        ),
                                                    )
                                                },
                                            ))
                                            .on_click(cx.listener(
                                                |this, _: &ClickEvent, _, cx| {
                                                    if let Some(flow) =
                                                        this.activities.oauth.as_mut()
                                                    {
                                                        flow.description_expanded =
                                                            !flow.description_expanded;
                                                    }
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                }),
                        ),
                )
        });
        // `header_PVs2Ok`: a centred column, 16 apart.
        let header = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.))
            .child(app_icon)
            .child(title)
            .children(details);
        let last = types.len().saturating_sub(1);
        let rows: Vec<AnyElement> = types
            .into_iter()
            .enumerate()
            .map(|(at, integration)| {
                let (title, subtitle, glyph) = install_type_row(integration);
                // `row_PVs2Ok`: 16 before the icon, 12 between it and `rowInner_PVs2Ok`, the outer corners rounded.
                div()
                    .id(("oauth-install-type", integration as usize))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .pl(px(16.))
                    .bg(color("--background-surface-higher"))
                    .hover(|style| style.bg(color("--background-surface-high")))
                    .cursor_pointer()
                    .when(at == 0, |row| row.rounded_t(px(8.)))
                    .when(at == last, |row| row.rounded_b(px(8.)))
                    .child(
                        div()
                            .p(px(4.))
                            .child(icon(glyph, 24., "--interactive-text-default")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .py(px(8.))
                            .pr(px(16.))
                            .when(at != last, |inner| {
                                inner.border_b_1().border_color(color("--border-subtle"))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .line_height(px(20.))
                                            .font_weight(FontWeight(500.))
                                            .text_color(color("--interactive-text-active"))
                                            .child(dc_intl::t(title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .font_weight(FontWeight(500.))
                                            .text_color(color("--text-muted"))
                                            .child(dc_intl::t(subtitle)),
                                    ),
                            )
                            .child(icon(
                                "bot_chevron_small_right",
                                24.,
                                "--interactive-text-default",
                            )),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.oauth_choose_install(integration, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        // `rows_PVs2Ok`: one bordered list, `--radius-sm`.
        let rows = div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(color("--border-subtle"))
            .rounded(px(8.))
            .children(rows);
        // `authorize_2Zx6d1` centres `container_PVs2Ok` (a column, `--space-24` apart, at most 400 wide).
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .parity("oauth-install-types")
                    .w_full()
                    .max_w(px(400.))
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .child(header)
                    .child(rows),
            )
            .into_any_element()
    }

    /// The application's description as `parseBioReact` draws it, in `body-sm/medium` (`markup_ku1OHH`), at most
    /// `lines` lines when clamped; `cut` is set when lines were left out.
    fn oauth_description(
        &self,
        description: &str,
        lines: Option<usize>,
        cut: Rc<Cell<bool>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text: gpui::Hsla = color("--text-default").into();
        let blocks = dc_markdown::parse(description);
        let mut pieces: Vec<crate::inline::Piece> = Vec::new();
        let mut links = Vec::new();
        for (at, block) in blocks.iter().enumerate() {
            let spans = super::block_spans(block).to_vec();
            let block_pieces: Vec<crate::inline::Piece> = spans
                .iter()
                .map(|span| self.piece(span, text, 14., 500., 18.))
                .collect();
            // Each paragraph after the first starts on its own line.
            if at > 0
                && let Some(first) = block_pieces
                    .iter()
                    .chain(pieces.iter())
                    .find(|piece| piece.image.is_none())
            {
                let mut gap = first.clone();
                gap.text = "\n".to_owned();
                gap.boxed = None;
                gap.hover = None;
                gap.hover_underline = false;
                gap.underline = false;
                gap.strike = false;
                gap.gradient = None;
                pieces.push(gap);
                links.push(None);
            }
            links.extend(super::link_runs(&spans));
            pieces.extend(block_pieces);
        }
        let root = cx.weak_entity();
        let text = crate::inline::inline(pieces, px(18.));
        let text = match lines {
            Some(lines) => text.line_clamp(lines, cut),
            None => text,
        };
        text.on_piece_click(move |piece, _, cx| {
            if let Some(Some((url, _))) = links.get(piece).cloned() {
                let _ = root.update(cx, |this, cx| this.follow_untrusted_link(&url, cx));
            }
        })
        .into_any_element()
    }

    /// Opens the OAuth2 Authorized Success page (module 595244 `dR` / `Sm` / `xb`).
    pub(super) fn open_oauth_authorized_view(&mut self, view: View, cx: &mut Context<Self>) {
        let mut flow = Flow::new(
            String::new(),
            Args {
                client_id: String::new(),
                response_type: "code".to_owned(),
                redirect_uri: None,
                code_challenge: None,
                code_challenge_method: None,
                state: None,
                nonce: None,
                scopes: Vec::new(),
                permissions: 0,
                guild_id: None,
                channel_id: None,
                prompt: None,
                integration_type: None,
                disable_guild_select: false,
            },
        );
        flow.standalone = true;
        flow.view = view;
        self.activities.oauth = Some(flow);
        cx.notify();
    }

    /// Capture helper: `oauth-success [guild|user|external|error]` opens module 595244's views.
    #[cfg(feature = "capture")]
    pub(crate) fn script_oauth_success(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        let guild_id = self
            .guild
            .or_else(|| self.stores.guilds.first().map(|g| g.id));
        let guild_name = guild_id
            .and_then(|gid| self.stores.guild(gid))
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "cloudcord fixture".to_owned());
        let view = if arg.contains("external") {
            View::ExternalConnect {
                app_name: "Steam".to_owned(),
            }
        } else if arg.contains("error") {
            View::ExternalError {
                message: None,
                shows_close_window_text: true,
            }
        } else if arg.contains("user") {
            View::Authorized(AuthorizedSuccess {
                app_id: Some("880218394199220334".to_owned()),
                app_name: Some("Wordle".to_owned()),
                guild_id: None,
                guild_name: None,
                shows_close_window_text: false,
            })
        } else {
            View::Authorized(AuthorizedSuccess {
                app_id: Some("880218394199220334".to_owned()),
                app_name: Some("Midjourney Bot".to_owned()),
                guild_id,
                guild_name: Some(guild_name),
                shows_close_window_text: false,
            })
        };
        self.open_oauth_authorized_view(view, cx);
        format!("oauth-success: opened ({arg})")
    }

    /// The consent modal, or its error / authorized success page (module 595244 / 321987).
    pub(super) fn oauth_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Module 321987 (`726249.HU`): set window title to `3S2494` ("Authorize access to your account") while OAuth
        // is active, restoring the app title once dismissed.
        let want_title = self.activities.oauth.is_some();
        if want_title != self.activities.oauth_title_active {
            self.activities.oauth_title_active = want_title;
            let restored = super::plugin_hooks::title::window_base_title("CloudCord");
            if !want_title {
                self.plugin_window_title = Some(restored.clone());
            }
            window.set_window_title(if want_title {
                dc_intl::t("3S2494")
            } else {
                restored.as_str()
            });
        }
        let flow = self.activities.oauth.as_ref()?;
        if let View::Authorized(success) = &flow.view {
            let subtext = authorized_success_subtext(
                success.app_name.as_deref(),
                success.guild_name.as_deref(),
            );
            let shows_close = success.shows_close_window_text;
            let guild_id = success.guild_id;
            let guild_name = success.guild_name.clone();
            let app_id = success.app_id.clone();
            let can_send = self.channel.is_some() && guild_id.is_none();

            let mut buttons = vec![super::modal::button(
                "oauth-success-close",
                dc_intl::t("cpT0Cq"),
                super::modal::Tone::Secondary,
                |this, _, cx| {
                    this.activities.oauth = None;
                    cx.notify();
                },
            )];
            if let (Some(gid), Some(gname)) = (guild_id, guild_name) {
                let label = authorized_guild_button_label(&gname);
                buttons.push(super::modal::button(
                    "oauth-success-go-guild",
                    label,
                    super::modal::Tone::Primary,
                    move |this, _, cx| {
                        this.activities.oauth = None;
                        this.select(gid, None);
                        cx.notify();
                    },
                ));
            } else if can_send && app_id.is_some() {
                buttons.push(super::modal::button(
                    "oauth-success-open-app",
                    dc_intl::t("0cCDKP"),
                    super::modal::Tone::Primary,
                    |this, _, cx| {
                        this.activities.oauth = None;
                        cx.notify();
                    },
                ));
            }

            let body = div()
                .py(px(12.))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .size(px(80.))
                        .rounded_full()
                        .bg(color("--status-positive"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("checkmark_large", 40., "--white")),
                )
                .child(
                    div()
                        .mt(px(20.))
                        .text_center()
                        .text_size(px(20.))
                        .line_height(px(24.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("se5gLj")),
                )
                .child(
                    div()
                        .mt(px(12.))
                        .max_w(px(300.))
                        .text_center()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(color("--text-default"))
                        .child(subtext),
                )
                .when(shows_close, |d| {
                    d.child(
                        div()
                            .mt(px(12.))
                            .text_center()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("k7J/w/")),
                    )
                });

            return Some(super::modal::render(
                super::modal::Spec {
                    id: "oauth-authorized-success",
                    title: String::new().into(),
                    subtitle: None,
                    body: Some(body.into_any_element()),
                    buttons,
                    close: Box::new(|this, _, cx| {
                        this.activities.oauth = None;
                        cx.notify();
                    }),
                },
                cx,
            ));
        }
        if let View::ExternalConnect { app_name } = &flow.view {
            let app = app_name.clone();
            let initial = app.chars().next().unwrap_or('A').to_uppercase().to_string();
            let body = div()
                .py(px(12.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(20.))
                .child(
                    div()
                        .size(px(86.))
                        .rounded(px(20.))
                        .bg(color("--brand-500"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(34.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--white"))
                        .child(initial),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(22.))
                                .line_height(px(28.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::t!("1Q+p1k", appName = app.as_str())),
                        )
                        .child(
                            div()
                                .text_center()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(color("--text-muted"))
                                .child(dc_intl::t!("Mr7x5U", appName = app.as_str())),
                        ),
                );
            return Some(super::modal::render(
                super::modal::Spec {
                    id: "oauth-external-connect",
                    title: String::new().into(),
                    subtitle: None,
                    body: Some(body.into_any_element()),
                    buttons: vec![super::modal::button(
                        "oauth-external-close",
                        dc_intl::t("31Bci5"),
                        super::modal::Tone::Primary,
                        |this, _, cx| {
                            this.activities.oauth = None;
                            cx.notify();
                        },
                    )],
                    close: Box::new(|this, _, cx| {
                        this.activities.oauth = None;
                        cx.notify();
                    }),
                },
                cx,
            ));
        }
        if let View::ExternalError {
            message,
            shows_close_window_text,
        } = &flow.view
        {
            let msg = message
                .clone()
                .unwrap_or_else(|| dc_intl::t("/B7kXy").to_owned());
            let fallback = dc_intl::t("mqn873");
            let shown_msg = if msg.is_empty() {
                fallback.to_owned()
            } else {
                msg
            };
            let shows_close = *shows_close_window_text;
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(color("--text-default"))
                        .child(shown_msg),
                )
                .when(shows_close, |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("k7J/w/")),
                    )
                });
            return Some(super::modal::render(
                super::modal::Spec {
                    id: "oauth-external-error",
                    title: dc_intl::t("j2d6Km").into(),
                    subtitle: None,
                    body: Some(body.into_any_element()),
                    buttons: vec![super::modal::button(
                        "oauth-external-error-close",
                        dc_intl::t("31Bci5"),
                        super::modal::Tone::Primary,
                        |this, _, cx| {
                            this.activities.oauth = None;
                            cx.notify();
                        },
                    )],
                    close: Box::new(|this, _, cx| {
                        this.activities.oauth = None;
                        cx.notify();
                    }),
                },
                cx,
            ));
        }
        if let View::Failed(message) = &flow.view {
            let message = message.clone();
            return Some(super::modal::render(
                super::modal::Spec {
                    id: "oauth-error",
                    title: plain(spec::ERROR, &[]).into(),
                    subtitle: Some(div().child(message).into_any_element()),
                    body: None,
                    buttons: vec![super::modal::button(
                        "oauth-error-close",
                        plain(spec::CLOSE, &[]),
                        super::modal::Tone::Secondary,
                        |this, _, cx| this.oauth_close(cx),
                    )],
                    close: Box::new(|this, _, cx| this.oauth_close(cx)),
                },
                cx,
            ));
        }
        if flow.view == View::SelectInstall {
            // No actions on this step: the modal has no footer (`H` of 696208 draws nothing without actions).
            let content = self.oauth_install_types(cx);
            // The frame takes the content's height (`max-height: 100%` of `container_dvN-MP`), scrolling past it.
            let scroll = flow_scroll(self);
            let body = div()
                .relative()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("oauth-scroll")
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(
                            div()
                                .w(px(462.))
                                .pl(px(24.))
                                .pt(px(12.))
                                .pb(px(12.))
                                .child(div().w(px(430.)).child(content)),
                        ),
                )
                .child(super::settings::auto_scrollbar(scroll))
                .into_any_element();
            return Some(self.oauth_modal(body, None, false, window, cx));
        }
        if flow.view != View::Consent {
            return None;
        }
        let get = flow.get.clone()?;
        let integration = flow.integration.unwrap_or(GUILD_INSTALL);
        let requested = flow.requested.clone();
        let disclosures = disclosure_ids(flow.disclosures.as_ref());
        let guild_install = needs_guild(&requested, integration);
        let guilds = pickable_guilds(&get);
        // The server the request names, or the one picked, when the account may manage it.
        let chosen = flow
            .args
            .guild_id
            .as_deref()
            .and_then(|id| guilds.iter().find(|guild| guild.id == id))
            .cloned();
        let needs_guild = guild_install && chosen.is_none();
        let permissions_step = has_permissions_step(&requested, integration, flow.args.permissions);
        let on_permissions = permissions_step && flow.on_permissions && chosen.is_some();
        let (denied, asked) = (flow.denied, flow.args.permissions);
        let locked = flow.args.disable_guild_select && chosen.is_some();
        // `n = "SELECT_INSTALL_TYPE"`: with more than one install type, the scopes step goes Back to them.
        let back_to_install = flow.install_types.len() > 1;
        let app_name = get["application"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let busy = flow.posting.is_some();
        let (scroll, reached) = (flow.scroll.clone(), flow.reached.clone());
        let data = ConsentData {
            get,
            disclosures,
            requested,
            integration,
            fake: flow.fake,
            trusted_name: false,
        };
        let (head, scope_list, detail_list) = self.oauth_consent_parts(&data, cx);
        let content = div()
            .w_full()
            .p(px(32.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-muted"))
            .bg(color("--background-mod-subtle"))
            .flex()
            .flex_col();
        // The server picker sits in the box under the scope list, past a divider, as the official modal has it.
        let picker = (guild_install && !on_permissions)
            .then(|| self.oauth_server_picker(&guilds, chosen.as_ref(), locked, cx));
        // The application's details show only on the last step (`appDetails` when there is no `nextStep`): under the
        // permissions of a bot install, not on the step that continues to them.
        let content = match (&chosen, on_permissions) {
            (Some(guild), true) => content
                .child(self.oauth_permissions(&app_name, guild, asked, denied, cx))
                .child(detail_list),
            _ => content
                .child(scope_list)
                .children(picker)
                .when(!permissions_step, |content| content.child(detail_list)),
        };
        let authorize = div()
            .w(px(430.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(head)
            .child(content);

        let scrolled = scroll.clone();
        let seen = reached.clone();
        let sensor = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let laid_out = scrolled.bounds().size.height > px(0.);
                let end = at_end(
                    f32::from(scrolled.max_offset().y),
                    f32::from(-scrolled.offset().y),
                );
                if laid_out && end && !seen.get() {
                    seen.set(true);
                    window.refresh();
                }
            },
        )
        .absolute()
        .size_0();
        let body = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .id("oauth-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(
                        div()
                            .w(px(462.))
                            .pl(px(24.))
                            .pt(px(12.))
                            .pb(px(12.))
                            .child(authorize),
                    ),
            )
            .child(super::settings::auto_scrollbar(scroll.clone()))
            .child(sensor);

        let at_bottom = reached.get();
        let primary = if !at_bottom {
            footer_button(
                "oauth-keep-scrolling",
                plain(spec::KEEP_SCROLLING, &[]).into(),
                true,
                true,
                Some("oauth_arrow_down"),
                cx,
                |_, _| {},
            )
        } else if needs_guild {
            footer_button(
                "oauth-authorize",
                plain(spec::MISSED_FIELDS, &[]).into(),
                true,
                true,
                None,
                cx,
                |_, _| {},
            )
        } else if permissions_step && !on_permissions {
            // A bot install: the server chosen, Continue goes on to the permissions it is given.
            footer_button(
                "oauth-continue",
                plain(spec::CONTINUE, &[]).into(),
                true,
                busy,
                None,
                cx,
                |this, cx| this.oauth_to_permissions(cx),
            )
        } else {
            footer_button(
                "oauth-authorize",
                plain(spec::AUTHORIZE, &[]).into(),
                true,
                busy,
                None,
                cx,
                |this, cx| this.oauth_authorize(cx),
            )
        };
        let cancel = if on_permissions {
            footer_button(
                "oauth-back",
                plain(spec::BACK, &[]).into(),
                false,
                busy,
                None,
                cx,
                |this, cx| this.oauth_back_to_scopes(cx),
            )
        } else if back_to_install {
            footer_button(
                "oauth-back",
                plain(spec::BACK, &[]).into(),
                false,
                busy,
                None,
                cx,
                |this, cx| this.oauth_back_to_install(cx),
            )
        } else {
            footer_button(
                "oauth-cancel",
                plain(spec::CANCEL, &[]).into(),
                false,
                busy,
                None,
                cx,
                |this, cx| this.oauth_cancel(cx),
            )
        };
        let footer = div()
            .h(px(64.))
            .flex_none()
            .pt(px(16.))
            .px(px(24.))
            .pb(px(8.))
            .flex()
            .gap(px(8.))
            .child(cancel)
            .child(primary)
            .into_any_element();
        Some(self.oauth_modal(body.into_any_element(), Some(footer), true, window, cx))
    }

    /// The consent modal's frame (321987 `f`): the close button over `body`, then the action bar when there are
    /// actions, on the dimmed layer. `full` keeps the consent steps' full height; otherwise the frame fits its
    /// content up to that height.
    fn oauth_modal(
        &mut self,
        body: AnyElement,
        footer: Option<AnyElement>,
        full: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let height = (f32::from(window.viewport_size().height) - 112.).max(300.);
        let modal = div()
            .parity_with_border("oauth-modal", 1.)
            .id("oauth-modal")
            .aria_label(dc_intl::t("3S2494"))
            .occlude()
            .w(px(480.))
            .map(|modal| {
                if full {
                    modal.h(px(height))
                } else {
                    modal.max_h(px(height))
                }
            })
            .pt(px(8.))
            .pb(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.24),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .child(
                div().relative().h(px(48.)).flex_none().child(
                    div()
                        .id("oauth-close")
                        .absolute()
                        .top_0()
                        .right(px(8.))
                        .size(px(40.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("modal_close", 20., "--control-icon-only-icon-default"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.oauth_close(cx);
                            cx.notify();
                        })),
                ),
            )
            .child(div().h(px(16.)).flex_none())
            .child(body)
            .when_some(footer, |modal, footer| {
                modal.child(div().h(px(9.)).flex_none()).child(footer)
            });
        let pose = crate::ui::motion::modal_pose("oauth");
        deferred(
            div()
                .id("oauth-layer")
                .occlude()
                .absolute()
                .inset_0()
                .bg(pose.dim(rgba(0x000000b8)))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.oauth_close(cx);
                    cx.notify();
                }))
                .child(modal.posed(pose)),
        )
        .with_priority(1)
        .into_any_element()
    }
}

/// The scroll handle of the open flow.
fn flow_scroll(root: &Root) -> ScrollHandle {
    root.activities
        .oauth
        .as_ref()
        .map_or_else(ScrollHandle::new, |flow| flow.scroll.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::permissions::{
        ADMINISTRATOR, EMBED_LINKS, MANAGE_ROLES, SEND_MESSAGES, VIEW_CHANNEL,
    };

    #[test]
    fn an_authorize_link_opens_the_consent_flow_as_the_official_client_matches_it() {
        let args = oauth_link_args(
            "https://discord.com/oauth2/authorize?client_id=123&scope=bot+applications.commands&permissions=268454912",
        )
        .unwrap();
        assert_eq!(args.client_id, "123");
        assert_eq!(args.scopes, strings(&["bot", "applications.commands"]));
        assert_eq!(
            args.permissions,
            VIEW_CHANNEL | SEND_MESSAGES | EMBED_LINKS | MANAGE_ROLES
        );
        // No `integration_type`: a server install is decided where the flow starts, not read into the link.
        assert_eq!(args.integration_type, None);
        assert!(!is_default_install(&args));
        // No `response_type` in the link: none in the requests either (`code` would need a `redirect_uri`).
        assert_eq!(args.response_type, "");
        let get = authorize_get_route(&args, GUILD_INSTALL);
        assert!(!get.contains("response_type"), "{get}");
        assert!(!authorize_post_route(&args, &args.scopes).contains("response_type"));
        let coded = oauth_link_args(
            "https://discord.com/oauth2/authorize?client_id=1&scope=identify&response_type=code&redirect_uri=https%3A%2F%2Fexample.com",
        )
        .unwrap();
        assert!(authorize_get_route(&coded, GUILD_INSTALL).contains("response_type=code"));
        // A website's grant opens in the modal too, its redirect kept for after Authorize.
        let website = oauth_link_args(
            "https://discord.com/oauth2/authorize?client_id=1&scope=identify&redirect_uri=https%3A%2F%2Fexample.com%2Fcb",
        )
        .unwrap();
        assert_eq!(
            website.redirect_uri.as_deref(),
            Some("https://example.com/cb")
        );
        assert!(!is_default_install(&website));
        // The default install link: only a `client_id`, the application's install params decide.
        let default = oauth_link_args("https://discord.com/oauth2/authorize?client_id=1").unwrap();
        assert!(default.scopes.is_empty());
        assert_eq!(default.integration_type, None);
        assert!(is_default_install(&default));
        // Naming an install type makes it another link.
        let typed =
            oauth_link_args("https://discord.com/oauth2/authorize?client_id=1&integration_type=1")
                .unwrap();
        assert!(!is_default_install(&typed));
        // `disable_guild_select` is read.
        let locked = oauth_link_args(
            "https://discord.com/oauth2/authorize?client_id=1&scope=bot&guild_id=5&disable_guild_select=true",
        )
        .unwrap();
        assert!(locked.disable_guild_select);
        // Any subdomain of discord.com and discordapp.com (`isDiscordHostname`), and the API path.
        for url in [
            "https://canary.discord.com/oauth2/authorize?client_id=1&scope=bot",
            "https://ptb.discord.com/oauth2/authorize?client_id=1&scope=bot",
            "https://www.discordapp.com/api/oauth2/authorize?client_id=1&scope=bot",
            "https://any.thing.discord.com/oauth2/authorize?client_id=1&scope=bot",
            "https://DISCORD.com:443/oauth2/authorize?client_id=1&scope=bot",
        ] {
            assert!(oauth_link_args(url).is_some(), "{url}");
        }
        // A versioned API path, other pages and other hosts stay links.
        for url in [
            "https://discord.com/api/v10/oauth2/authorize?client_id=1&scope=bot",
            "https://discord.com/oauth2/authorized",
            "https://example.com/oauth2/authorize?client_id=1&scope=bot",
            "https://discordmerch.com/oauth2/authorize?client_id=1&scope=bot",
            "https://notdiscord.com/oauth2/authorize?client_id=1&scope=bot",
            "https://discord.com.evil.example/oauth2/authorize?client_id=1&scope=bot",
            "https://discord.com@evil.example/oauth2/authorize?client_id=1&scope=bot",
            "https://discord.com/oauth2/authorize?client_id=abc&scope=bot",
            "https://discord.com/oauth2/authorize?scope=bot",
        ] {
            assert!(oauth_link_args(url).is_none(), "{url}");
        }
    }

    #[test]
    fn a_default_install_link_takes_the_application_install_params() {
        let public = json!({
            "install_params": {"scopes": ["identify"], "permissions": "0"},
            "integration_types_config": {
                "0": {"oauth2_install_params": {"scopes": ["bot", "applications.commands"], "permissions": "2048"}},
                "1": {}
            }
        });
        assert_eq!(
            install_params(&public, GUILD_INSTALL),
            (strings(&["bot", "applications.commands"]), SEND_MESSAGES)
        );
        // No install params for the install type: nothing, never the application's `install_params`.
        assert_eq!(install_params(&public, USER_INSTALL), (Vec::new(), 0));
        // `tl`: only the types with install params.
        assert_eq!(install_types(&public), vec![GUILD_INSTALL]);
        let both = json!({"integration_types_config": {
            "1": {"oauth2_install_params": {"scopes": ["applications.commands"], "permissions": "0"}},
            "0": {"oauth2_install_params": {"scopes": ["bot"], "permissions": "0"}}
        }});
        // Module 991054's order: the user install first, whatever the key order.
        assert_eq!(install_types(&both), vec![USER_INSTALL, GUILD_INSTALL]);
        assert!(install_types(&json!({})).is_empty());
        assert_eq!(
            install_type_row(USER_INSTALL),
            ("aCg60P", "YeiIUZ", "user_plus")
        );
        assert_eq!(
            install_type_row(GUILD_INSTALL),
            ("E64YCz", "bbtoKm", "plugin_server")
        );
        assert_eq!(dc_intl::t("YeiIUZ"), "Use this app everywhere!");
    }

    #[test]
    fn a_bot_install_lists_the_official_permissions_against_the_account_own() {
        let asked = VIEW_CHANNEL | SEND_MESSAGES | EMBED_LINKS | MANAGE_ROLES;
        assert!(has_permissions_step(
            &strings(&["bot"]),
            GUILD_INSTALL,
            asked
        ));
        assert!(!has_permissions_step(&strings(&["bot"]), GUILD_INSTALL, 0));
        assert!(!has_permissions_step(
            &strings(&["applications.commands"]),
            GUILD_INSTALL,
            asked
        ));
        // The modal's order (module 376092 `Q`): Manage Roles comes first, then View Channels, Send Messages, Embed Links.
        let (grantable, not) = permission_split(asked, VIEW_CHANNEL | SEND_MESSAGES | EMBED_LINKS);
        assert_eq!(grantable, vec![VIEW_CHANNEL, SEND_MESSAGES, EMBED_LINKS]);
        assert_eq!(not, vec![MANAGE_ROLES]);
        // No administrator shortcut: what the account does not hold itself it cannot grant.
        let (grantable, not) = permission_split(asked, ADMINISTRATOR);
        assert!(grantable.is_empty());
        assert_eq!(not.len(), 4);
        // Flags the role page leaves out are listed, with the modal's own labels.
        let request_to_speak = 1 << 32;
        let insights = 1 << 19;
        let (grantable, _) =
            permission_split(request_to_speak | insights, request_to_speak | insights);
        assert_eq!(grantable, vec![insights, request_to_speak]);
        assert_eq!(OAUTH_PERMISSIONS.len(), 53);
        assert_eq!(permission_title(MANAGE_ROLES), "Manage Roles");
        assert_eq!(permission_title(1 << 9), "Video");
        assert_eq!(permission_title(1), "Create Invite");
        // The POST sends what was asked minus what was unchecked, so a bit outside the 53 listed flags still goes.
        let unlisted = 1 << 60;
        assert_eq!(
            granted_permissions(asked | unlisted, EMBED_LINKS),
            VIEW_CHANNEL | SEND_MESSAGES | MANAGE_ROLES | unlisted
        );
        assert_eq!(granted_permissions(asked, 0), asked);
    }

    #[test]
    fn an_activity_cannot_take_the_nonce_of_a_link_or_caller_flow() {
        assert!(activity_nonce_allowed("1234"));
        assert!(activity_nonce_allowed("discover-add-1"));
        assert!(!activity_nonce_allowed(&next_link_nonce()));
        assert!(!activity_nonce_allowed("link-7"));
        assert!(!activity_nonce_allowed("caller-plugin"));
        // Only the prefix counts.
        assert!(activity_nonce_allowed("my-link-7"));
    }

    #[test]
    fn permissions_the_account_lacks_on_the_server_are_never_posted() {
        let asked = VIEW_CHANNEL | SEND_MESSAGES | EMBED_LINKS | MANAGE_ROLES;
        let held = VIEW_CHANNEL | SEND_MESSAGES | EMBED_LINKS;
        // `E.pb(n, E.B8(guild.permissions))`: what was asked and is not held.
        assert_eq!(ungrantable(asked, held), MANAGE_ROLES);
        assert_eq!(ungrantable(asked, asked), 0);
        // Administrator is compared bit by bit, as the step lists it.
        assert_eq!(ungrantable(asked, ADMINISTRATOR), asked);
        // The POST drops them even when the step was never opened.
        assert_eq!(posted_permissions(asked, 0, Some(held)), held);
        assert_eq!(
            posted_permissions(asked, EMBED_LINKS, Some(held)),
            VIEW_CHANNEL | SEND_MESSAGES
        );
        // A held bit outside the listed flags still goes; an unheld one does not.
        let unlisted = 1 << 60;
        assert_eq!(
            posted_permissions(asked | unlisted, 0, Some(held | unlisted)),
            held | unlisted
        );
        assert_eq!(posted_permissions(unlisted, 0, Some(held)), 0);
        // No server chosen (a user install): only the unchecked ones are taken out.
        assert_eq!(
            posted_permissions(asked, EMBED_LINKS, None),
            asked & !EMBED_LINKS
        );
    }

    #[test]
    fn a_link_flow_follows_the_location_its_post_answers() {
        // Discord's authorized page: the success view.
        assert_eq!(
            after_post("https://discord.com/oauth2/authorized", false),
            After::Authorized
        );
        // Discord's error page: its description, else its error, else the generic message; nothing after Cancel.
        assert_eq!(
            after_post(
                "https://discord.com/oauth2/error?error=invalid_scope&error_description=Bad%20scope",
                false
            ),
            After::Error(Some("Bad scope".to_owned()))
        );
        assert_eq!(
            after_post(
                "https://discord.com/oauth2/error?error=access_denied",
                false
            ),
            After::Error(Some("access_denied".to_owned()))
        );
        assert_eq!(
            after_post("https://discord.com/oauth2/error", false),
            After::Error(None)
        );
        assert_eq!(
            after_post("https://discord.com/oauth2/error?error=access_denied", true),
            After::Closed
        );
        // Any other http(s) location opens in the browser, after Cancel too.
        let site = "https://example.com/cb?code=abc&state=s";
        assert_eq!(after_post(site, false), After::Browser(site.to_owned()));
        let denied = "https://example.com/cb?error=access_denied";
        assert_eq!(after_post(denied, true), After::Browser(denied.to_owned()));
        // Another scheme is never opened.
        for location in [
            "javascript:alert(1)",
            "file:///C:/Windows/System32/calc.exe",
            "ms-settings://privacy",
            "steam://run/1",
            "not a url",
        ] {
            assert_eq!(after_post(location, false), After::Refused, "{location}");
        }
        // A page (the SDK) still needs the code.
        assert!(reply_from_location("https://discord.com/oauth2/authorized").is_err());
    }

    #[test]
    fn the_server_select_lists_managed_servers_by_name() {
        let guilds = pickable_guilds(&json!({"guilds": [
            {"id": "9", "name": "zeta", "icon": null, "permissions": "32"},
            {"id": "8", "name": "Member only", "icon": null, "permissions": "1024"},
            {"id": "7", "name": "Alpha", "icon": null, "permissions": "32"},
            {"id": "6", "name": "beta", "icon": null, "permissions": "40"},
            {"name": "no id", "permissions": "32"}
        ]}));
        let names: Vec<&str> = guilds.iter().map(|guild| guild.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "zeta"]);
    }

    #[test]
    fn a_link_never_authorizes_without_a_click() {
        // A page (the SDK) renews a grant it already has without the modal.
        assert!(silent_renewal(false, Some("none"), true, true));
        assert!(!silent_renewal(false, Some("consent"), true, true));
        assert!(!silent_renewal(false, Some("none"), false, true));
        assert!(!silent_renewal(false, Some("none"), true, false));
        // A clicked link with `prompt=none` still shows the modal.
        assert!(!silent_renewal(true, Some("none"), true, true));
    }

    #[test]
    fn each_link_flow_has_its_own_nonce() {
        let (first, second) = (next_link_nonce(), next_link_nonce());
        assert_ne!(first, second);
        assert!(first.starts_with("link-") && !first.contains(':'));
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn wordle() -> Args {
        parse_args(&json!({
            "client_id": "880",
            "response_type": "code",
            "state": "",
            "prompt": "none",
            "scope": ["identify", "guilds", "guilds.members.read", "rpc.activities.write", "applications.commands"],
        }))
        .unwrap()
    }

    #[test]
    fn the_scope_list_follows_the_official_order_and_wording() {
        let requested = requested_scopes(&wordle().scopes);
        let accounts = account_scopes(&requested);
        assert_eq!(
            accounts,
            [
                "identify",
                "guilds",
                "guilds.members.read",
                "rpc.activities.write",
                "applications.commands"
            ]
        );
        // The golden: Wordle, a user install, the made-up line last.
        let rows = scope_rows(&accounts, &requested, USER_INSTALL, 6);
        let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Access your username, avatar, and banner",
                "Know what servers you're in",
                "Read your member info (nickname, avatar, roles, etc...) for servers you belong to",
                "Set your current activity",
                "Create commands",
                "Send you direct messages",
                "Paint a happy little tree",
            ]
        );
        assert!(rows.last().unwrap().fake && !rows[0].fake);
        // A guild install has no direct-message line.
        assert_eq!(scope_rows(&accounts, &requested, GUILD_INSTALL, 6).len(), 6);
        assert_eq!(
            scopes_heading("Wordle", false),
            "This will allow the developer of Wordle to:"
        );
    }

    #[test]
    fn members_line_changes_with_the_voice_scope() {
        let lines = scope_lines("guilds.members.read", &["guilds.members.read", "voice"]);
        assert!(lines[0].starts_with("Read member info"));
    }

    #[test]
    fn scopes_are_filtered_and_checked_like_the_modal() {
        assert_eq!(
            requested_scopes(&strings(&["rpc.api", "bot"])),
            ["bot", "applications.commands"]
        );
        assert_eq!(
            scope_error(&[]),
            Some("No scopes were provided.".to_owned())
        );
        assert_eq!(
            scope_error(&strings(&["identify", "nonsense"])),
            Some("Invalid scope: nonsense".to_owned())
        );
        assert_eq!(
            scope_error(&strings(&["identify", "webhook.incoming"])),
            None
        );
        // Nothing the modal lists: no scopes card at all.
        assert!(scope_rows(&account_scopes(&strings(&["webhook.incoming"])), &[], 0, 0).is_empty());
    }

    #[test]
    fn keep_scrolling_turns_into_authorize_only_at_the_end() {
        // The golden: 294px to scroll.
        assert!(!at_end(294., 0.));
        assert!(!at_end(294., 200.));
        assert!(!at_end(294., 256.));
        assert!(at_end(294., 257.));
        assert!(at_end(294., 294.));
        // A list that does not scroll shows the sentinel at once.
        assert!(at_end(0., 0.));
    }

    #[test]
    fn requests_carry_the_official_query() {
        let args = parse_args(&json!({
            "client_id": "880",
            "response_type": "code",
            "state": "a b",
            "code_challenge": "abc",
            "code_challenge_method": "S256",
            "scope": "identify guilds",
            "prompt": "none",
        }))
        .unwrap();
        assert_eq!(
            authorize_get_route(&args, USER_INSTALL),
            "/oauth2/authorize?client_id=880&response_type=code&code_challenge=abc&code_challenge_method=S256&scope=identify%20guilds&state=a%20b&integration_type=1"
        );
        assert_eq!(
            authorize_post_route(&args, &strings(&["identify"])),
            "/oauth2/authorize?client_id=880&response_type=code&code_challenge=abc&code_challenge_method=S256&scope=identify&state=a%20b"
        );
    }

    #[test]
    fn request_arguments_are_parsed_like_di() {
        assert_eq!(
            parse_args(&json!({"scope": ["identify"]})).unwrap_err().1,
            "No Client ID provided"
        );
        assert_eq!(
            parse_args(&json!({"client_id": "1", "redirect_uri": "https://x"}))
                .unwrap_err()
                .1,
            "Redirect URI cannot be used in the RPC OAuth2 Authorization flow"
        );
        // `scopes` wins over `scope` when it is not empty.
        let args = parse_args(&json!({"client_id": "1", "scopes": "a b", "scope": ["c"]})).unwrap();
        assert_eq!(args.scopes, ["a", "b"]);
        assert_eq!(args.response_type, "code");
        let args = parse_args(
            &json!({"client_id": "1", "scopes": "", "scope": ["c"], "integration_type": 1}),
        )
        .unwrap();
        assert_eq!(
            (args.scopes, args.integration_type),
            (strings(&["c"]), Some(1))
        );
    }

    #[test]
    fn the_post_body_is_the_official_one() {
        let somewhere = Location {
            guild_id: Some("10".to_owned()),
            channel_id: Some("20".to_owned()),
            channel_type: Some(2),
        };
        assert_eq!(
            post_body(true, USER_INSTALL, 0, Some("99"), &somewhere),
            json!({
                "permissions": "0",
                "authorize": true,
                "integration_type": 1,
                "location_context": {"guild_id": "10", "channel_id": "20", "channel_type": 2},
            })
        );
        // A guild install names its server; with no place the context is 10000.
        let nowhere = Location {
            guild_id: None,
            channel_id: None,
            channel_type: None,
        };
        assert_eq!(
            post_body(false, GUILD_INSTALL, 8, Some("99"), &nowhere),
            json!({
                "permissions": "8",
                "authorize": false,
                "integration_type": 0,
                "guild_id": "99",
                "location_context": {"guild_id": "10000", "channel_id": "10000", "channel_type": 10000},
            })
        );
    }

    #[test]
    fn the_location_decides_the_sdk_reply() {
        assert_eq!(
            reply_from_location("https://discord.com/oauth2/authorized?code=abc%20d&state=1")
                .unwrap(),
            json!({"code": "abc d"})
        );
        assert_eq!(
            reply_from_location(
                "https://x/?error=access_denied&error_description=The+resource+owner+denied"
            )
            .unwrap_err()
            .1,
            "OAuth2 Error: access_denied: The resource owner denied"
        );
        assert_eq!(
            reply_from_location("https://x/?state=1").unwrap_err().1,
            "OAuth2 Error: Unable to find auth code"
        );
    }

    #[test]
    fn cancel_answers_with_the_official_error() {
        assert_eq!(
            cancel_reply(),
            Err((5000, "User cancelled authorization".to_owned()))
        );
    }

    #[test]
    fn an_authorized_prompt_none_request_skips_the_modal() {
        // `DI`: prompt none, `authorized` and every disclosure acknowledged.
        let args = wordle();
        assert_eq!(args.prompt.as_deref(), Some("none"));
        let get = json!({"authorized": true});
        let disclosures = json!({"all_acked": true});
        let renew = args.prompt.as_deref() == Some("none")
            && get["authorized"].as_bool() == Some(true)
            && disclosures["all_acked"].as_bool() == Some(true);
        assert!(renew);
        // A capture build never sends it.
        assert_eq!(grants_allowed(), !cfg!(feature = "capture"));
    }

    #[test]
    fn the_details_match_the_golden() {
        let application = json!({
            "id": "1211781489931452447",
            "name": "Wordle",
            "privacy_policy_url": "https://example.com/p",
            "terms_of_service_url": "https://example.com/t",
            "flags": 0,
        });
        let entries = details(&application, &strings(&["identify"]), &[], None);
        let plain_text = |entry: &Entry| {
            entry
                .segs
                .iter()
                .map(|seg| match seg {
                    Seg::Text(text) | Seg::Bold(text) | Seg::Link(text, _) => text.as_str(),
                })
                .collect::<String>()
        };
        assert_eq!(
            plain_text(&entries[0]),
            "The developer of Wordle's privacy policy and terms of service apply to this application. Discord's Privacy Policy applies to data it receives."
        );
        assert!(
            matches!(&entries[0].segs[1], Seg::Link(text, url) if text == "privacy policy" && url == "https://example.com/p")
        );
        // The golden was made in UTC+3: the id is Feb 26, 21:00 UTC.
        let zone = chrono::FixedOffset::east_opt(3 * 3600).unwrap();
        assert_eq!(
            snowflake_date_in("1211781489931452447", &zone),
            "Feb 27, 2024"
        );
        assert!(plain_text(&entries[1]).starts_with("Active since Feb 2"));
        assert_eq!(
            plain_text(&entries[2]),
            "This application cannot read your messages or send messages as you."
        );
        assert_eq!(entries[2].segs[1], Seg::Bold("cannot".to_owned()));
        assert_eq!(entries.len(), 3);
        // A bot's server count and the disclosures follow.
        let more = details(&application, &strings(&["bot"]), &[1, 2], Some(12345));
        assert_eq!(plain_text(&more[2]), "Used in 12,345 servers");
        assert_eq!(more.len(), 6);
    }

    #[test]
    fn a_guild_install_of_commands_needs_a_server() {
        assert!(needs_guild(
            &strings(&["applications.commands"]),
            GUILD_INSTALL
        ));
        assert!(!needs_guild(
            &strings(&["applications.commands"]),
            USER_INSTALL
        ));
        assert!(!needs_guild(&strings(&["identify"]), GUILD_INSTALL));
    }

    #[test]
    fn failures_read_like_the_official_error_text() {
        assert_eq!(
            failure_message(&json!({"body": {"message": "Unknown Application", "code": 10002}})),
            Some("Unknown Application".to_owned())
        );
        assert_eq!(
            failure_message(&json!({"body": {"scope": "bad"}})),
            Some("scope: bad".to_owned())
        );
    }

    #[test]
    fn authorized_success_views_and_strings_match_595244() {
        for key in [
            "3S2494", "k7J/w/", "se5gLj", "IlF6IY", "vTVC5T", "Dp+rgP", "31Bci5", "1Q+p1k",
            "Mr7x5U", "mqn873", "cpT0Cq", "M35zFB", "UdYYP3", "0cCDKP", "j2d6Km", "/B7kXy",
        ] {
            assert!(
                dc_intl::has_key(key),
                "missing en-US key {key} in oauth 595244"
            );
        }
        assert!(authorized_success_subtext(Some("Wordle"), Some("My Guild")).contains("My Guild"));
        assert!(authorized_success_subtext(Some("Wordle"), None).contains("your apps"));
        assert_eq!(
            authorized_success_subtext(None, None),
            "This application has been authorized and added to the server."
        );
        assert_eq!(authorized_guild_button_label("Short"), "Go to Short");
        assert_eq!(
            authorized_guild_button_label("A Very Long Server Name Exceeding Thirty Chars"),
            "Go to Server"
        );
    }
}

#[cfg(all(test, feature = "capture"))]
mod root_tests {
    use super::{Root, View};
    use crate::net::{RequestQueue, request_channel};
    use gpui::{AppContext, Entity, VisualTestContext};
    use serde_json::json;

    fn root(cx: &mut gpui::TestAppContext) -> (Entity<Root>, RequestQueue, &mut VisualTestContext) {
        let (requests, queue) = request_channel();
        let (updates, _) = tokio::sync::mpsc::unbounded_channel();
        let cx = cx.add_empty_window();
        let root = cx.update(|_, cx| cx.new(|cx| Root::new(requests, updates, cx)));
        (root, queue, cx)
    }

    fn nonce(root: &Entity<Root>, cx: &mut VisualTestContext) -> String {
        root.read_with(cx, |root, _| {
            root.activities.oauth.as_ref().unwrap().nonce.clone()
        })
    }

    /// Close one application's modal and click another's link at once: the first one's late answers must not reach
    /// the second.
    #[gpui::test]
    fn a_late_answer_of_a_closed_link_flow_is_dropped(cx: &mut gpui::TestAppContext) {
        let (root, _queue, cx) = root(cx);
        root.update(cx, |root, cx| {
            assert!(root.open_oauth_link(
                "https://discord.com/oauth2/authorize?client_id=1&scope=identify",
                cx
            ));
        });
        let first = nonce(&root, cx);
        root.update(cx, |root, cx| {
            root.oauth_close(cx);
            assert!(root.activities.oauth.is_none());
            assert!(root.open_oauth_link(
                "https://discord.com/oauth2/authorize?client_id=2&scope=identify",
                cx
            ));
        });
        let second = nonce(&root, cx);
        assert_ne!(first, second);
        let answer = json!({"ok": true, "body": {
            "authorized": false,
            "application": {"id": "1", "name": "First"},
            "user": {"id": "7", "username": "me"}
        }});
        root.update(cx, |root, cx| {
            root.oauth_fetched("oauth-get", &first, &answer, cx);
            root.oauth_fetched(
                "oauth-disc",
                &first,
                &json!({"ok": true, "body": {"all_acked": true}}),
                cx,
            );
            let flow = root.activities.oauth.as_ref().unwrap();
            assert_eq!(flow.args.client_id, "2");
            assert!(
                flow.get.is_none(),
                "the first application's answer stays out"
            );
            assert_eq!(flow.view, View::Loading);
        });
    }

    /// An activity asking to authorize with a link flow's nonce is refused: the open link flow stays, and the
    /// activity never takes its answers.
    #[gpui::test]
    fn an_activity_cannot_take_over_a_link_flow_nonce(cx: &mut gpui::TestAppContext) {
        let (root, _queue, cx) = root(cx);
        root.update(cx, |root, cx| {
            assert!(root.open_oauth_link(
                "https://discord.com/oauth2/authorize?client_id=1&scope=identify",
                cx
            ));
        });
        let link = nonce(&root, cx);
        root.update(cx, |root, cx| {
            root.oauth_begin(
                link.clone(),
                &json!({"client_id": "2", "scopes": ["identify"]}),
                cx,
            );
            let flow = root.activities.oauth.as_ref().unwrap();
            assert_eq!(flow.args.client_id, "1");
            assert!(flow.standalone);
        });
        assert_eq!(nonce(&root, cx), link);
    }
}
