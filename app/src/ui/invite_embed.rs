//! Invite links in messages become cards (`guildInviteContainer_fknPy8`): the link resolves through
//! `GET /invites/{code}`, and the card shows the server's banner gradient, its icon, name, online and member counts,
//! its founding month and "Go to Server" (a member) or "Join". Measured in
//! `design/dom/channel/dm-invite-embed-darker-cozy.json`.
//!
//! The banner is module 649640's `n6`: `radial-gradient(105.43% 127.05% at 50.1% 127.05%, brighten(c, 1.75) 20.65%,
//! c 85.16%)` where `c` is the icon's first palette color, or `--guild-profile-banner-background-default` without an
//! icon. gpui draws only linear gradients, so the gradient is rendered to an image once per color.

use super::{Root, color, icon};
use crate::net::Request;
use crate::parity::Parity;
use dc_state::{Id, Message};
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px};
use std::sync::Arc;

/// The key of an invite card's Join (`POST /invites/{code}`): `invite-accept:{code}`.
pub(super) const ACCEPT_KEY: &str = "invite-accept:";
/// `UNDER_MINIMUM_AGE` and `AGE_GROUP_UNVERIFIED` of the abort codes (module 652215 `t02`).
const UNDER_MINIMUM_AGE: u64 = 20024;
const AGE_GROUP_UNVERIFIED: u64 = 20086;
/// The user experiment module 42376 reads (`invite_accept_error`).
const AGE_ERRORS_EXPERIMENT: &str = "2026-09-invite-accept-age-group-errors";
/// The user experiment module 484051 reads (`NsfwServerWarning`) for the pre-join gate (module 963055 `qC`).
const NSFW_SERVER_WARNING_EXPERIMENT: &str = "2026-08-tiny-bronco";

/// `M$` of module 506775: the age group the Age-Restricted Server dialog speaks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgeGroup {
    Adult,
    Teen,
    Unverified,
}

/// `36149` (`yM` / `uE`): derive the account's age group for the pre-join gate (module 656 `g` fallback).
/// `VERIFIED_TEEN = 2`, `INFERRED_TEEN = 5`; `VERIFIED_ADULT = 3`, `INFERRED_ADULT = 4`.
pub(super) fn account_age_group(status: Option<u64>) -> AgeGroup {
    match status {
        Some(2 | 5) => AgeGroup::Teen,
        Some(3 | 4) => AgeGroup::Adult,
        _ => AgeGroup::Unverified,
    }
}

/// `qC` of module 963055: show module 656 before joining when the invite is for an EXPLICIT (1) or AGE_RESTRICTED (3)
/// guild, the user is not a member, the region enables age-gated features (module 454409), and `"2026-08-tiny-bronco"`
/// variation 1 is active (module 484051).
pub(super) fn pre_join_age_gate_shown(
    nsfw_level: u64,
    joined: bool,
    age_gated_features: u64,
    tiny_bronco: bool,
) -> bool {
    !joined && matches!(nsfw_level, 1 | 3) && age_gated_features != 0 && tiny_bronco
}

/// `M` of module 656: an accept refused with `UNDER_MINIMUM_AGE` speaks to a teen, `AGE_GROUP_UNVERIFIED` to an
/// unverified account, and only for an account in the experiment.
pub(super) fn age_gate_for(code: Option<u64>, experiment: bool) -> Option<AgeGroup> {
    let group = match code? {
        UNDER_MINIMUM_AGE => AgeGroup::Teen,
        AGE_GROUP_UNVERIFIED => AgeGroup::Unverified,
        _ => return None,
    };
    experiment.then_some(group)
}

/// The Age-Restricted Server dialog (module 656 `g` on the dialog of module 189213): the group's line of module
/// 112417 `K` as its subtitle. An adult gets Go Back (`secondary`) before Continue (`primary`, joins); a teen gets
/// Confirm Age (`secondary`) before Go Back (`primary`); an unverified account Go Back (`secondary`) before Confirm Age.
pub(super) fn age_restricted_alert(
    group: AgeGroup,
    on_confirm: Option<(String, Id, serde_json::Value)>,
) -> super::chat_notices::Alert {
    use super::chat_notices::{Alert, AlertButton, Then};
    use super::modal::Tone;
    let subtitle = match group {
        AgeGroup::Adult => dc_intl::t("fp3xf5"),
        AgeGroup::Teen => dc_intl::t("dqC1w2"),
        AgeGroup::Unverified => dc_intl::t("qiLic6"),
    };
    // GAP: Confirm Age would open module 871309's age verification (`NSFW_AGE_GATE`); this client does not verify
    // ages, so the button only closes.
    let confirm = |tone| AlertButton {
        id: "age-restricted-confirm",
        label: dc_intl::t("FDSSia").to_owned(),
        tone,
        then: Then::Close,
    };
    let cont = AlertButton {
        id: "age-restricted-continue",
        label: dc_intl::t("wVq7uo").to_owned(),
        tone: Tone::Primary,
        then: on_confirm.map_or(Then::Close, |(code, guild, context)| Then::AcceptInvite {
            code,
            guild,
            context,
        }),
    };
    let back = |tone| AlertButton {
        id: "age-restricted-back",
        label: dc_intl::t("/g10LC").to_owned(),
        tone,
        then: Then::Close,
    };
    Alert {
        id: "age-restricted-server",
        title: dc_intl::t("xi46lg").to_owned(),
        subtitle: Some(vec![(subtitle.to_owned(), false)]),
        content: None,
        buttons: match group {
            AgeGroup::Adult => vec![back(Tone::Secondary), cont],
            AgeGroup::Teen => vec![confirm(Tone::Secondary), back(Tone::Primary)],
            AgeGroup::Unverified => vec![back(Tone::Secondary), confirm(Tone::Primary)],
        },
    }
}

/// `INVITE_ACCEPT_FAILURE`'s error (module 574332): the answer's `code` and `message`, both absent for a captcha closed
/// unsolved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InviteAcceptError {
    pub code: Option<u64>,
    pub message: Option<String>,
}

impl InviteAcceptError {
    /// From `Request::Rest`'s envelope of a failed accept.
    pub(super) fn from_answer(report: &serde_json::Value) -> Self {
        Self {
            code: report["body"]["code"].as_u64(),
            message: report["body"]["message"].as_str().map(str::to_owned),
        }
    }
}

/// `g` of module 4274: the title and description some error codes give an invite card; none for the rest.
pub(super) fn card_error_text(code: Option<u64>, increased_cap: bool) -> Option<(String, String)> {
    let text = match code? {
        30_001 => (
            dc_intl::format(
                "ttJ/hj",
                &[(
                    "quantity",
                    dc_intl::Arg::Num(if increased_cap { 200. } else { 100. }),
                )],
            ),
            dc_intl::t("iLyuDO").to_owned(),
        ),
        30_019 => (
            dc_intl::t("ZZlox4").to_owned(),
            dc_intl::t("ZUEGFn").to_owned(),
        ),
        400_002 => (
            dc_intl::t("kJwpBW").to_owned(),
            dc_intl::t("ZUEGFn").to_owned(),
        ),
        700_000 => (
            dc_intl::t("u/xsK9").to_owned(),
            dc_intl::t("SxY4IW").to_owned(),
        ),
        UNDER_MINIMUM_AGE => (
            dc_intl::t("2yTd7D").to_owned(),
            dc_intl::t("vRw5lm").to_owned(),
        ),
        AGE_GROUP_UNVERIFIED => (
            dc_intl::t("TCXgZL").to_owned(),
            dc_intl::t("8Ow7Xi").to_owned(),
        ),
        _ => return None,
    };
    Some(text)
}

/// `dg` of module 679636: "You sent an invite, but..." on the account's own message, else "You received an invite,
/// but...", then 4274 `g`'s title and description, or "Invalid Invite" and the answer's message.
pub(super) fn card_error_lines(
    own: bool,
    error: &InviteAcceptError,
    increased_cap: bool,
) -> (String, String, String) {
    let header = dc_intl::t(if own { "C89OLE" } else { "YVub5y" }).to_owned();
    match card_error_text(error.code, increased_cap) {
        Some((title, description)) => (header, title, description),
        None => (
            header,
            dc_intl::t("Jhx/ud").to_owned(),
            error.message.clone().unwrap_or_default(),
        ),
    }
}

impl Root {
    /// `acceptInvite` of `code` with `context` (`guild_join.rs`), marking `guild` as pending join. `code` may be an
    /// invite key (`code?event=...`); the route takes its base code.
    pub(super) fn accept_invite_code(&mut self, code: &str, guild: Id, context: serde_json::Value) {
        let session = self.stores.session_id.clone();
        let pending = super::guild_join::accept_write(code, context, session.as_deref());
        self.chat_extra.invite_accept_errors.remove(code);
        self.send_guild_join(format!("{ACCEPT_KEY}{code}"), pending);
        self.pending_join = Some(guild);
    }

    /// The context an invite card in `message` accepts `code` with: the message's place and the invite's event.
    pub(super) fn card_accept_context(
        &self,
        code: &str,
        channel: Id,
        message: Id,
    ) -> serde_json::Value {
        let place = self.card_place(channel, message);
        let invite = self.fetched.get(&format!("invite:{code}"));
        super::guild_join::with_event(
            super::guild_join::card_context(place, code),
            super::guild_join::invite_event(code, invite),
        )
    }

    fn pre_join_age_gate(&self, nsfw_level: u64, joined: bool) -> bool {
        pre_join_age_gate_shown(
            nsfw_level,
            joined,
            self.stores.account.age_gated_features,
            self.stores
                .experiments
                .variant(NSFW_SERVER_WARNING_EXPERIMENT)
                == Some(1),
        )
    }

    /// The answer of an invite card's Join: a refusal for the account's age group opens module 656's dialog.
    pub(super) fn invite_accept_answered(
        &mut self,
        key: &str,
        report: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(code) = key.strip_prefix(ACCEPT_KEY) else {
            return false;
        };
        if report["ok"].as_bool() != Some(true) {
            self.invite_join_failed(code, report);
            cx.notify();
            return true;
        }
        let pending = self.pending_invite_joins.remove(code);
        self.chat_extra.invite_accept_errors.remove(code);
        // Module 972387 closes the invite dialog once its accept succeeded.
        if self
            .invite_accept
            .as_ref()
            .is_some_and(|modal| modal.code == code)
        {
            self.invite_accept = None;
        }
        self.onboarding_invite_accepted(code, &report["body"]);
        if let Some(settings) = pending
            && let Some(gid) = report["body"]["guild"]["id"]
                .as_str()
                .and_then(|s| s.parse::<Id>().ok())
        {
            if !settings.nick.is_empty() {
                let _ = self.requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::PATCH,
                    route: format!("/guilds/{gid}/members/@me"),
                    body: Some(serde_json::json!({ "nick": settings.nick })),
                });
            }
            self.apply_guild_join_privacy(gid, settings.allow_dms, settings.show_activity);
        }
        true
    }

    /// A failed accept of `code` from a card or the invite dialog: `INVITE_ACCEPT_FAILURE` keeps the error for the
    /// invite's cards (module 299091), the dialog shows `s` of module 4274 and stays open (module 972387), and a
    /// refusal for the account's age group opens module 656's dialog.
    pub(super) fn invite_join_failed(&mut self, code: &str, report: &serde_json::Value) {
        self.pending_invite_joins.remove(code);
        self.pending_join = None;
        let error = InviteAcceptError::from_answer(report);
        if let Some(modal) = self.invite_accept.as_mut()
            && modal.code == code
        {
            modal.accepting = false;
            modal.error = Some(super::accept_invite::accept_error_message(error.code));
        }
        let experiment = self.stores.experiments.variant(AGE_ERRORS_EXPERIMENT) == Some(1);
        if let Some(group) = age_gate_for(error.code, experiment) {
            self.chat_extra.alert = Some(age_restricted_alert(group, None));
        }
        self.chat_extra
            .invite_accept_errors
            .insert(code.to_owned(), error);
    }

    /// Capture only: `invite-error <code>` answers a Join as Discord refuses it, or `adult` opens the pre-join adult
    /// confirmation variant of module 656.
    #[cfg(feature = "capture")]
    pub(crate) fn script_invite_error(&mut self, code: &str, cx: &mut Context<Self>) -> String {
        if code.trim().eq_ignore_ascii_case("adult") {
            self.chat_extra.alert = Some(age_restricted_alert(AgeGroup::Adult, None));
            cx.notify();
            return "alert Some(\"age-restricted-server\")".to_owned();
        }
        let report = serde_json::json!({"ok": false, "status": 403, "body": {"code": code.parse::<u64>().unwrap_or(0)}});
        // Through the same path a real answer takes.
        self.apply_update(
            crate::net::Update::Fetched {
                key: format!("{ACCEPT_KEY}x"),
                body: report,
            },
            cx,
        );
        format!(
            "alert {:?}",
            self.chat_extra.alert.as_ref().map(|alert| alert.id)
        )
    }
}

/// The invite keys of a text: its `INVITE` coded links (module 486889: `discord.gg/{code}` and `/invite/{code}` on
/// the client's own hosts, with the `event`, `channel` and `message` of the query kept in the key).
pub(super) fn invite_codes(content: &str) -> Vec<String> {
    dc_state::coded_links::coded_links_in(content)
        .into_iter()
        .filter(|link| link.kind == dc_state::coded_links::Kind::Invite)
        .map(|link| link.code)
        .collect()
}

/// chroma.js `brighten(amount)`: Lab lightness up by 18 per step.
pub(super) fn brighten(rgb: [u8; 3], amount: f32) -> [u8; 3] {
    let (l, a, b) = rgb_to_lab(rgb);
    lab_to_rgb(l + 18. * amount, a, b)
}

fn rgb_to_xyz_channel(value: u8) -> f32 {
    let value = f32::from(value) / 255.;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn xyz_to_rgb_channel(value: f32) -> u8 {
    let value = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1. / 2.4) - 0.055
    };
    (value * 255.).round().clamp(0., 255.) as u8
}

/// chroma's Lab constants: D65 white (Xn 0.950470, Zn 1.088830), t0..t3.
const XN: f32 = 0.950_47;
const YN: f32 = 1.;
const ZN: f32 = 1.088_83;
const T0: f32 = 0.137_931_04;
const T1: f32 = 0.206_896_55;
const T2: f32 = 0.128_418_55;
const T3: f32 = 0.008_856_452;

fn lab_f(t: f32) -> f32 {
    if t > T3 { t.cbrt() } else { t / T2 + T0 }
}

fn lab_f_inv(t: f32) -> f32 {
    if t > T1 { t * t * t } else { T2 * (t - T0) }
}

fn rgb_to_lab(rgb: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (
        rgb_to_xyz_channel(rgb[0]),
        rgb_to_xyz_channel(rgb[1]),
        rgb_to_xyz_channel(rgb[2]),
    );
    let x = lab_f((0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / XN);
    let y = lab_f((0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b) / YN);
    let z = lab_f((0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / ZN);
    let l = 116. * y - 16.;
    (l.max(0.), 500. * (x - y), 200. * (y - z))
}

fn lab_to_rgb(l: f32, a: f32, b: f32) -> [u8; 3] {
    let y = (l + 16.) / 116.;
    let x = y + a / 500.;
    let z = y - b / 200.;
    let (x, y, z) = (XN * lab_f_inv(x), YN * lab_f_inv(y), ZN * lab_f_inv(z));
    [
        xyz_to_rgb_channel(3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z),
        xyz_to_rgb_channel(-0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z),
        xyz_to_rgb_channel(0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z),
    ]
}

/// The banner as PNG bytes, `width` by `height`: the ellipse 105.43% by 127.05% of the box, centred at 50.1% across
/// and 127.05% down, `inner` up to 20.65% of the way out and `outer` from 85.16%.
pub(super) fn banner_png(base: [u8; 3], width: u32, height: u32) -> Vec<u8> {
    let inner = brighten(base, 1.75);
    let (rx, ry) = (1.0543 * width as f32, 1.2705 * height as f32);
    let (cx, cy) = (0.501 * width as f32, 1.2705 * height as f32);
    let mut pixels = image::RgbaImage::new(width, height);
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        let dx = (x as f32 + 0.5 - cx) / rx;
        let dy = (y as f32 + 0.5 - cy) / ry;
        let t = (dx * dx + dy * dy).sqrt();
        let mix = ((t - 0.2065) / (0.8516 - 0.2065)).clamp(0., 1.);
        let channel = |i: usize| {
            (f32::from(inner[i]) + (f32::from(base[i]) - f32::from(inner[i])) * mix).round() as u8
        };
        *pixel = image::Rgba([channel(0), channel(1), channel(2), 255]);
    }
    // The PNG encoder alone: `write_to` would build every format's encoder into this crate.
    let mut bytes = Vec::new();
    let _ = image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut bytes),
        pixels.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    );
    bytes
}

/// Pure helper mirroring module 9994 `oO`: prefers `body["profile"]` when present as an object,
/// falling back to `body["guild"]` + top-level approximate counts. Never copies `guild.banner` into
/// `custom_banner` so `/discovery-splashes/` never receives a guild banner hash.
pub(super) fn invite_profile_from_body(
    body: &serde_json::Value,
) -> Option<super::discover::profile::Profile> {
    if body["profile"].is_object()
        && let Some(mut profile) = super::discover::profile::parse_profile(&body["profile"])
    {
        if body["profile"]["online_count"].is_null() {
            profile.online = body["approximate_presence_count"].as_u64().unwrap_or(0);
        }
        if body["profile"]["member_count"].is_null() {
            profile.members = body["approximate_member_count"].as_u64().unwrap_or(0);
        }
        if profile.custom_banner.is_none() {
            profile.custom_banner = body["guild"]["discovery_splash"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        return Some(profile);
    }
    let guild = body.get("guild").filter(|value| value.is_object())?;
    let id: Id = guild["id"]
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| guild["id"].as_u64())?;
    let non_empty = |value: &serde_json::Value| {
        value
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let tag = non_empty(&guild["profile"]["tag"]).or_else(|| non_empty(&guild["clan"]["tag"]));
    let badge_hash =
        non_empty(&guild["profile"]["badge"]).or_else(|| non_empty(&guild["clan"]["badge"]));
    Some(super::discover::profile::Profile {
        id,
        name: guild["name"].as_str().unwrap_or_default().to_owned(),
        description: guild["description"].as_str().unwrap_or_default().to_owned(),
        icon: non_empty(&guild["icon"]),
        custom_banner: non_empty(&guild["discovery_splash"]),
        online: guild["approximate_presence_count"]
            .as_u64()
            .or_else(|| body["approximate_presence_count"].as_u64())
            .unwrap_or(0),
        members: guild["approximate_member_count"]
            .as_u64()
            .or_else(|| body["approximate_member_count"].as_u64())
            .unwrap_or(0),
        brand_color: None,
        visibility: 0,
        traits: Vec::new(),
        games: Vec::new(),
        activity: std::collections::HashMap::new(),
        features: guild["features"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|feature| feature.as_str().map(str::to_owned))
            .collect(),
        tag,
        badge_hash,
        boosts: guild["premium_subscription_count"].as_u64().unwrap_or(0),
        tier: guild["premium_tier"].as_u64().unwrap_or(0),
    })
}

/// Banner URL rule (module 649640 `_3` + safe `banners/` fallback): only discoverable guilds use a photo banner.
/// `custom_banner_or_splash` maps to `/discovery-splashes/{id}/{hash}.jpg?size={ladder(512 * dpr)}`; `guild_banner`
/// is only ever requested from `/banners/{id}/{hash}.webp?size=512`.
pub(super) fn guild_banner_cdn_url(
    guild: Id,
    features: &[String],
    custom_banner_or_splash: Option<&str>,
    guild_banner: Option<&str>,
    dpr: f32,
) -> Option<String> {
    if !features.iter().any(|feature| feature == "DISCOVERABLE") {
        return None;
    }
    if let Some(hash) = custom_banner_or_splash.filter(|hash| !hash.is_empty()) {
        return Some(super::message_header::discovery_splash_url_at(
            guild, hash, dpr,
        ));
    }
    guild_banner
        .filter(|hash| !hash.is_empty())
        .map(|hash| format!("https://cdn.discordapp.com/banners/{guild}/{hash}.webp?size=512"))
}

/// Call-to-action classification for an invite card (module 461888).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InviteCta {
    GoToServer,
    AcceptRoles,
    ViewApplicationStatus,
    ApplyToJoin,
    Join,
}

impl InviteCta {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::GoToServer => dc_intl::t("IRoQXr"),
            Self::AcceptRoles => dc_intl::t("MMlhsr"),
            Self::ViewApplicationStatus => dc_intl::t("4yfIDk"),
            Self::ApplyToJoin => dc_intl::t("7XdMW2"),
            Self::Join => dc_intl::t("VJlc0S"),
        }
    }
}

pub(super) fn invite_cta_kind(
    joined: bool,
    missing_invite_role: bool,
    has_pending_application: bool,
    features: &[String],
    invite_flags: u64,
) -> InviteCta {
    if joined {
        return if missing_invite_role {
            InviteCta::AcceptRoles
        } else {
            InviteCta::GoToServer
        };
    }
    if has_pending_application {
        return InviteCta::ViewApplicationStatus;
    }
    let has = |feature: &str| features.iter().any(|known| known == feature);
    let bypass = (invite_flags & super::invite::IS_APPLICATION_BYPASS) != 0;
    if has("MEMBER_VERIFICATION_GATE_ENABLED")
        && has("MEMBER_VERIFICATION_MANUAL_APPROVAL")
        && !bypass
    {
        return InviteCta::ApplyToJoin;
    }
    InviteCta::Join
}

/// Localized `{online} Online` label (`LC+S+m`) with automatic ICU digit grouping.
pub(super) fn online_count_label(online: u64) -> String {
    dc_intl::t!("LC+S+m", membersOnline = online)
}

/// Localized `{count} Member(s)` label (`zRl6XR`) with automatic ICU digit grouping.
pub(super) fn member_count_label(members: u64) -> String {
    dc_intl::t!("zRl6XR", count = members)
}

/// A role the invite grants (`ZW` of module 7864 over the invite's `roles`).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InviteRole {
    pub id: Id,
    pub name: String,
    pub color: u32,
    pub position: i64,
    /// `colors`: the primary, secondary and tertiary colours of a gradient role.
    pub colors: Option<(u32, Option<u32>, Option<u32>)>,
    /// Optional role icon hash (`7864.ZW`).
    #[allow(dead_code)]
    pub icon: Option<String>,
    /// Optional role unicode emoji (`7864.ZW`).
    pub unicode_emoji: Option<String>,
}

/// The invite's roles in the order of `d6` (module 7864): highest position first, then by id.
pub(super) fn invite_roles(body: &serde_json::Value) -> Vec<InviteRole> {
    let mut roles: Vec<InviteRole> = body["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|role| {
            let colour = |value: &serde_json::Value| value.as_u64().map(|value| value as u32);
            let colors = &role["colors"];
            Some(InviteRole {
                id: role["id"].as_str()?.parse().ok()?,
                name: role["name"].as_str()?.to_owned(),
                color: colour(&role["color"]).unwrap_or(0),
                position: role["position"].as_i64().unwrap_or(0),
                colors: colour(&colors["primary_color"])
                    .filter(|_| colour(&colors["secondary_color"]).is_some())
                    .map(|primary| {
                        (
                            primary,
                            colour(&colors["secondary_color"]),
                            colour(&colors["tertiary_color"]),
                        )
                    }),
                icon: role["icon"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                unicode_emoji: role["unicode_emoji"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect();
    roles.sort_by(|a, b| b.position.cmp(&a.position).then(a.id.cmp(&b.id)));
    roles
}

impl Root {
    /// "Roles Granted" under the server's profile on an invite (module 897288, `rolesList_fknPy8` of 679636
    /// and `700156` Accept Invite modal): the heading and the role pills (`rolePill_8JQJle` over the pill of
    /// 417454: 24 tall, 4px padding, the role's circle, optional unicode emoji, the name in 12px semibold).
    pub(super) fn invite_roles_list(
        &self,
        roles: &[InviteRole],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if roles.is_empty() {
            return None;
        }
        let dot_style = self.pref_index("role_style", 0) == 1;
        let pills = roles.iter().map(|role| {
            let tint = if role.color == 0 {
                color("--primary-300")
            } else {
                gpui::rgb(role.color)
            };
            let gradient = role
                .colors
                .map(|(primary, secondary, tertiary)| dc_state::RoleColors {
                    primary,
                    secondary,
                    tertiary,
                });
            // `roleCircle_7RsUnm`: 12px with 4px each side; the dot style (`roleDot`) rings a 10px dot.
            let circle = match (dot_style, gradient) {
                (false, Some(colors)) => {
                    div().child(img(super::role_gradient::circle(&colors, 12, 1.)).size(px(12.)))
                }
                (false, None) => div().rounded_full().bg(tint),
                (true, Some(colors)) => div()
                    .rounded_full()
                    .bg(color("--background-base-lowest"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(super::role_gradient::circle(&colors, 10, 1.)).size(px(10.))),
                (true, None) => div()
                    .rounded_full()
                    .bg(color("--background-base-lowest"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(10.)).rounded_full().bg(tint)),
            };
            let role_id = role.id;
            div()
                .id(SharedString::from(format!("invite-role-pill-{role_id}")))
                .aria_label(role.name.clone())
                .h(px(24.))
                .p(px(4.))
                .rounded(px(8.))
                .bg(color("--background-base-lowest"))
                .flex()
                .items_center()
                .on_mouse_up(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                        if this.open_role_chip_menu(role_id, event.position, cx) {
                            cx.stop_propagation();
                        }
                    }),
                )
                .child(
                    div()
                        .mr(px(4.))
                        .child(circle.mx(px(4.)).size(px(12.)).flex_none()),
                )
                .when_some(role.unicode_emoji.clone(), |pill, emoji| {
                    pill.child(
                        div()
                            .mr(px(4.))
                            .text_size(px(12.))
                            .line_height(px(14.))
                            .child(emoji),
                    )
                })
                .child(
                    div()
                        .mr(px(2.))
                        .max_w(px(200.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--interactive-text-active"))
                        .child(role.name.clone()),
                )
        });
        Some(
            div()
                .mb(px(16.))
                .px(px(16.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .mb(px(4.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-default"))
                        .child(dc_intl::t("stcSfI")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("invite-roles-{}", roles[0].id)))
                        .aria_label(SharedString::from(
                            dc_intl::t!("PCs0oo", numRoles = roles.len()).to_string(),
                        ))
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .children(pills),
                )
                .into_any_element(),
        )
    }

    /// Codes in loaded messages that have not been asked for yet.
    pub(super) fn request_invites(&mut self) {
        let codes: Vec<String> = self
            .channel
            .and_then(|channel| self.stores.messages.get(&channel))
            .into_iter()
            .flatten()
            .flat_map(|message| invite_codes(&message.content))
            .collect();
        for code in codes {
            if self.requested_invites.insert(code.clone()) {
                let _ = self.requests.send(Request::Fetch {
                    route: super::coded_link_cards::invite_resolve_route(&code),
                    key: format!("invite:{code}"),
                });
            }
        }
        self.request_voice_invite_start_times();
    }

    /// A resolved invite: cache embedded guild profile (`guildprof:{id}`) and prefetch icon, banner, badge, and games.
    pub(super) fn invite_fetched(&mut self, key: &str) {
        let Some(body) = self.fetched.get(key).cloned() else {
            return;
        };
        // `INVITE_RESOLVE` starts the invite over (module 299091): an earlier accept's error goes.
        if let Some(code) = key.strip_prefix("invite:") {
            self.chat_extra.invite_accept_errors.remove(code);
        }
        // `INVITE_RESOLVE_SUCCESS` of GuildScheduledEventStore (module 698441): the invite's event is kept.
        if let Some(event_id) = super::coded_link_cards::invite_event(&body) {
            let event = body["guild_scheduled_event"].clone();
            let guild = event["guild_id"]
                .as_str()
                .and_then(|id| id.parse::<Id>().ok());
            self.stores.dispatch(
                "FETCH_GUILD_EVENT",
                &serde_json::json!({ "guildScheduledEvent": event }),
            );
            // The card's interested count (module 826383).
            if let Some(guild) = guild
                && self.coded_link_ask(format!("coded-event-counts:{event_id}"))
            {
                self.event_fetch_counts(guild, event_id);
            }
        }
        // `INVITE_RESOLVE_SUCCESS` (module 837011): persist `body["profile"]` into the shared `guildprof:{id}` cache.
        if body["profile"].is_object()
            && let Some(gid) = body["profile"]["id"]
                .as_str()
                .and_then(|id| id.parse::<Id>().ok())
                .or_else(|| body["profile"]["id"].as_u64())
        {
            self.fetched
                .insert(super::message_header::profile_key(gid), body["profile"].clone());
        }
        if let Some(profile) = invite_profile_from_body(&body) {
            let id = profile.id;
            if let Some(icon) = profile.icon.as_deref().filter(|s| !s.is_empty()) {
                self.request_image(
                    format!("guild:{id}"),
                    format!("https://cdn.discordapp.com/icons/{id}/{icon}.webp?size=96"),
                );
            }
            let guild_banner = body["guild"]["banner"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    self.stores
                        .guild(id)
                        .and_then(|known| known.banner.as_deref())
                });
            let splash = profile.custom_banner.as_deref().or_else(|| {
                self.stores
                    .guild(id)
                    .and_then(|known| known.discovery_splash.as_deref())
            });
            if let Some(url) = guild_banner_cdn_url(
                id,
                &profile.features,
                splash,
                guild_banner,
                super::media_image::pixel_ratio(),
            ) {
                self.request_image(url.clone(), url);
            }
            if let Some(badge) = profile.badge_hash.as_deref().filter(|s| !s.is_empty()) {
                let url =
                    format!("https://cdn.discordapp.com/clan-badges/{id}/{badge}.png?size=16");
                self.request_image(url.clone(), url);
            }
            if !profile.games.is_empty() {
                self.request_games(&profile.games);
            }
        }
        self.request_voice_invite_start_times();
    }

    /// The banner image for a guild, made once per color.
    /// The banner color a server gets by default: its icon's main color, else `--guild-profile-banner-background-default`
    /// (module 649640 `aG`, `b2`).
    pub(super) fn guild_banner_base(&self, guild: Id) -> [u8; 3] {
        let base = self
            .images
            .get(&format!("guild:{guild}"))
            .and_then(|picture| image::load_from_memory(picture.bytes()).ok())
            .and_then(|decoded| {
                crate::palette::avatar_palette(decoded.to_rgba8().as_raw())
                    .first()
                    .copied()
            });
        base.unwrap_or_else(|| {
            let token = color("--guild-profile-banner-background-default");
            [
                (token.r * 255.) as u8,
                (token.g * 255.) as u8,
                (token.b * 255.) as u8,
            ]
        })
    }

    /// Module 649640 `n6`'s gradient for `base` at a size, made once.
    pub(super) fn banner_image(&self, base: [u8; 3], width: u32, height: u32) -> Arc<gpui::Image> {
        let key = format!(
            "banner:{:02x}{:02x}{:02x}:{width}x{height}",
            base[0], base[1], base[2]
        );
        if let Some(found) = self.generated_images.borrow().get(&key) {
            return found.clone();
        }
        let made = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            banner_png(base, width, height),
        ));
        self.generated_images.borrow_mut().insert(key, made.clone());
        made
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_guild_banner(
        &self,
        guild: Id,
        features: &[String],
        splash_hash: Option<&str>,
        guild_banner: Option<&str>,
        brand_color: Option<&str>,
        color_override: Option<[u8; 3]>,
        allow_photo: bool,
        width: u32,
        height: u32,
    ) -> Arc<gpui::Image> {
        if allow_photo && features.iter().any(|feature| feature == "DISCOVERABLE") {
            let dpr = super::media_image::pixel_ratio();
            if let Some(hash) = splash_hash.filter(|hash| !hash.is_empty()) {
                let url = super::message_header::discovery_splash_url_at(guild, hash, dpr);
                if let Some(image) = self.images.get(&url).cloned() {
                    return image;
                }
                self.images.want(url.clone(), url);
                if let Some(image) = self.images.get(&format!("guild-banner:{guild}")).cloned() {
                    return image;
                }
                if let Some(banner_hash) = guild_banner.filter(|h| !h.is_empty()) {
                    let banner_url = format!(
                        "https://cdn.discordapp.com/banners/{guild}/{banner_hash}.webp?size=512"
                    );
                    if let Some(image) = self.images.get(&banner_url).cloned() {
                        return image;
                    }
                }
            } else {
                if let Some(image) = self.images.get(&format!("guild-banner:{guild}")).cloned() {
                    return image;
                }
                if let Some(banner_hash) = guild_banner.filter(|h| !h.is_empty()) {
                    let banner_url = format!(
                        "https://cdn.discordapp.com/banners/{guild}/{banner_hash}.webp?size=512"
                    );
                    if let Some(image) = self.images.get(&banner_url).cloned() {
                        return image;
                    }
                    self.images.want(banner_url.clone(), banner_url);
                }
            }
        }
        let base = color_override
            .or_else(|| brand_color.and_then(super::discover::profile::parse_hex))
            .unwrap_or_else(|| self.guild_banner_base(guild));
        self.banner_image(base, width, height)
    }

    /// `.body_Xweo-z` (module 136696): description, games row (26px tiles + high-activity fire badge + `+N` overflow),
    /// and bordered trait pills (`rounded(16.)`, `px(8.) py(4.)`). Returns `(element, estimated_height)`.
    fn guild_profile_body(
        &self,
        profile: &super::discover::profile::Profile,
    ) -> Option<(AnyElement, f32)> {
        let mut known_games: Vec<(&str, &str, String, Option<Arc<gpui::Image>>)> = Vec::new();
        for game_id in &profile.games {
            let Some(game) = self.games.get(game_id) else {
                continue;
            };
            let Some(icon_url) = game.icon.as_ref().filter(|url| !url.is_empty()) else {
                continue;
            };
            let key = format!("game-icon:{icon_url}");
            let picture = self.images.get(&key).cloned();
            if picture.is_none() {
                self.images.want(key, icon_url.clone());
            }
            known_games.push((game_id.as_str(), game.name.as_str(), icon_url.clone(), picture));
        }
        known_games.sort_by_key(|(id, _, _, _)| {
            std::cmp::Reverse(profile.activity.get(*id).map_or(0, |(_, score)| *score))
        });
        let total_games = known_games.len();
        let max_tiles = if total_games > 5 { 4 } else { 5 };
        let overflow_games = total_games.saturating_sub(max_tiles);
        known_games.truncate(max_tiles);

        let games_el = (!known_games.is_empty()).then(|| {
            let single = known_games.len() == 1 && overflow_games == 0;
            let tile = |game_id: &str, picture: Option<Arc<gpui::Image>>| {
                let busy = profile
                    .activity
                    .get(game_id)
                    .is_some_and(|(level, _)| *level == 2);
                div()
                    .relative()
                    .flex_none()
                    .size(px(26.))
                    .child(
                        div()
                            .size(px(26.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-mod-subtle"))
                            .overflow_hidden()
                            .children(picture.map(|image| {
                                img(image)
                                    .size_full()
                                    .rounded(px(3.))
                                    .object_fit(gpui::ObjectFit::Cover)
                            })),
                    )
                    .when(busy, |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(-4.))
                                .left(px(16.))
                                .size(px(14.))
                                .rounded_full()
                                .bg(color("--background-surface-highest"))
                                .p(px(2.))
                                .child(icon("discover_fire", 10., "--orange-330")),
                        )
                    })
            };
            div()
                .flex_none()
                .h(px(26.))
                .flex()
                .items_center()
                .gap(px(if single { 8. } else { 4. }))
                .children(known_games.iter().map(|(game_id, name, _, picture)| {
                    let tile = tile(game_id, picture.clone());
                    if single {
                        div()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(tile)
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-default"))
                                    .child((*name).to_owned()),
                            )
                            .into_any_element()
                    } else {
                        tile.into_any_element()
                    }
                }))
                .when(overflow_games > 0, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .h(px(26.))
                            .px(px(6.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-mod-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-muted"))
                            .child(format!("+{overflow_games}")),
                    )
                })
                .into_any_element()
        });

        let traits_el = (!profile.traits.is_empty()).then(|| {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(profile.traits.iter().map(|label| {
                    div()
                        .flex_none()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(16.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-default"))
                        .child(label.clone())
                }))
                .into_any_element()
        });

        let desc = (!profile.description.is_empty()).then(|| profile.description.clone());
        if desc.is_none() && games_el.is_none() && traits_el.is_none() {
            return None;
        }
        let mut sections = 0usize;
        let mut est_h = 16.0_f32;
        if let Some(ref text) = desc {
            sections += 1;
            let lines = text
                .lines()
                .map(|line| (line.chars().count().max(1) as f32 / 36.).ceil())
                .sum::<f32>()
                .max(1.);
            est_h += lines * 18.;
        }
        if games_el.is_some() {
            sections += 1;
            est_h += 26.;
        }
        if traits_el.is_some() {
            sections += 1;
            let trait_lines = (profile.traits.len() as f32 / 3.).ceil().max(1.);
            est_h += trait_lines * 28. + (trait_lines - 1.).max(0.) * 4.;
        }
        if sections > 1 {
            est_h += (sections - 1) as f32 * 16.;
        }
        let body = div()
            .px(px(16.))
            .mb(px(16.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .when_some(desc, |this, text| {
                this.child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-subtle"))
                        .child(text),
                )
            })
            .children(games_el)
            .children(traits_el)
            .into_any_element();
        Some((body, est_h))
    }

    fn invalid_invite_card(&self, message: &Message, banned: bool, probe: bool) -> AnyElement {
        let own = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == message.author.id);
        let (label, detail) = if own {
            (
                dc_intl::tr("You sent an invite, but"),
                dc_intl::tr("Try sending a new invite"),
            )
        } else if banned {
            (
                dc_intl::tr("You've been invited, but"),
                dc_intl::tr("Uh-oh. Looks like you've been banned."),
            )
        } else {
            (
                dc_intl::tr("You've been invited, but"),
                dc_intl::tr("Ask for a new invite"),
            )
        };
        // 679636 dD and 529200, measured in channel/dm-invalid-invite-darker-cozy.
        let info = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .when(probe, |d| d.parity("invalid-invite-title"))
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-feedback-critical"))
                    .truncate()
                    .mb(px(4.))
                    .child(dc_intl::tr("Invalid Invite")),
            )
            .child(
                div()
                    .when(probe, |d| d.parity("invalid-invite-detail"))
                    .text_size(px(14.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(400.))
                    .text_color(color("--interactive-text-default"))
                    .child(detail),
            );
        div()
            .when(probe, |d| d.parity_with_border("invalid-invite", 1.))
            .w_full()
            .max_w(px(432.))
            .min_w(px(160.))
            .p(px(16.))
            .border_1()
            .border_color(color("--border-subtle"))
            .rounded(px(12.))
            .bg(color("--background-surface-high"))
            .flex()
            .flex_col()
            .child(
                div()
                    .when(probe, |d| d.parity("invalid-invite-label"))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-muted"))
                    .truncate()
                    .mb(px(12.))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(
                        div()
                            .when(probe, |d| d.parity_with_border("invalid-invite-icon", 1.))
                            .size(px(48.))
                            .flex_none()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(color("--opacity-red-12"))
                            .bg(color("--opacity-red-12"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("access_envelope", 26., "--icon-feedback-critical")),
                    )
                    .child(info),
            )
            .into_any_element()
    }

    /// `dg` of module 679636 on module 529200's parts, with the classes of module 548648: the header
    /// (`heading-sm/semibold`, `.header`: bold, `--interactive-text-default`, 12px under it, one line), then the
    /// expired icon beside the title (`heading-sm/semibold`, `.inviteDestination` and `Expired`) and the detail
    /// (`body-sm/normal`, `.guildDetail`) in a row 16px apart (`.content`).
    fn accept_error_card(&self, message: &Message, error: &InviteAcceptError) -> AnyElement {
        let own = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == message.author.id);
        let (header, title, detail) = card_error_lines(own, error, self.increased_guild_cap());
        let info = div()
            .flex_1()
            .min_w(px(1.))
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-feedback-critical"))
                    .truncate()
                    .mb(px(2.))
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(400.))
                    .text_color(color("--interactive-text-default"))
                    .child(detail),
            );
        div()
            .w_full()
            .max_w(px(432.))
            .min_w(px(160.))
            .p(px(16.))
            .border_1()
            .border_color(color("--border-subtle"))
            .rounded(px(12.))
            .bg(color("--background-surface-high"))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--interactive-text-default"))
                    .truncate()
                    .mb(px(12.))
                    .child(header),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .size(px(48.))
                            .flex_none()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(color("--opacity-red-12"))
                            .bg(color("--opacity-red-12"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("access_envelope", 26., "--icon-feedback-critical")),
                    )
                    .child(info),
            )
            .into_any_element()
    }

    pub(super) fn invite_card(
        &self,
        code: &str,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let body = self.fetched.get(&format!("invite:{code}"))?;
        if body["invite_resolve_failed"] == true {
            #[cfg(feature = "capture")]
            let probe = self
                .stores
                .messages
                .get(&message.channel_id)
                .into_iter()
                .flatten()
                .flat_map(|message| {
                    invite_codes(&message.content)
                        .into_iter()
                        .map(move |code| (message.id, code))
                })
                .find(|(_, code)| {
                    self.fetched
                        .get(&format!("invite:{code}"))
                        .is_some_and(|body| body["invite_resolve_failed"] == true)
                })
                .is_some_and(|(id, first_code)| id == message.id && first_code == code);
            #[cfg(not(feature = "capture"))]
            let probe = false;
            return Some(self.invalid_invite_card(message, body["banned"] == true, probe));
        }
        // `case elq.ERROR` of module 679636: the last accept of this invite failed (`dg`).
        if let Some(error) = self.chat_extra.invite_accept_errors.get(code) {
            return Some(self.accept_error_card(message, error));
        }
        // Module 679636 `cr`: an invite that carries a scheduled event (`ly`, the invite key's `?event=`) is the event
        // card (module 427080), whose Join accepts the invite.
        if let Some(event) = super::coded_link_cards::invite_event(body).and_then(|event| {
            self.stores
                .scheduled_events
                .get_guild_scheduled_event(event)
        }) {
            let invite = (code.to_owned(), message.channel_id, message.id);
            return Some(self.scheduled_event_card(event, Some(invite), Some(body), cx));
        }
        // Module 679636 `cr`: a guild invite to a voice channel the account can see is drawn as the channel (`dX`).
        if let Some((guild, channel)) = self.voice_invite_channel(body) {
            return Some(self.voice_channel_invite_card(code, message, guild, &channel, cx));
        }
        let profile = invite_profile_from_body(body)?;
        let guild = &body["guild"];
        let id = profile.id;
        let name = profile.name.clone();
        let online = profile.online;
        let members = profile.members;
        let known = self.stores.guild(id);
        let joined = known.is_some();
        let founded = super::message_header::established(id);
        let icon = self.images.get(&format!("guild:{id}")).cloned();
        let acronym = dc_state::Guild::acronym_of(&name);
        let stat = |dot: &str, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().size(px(8.)).rounded_full().bg(color(dot)))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-subtle"))
                        .child(text),
                )
        };
        let code_owned = code.to_owned();
        // Built on a press only: `getAcceptInviteContext` runs in the button's handler.
        let (message_channel, message_id) = (message.channel_id, message.id);
        let nsfw_level = guild["nsfw_level"].as_u64().unwrap_or(0);
        let target_channel = body["channel"]["id"]
            .as_str()
            .and_then(|channel| channel.parse::<Id>().ok());
        let roles = invite_roles(body);
        let missing_invite_role = known.is_some_and(|known| {
            !roles.is_empty() && roles.iter().any(|role| !known.my_roles.contains(&role.id))
        });
        let has_pending_application = self.stores.join_requests.get_request(id).is_some();
        let invite_flags = body["flags"].as_u64().unwrap_or(0);
        let cta = invite_cta_kind(
            joined,
            missing_invite_role,
            has_pending_application,
            &profile.features,
            invite_flags,
        );
        let badge = super::tooltip::badge_image_for(
            dc_state::Badge::from_features(&profile.features),
            profile.boosts > 0 || profile.tier > 0,
            18,
        );
        let tag_chip = profile
            .tag
            .as_deref()
            .filter(|tag| !tag.is_empty())
            .map(|tag| {
                let chip = dc_state::ServerTag {
                    guild_id: id,
                    badge: profile.badge_hash.clone(),
                    tag: tag.to_owned(),
                };
                self.server_tag_chip(&chip)
                    .ml(px(0.))
                    .mt(px(-2.))
                    .into_any_element()
            });
        // Each part is erased on its own: one long builder chain here overflows the code generator.
        let avatar: AnyElement = div()
            .mt(px(-34.))
            .px(px(16.))
            .child(
                div()
                    .size(px(70.))
                    .rounded(px(20.))
                    .bg(color("--background-surface-highest"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(64.))
                            .rounded(px(18.))
                            .overflow_hidden()
                            .bg(color("--background-base-lowest"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(14.))
                            .line_height(px(14.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .when_some(icon.clone(), |this, picture| {
                                this.child(img(picture).size(px(64.)).rounded(px(18.)))
                            })
                            .when(icon.is_none(), |this| this.child(acronym)),
                    ),
            )
            .into_any_element();
        let stats: AnyElement = div()
            .flex()
            .flex_wrap()
            .gap_x(px(8.))
            .child(stat("--icon-status-online", online_count_label(online)))
            .child(stat("--icon-status-offline", member_count_label(members)))
            .into_any_element();
        let expiry_badge = self.better_invites_expiry_badge(code, body, cx);
        let inviter_row = self.better_invites_inviter_row(code, body, &name, cx);
        let discoverable = super::plugin_hooks::better_invites::on()
            && super::plugin_hooks::better_invites::is_discoverable(guild);
        let header: AnyElement = div()
            .my(px(8.))
            .px(px(16.))
            .flex()
            .flex_col()
            .child(
                div()
                    .min_h(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(SharedString::from(format!("invite-guild-name-{code}")))
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .when(discoverable, |title| {
                                title.cursor_pointer().hover(|s| s.underline()).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.better_invites_preview_guild(id, cx);
                                    }),
                                )
                            })
                            .child(name),
                    )
                    .children(badge.map(|image| img(image).size(px(18.)).flex_none()))
                    .children(tag_chip)
                    .children(expiry_badge.map(|el| div().ml_auto().flex_none().child(el))),
            )
            .child(stats)
            .child(
                div()
                    .h(px(18.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-subtle"))
                    .child(founded),
            )
            .into_any_element();
        let profile_body = self.guild_profile_body(&profile);
        let collapsible = profile_body
            .as_ref()
            .is_some_and(|(_, est_h)| 230. + *est_h > 292. && *est_h > 96.);
        let expanded = !collapsible || self.expanded_invites.contains(code);
        let expand_code = code.to_owned();
        let collapse_code = code.to_owned();
        let body_slot: AnyElement = match profile_body {
            Some((body_el, _)) if collapsible && !expanded => {
                let surface = color("--background-surface-high");
                let transparent = gpui::Rgba { a: 0., ..surface };
                div()
                    .id(SharedString::from(format!("invite-expand-{code}")))
                    .relative()
                    .max_h(px(96.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.expanded_invites.insert(expand_code.clone());
                        cx.notify();
                    }))
                    .child(body_el)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(48.))
                            .bg(gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(transparent, 0.),
                                gpui::linear_color_stop(surface, 1.),
                            )),
                    )
                    .into_any_element()
            }
            Some((body_el, _)) => body_el,
            None => div().h(px(8.)).into_any_element(),
        };
        let hide_details = (collapsible && expanded).then(|| {
            div()
                .id(SharedString::from(format!("invite-collapse-{code}")))
                .px(px(16.))
                .mb(px(8.))
                .cursor_pointer()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-muted"))
                .hover(|s| s.text_color(color("--text-default")).underline())
                .child(dc_intl::t("xdCLeM"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.expanded_invites.remove(&collapse_code);
                    cx.notify();
                }))
                .into_any_element()
        });
        let button: AnyElement = div()
            .id(SharedString::from(format!("invite-embed-{code}")))
            .h(px(32.))
            .rounded(px(8.))
            .border_1()
            .border_color(gpui::rgba(0xffffff14))
            .bg(color("--control-connected-background-default"))
            .hover(|style| style.bg(color("--control-connected-background-hover")))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child(cta.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                match cta {
                    InviteCta::GoToServer => {
                        this.select(id, target_channel);
                    }
                    InviteCta::AcceptRoles => {
                        let context =
                            this.card_accept_context(&code_owned, message_channel, message_id);
                        this.accept_invite_code(&code_owned, id, context);
                    }
                    InviteCta::ViewApplicationStatus => {
                        if this.stores.guild(id).is_some() {
                            this.select(id, target_channel);
                        } else {
                            this.open_invite_accept(
                                code_owned.clone(),
                                super::guild_join::location::DESKTOP_INVITE_MODAL,
                                cx,
                            );
                        }
                    }
                    InviteCta::ApplyToJoin | InviteCta::Join => {
                        if this.pre_join_age_gate(nsfw_level, joined) {
                            // `qC` of module 963055: an age-restricted server warns before joining (module 656 `DO`); adults
                            // can continue into the guild cap check and `POST /invites/{code}`.
                            let group = account_age_group(this.stores.account.age_verification_status);
                            let context =
                                this.card_accept_context(&code_owned, message_channel, message_id);
                            this.chat_extra.alert = Some(age_restricted_alert(
                                group,
                                Some((code_owned.clone(), id, context)),
                            ));
                        } else if this.birthday_invite_gate(nsfw_level, joined) {
                            // `N` of module 963055: an age-restricted server asks an account without a date of birth for one
                            // (module 189282, `NSFW_SERVER_INVITE_EMBED`); nothing is joined.
                            this.open_birthday_modal(
                                super::birthday::Source::NsfwServerInviteEmbed,
                                cx,
                            );
                        } else if this.at_guild_cap() {
                            // `GUILD_CAP_SHOWN` of module 963055: the upsell of module 716480 instead of the join.
                            this.open_guild_cap_upsell(cx);
                        } else {
                            // `acceptInvite`: POST /invites/{code}, then the server opens when it arrives.
                            let context =
                                this.card_accept_context(&code_owned, message_channel, message_id);
                            this.accept_invite_code(&code_owned, id, context);
                        }
                    }
                }
                cx.notify();
            }))
            .into_any_element();
        let splash_hash = profile
            .custom_banner
            .as_deref()
            .or_else(|| known.and_then(|known| known.discovery_splash.as_deref()));
        let guild_banner = guild["banner"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| known.and_then(|known| known.banner.as_deref()));
        let banner_pic = self.resolve_guild_banner(
            id,
            &profile.features,
            splash_hash,
            guild_banner,
            profile.brand_color.as_deref(),
            None,
            true,
            300,
            72,
        );
        let banner = div()
            .flex_none()
            .w(px(300.))
            .h(px(72.))
            .rounded_t(px(15.))
            .overflow_hidden()
            .child(
                img(banner_pic)
                    .size_full()
                    .rounded_t(px(15.))
                    .object_fit(gpui::ObjectFit::Cover),
            );
        Some(
            div()
                .parity_with_border("invite-embed", 1.)
                .w(px(302.))
                .rounded(px(16.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-surface-high"))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(banner)
                .child(avatar)
                .child(header)
                .children(inviter_row)
                .child(body_slot)
                .children(hide_details)
                .children(self.invite_roles_list(&roles, cx))
                .child(div().px(px(16.)).pb(px(16.)).child(button))
                .into_any_element(),
        )
    }

    /// The 70px squircle-backed server picture on profile cards; the acronym measures 14px in the capture.
    pub(super) fn profile_card_avatar(
        &self,
        picture: Option<Arc<gpui::Image>>,
        acronym: String,
    ) -> AnyElement {
        div()
            .size(px(70.))
            .rounded(px(22.))
            .bg(color("--background-surface-highest"))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(64.))
                    .rounded(px(18.))
                    .overflow_hidden()
                    .bg(color("--background-base-lowest"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-strong"))
                    .when_some(picture.clone(), |this, picture| {
                        this.child(img(picture).size(px(64.)).rounded(px(18.)))
                    })
                    .when(picture.is_none(), |this| this.child(acronym)),
            )
            .into_any_element()
    }

    /// Server Profile's preview (`container_Xweo-z`): the invite card's top for a joined server, counts from the store,
    /// no button; `color_override` is a banner preset picked on the page, `custom_banner_override` replaces the profile's
    /// custom banner hash when editing Server Profile (`Some(None)` clears a custom banner in favour of the preset color).
    pub(super) fn invite_preview(
        &self,
        guild: Id,
        color_override: Option<[u8; 3]>,
        custom_banner_override: Option<Option<&str>>,
        name_override: Option<String>,
        body: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.invite_preview_with_banner(
            guild,
            color_override,
            custom_banner_override,
            name_override,
            body,
            300.,
            cx,
        )
    }

    /// The card at another width (Access shows it 314 and 282 wide, Screening 280 wide), its banner across it.
    pub(super) fn invite_preview_sized(
        &self,
        guild: Id,
        color_override: Option<[u8; 3]>,
        name_override: Option<String>,
        body: Option<AnyElement>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.invite_preview_with_banner(guild, color_override, None, name_override, body, width, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn invite_preview_with_banner(
        &self,
        guild: Id,
        color_override: Option<[u8; 3]>,
        custom_banner_override: Option<Option<&str>>,
        name_override: Option<String>,
        body: Option<AnyElement>,
        width: f32,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let known = self.stores.guilds.iter().find(|known| known.id == guild)?;
        let cached_profile = self
            .fetched
            .get(&super::message_header::profile_key(guild))
            .filter(|body| !super::fetch_failures::private_guild_profile(body))
            .and_then(super::discover::profile::parse_profile);
        // The page's edits show on the card as they are typed.
        let name = name_override.unwrap_or_else(|| {
            cached_profile
                .as_ref()
                .map(|p| p.name.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&known.name)
                .to_owned()
        });
        let picture = self.images.get(&format!("guild:{guild}")).cloned();
        let acronym = dc_state::Guild::acronym_of(&name);
        let preview = self
            .fetched
            .get(&format!("screening-preview:{guild}"))
            .filter(|report| report["ok"].as_bool() == Some(true))
            .map(|report| &report["body"]);
        // Prefer cached `guildprof:{guild}` when populated, else member count store and `screening-preview`.
        let counts = &self.stores.member_counts;
        let members = cached_profile
            .as_ref()
            .map(|p| p.members)
            .filter(|n| *n > 0)
            .or_else(|| counts.get_member_count(guild))
            .or_else(|| preview.and_then(|body| body["approximate_member_count"].as_u64()));
        let online = cached_profile
            .as_ref()
            .map(|p| p.online)
            .filter(|n| *n > 0)
            .or_else(|| counts.get_online_count(guild))
            .or_else(|| preview.and_then(|body| body["approximate_presence_count"].as_u64()));
        let founded = super::message_header::established(guild);
        let stat = |dot: &str, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().size(px(8.)).rounded_full().bg(color(dot)))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-subtle"))
                        .child(text),
                )
        };
        let features = cached_profile
            .as_ref()
            .filter(|p| !p.features.is_empty())
            .map(|p| p.features.as_slice())
            .unwrap_or(known.features.as_slice());
        let premium = cached_profile
            .as_ref()
            .map(|p| p.boosts > 0 || p.tier > 0)
            .unwrap_or_else(|| known.premium());
        let badge = super::tooltip::badge_image_for(
            dc_state::Badge::from_features(features),
            premium,
            18,
        );
        let tag_chip = cached_profile
            .as_ref()
            .and_then(|p| {
                let tag = p.tag.as_deref().filter(|t| !t.is_empty())?;
                Some((tag.to_owned(), p.badge_hash.clone()))
            })
            .or_else(|| {
                let tag = known.tag.as_deref().filter(|t| !t.is_empty())?;
                Some((tag.to_owned(), known.tag_badge.clone()))
            })
            .map(|(tag, badge)| {
                let chip = dc_state::ServerTag {
                    guild_id: guild,
                    badge,
                    tag,
                };
                self.server_tag_chip(&chip)
                    .ml(px(0.))
                    .mt(px(-2.))
                    .into_any_element()
            });
        let (allow_photo, splash_hash) = match custom_banner_override {
            Some(Some(hash)) => (true, Some(hash)),
            Some(None) => (false, None),
            None => (
                color_override.is_none(),
                cached_profile
                    .as_ref()
                    .and_then(|p| p.custom_banner.as_deref())
                    .or(known.discovery_splash.as_deref())
                    .or_else(|| {
                        preview
                            .and_then(|body| body["discovery_splash"].as_str())
                            .filter(|s| !s.is_empty())
                    }),
            ),
        };
        let guild_banner = known.banner.as_deref().or_else(|| {
            preview
                .and_then(|body| body["banner"].as_str())
                .filter(|s| !s.is_empty())
        });
        let banner_w = (width - 2.).max(1.) as u32;
        let banner = self.resolve_guild_banner(
            guild,
            features,
            splash_hash,
            guild_banner,
            cached_profile
                .as_ref()
                .and_then(|p| p.brand_color.as_deref()),
            color_override,
            allow_photo,
            banner_w,
            120,
        );
        let body_slot = body.unwrap_or_else(|| {
            cached_profile
                .as_ref()
                .and_then(|profile| self.guild_profile_body(profile).map(|(el, _)| el))
                .or_else(|| {
                    let desc = known
                        .description
                        .as_deref()
                        .or_else(|| preview.and_then(|b| b["description"].as_str()))
                        .filter(|s| !s.is_empty())?;
                    Some(
                        div()
                            .px(px(16.))
                            .mb(px(16.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-subtle"))
                            .child(desc.to_owned())
                            .into_any_element(),
                    )
                })
                .unwrap_or_else(|| div().h(px(8.)).into_any_element())
        });
        Some(
            div()
                .w(px(width))
                .rounded(px(16.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-surface-highest"))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .h(px(120.))
                        .rounded_t(px(15.))
                        .overflow_hidden()
                        .child(
                            img(banner)
                                .size_full()
                                .rounded_t(px(15.))
                                .object_fit(gpui::ObjectFit::Cover),
                        ),
                )
                .child(
                    div()
                        .mt(px(-34.))
                        .px(px(16.))
                        .child(self.profile_card_avatar(picture, acronym)),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .mb(px(8.))
                        .px(px(16.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(div().min_w(px(0.)).truncate().child(name))
                                .children(badge.map(|image| img(image).size(px(18.)).flex_none()))
                                .children(tag_chip),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_x(px(8.))
                                .children(online.map(|online| {
                                    stat("--icon-status-online", online_count_label(online))
                                }))
                                .children(members.map(|members| {
                                    stat("--icon-status-offline", member_count_label(members))
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(color("--text-subtle"))
                                .child(founded),
                        ),
                )
                // `emptyBody_Xweo-z` (8px) unless the description, games or traits fill `body_Xweo-z`.
                .child(body_slot)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AGE_GROUP_UNVERIFIED, AgeGroup, InviteAcceptError, InviteCta, UNDER_MINIMUM_AGE,
        account_age_group, age_gate_for, age_restricted_alert, brighten, card_error_lines,
        card_error_text, guild_banner_cdn_url, invite_codes, invite_cta_kind,
        invite_profile_from_body, invite_roles, member_count_label, online_count_label,
        pre_join_age_gate_shown,
    };

    /// Module 897288 sorts the granted roles by `d6`: position high to low, then id.
    #[test]
    fn granted_roles_follow_position_then_id() {
        let body = serde_json::json!({"roles": [
            {"id": "3", "name": "c", "color": 0, "position": 1},
            {"id": "2", "name": "b", "color": 255, "position": 5},
            {"id": "1", "name": "a", "color": 0, "position": 1,
             "colors": {"primary_color": 1, "secondary_color": 2, "tertiary_color": null}},
            {"id": "x", "name": "broken"}
        ]});
        let roles = invite_roles(&body);
        let names: Vec<&str> = roles.iter().map(|role| role.name.as_str()).collect();
        assert_eq!(names, ["b", "a", "c"]);
        assert_eq!(roles[1].colors, Some((1, Some(2), None)));
        assert_eq!(roles[2].colors, None);
        assert!(invite_roles(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn a_failed_accept_turns_the_card_into_module_679636s_error() {
        // The server limit: 4274 `g`'s title and description.
        let limit = InviteAcceptError::from_answer(&serde_json::json!({
            "ok": false, "status": 400, "body": {"code": 30001, "message": "Maximum number of guilds reached (100)"}
        }));
        let (header, title, detail) = card_error_lines(false, &limit, false);
        assert_eq!(header, "You received an invite, but...");
        assert!(title.contains("100"), "{title}");
        assert_eq!(detail, dc_intl::t("iLyuDO"));
        assert!(card_error_lines(false, &limit, true).1.contains("200"));
        // A ban or an unknown invite: "Invalid Invite" and the server's message.
        let banned = InviteAcceptError::from_answer(&serde_json::json!({
            "ok": false, "status": 403, "body": {"code": 40007, "message": "The user is banned from this guild."}
        }));
        assert_eq!(
            card_error_lines(true, &banned, false),
            (
                "You sent an invite, but...".to_owned(),
                "Invalid Invite".to_owned(),
                "The user is banned from this guild.".to_owned()
            )
        );
        let unknown = InviteAcceptError::from_answer(&serde_json::json!({
            "ok": false, "status": 404, "body": {"code": 10006, "message": "Unknown Invite"}
        }));
        assert_eq!(card_error_lines(false, &unknown, false).2, "Unknown Invite");
        // A full server and the age refusals have their own lines.
        assert_eq!(
            card_error_text(Some(30019), false),
            Some((
                dc_intl::t("ZZlox4").to_owned(),
                dc_intl::t("ZUEGFn").to_owned()
            ))
        );
        assert_eq!(
            card_error_text(Some(UNDER_MINIMUM_AGE), false).map(|(title, _)| title),
            Some(dc_intl::t("2yTd7D").to_owned())
        );
        assert_eq!(
            card_error_text(Some(AGE_GROUP_UNVERIFIED), false).map(|(title, _)| title),
            Some(dc_intl::t("TCXgZL").to_owned())
        );
        // A captcha closed unsolved rejects without a body: "Invalid Invite" with nothing under it.
        let cancelled =
            InviteAcceptError::from_answer(&super::super::guild_join::cancelled_answer());
        assert_eq!(cancelled, InviteAcceptError::default());
        assert_eq!(
            card_error_lines(false, &cancelled, false).1,
            "Invalid Invite"
        );
        assert_eq!(card_error_lines(false, &cancelled, false).2, "");
    }

    #[test]
    fn age_refusals_open_the_gate_only_inside_the_experiment() {
        assert_eq!(age_gate_for(Some(20024), true), Some(AgeGroup::Teen));
        assert_eq!(age_gate_for(Some(20086), true), Some(AgeGroup::Unverified));
        assert_eq!(age_gate_for(Some(20024), false), None);
        assert_eq!(age_gate_for(Some(50013), true), None);
        assert_eq!(age_gate_for(None, true), None);
        let teen = age_restricted_alert(AgeGroup::Teen, None);
        assert_eq!(teen.title, "Age-Restricted Server");
        assert_eq!(teen.buttons[0].label, "Confirm Age");
        let unverified = age_restricted_alert(AgeGroup::Unverified, None);
        assert_eq!(unverified.buttons[0].label, "Go Back");
        let context = serde_json::json!({"location": "Invite Button Embed"});
        let adult = age_restricted_alert(
            AgeGroup::Adult,
            Some(("abc".to_owned(), 42, context.clone())),
        );
        assert_eq!(adult.buttons[0].label, "Go Back");
        assert_eq!(adult.buttons[1].label, "Continue");
        // Continue accepts with the card's context.
        assert!(matches!(
            &adult.buttons[1].then,
            super::super::chat_notices::Then::AcceptInvite { code, guild: 42, context: sent }
                if code == "abc" && *sent == context
        ));
        assert_eq!(account_age_group(Some(2)), AgeGroup::Teen);
        assert_eq!(account_age_group(Some(5)), AgeGroup::Teen);
        assert_eq!(account_age_group(Some(3)), AgeGroup::Adult);
        assert_eq!(account_age_group(Some(4)), AgeGroup::Adult);
        assert_eq!(account_age_group(Some(1)), AgeGroup::Unverified);
        assert_eq!(account_age_group(None), AgeGroup::Unverified);
        assert!(pre_join_age_gate_shown(3, false, 1, true));
        assert!(pre_join_age_gate_shown(1, false, 1, true));
        assert!(!pre_join_age_gate_shown(3, true, 1, true));
        assert!(!pre_join_age_gate_shown(0, false, 1, true));
        assert!(!pre_join_age_gate_shown(3, false, 0, true));
        assert!(!pre_join_age_gate_shown(3, false, 1, false));
    }

    #[test]
    fn codes_come_from_invite_hosts_only() {
        assert_eq!(
            invite_codes(
                "join https://discord.gg/8UZeNuWZ and discord.com/invite/abc-def, https://example.com/x"
            ),
            vec!["8UZeNuWZ".to_owned(), "abc-def".to_owned()]
        );
        assert!(invite_codes("https://discord.com/channels/1/2").is_empty());
    }

    #[test]
    fn brighten_matches_the_capture() {
        // `--guild-profile-banner-background-default` (#121214) brightened 1.75 is rgb(87, 87, 89) in the capture.
        let lighter = brighten([18, 18, 20], 1.75);
        for (got, want) in lighter.iter().zip([87u8, 87, 89]) {
            assert!(got.abs_diff(want) <= 1, "{lighter:?}");
        }
    }

    #[test]
    fn invite_profile_prefers_profile_and_falls_back_to_guild() {
        let with_profile = serde_json::json!({
            "approximate_presence_count": 100,
            "approximate_member_count": 500,
            "guild": {
                "id": "12345",
                "name": "Guild Name",
                "banner": "guild_banner_hash",
                "discovery_splash": "splash_from_guild",
                "features": ["COMMUNITY"]
            },
            "profile": {
                "id": "12345",
                "name": "HUNGER",
                "description": "Play with us",
                "icon_hash": "icon_h",
                "custom_banner_hash": "custom_h",
                "online_count": 29434,
                "member_count": 61650,
                "brand_color_primary": "#1a2b3c",
                "features": ["DISCOVERABLE", "VERIFIED"],
                "tag": "HNGR",
                "badge_hash": "badge_h",
                "game_application_ids": ["999"],
                "traits": [{"position": 0, "label": "PvP"}],
                "premium_subscription_count": 14,
                "premium_tier": 3
            }
        });
        let parsed = invite_profile_from_body(&with_profile).unwrap();
        assert_eq!(parsed.name, "HUNGER");
        assert_eq!(parsed.online, 29_434);
        assert_eq!(parsed.members, 61_650);
        assert_eq!(parsed.custom_banner.as_deref(), Some("custom_h"));
        assert_eq!(parsed.tag.as_deref(), Some("HNGR"));
        assert_eq!(parsed.badge_hash.as_deref(), Some("badge_h"));
        assert_eq!(parsed.traits, vec!["PvP".to_owned()]);
        assert_eq!(parsed.games, vec!["999".to_owned()]);

        // Guild fallback never copies `guild.banner` into `custom_banner`.
        let guild_only = serde_json::json!({
            "approximate_presence_count": 42,
            "approximate_member_count": 900,
            "guild": {
                "id": "54321",
                "name": "Fallback Guild",
                "description": "Desc",
                "icon": "g_icon",
                "banner": "g_banner_only",
                "features": ["DISCOVERABLE", "COMMUNITY"]
            }
        });
        let fallback = invite_profile_from_body(&guild_only).unwrap();
        assert_eq!(fallback.name, "Fallback Guild");
        assert_eq!(fallback.online, 42);
        assert_eq!(fallback.members, 900);
        assert_eq!(fallback.custom_banner, None);

        // Guild fallback preserves explicit `discovery_splash`.
        let with_splash = serde_json::json!({
            "guild": {
                "id": "54321",
                "name": "Splash Guild",
                "discovery_splash": "ds_hash",
                "banner": "g_banner",
                "features": ["DISCOVERABLE"]
            }
        });
        assert_eq!(
            invite_profile_from_body(&with_splash)
                .unwrap()
                .custom_banner
                .as_deref(),
            Some("ds_hash")
        );
    }

    #[test]
    fn banner_url_uses_discovery_splash_safe_banner_fallback_or_gradient() {
        let discoverable = vec!["DISCOVERABLE".to_owned()];
        assert_eq!(
            guild_banner_cdn_url(77, &discoverable, Some("sp_hash"), Some("bn_hash"), 1.0)
                .as_deref(),
            Some("https://cdn.discordapp.com/discovery-splashes/77/sp_hash.jpg?size=512")
        );
        assert_eq!(
            guild_banner_cdn_url(77, &discoverable, Some("sp_hash"), None, 1.5).as_deref(),
            Some("https://cdn.discordapp.com/discovery-splashes/77/sp_hash.jpg?size=1024")
        );
        // Never sends `guild.banner` to `/discovery-splashes/`.
        assert_eq!(
            guild_banner_cdn_url(77, &discoverable, None, Some("bn_hash"), 1.0).as_deref(),
            Some("https://cdn.discordapp.com/banners/77/bn_hash.webp?size=512")
        );
        assert_eq!(guild_banner_cdn_url(77, &discoverable, None, None, 1.0), None);
        // Non-discoverable stays radial gradient.
        let community = vec!["COMMUNITY".to_owned()];
        assert_eq!(
            guild_banner_cdn_url(77, &community, Some("sp_hash"), Some("bn_hash"), 1.0),
            None
        );
    }

    #[test]
    fn invite_counts_group_digits_and_cta_labels_match_intl() {
        assert_eq!(online_count_label(29_434), "29,434 Online");
        assert_eq!(member_count_label(61_650), "61,650 Members");
        assert_eq!(member_count_label(1), "1 Member");

        let gated = vec![
            "MEMBER_VERIFICATION_GATE_ENABLED".to_owned(),
            "MEMBER_VERIFICATION_MANUAL_APPROVAL".to_owned(),
        ];
        assert_eq!(
            invite_cta_kind(true, false, false, &gated, 0),
            InviteCta::GoToServer
        );
        assert_eq!(
            invite_cta_kind(true, true, false, &gated, 0),
            InviteCta::AcceptRoles
        );
        assert_eq!(
            invite_cta_kind(false, false, true, &gated, 0),
            InviteCta::ViewApplicationStatus
        );
        assert_eq!(
            invite_cta_kind(false, false, false, &gated, 0),
            InviteCta::ApplyToJoin
        );
        assert_eq!(
            invite_cta_kind(
                false,
                false,
                false,
                &gated,
                super::super::invite::IS_APPLICATION_BYPASS
            ),
            InviteCta::Join
        );
        assert_eq!(InviteCta::GoToServer.label(), "Go to Server");
        assert_eq!(InviteCta::AcceptRoles.label(), "Accept");
        assert_eq!(
            InviteCta::ViewApplicationStatus.label(),
            "View Application Status"
        );
        assert_eq!(InviteCta::ApplyToJoin.label(), "Apply to Join");
        assert_eq!(InviteCta::Join.label(), "Join");
        assert_eq!(dc_intl::t("xdCLeM"), "Hide Details");
    }
}
