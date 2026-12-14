//! The member side of server onboarding: the blocked page (module 140354, `GuildOnboardingBlockedPage`) the channel
//! route draws in place of the channel while the member has started onboarding and not finished it (961973 `$Y`,
//! called from the channel renderer `gk` of 596339 after its static routes), its Start Onboarding button (`sy` of
//! 817818, then 197463), the interactive flow (`GuildOnboardingPage`, module 215764, CSS `689966`, `579235`,
//! `293403` and `660238`: the cover, the connections, the questions and the server rules, in the order of
//! `GuildOnboardingStore` 713125), submitting via `POST /guilds/{id}/onboarding-responses` (module 669953) and the
//! rules via `PUT /guilds/{id}/requests/@me` (module 408213), and Guild Onboarding Connection Cards (module 528275).
use super::onboarding_prompts::{self, Prompt};
use super::{Root, color, motion};
use crate::parity::Parity;
use dc_state::{Guild, Id};
use gpui::{
    AnyElement, Context, DevicePixels, FontWeight, Hsla, IntoElement, ObjectFit, SvgSize, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, size,
};
use motion::Transitions as _;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// `m` of 961973: `new Date(16824888e5)`, 2023-04-26T06:00:00Z. Members who joined before it are never blocked.
const CUTOFF_MS: i64 = 1_682_488_800_000;
/// GuildMemberFlags (340837 `D`).
const COMPLETED_ONBOARDING: u64 = 2;
const STARTED_ONBOARDING: u64 = 8;
/// The fetch key the channel browser uses for the same route, so one answer serves both.
const PROMPTS: &str = onboarding_prompts::FETCH_PREFIX;
/// Key prefix for `POST /guilds/{guild}/onboarding-responses` completion answers (`669953`).
pub(super) const SUBMIT_KEY: &str = "member-onboarding-submit:";
/// The no-splash art is drawn blurred: a quarter of the SVG's 1000 units is all the detail it has.
const ART_RASTER: i32 = 250;
/// Key prefix for `GET /guilds/{guild}/member-verification` (408213 `fetchVerificationForm`).
pub(super) const FORM_KEY: &str = "member-onboarding-form:";
/// Key prefix for `PUT /guilds/{guild}/requests/@me` (408213 `submitVerificationForm`) from the rules step.
pub(super) const RULES_KEY: &str = "member-onboarding-rules:";
/// `W` of 215764: the cover moves on by itself (`setTimeout(..., 3e3)` on mount).
const COVER_WAIT: Duration = Duration::from_millis(3000);
/// `em` of 215764: with onboarding no longer to be shown, the page moves to the server after a second.
const LEAVE_WAIT: Duration = Duration::from_millis(1000);
/// `M.Iv(guild, 135, false, true)`: the size the cover asks the server icon at.
const COVER_ICON: f32 = 135.;
/// `PRIVACY` of 652215 (`${MARKETING_ENDPOINT}/privacy`).
const PRIVACY_URL: &str = "https://discord.com/privacy";

/// `getCurrentOnboardingStep` of 713125 (`"cover"` until a step is set): the cover, the connections, a question by
/// its index among the onboarding questions, or the server rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FlowStep {
    Cover,
    Connections,
    Prompt(usize),
    Rules,
}

/// Interactive member onboarding flow (`GuildOnboardingPage`, module 215764): which step is shown. The answers live
/// in the prompts store (`onboarding_prompts`), as `selectOption` keeps them in 591552.
#[derive(Clone, Debug)]
pub(super) struct OnboardingFlow {
    pub(super) guild_id: Id,
    pub(super) return_channel_id: Option<Id>,
    pub(super) step: FlowStep,
    /// `u` of `ea`, `K` of `em` and `h` of `ec`: the completion (or the rules before it) is on its way.
    pub(super) submitting: bool,
    /// The cover's three seconds have started.
    pub(super) cover_timer: bool,
    /// `m` of `ec`: the rules were agreed before, or their last row has been in view.
    pub(super) rules_read: bool,
    /// The rules' scroller, to tell when their last row comes into view.
    pub(super) rules_scroll: gpui::ScrollHandle,
    /// The prompts failed to load (`not_applicable`): the page draws nothing and leaves for the server a second later.
    pub(super) leaving: bool,
}

impl OnboardingFlow {
    fn new(guild_id: Id, return_channel_id: Option<Id>, step: FlowStep) -> Self {
        Self {
            guild_id,
            return_channel_id,
            step,
            submitting: false,
            cover_timer: false,
            rules_read: false,
            rules_scroll: gpui::ScrollHandle::new(),
            leaving: false,
        }
    }
}

/// `ee` of 215764, the cover's `onStart`: with the prompts fetched and onboarding on, the connections when the
/// server has some, else the first question; with neither (or onboarding off), `None`: onboarding is completed.
fn cover_next(ready: bool, enabled: bool, prompts: usize, connections: usize) -> Option<FlowStep> {
    (ready && enabled && (prompts > 0 || connections > 0)).then_some(if connections > 0 {
        FlowStep::Connections
    } else {
        FlowStep::Prompt(0)
    })
}

/// The connections step's `onComplete`: the first question, else the rules, else `None` (completed).
fn connections_next(prompts: usize, rules: bool) -> Option<FlowStep> {
    if prompts > 0 {
        Some(FlowStep::Prompt(0))
    } else {
        rules.then_some(FlowStep::Rules)
    }
}

/// `lastPrompt` of `ea`: the last question with no rules after it, where the button reads Finish.
fn prompt_is_last(step: usize, prompts: usize, rules: bool) -> bool {
    step + 1 >= prompts && !rules
}

/// `_` of `ea`: the next question, else the rules.
fn prompt_next(step: usize, prompts: usize, rules: bool) -> Option<FlowStep> {
    if step + 1 < prompts {
        Some(FlowStep::Prompt(step + 1))
    } else {
        rules.then_some(FlowStep::Rules)
    }
}

/// `s>0||o` of `er`/`el`: a question has Back after the first one, or on the first when connections came before.
fn prompt_has_back(step: usize, connections: usize) -> bool {
    step > 0 || connections > 0
}

/// `b` of `ea`: the connections from the first question when the server has some, else the question before.
fn prompt_back(step: usize, connections: usize) -> FlowStep {
    if step == 0 && connections > 0 {
        FlowStep::Connections
    } else {
        FlowStep::Prompt(step.saturating_sub(1))
    }
}

/// `previousPromptIndex` of `ec`: the last question, else the connections; `None` when the cover came before, where
/// the rules have no Back.
fn rules_back(prompts: usize, connections: usize) -> Option<FlowStep> {
    if prompts > 0 {
        Some(FlowStep::Prompt(prompts - 1))
    } else {
        (connections > 0).then_some(FlowStep::Connections)
    }
}

fn has_feature(guild: &Guild, feature: &str) -> bool {
    guild.features.iter().any(|known| known == feature)
}

/// `L1` of 961973: the rules step is shown when the server has a rules field and does not review join requests by
/// hand.
fn rules_shown(guild: &Guild, rules: Option<&Value>) -> bool {
    !(has_feature(guild, "MEMBER_VERIFICATION_MANUAL_APPROVAL")
        && has_feature(guild, "MEMBER_VERIFICATION_GATE_ENABLED"))
        && rules.is_some()
}

/// The effect of `ea` on its server: the form is fetched when the server gates new members without reviewing them.
fn fetches_form(guild: &Guild) -> bool {
    has_feature(guild, "MEMBER_VERIFICATION_GATE_ENABLED")
        && !has_feature(guild, "MEMBER_VERIFICATION_MANUAL_APPROVAL")
}

/// `getRulesPrompt` of 60175: the form's first `TERMS` field (513461 `i7`).
fn rules_field(form: &Value) -> Option<&Value> {
    form["form_fields"]
        .as_array()?
        .iter()
        .find(|field| field["field_type"] == "TERMS")
}

/// The form kept after an answer to `fetchVerificationForm`: the answer's `version`, `description` and `form_fields`
/// over what was kept (`MEMBER_VERIFICATION_FORM_UPDATE`); after a failure what was kept, else the empty form
/// (`MEMBER_VERIFICATION_FORM_FETCH_FAIL`, `U` of 60175).
fn merged_form(kept: Option<&Value>, fetched: Option<&Value>) -> Value {
    let mut form = kept
        .cloned()
        .unwrap_or_else(|| json!({ "version": "", "description": "", "form_fields": [] }));
    if let Some(body) = fetched.filter(|body| body.is_object()) {
        for field in ["version", "description", "form_fields"] {
            form[field] = body[field].clone();
        }
    }
    form
}

/// `fetchVerificationForm`: the member's own server, so `with_guild` is false; `invite_code` is the base code of the
/// invite last seen for the server (`m0` of 21599: the key up to its `?`).
fn form_request(guild: Id, invite_key: Option<&str>) -> crate::net::Request {
    let invite = invite_key
        .and_then(|key| key.split('?').next())
        .map(|code| {
            let code: String = url::form_urlencoded::byte_serialize(code.as_bytes()).collect();
            format!("&invite_code={code}")
        })
        .unwrap_or_default();
    crate::net::Request::Rest {
        key: Some(format!("{FORM_KEY}{guild}")),
        method: reqwest::Method::GET,
        route: format!("/guilds/{guild}/member-verification?with_guild=false{invite}"),
        body: None,
    }
}

/// The server of a resolved or accepted invite (`invite.guild.id`).
fn invite_guild(invite: &Value) -> Option<Id> {
    invite["guild"]["id"].as_str()?.parse().ok()
}

/// `INVITE_ACCEPT_SUCCESS` of 60175: an invite that carries a join form puts it in place for its server
/// (`{version, description ?? "", form_fields}`).
fn accepted_form(invite: &Value) -> Option<(Id, Value)> {
    let guild = invite_guild(invite)?;
    let form = &invite["member_verification_form"];
    if !form.is_object() {
        return None;
    }
    let description = if form["description"].is_null() {
        json!("")
    } else {
        form["description"].clone()
    };
    Some((
        guild,
        json!({
            "version": form["version"].clone(),
            "description": description,
            "form_fields": form["form_fields"].clone(),
        }),
    ))
}

/// What the rules' answer does besides completing onboarding (408213 `submitVerificationForm`).
#[derive(Debug, PartialEq)]
enum RulesAnswer {
    /// `USER_GUILD_JOIN_REQUEST_UPDATE` with the request the server answered.
    Request(Value),
    /// 429: the context menu closes and "WOAH THERE. WAY TOO SPICY" is shown.
    TooMany,
    /// Any other failure: thrown, and swallowed by `ec`.
    Failed,
}

fn rules_answer(report: &Value) -> RulesAnswer {
    if report["ok"].as_bool() == Some(true) {
        RulesAnswer::Request(report["body"].clone())
    } else if report["status"].as_u64() == Some(429) {
        RulesAnswer::TooMany
    } else {
        RulesAnswer::Failed
    }
}

/// `_` of `ec`: `submitVerificationForm(guild, {...form, formFields: [{...rules, response}]})`, the rules field alone.
fn rules_request(guild: Id, form: &Value, rules: &Value, response: bool) -> crate::net::Request {
    let mut field = rules.clone();
    field["response"] = json!(response);
    crate::net::Request::Rest {
        key: Some(format!("{RULES_KEY}{guild}")),
        method: reqwest::Method::PUT,
        route: format!("/guilds/{guild}/requests/@me"),
        body: Some(json!({ "version": form["version"].clone(), "form_fields": [field] })),
    }
}

/// `L(guild, true)` of 669953: every answer to the onboarding questions, sent once at the end.
fn completion_request(guild: Id, payload: Value) -> crate::net::Request {
    crate::net::Request::Rest {
        key: Some(format!("{SUBMIT_KEY}{guild}")),
        method: reqwest::Method::POST,
        route: format!("/guilds/{guild}/onboarding-responses"),
        body: Some(payload),
    }
}

/// `getGuildIconURL({id, size, icon, canAnimate: false, lossless: true})` (486020 `w`): a still WebP at
/// `kr(size * devicePixelRatio)`.
fn cover_icon_url(guild: Id, hash: &str, side: u32) -> String {
    format!("https://cdn.discordapp.com/icons/{guild}/{hash}.webp?size={side}&quality=lossless")
}

/// `clamp(min, share * viewport, max)`, the paddings of `scrollerContent_8Ei6w_`.
fn clamp_share(viewport: f32, share: f32, min: f32, max: f32) -> f32 {
    (viewport * share).clamp(min, max)
}

/// The primary button's label and look of a flow step (`er` of 215764): Finish 🎉 on the last step, Skip while the
/// step has no answer (secondary), Next otherwise.
fn flow_next_label(last: bool, unanswered: bool) -> (String, bool) {
    let label = if last {
        format!("{} \u{1F389}", dc_intl::t("8SuVoE"))
    } else if unanswered {
        dc_intl::t("5Wxrcd").to_owned()
    } else {
        dc_intl::t("PDTjLN").to_owned()
    };
    (label, !unanswered)
}

/// Guild Onboarding connection item (`GET /guilds/{id}/onboarding` `connections[]`, module 528275).
/// `connection_type`: `0 = APPLICATION`, `1 = PROVIDER_CONNECTED_ACCOUNT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OnboardingConnection {
    pub connection_type: u64,
    pub application_id: Option<String>,
    pub provider_id: Option<String>,
    pub description: String,
}

pub(super) fn parse_onboarding_connections(value: &Value) -> Vec<OnboardingConnection> {
    value
        .get("connections")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|item| OnboardingConnection {
                    connection_type: item["connection_type"].as_u64().unwrap_or(1),
                    application_id: item["application_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    provider_id: item["provider_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    description: item["description"].as_str().unwrap_or_default().to_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Display name & description fallback for a guild onboarding connection card (module 528275).
pub(super) fn onboarding_connection_copy(conn: &OnboardingConnection) -> (String, String) {
    let title = if conn.connection_type == 0 {
        conn.application_id
            .clone()
            .filter(|id| !id.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or_else(|| dc_intl::t("cgPbaZ").to_owned())
    } else {
        match conn.provider_id.as_deref() {
            Some("twitch") => "Twitch".to_owned(),
            Some("youtube") => "YouTube".to_owned(),
            Some("spotify") => "Spotify".to_owned(),
            Some("steam") => "Steam".to_owned(),
            Some("github") => "GitHub".to_owned(),
            Some("xbox") => "Xbox".to_owned(),
            Some("playstation") => "PlayStation Network".to_owned(),
            Some("battlenet") => "Battle.net".to_owned(),
            Some("epicgames") => "Epic Games".to_owned(),
            Some("riotgames") => "Riot Games".to_owned(),
            Some(other) if !other.is_empty() => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => dc_intl::t("NzCoRx").to_owned(),
                }
            }
            _ => dc_intl::t("NzCoRx").to_owned(),
        }
    };
    let description = if !conn.description.trim().is_empty() {
        conn.description.clone()
    } else {
        match conn.provider_id.as_deref() {
            Some("twitch") => dc_intl::t("D/wRWb").to_owned(),
            Some("youtube") => dc_intl::t("TC0upt").to_owned(),
            _ => String::new(),
        }
    };
    (title, description)
}

fn guild_splash_key(guild: Id, splash: &str) -> String {
    format!("guild-splash:{guild}:{splash}")
}

fn guild_splash_url(guild: &Guild) -> Option<String> {
    let splash = guild.splash.as_deref().filter(|s| !s.is_empty())?;
    Some(format!(
        "https://cdn.discordapp.com/splashes/{}/{splash}.png?size=2048",
        guild.id
    ))
}

/// The backdrop of `main_kgfy3D`: the splash under its two gradients (`gradient_kgfy3D`), or the 426660 art.
fn onboarding_backdrop(splash: Option<Arc<gpui::Image>>) -> AnyElement {
    if let Some(splash) = splash {
        let mut tint: Hsla = color("--brand-500").into();
        let top_tint = Hsla { a: 0.16, ..tint };
        tint.a = 1.0;
        let mut base: Hsla = color("--primary-800").into();
        let top_base = Hsla { a: 0.5, ..base };
        base.a = 1.0;
        div()
            .absolute()
            .inset_0()
            .child(img(splash).size_full().object_fit(ObjectFit::Cover))
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(top_tint, 0.),
                linear_color_stop(tint, 1.),
            )))
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(top_base, 0.),
                linear_color_stop(base, 1.),
            )))
            .into_any_element()
    } else {
        // 426660's SVG: `position: absolute; bottom: 0; width: 100%`, 1000px tall, stretched (`preserveAspectRatio`
        // none).
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(1000.))
            .child(
                img(move |window: &mut gpui::Window, cx: &mut gpui::App| {
                    window.use_asset::<FallbackArt>(&(), cx).flatten().map(Ok)
                })
                .size_full()
                .object_fit(ObjectFit::Fill),
            )
            .into_any_element()
    }
}

/// `o` of module 426660: the static art drawn without hardware acceleration or with animation off. With them, the
/// client plays the Rive file of 893030 instead (GAP: Rive is not played; this static art stands in).
const FALLBACK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="1000" fill="none" preserveAspectRatio="none" viewBox="0 0 1000 1000"><g clip-path="url(#a)"><path fill="#000" d="M1000 0H0v1000h1000V0Z"/><g filter="url(#b)" opacity=".8"><path fill="#201E6E" d="M500 1922.1c349.485 0 632.8-379.26 632.8-847.1 0-467.841-283.315-847.101-632.8-847.101-349.486 0-632.8 379.26-632.8 847.101 0 467.84 283.314 847.1 632.8 847.1Z"/></g><g filter="url(#c)" opacity=".5"><path fill="#EB459E" d="M500 1428c177.283 0 321-179.98 321-402 0-222.018-143.717-402-321-402s-321 179.982-321 402c0 222.02 143.717 402 321 402Z"/></g><g filter="url(#d)"><path stroke="#5865F2" stroke-width="14.648" d="M500 1664.5c368.098 0 666.5-298.4 666.5-666.5 0-368.098-298.402-666.5-666.5-666.5S-166.5 629.902-166.5 998c0 368.1 298.402 666.5 666.5 666.5Z"/></g><g filter="url(#e)"><path fill="#5865F2" d="M500 1379c166.79 0 302-123.35 302-275.5C802 951.346 666.79 828 500 828s-302 123.346-302 275.5c0 152.15 135.21 275.5 302 275.5Z"/></g></g><defs><filter id="b" width="1753.88" height="2182.48" x="-376.941" y="-16.241" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur_1212_34965" stdDeviation="122.07"/></filter><filter id="c" width="1227.94" height="1389.94" x="-113.969" y="331.031" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur_1212_34965" stdDeviation="146.484"/></filter><filter id="d" width="1738.27" height="1738.27" x="-369.137" y="128.863" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur_1212_34965" stdDeviation="97.656"/></filter><filter id="e" width="1287.59" height="1234.59" x="-143.797" y="486.203" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur_1212_34965" stdDeviation="170.898"/></filter><clipPath id="a"><path fill="#fff" d="M0 0h1000v1000H0z"/></clipPath></defs></svg>"##;

/// The fallback art, rasterized once off the UI thread and kept by gpui's asset cache.
struct FallbackArt;

impl gpui::Asset for FallbackArt {
    type Source = ();
    type Output = Option<Arc<gpui::RenderImage>>;

    fn load(
        _source: Self::Source,
        cx: &mut gpui::App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let parsed = renderer.parse_svg(FALLBACK_SVG.as_bytes()).ok()?;
            renderer
                .render_parsed(
                    &parsed,
                    SvgSize::ExactSize(size(DevicePixels(ART_RASTER), DevicePixels(ART_RASTER))),
                )
                .ok()
        }
    }
}

/// Member onboarding blocked page (`140354`) enabled now that `GuildOnboardingPage` (`215764`) and
/// `POST /guilds/{id}/onboarding-responses` (`669953`) are wired end-to-end.
const SHOW_BLOCKED_PAGE: bool = true;

/// `$Y` of module 961973: the server has `GUILD_ONBOARDING`, the member joined (on or after the cutoff), started
/// onboarding and did not complete it. A member with no join date (a lurker) is never blocked.
pub(super) fn blocked(guild: &Guild) -> bool {
    if super::plugin_hooks::equi_tweaks::no_onboarding() {
        return false;
    }
    guild
        .features
        .iter()
        .any(|feature| feature == "GUILD_ONBOARDING")
        && chrono::DateTime::parse_from_rfc3339(&guild.joined_at)
            .is_ok_and(|joined| joined.timestamp_millis() >= CUTOFF_MS)
        && guild.my_flags & STARTED_ONBOARDING != 0
        && guild.my_flags & COMPLETED_ONBOARDING == 0
}

impl Root {
    /// True while the interactive onboarding flow (`215764`) is open for the current server.
    pub(super) fn onboarding_flow_active(&self) -> bool {
        self.onboarding_flow
            .as_ref()
            .is_some_and(|flow| Some(flow.guild_id) == self.guild)
    }

    /// The channel route shows the blocked page instead of the channel (`gk` of 596339 passes it the channel id, and
    /// its button needs one). The static routes (server guide, channel browser, members) are checked before it.
    pub(super) fn onboarding_blocked(&self) -> bool {
        SHOW_BLOCKED_PAGE && self.channel.is_some() && self.current_guild().is_some_and(blocked)
    }

    /// Module 140354 (`GuildOnboardingBlockedPage`): renders the server's invite splash (`getGuildSplashURL`) with the
    /// average-color & `--primary-800` `gradient_kgfy3D` layers when present, or `fullBorderWithGradient_kgfy3D` and
    /// the 426660 static fallback art otherwise.
    pub(super) fn onboarding_blocked_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(guild) = self.current_guild() else {
            return div().into_any_element();
        };
        let id = guild.id;
        let splash_image = self.onboarding_splash(guild);
        // `.md.hasText` of the button (65406): 38px children box (7px/15px padding) inside a 1px border, 100px wide
        // at least, `--radius-sm` corners, `body-md/medium`; `overlay-primary` colours.
        let button = div()
            .id("onboarding-blocked-start")
            .flex_none()
            .h(px(40.))
            .min_w(px(100.))
            .px(px(15.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--control-overlay-primary-border-default"))
            .bg(color("--control-overlay-primary-background-default"))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
            .text_color(color("--control-overlay-primary-text-default"))
            .hover(|style| {
                style
                    .bg(color("--control-overlay-primary-background-hover"))
                    .border_color(color("--control-overlay-primary-border-hover"))
                    .text_color(color("--control-overlay-primary-text-hover"))
            })
            .active(|style| {
                style
                    .bg(color("--control-overlay-primary-background-active"))
                    .border_color(color("--control-overlay-primary-border-active"))
                    .text_color(color("--control-overlay-primary-text-active"))
            })
            .rule(motion::Rule::Button)
            .child(dc_intl::t("VVFjAC"))
            .on_click(cx.listener(move |this, _, _, cx| this.start_member_onboarding(id, cx)));
        // `explainerContainer_MLlSjX` with `transparentBackground_MLlSjX`, and `header_MLlSjX`.
        let explainer = div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(32.))
            .m(px(32.))
            .max_w(px(500.))
            .p(px(32.))
            .rounded(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .text_color(color("--text-overlay-light"))
                    // `heading-xxl/medium`: 32px, 500, line height 1.25.
                    .child(
                        div()
                            .text_size(px(32.))
                            .line_height(px(40.))
                            .font_weight(FontWeight(500.))
                            .child(dc_intl::t("CCmhpF")),
                    )
                    // `body-lg/normal`: 20px, 400, line height 1.2.
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(24.))
                            .font_weight(FontWeight(400.))
                            .child(dc_intl::t("gRAHcZ")),
                    ),
            )
            .child(button);
        let backdrop = onboarding_backdrop(splash_image);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(color("--background-base-lower"))
            .child(
                // `outerWrapping_MLlSjX` (24px margin) on `main_kgfy3D` (centred column, 80px above and below, clipped)
                // with `fullBorderWithGradient_kgfy3D` (16px corners, the gradient base colour).
                div()
                    .parity("onboarding-blocked")
                    .m(px(24.))
                    .relative()
                    .overflow_hidden()
                    .rounded(px(16.))
                    .bg(color("--bg-animated-gradient-background-not-black"))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .py(px(80.))
                    .child(backdrop)
                    .child(explainer),
            )
            .into_any_element()
    }

    /// The splash of the server's invite (`getGuildSplashURL`), asked for when missing.
    fn onboarding_splash(&self, guild: &Guild) -> Option<Arc<gpui::Image>> {
        let splash = guild.splash.as_deref().filter(|s| !s.is_empty())?;
        let key = guild_splash_key(guild.id, splash);
        let found = self.images.get(&key).cloned();
        if found.is_none()
            && let Some(url) = guild_splash_url(guild)
        {
            self.images.want(key, url);
        }
        found
    }

    /// Interactive member onboarding flow (`GuildOnboardingPage`, module 215764) over the server's splash (or the
    /// 426660 art): the cover (`W`) until its three seconds are up, then the connections (`F`), one question at a time
    /// (`er`) and the server rules (`ec`), each in a centred box (`prompt_8Ei6w_`, `container_ua4KT5`: at most 800 by
    /// 640, nine tenths of the window at most) with its buttons under it. The privacy line is drawn under the cover
    /// only.
    pub(super) fn onboarding_flow_page(
        &self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(flow) = self.onboarding_flow.as_ref() else {
            return div().into_any_element();
        };
        let Some(guild) = self.stores.guild(flow.guild_id) else {
            return div().into_any_element();
        };
        if flow.leaving {
            // `shouldShowOnboarding` is false: `em` renders nothing until it moves to the server.
            return div().flex_1().into_any_element();
        }
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let splash = self.onboarding_splash(guild);
        let has_splash = splash.is_some();
        let card = |content: AnyElement| {
            div()
                .parity("onboarding-flow")
                .w(px((vw * 0.9).min(800.)))
                .h(px((vh * 0.9).min(640.)))
                .rounded(px(12.))
                .bg(color("--modal-background"))
                .overflow_hidden()
                .child(content)
                .into_any_element()
        };
        let step = match flow.step {
            FlowStep::Cover => Some(self.onboarding_cover(guild, window)),
            FlowStep::Connections => Some(card(self.onboarding_connections_step(
                guild,
                flow.submitting,
                vw,
                cx,
            ))),
            FlowStep::Prompt(index) => self
                .onboarding_prompt_step(guild, index, flow.submitting, vw, vh, cx)
                .map(card),
            FlowStep::Rules => self
                .onboarding_rules_step(guild, flow, vw, vh, cx)
                .map(card),
        };
        let cover = flow.step == FlowStep::Cover;
        div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(color("--background-base-lower"))
            // `main_kgfy3D`, with `fullBorderWithGradient_kgfy3D` without a splash.
            .when(!has_splash, |main| {
                main.rounded(px(16.))
                    .bg(color("--bg-animated-gradient-background-not-black"))
            })
            .child(onboarding_backdrop(splash))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(step),
            )
            .when(cover, |main| main.child(self.onboarding_privacy_line(cx)))
            .into_any_element()
    }

    /// `getOnboardingPromptsForOnboarding` of 591552: the questions asked during onboarding.
    fn onboarding_flow_prompts(&self, guild: Id) -> Vec<&Prompt> {
        self.onboarding_prompts
            .guilds
            .get(&guild)
            .map(|entry| {
                entry
                    .prompts
                    .iter()
                    .filter(|prompt| prompt.in_onboarding)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `getOnboardingConnections(guild).length` of 591552.
    fn onboarding_connection_count(&self, guild: Id) -> usize {
        self.fetched
            .get(&format!("{PROMPTS}{guild}"))
            .map_or(0, |body| parse_onboarding_connections(body).len())
    }

    /// The rules step's form and its rules field, when the step is shown (`getRulesPrompt` with `L1`).
    fn onboarding_rules(&self, guild: &Guild) -> Option<(&Value, &Value)> {
        let form = self.onboarding_prompts.verification_forms.get(&guild.id)?;
        let rules = rules_field(form);
        rules_shown(guild, rules).then_some((form, rules?))
    }

    /// The connected providers the connection cards check against (`ConnectedAccountsStore.getAccount`).
    fn onboarding_connected_providers(&self) -> HashSet<String> {
        self.fetched
            .get("connections")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| c["type"].as_str().map(str::to_lowercase))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `g` of `F`: one of the server's connections is linked. Only provider accounts are known here; an application
    /// connection counts as not linked.
    fn onboarding_any_connected(&self, guild: Id) -> bool {
        let connected = self.onboarding_connected_providers();
        self.fetched
            .get(&format!("{PROMPTS}{guild}"))
            .map(parse_onboarding_connections)
            .unwrap_or_default()
            .iter()
            .any(|conn| {
                conn.connection_type == 1
                    && conn
                        .provider_id
                        .as_deref()
                        .is_some_and(|provider| connected.contains(&provider.to_lowercase()))
            })
    }

    /// `W` of 215764 in `coverContainer_gKVfTc` (640px tall, 24px each side, 12px corners) around
    /// `centerContent_gKVfTc` (a column, 12px apart): the server icon (`guildImage_gKVfTc`, 42px corners, drawn at the
    /// size the CDN serves), then `coverContent_gKVfTc` (500px at most, 24px in, centred) with "Welcome to
    /// {guildName}" (`body-lg/normal`, 16px over the next line) and "Let's customize your experience"
    /// (`heading-xxl/medium`), both `text-overlay-light`; the spinner stands in for the second line while the prompts
    /// load. `W` is always given `READY`, so `Q5ibtV` is never shown here.
    fn onboarding_cover(&self, guild: &Guild, window: &gpui::Window) -> AnyElement {
        let side = super::cdn::side_for(COVER_ICON, window.scale_factor());
        let icon = guild
            .icon
            .as_deref()
            .filter(|hash| !hash.is_empty())
            .and_then(|hash| {
                let key = format!("onboarding-cover-icon:{}:{hash}:{side}", guild.id);
                let found = self.images.get(&key).cloned();
                if found.is_none() {
                    self.images.want(key, cover_icon_url(guild.id, hash, side));
                }
                found
            });
        let loading = self.onboarding_prompts.is_loading(guild.id);
        div()
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .h(px(640.))
            .px(px(24.))
            .rounded(px(12.))
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .child(div().children(icon.map(|icon| {
                        img(icon)
                            .size(px(side as f32))
                            .rounded(px(42.))
                            .into_any_element()
                    })))
                    .child(
                        div()
                            .max_w(px(500.))
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .text_center()
                            .text_color(color("--text-overlay-light"))
                            .child(
                                div()
                                    .mb(px(16.))
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(400.))
                                    .child(dc_intl::format(
                                        "j59F/c",
                                        &[("guildName", guild.name.clone().into())],
                                    )),
                            )
                            .child(if loading {
                                div().child(super::login::wandering_cubes())
                            } else {
                                div()
                                    .text_size(px(32.))
                                    .line_height(px(40.))
                                    .font_weight(FontWeight(500.))
                                    .child(dc_intl::t("Alcl/e"))
                            }),
                    ),
            )
            .into_any_element()
    }

    /// `bottomCenterContent_kgfy3D` under the cover: 16px over the bottom, centred, "Your responses will be treated in
    /// accordance with Discord's Privacy Policy" (`heading-xs/medium`, `text-default`), the link underlined in the same
    /// colour (`privacyPolicy_kgfy3D a`).
    fn onboarding_privacy_line(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut text = String::new();
        let mut links = Vec::new();
        let mut highlights = Vec::new();
        for (run, tag) in dc_intl::format_runs("kI6UoD", &[("privacyLink", PRIVACY_URL.into())]) {
            let start = text.len();
            text.push_str(&run);
            if tag.as_deref() == Some("$link") {
                links.push(start..text.len());
                highlights.push((
                    start..text.len(),
                    gpui::HighlightStyle {
                        underline: Some(gpui::UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ));
            }
        }
        let open = cx.listener(|this, _: &usize, _, cx| this.follow_link(PRIVACY_URL, "", cx));
        div()
            .absolute()
            .bottom(px(16.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .text_center()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(color("--text-default"))
            .child(
                gpui::InteractiveText::new(
                    "onboarding-privacy",
                    gpui::StyledText::new(text).with_highlights(highlights),
                )
                .on_click(links, move |index, window, cx| open(&index, window, cx)),
            )
            .into_any_element()
    }

    /// `loadingContainer_ua4KT5`: the spinner over "Loading" (`body-md/normal`, `text-muted`), 12px apart, centred.
    fn onboarding_loading() -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(super::login::wandering_cubes())
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-muted"))
                    .child(dc_intl::t("ZTNur7")),
            )
            .into_any_element()
    }

    /// The step's primary button (`k.$`, `md`): its label, primary or secondary, the arrow after it unless it
    /// finishes, half opacity and no click while disabled.
    fn onboarding_flow_button(
        id: &'static str,
        label: String,
        primary: bool,
        arrow: bool,
        disabled: bool,
    ) -> gpui::Stateful<gpui::Div> {
        super::voice_invite::ds_button(
            id,
            label,
            if primary {
                super::voice_invite::ButtonLook::Primary
            } else {
                super::voice_invite::ButtonLook::Secondary
            },
            false,
            None,
        )
        .w_auto()
        .min_w(px(100.))
        .when(arrow, |button| {
            let tint = if primary {
                "--control-primary-text-default"
            } else {
                "--control-secondary-text-default"
            };
            button.child(super::icon("arrow_large_right", 20., tint))
        })
        // `.button_F7qvhY:disabled`: half opacity, no pointer events.
        .when(disabled, |button| button.opacity(0.5).cursor_default())
    }

    /// Back (`k.$` `secondary`, `md`, the arrow before it).
    fn onboarding_back_button(id: &'static str) -> gpui::Stateful<gpui::Div> {
        super::voice_invite::ds_button(
            id,
            dc_intl::t("13/7kX"),
            super::voice_invite::ButtonLook::Secondary,
            false,
            Some("arrow_large_left"),
        )
        .w_auto()
        .min_w(px(100.))
    }

    /// `navButtons_8Ei6w_`: on `--background-base-lower` with the box's bottom corners, 20px in, Back at the start
    /// (`leftButtons_8Ei6w_`) and the help line (`helpText_8Ei6w_`: `body-xs/normal`, `text-muted`, 300px at most,
    /// 12px after the start, at the end) before the primary button (`rightButtons_8Ei6w_`), 16px apart.
    fn onboarding_nav(
        back: Option<AnyElement>,
        help: impl IntoElement,
        next: AnyElement,
    ) -> AnyElement {
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .p(px(20.))
            .rounded_b(px(12.))
            .bg(color("--background-base-lower"))
            .child(div().flex().items_center().gap(px(16.)).children(back))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .ml(px(12.))
                            .max_w(px(300.))
                            .text_right()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(help),
                    )
                    .child(next),
            )
            .into_any_element()
    }

    /// The connections (`F` of 215764, CSS `579235`): "Connect your account" (`heading-xl/semibold`, 8px margin and an
    /// 8px gap over the description) and its description (`body-md/normal`, `text-muted`), 24px over the cards (8px
    /// apart, in a scroller with 8px at its end); 80px under the top, `clamp(16px, 10vw, 100px)` each side, 40px over
    /// the footer (`footer_ua4KT5`: `--background-base-lower`, 20px in) with Skip, Next or Finish at its end.
    fn onboarding_connections_step(
        &self,
        guild: &Guild,
        submitting: bool,
        vw: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.onboarding_prompts.is_loading(guild.id) {
            return Self::onboarding_loading();
        }
        let prompts = self.onboarding_flow_prompts(guild.id).len();
        let rules = self.onboarding_rules(guild).is_some();
        let last = prompts == 0 && !rules;
        let connected = self.onboarding_any_connected(guild.id);
        let label = if !connected {
            dc_intl::t("5Wxrcd").to_owned()
        } else if last {
            format!("{} \u{1F389}", dc_intl::t("8SuVoE"))
        } else {
            dc_intl::t("PDTjLN").to_owned()
        };
        let next = Self::onboarding_flow_button(
            "onboarding-flow-connections-next",
            label,
            connected,
            !last,
            submitting,
        )
        .when(!submitting, |button| {
            button.on_click(cx.listener(move |this, _, _, cx| {
                match connections_next(prompts, rules) {
                    Some(step) => this.onboarding_set_step(step, cx),
                    None => this.send_onboarding_completion(cx),
                }
            }))
        });
        let cards = self
            .onboarding_connection_cards(guild.id, cx)
            .unwrap_or_default();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .pt(px(80.))
                    .px(px(clamp_share(vw, 0.10, 16., 100.)))
                    .pb(px(40.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .mb(px(24.))
                            .child(
                                div()
                                    .mb(px(8.))
                                    .text_size(px(24.))
                                    .line_height(px(30.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("eDVMrA")),
                            )
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .text_color(color("--text-muted"))
                                    .child(dc_intl::t("BozOXu")),
                            ),
                    )
                    .child(
                        div()
                            .id("onboarding-flow-connections")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .pr(px(8.))
                            .child(div().flex().flex_col().gap(px(8.)).children(cards)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(20.))
                    .rounded_b(px(12.))
                    .bg(color("--background-base-lower"))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div())
                            .child(div().flex().gap(px(12.)).child(next)),
                    ),
            )
            .into_any_element()
    }

    /// One question (`er` of 215764): "Question {n} of {count}" (`body-sm/medium`, `text-muted`), Required after a
    /// dot (`headerSeparator_8Ei6w_`, `text-brand`), the title (`title_8Ei6w_`, `heading-xl/semibold`) and the options
    /// two by two (`promptOptions_8Ei6w_`) in the scroller (`scrollerContent_8Ei6w_`), the buttons under it.
    /// A DROPDOWN question (`el`) has the same header, title and buttons with the combobox of module 839447 in place
    /// of the options.
    fn onboarding_prompt_step(
        &self,
        guild: &Guild,
        index: usize,
        submitting: bool,
        vw: f32,
        vh: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let guild_id = guild.id;
        let Some(entry) = self.onboarding_prompts.guilds.get(&guild_id) else {
            return Some(Self::onboarding_loading());
        };
        let prompts = self.onboarding_flow_prompts(guild_id);
        let prompt = *prompts.get(index)?;
        let total = prompts.len();
        let connections = self.onboarding_connection_count(guild_id);
        let rules = self.onboarding_rules(guild).is_some();
        let last = prompt_is_last(index, total, rules);
        let answered = entry.responses_for_prompt(prompt.id);
        let unanswered = answered.is_empty();
        let blocked = unanswered && prompt.required;
        let prompt_id = prompt.id;
        let options: AnyElement = if prompt.kind == super::onboarding_prompts::DROPDOWN {
            self.onboarding_question_dropdown(
                format!("onboarding-flow-dropdown:{prompt_id}"),
                prompt,
                &answered,
                false,
                Rc::new(move |this, option, selected, cx| {
                    this.onboarding_prompts
                        .select_option(guild_id, prompt_id, option, selected);
                    cx.notify();
                }),
                cx,
            )
        } else {
            let rows = prompt.options.len().div_ceil(2).max(1) as u16;
            let mut grid = div()
                .grid()
                .grid_cols(2)
                .grid_rows(rows)
                .gap(px(12.))
                .mb(px(24.));
            for option in &prompt.options {
                let option_id = option.id;
                grid = grid.child(self.onboarding_option_button(
                    option,
                    answered.contains(&option.id),
                    false,
                    move |this, selected, cx| {
                        this.onboarding_prompts
                            .select_option(guild_id, prompt_id, option_id, selected);
                        cx.notify();
                    },
                    cx,
                ));
            }
            grid.into_any_element()
        };
        let help = self.onboarding_flow_help(guild, prompt, &answered);
        let header = div()
            .flex()
            .items_center()
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-muted"))
                    .child(dc_intl::format(
                        "isV0NW",
                        &[
                            ("currentQuestion", dc_intl::Arg::Num((index + 1) as f64)),
                            ("questionCount", dc_intl::Arg::Num(total as f64)),
                        ],
                    )),
            )
            .when(prompt.required, |row| {
                // `headerSeparator_8Ei6w_`, then Required in `--text-brand`.
                row.child(
                    div()
                        .flex_none()
                        .self_center()
                        .size(px(4.))
                        .mx(px(8.))
                        .rounded(px(4.))
                        .bg(color("--border-subtle")),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-brand"))
                        .child(dc_intl::t("Ur8Vrt")),
                )
            });
        let scroller = div()
            .id("onboarding-flow-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .pt(px(clamp_share(vh, 0.08, 24., 80.)))
            .px(px(clamp_share(vw, 0.10, 24., 100.)))
            .pb(px(clamp_share(vh, 0.05, 16., 40.)))
            .child(header)
            .child(
                div()
                    .mt(px(8.))
                    .mb(px(24.))
                    .text_size(px(24.))
                    .line_height(px(30.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(prompt.title.clone()),
            )
            .child(options);
        let back = prompt_has_back(index, connections).then(|| {
            Self::onboarding_back_button("onboarding-flow-back")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding_set_step(prompt_back(index, connections), cx);
                }))
                .into_any_element()
        });
        let (label, primary) = flow_next_label(last, unanswered);
        let next = Self::onboarding_flow_button(
            "onboarding-flow-next",
            label,
            primary,
            !last,
            blocked || submitting,
        )
        .when(!blocked && !submitting, |button| {
            button.on_click(cx.listener(move |this, _, _, cx| {
                if last {
                    this.submit_onboarding_responses(cx);
                } else if let Some(step) = prompt_next(index, total, rules) {
                    this.onboarding_set_step(step, cx);
                }
            }))
        });
        let next: AnyElement = if blocked {
            self.with_tip(
                "onboarding-flow-required",
                super::tooltip::Tip::text(dc_intl::t("dA1dSf"), super::tooltip::Side::Top),
                next,
                cx,
            )
            .into_any_element()
        } else {
            next.into_any_element()
        };
        Some(
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .child(scroller)
                .child(Self::onboarding_nav(back, help, next))
                .into_any_element(),
        )
    }

    /// The server rules (`ec` of 215764): "One last step!" (`body-sm/medium`, `text-muted`) over "Read & Agree to
    /// Server Rules" (`heading-xl/semibold`), then the numbered rules in `termsFieldBody_8Ei6w_` (on
    /// `--background-base-lower`, 12px corners, 32px under the heading, 16px each side): a `termsRow_8Ei6w_` per rule
    /// (16px above and below, the number in `text-muted` 8px from the rule, `body-sm/normal`, a `--border-subtle` line
    /// under every row but the last). The fade of `overlay_8Ei6w_` covers the 80px over the buttons. Finish waits for
    /// the rules to have been agreed before or for their last row to come into view.
    fn onboarding_rules_step(
        &self,
        guild: &Guild,
        flow: &OnboardingFlow,
        vw: f32,
        vh: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, rules) = self.onboarding_rules(guild)?;
        let values: Vec<&str> = rules["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let read = flow.rules_read;
        let count = values.len();
        let weak = cx.entity().downgrade();
        let scroll = flow.rules_scroll.clone();
        let rows = values.into_iter().enumerate().map(|(at, text)| {
            let last = at + 1 == count;
            div()
                .relative()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(8.))
                .py(px(16.))
                .when(!last, |row| {
                    row.border_b_1().border_color(color("--border-subtle"))
                })
                .child(
                    div()
                        .flex_none()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-muted"))
                        .child(format!("{}.", at + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .pl(px(8.))
                        .child(crate::inline::inline(
                            super::first_spans(text)
                                .iter()
                                .map(|span| {
                                    self.piece(span, super::hsla("--text-default"), 14., 400., 14.)
                                })
                                .collect(),
                            px(18.),
                        )),
                )
                // The `IntersectionObserver` on the last row (threshold 0, the box as its root): any part of it in the
                // scroller's view counts as read.
                .when(last && !read, |row| {
                    let weak = weak.clone();
                    let scroll = scroll.clone();
                    row.child(
                        gpui::canvas(
                            move |bounds, _, cx| {
                                let view = scroll.bounds();
                                if bounds.top() < view.bottom() && bounds.bottom() > view.top() {
                                    cx.defer(move |cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            if let Some(flow) = this.onboarding_flow.as_mut() {
                                                flow.rules_read = true;
                                            }
                                            cx.notify();
                                        });
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
        });
        let scroller = div()
            .id("onboarding-flow-rules")
            .track_scroll(&flow.rules_scroll)
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .pt(px(clamp_share(vh, 0.08, 24., 80.)))
            .px(px(clamp_share(vw, 0.10, 24., 100.)))
            .pb(px(clamp_share(vh, 0.05, 16., 40.)))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-muted"))
                    .child(dc_intl::t("b1JC+l")),
            )
            .child(
                div()
                    .text_size(px(24.))
                    .line_height(px(30.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::t("prJqwT")),
            )
            .child(
                div()
                    .mt(px(32.))
                    .px(px(16.))
                    .rounded(px(12.))
                    .bg(color("--background-base-lower"))
                    .children(rows),
            );
        let fade: Hsla = color("--modal-background").into();
        let overlay = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(78.))
            .h(px(80.))
            .bg(linear_gradient(
                0.,
                linear_color_stop(fade, 0.),
                linear_color_stop(Hsla { a: 0., ..fade }, 1.),
            ));
        let back = rules_back(
            self.onboarding_flow_prompts(guild.id).len(),
            self.onboarding_connection_count(guild.id),
        )
        .map(|step| {
            Self::onboarding_back_button("onboarding-flow-rules-back")
                .on_click(cx.listener(move |this, _, _, cx| this.onboarding_set_step(step, cx)))
                .into_any_element()
        });
        let help = if read {
            dc_intl::t("arAe3I")
        } else {
            dc_intl::t("D0CVAc")
        };
        let disabled = !read || flow.submitting;
        let finish = Self::onboarding_flow_button(
            "onboarding-flow-rules-finish",
            format!("{} \u{1F389}", dc_intl::t("8SuVoE")),
            true,
            false,
            disabled,
        )
        .when(!disabled, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.submit_onboarding_rules(cx)))
        });
        Some(
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .child(scroller)
                .child(overlay)
                .child(Self::onboarding_nav(back, help, finish.into_any_element()))
                .into_any_element(),
        )
    }

    /// The help line of a flow question (`A` of module 218785, items in `--interactive-text-active`).
    fn onboarding_flow_help(
        &self,
        guild: &Guild,
        prompt: &Prompt,
        answered: &[Id],
    ) -> gpui::StyledText {
        let mut text = String::new();
        let mut highlights = Vec::new();
        for (run, item) in self.onboarding_flow_help_runs(guild, prompt, answered) {
            let start = text.len();
            text.push_str(&run);
            if item {
                highlights.push((
                    start..text.len(),
                    gpui::HighlightStyle {
                        color: Some(color("--interactive-text-active").into()),
                        ..Default::default()
                    },
                ));
            }
        }
        gpui::StyledText::new(text).with_highlights(highlights)
    }

    /// `J` of 215764 (`setUserOnboardingStep`). Entering a question fetches the server's join form when it gates new
    /// members without review (the effect of `ea`); entering the rules starts them agreed when the form says so
    /// (`useState(u?.response ?? !1)`).
    fn onboarding_set_step(&mut self, step: FlowStep, cx: &mut Context<Self>) {
        let Some(flow) = self.onboarding_flow.as_mut() else {
            return;
        };
        flow.step = step;
        let guild = flow.guild_id;
        self.drop_combobox();
        match step {
            FlowStep::Prompt(_) => {
                if self.stores.guild(guild).is_some_and(fetches_form) {
                    let invite = self.onboarding_prompts.invite_keys.get(&guild);
                    let _ = self
                        .requests
                        .send(form_request(guild, invite.map(String::as_str)));
                }
            }
            FlowStep::Rules => {
                let agreed = self
                    .onboarding_prompts
                    .verification_forms
                    .get(&guild)
                    .and_then(rules_field)
                    .and_then(|rules| rules["response"].as_bool())
                    .unwrap_or(false);
                if let Some(flow) = self.onboarding_flow.as_mut() {
                    flow.rules_read = agreed;
                }
            }
            FlowStep::Cover | FlowStep::Connections => {}
        }
        cx.notify();
    }

    /// The cover's three seconds (`W` of 215764), counted once the prompts are in: 197463 opens the page only after
    /// fetching them, and the cover starts its timer on mount.
    pub(super) fn onboarding_cover_wait(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.onboarding_flow.as_mut() else {
            return;
        };
        if flow.step != FlowStep::Cover
            || flow.cover_timer
            || !self.onboarding_prompts.guilds.contains_key(&flow.guild_id)
        {
            return;
        }
        flow.cover_timer = true;
        let guild = flow.guild_id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COVER_WAIT).await;
            let _ = this.update(cx, |this, cx| this.onboarding_cover_start(guild, cx));
        })
        .detach();
    }

    /// `ee` of 215764 once the cover's time is up.
    fn onboarding_cover_start(&mut self, guild: Id, cx: &mut Context<Self>) {
        if !self
            .onboarding_flow
            .as_ref()
            .is_some_and(|flow| flow.guild_id == guild && flow.step == FlowStep::Cover)
        {
            return;
        }
        let entry = self.onboarding_prompts.guilds.get(&guild);
        let next = cover_next(
            entry.is_some(),
            entry.is_some_and(|entry| entry.enabled),
            self.onboarding_flow_prompts(guild).len(),
            self.onboarding_connection_count(guild),
        );
        match next {
            Some(step) => self.onboarding_set_step(step, cx),
            None => self.send_onboarding_completion(cx),
        }
    }

    /// Finish on the last question: `completeOnboarding`, once.
    fn submit_onboarding_responses(&mut self, cx: &mut Context<Self>) {
        if self
            .onboarding_flow
            .as_ref()
            .is_none_or(|flow| flow.submitting)
        {
            return;
        }
        self.send_onboarding_completion(cx);
    }

    /// `completeOnboarding` (669953): every answer, sent once at the end.
    fn send_onboarding_completion(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.onboarding_flow.as_mut() else {
            return;
        };
        flow.submitting = true;
        let guild_id = flow.guild_id;
        let payload = self
            .onboarding_prompts
            .guilds
            .get(&guild_id)
            .map(|entry| entry.responses_body(true, chrono::Utc::now().timestamp_millis()))
            .unwrap_or_else(|| {
                json!({
                    "onboarding_responses": [],
                    "onboarding_prompts_seen": {},
                    "onboarding_responses_seen": {},
                })
            });
        let _ = self.requests.send(completion_request(guild_id, payload));
        cx.notify();
    }

    /// Finish on the rules (`_` of `ec`): the rules field with the answer, then onboarding is completed.
    fn submit_onboarding_rules(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.onboarding_flow.as_ref() else {
            return;
        };
        if flow.submitting {
            return;
        }
        let guild = flow.guild_id;
        let read = flow.rules_read;
        let Some(form) = self.onboarding_prompts.verification_forms.get(&guild) else {
            return;
        };
        let Some(rules) = rules_field(form) else {
            return;
        };
        let request = rules_request(guild, form, rules, read);
        if let Some(flow) = self.onboarding_flow.as_mut() {
            flow.submitting = true;
        }
        let _ = self.requests.send(request);
        cx.notify();
    }

    /// The answer to the rules: the join request goes to `UserGuildJoinRequestStore`, a 429 closes the context menu
    /// and shows module 408213's alert, and whatever it is (`try { await submitVerificationForm(...) } catch {}`),
    /// onboarding is completed.
    pub(super) fn onboarding_rules_answered(
        &mut self,
        rest: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) {
        let Ok(guild) = rest.parse::<Id>() else {
            return;
        };
        match rules_answer(report) {
            RulesAnswer::Request(request) => self.stores.dispatch(
                "USER_GUILD_JOIN_REQUEST_UPDATE",
                &json!({ "guildId": guild.to_string(), "request": request }),
            ),
            RulesAnswer::TooMany => {
                self.close_context_menu(cx);
                self.chat_extra.alert = Some(super::chat_notices::Alert::show(
                    "guild-applications-rate-limited",
                    dc_intl::t("MmIrpf"),
                    Some(dc_intl::t("yjpDQ3").to_owned()),
                    None,
                    Some(dc_intl::t("XNGT1O").to_owned()),
                    super::chat_notices::Then::Close,
                ));
            }
            RulesAnswer::Failed => {}
        }
        if self
            .onboarding_flow
            .as_ref()
            .is_some_and(|flow| flow.guild_id == guild)
        {
            self.send_onboarding_completion(cx);
        }
    }

    /// The join form's answer: `MEMBER_VERIFICATION_FORM_UPDATE` or `MEMBER_VERIFICATION_FORM_FETCH_FAIL`.
    pub(super) fn onboarding_form_answered(
        &mut self,
        rest: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) {
        let Ok(guild) = rest.parse::<Id>() else {
            return;
        };
        let fetched = (report["ok"].as_bool() == Some(true)).then(|| &report["body"]);
        let forms = &mut self.onboarding_prompts.verification_forms;
        let form = merged_form(forms.get(&guild), fetched);
        forms.insert(guild, form);
        cx.notify();
    }

    /// Handles the response from `POST /guilds/{guild}/onboarding-responses`.
    pub(super) fn onboarding_submit_answered(
        &mut self,
        rest: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        let Ok(guild_id) = rest.parse::<Id>() else {
            return;
        };
        let ok = body.get("ok").and_then(Value::as_bool).unwrap_or(false);
        if ok {
            if let Some(saved) = body.get("body").filter(|saved| saved.is_object()) {
                self.onboarding_prompts.saved(guild_id, saved);
            }
            if let Some(guild) = self.stores.guilds.iter_mut().find(|g| g.id == guild_id) {
                guild.my_flags |= COMPLETED_ONBOARDING;
            }
            let return_channel = self
                .onboarding_flow
                .take()
                .and_then(|flow| flow.return_channel_id);
            if let Some(channel) = return_channel {
                self.select(guild_id, Some(channel));
            }
        }
        // A failed POST is only reported (`captureException`): the steps keep their buttons disabled, as nothing sets
        // their `isSubmitting` back.
        cx.notify();
    }

    /// `GUILD_ONBOARDING_PROMPTS_FETCH_FAILURE`: the status is `not_applicable`, so `em` draws nothing and a second
    /// later moves to the server (`transitionTo(CHANNEL(guild))`).
    pub(super) fn onboarding_prompts_failed(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(guild) = key
            .strip_prefix(PROMPTS)
            .and_then(|id| id.parse::<Id>().ok())
        else {
            return;
        };
        self.onboarding_prompts.fetch_failed(guild);
        let Some(flow) = self
            .onboarding_flow
            .as_mut()
            .filter(|flow| flow.guild_id == guild && !flow.leaving)
        else {
            return;
        };
        flow.leaving = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVE_WAIT).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .onboarding_flow
                    .as_ref()
                    .is_some_and(|flow| flow.guild_id == guild && flow.leaving)
                {
                    this.onboarding_flow = None;
                    this.select(guild, None);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `InviteStore` (299091) on a resolved invite: the server's invite key, sent with `fetchVerificationForm`.
    pub(super) fn onboarding_invite_seen(&mut self, key: &str, invite: &Value) {
        if let Some(guild) = invite_guild(invite) {
            self.onboarding_prompts
                .invite_keys
                .insert(guild, key.to_owned());
        }
    }

    /// `INVITE_ACCEPT_SUCCESS`: the invite's key, and its join form when it carries one (60175).
    pub(super) fn onboarding_invite_accepted(&mut self, key: &str, invite: &Value) {
        self.onboarding_invite_seen(key, invite);
        if let Some((guild, form)) = accepted_form(invite) {
            self.onboarding_prompts
                .verification_forms
                .insert(guild, form);
        }
    }

    /// The Guild Onboarding Connection Cards (`528275.A`, `card_yId8-H`) of a server, when it has any.
    pub(super) fn onboarding_connection_cards(
        &self,
        guild_id: Id,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let key = format!("{PROMPTS}{guild_id}");
        let connections = parse_onboarding_connections(self.fetched.get(&key)?);
        if connections.is_empty() {
            return None;
        }
        let connected_providers: HashSet<String> = self
            .fetched
            .get("connections")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| c["type"].as_str().map(str::to_lowercase))
                    .collect()
            })
            .unwrap_or_default();

        let cards: Vec<AnyElement> = connections
            .iter()
            .enumerate()
            .map(|(i, conn)| {
                let (title, description) = onboarding_connection_copy(conn);
                let is_connected = conn
                    .provider_id
                    .as_deref()
                    .is_some_and(|p| connected_providers.contains(&p.to_lowercase()));
                let provider_for_click = conn.provider_id.clone();
                let app_for_click = conn.application_id.clone();
                let badge_letter = title
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                let right: AnyElement = if is_connected {
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(super::icon("circle_check", 16., "--status-positive"))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--status-positive"))
                                .child(dc_intl::t("LV+CXH")),
                        )
                        .into_any_element()
                } else {
                    div()
                        .id(gpui::SharedString::from(format!(
                            "onboarding-conn-connect-{i}"
                        )))
                        .flex_none()
                        .h(px(32.))
                        .px(px(14.))
                        .rounded(px(6.))
                        .bg(color("--control-primary-background-default"))
                        .hover(|s| s.bg(color("--control-primary-background-hover")))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--white"))
                        .child(dc_intl::t("S0W8Z5"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(provider) = provider_for_click.as_deref() {
                                let _ = this.requests.send(crate::net::Request::Rest {
                                    key: Some(format!("connection-authorize:{provider}")),
                                    method: reqwest::Method::GET,
                                    route: format!("/connections/{provider}/authorize"),
                                    body: None,
                                });
                            } else if let Some(app_id) = app_for_click.as_deref() {
                                cx.open_url(&format!(
                                    "https://discord.com/oauth2/authorize?client_id={app_id}"
                                ));
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                };
                div()
                    .id(gpui::SharedString::from(format!("onboarding-conn-{i}")))
                    .p(px(14.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(40.))
                                    .rounded(px(10.))
                                    .bg(color("--background-base-lowest"))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(badge_letter),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .line_height(px(20.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .truncate()
                                            .child(title),
                                    )
                                    .when(!description.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(px(18.))
                                                .text_color(color("--text-muted"))
                                                .child(description),
                                        )
                                    }),
                            ),
                    )
                    .child(right)
                    .into_any_element()
            })
            .collect();
        Some(cards)
    }

    /// Capture helper: seeds onboarding connections (`528275`) and opens the member onboarding page.
    #[cfg(feature = "capture")]
    pub(crate) fn script_onboarding_connections(&mut self, cx: &mut Context<Self>) -> String {
        let Some(guild_id) = self
            .guild
            .or_else(|| self.stores.guilds.first().map(|g| g.id))
        else {
            return "onboarding-connections: no guild".to_owned();
        };
        let key = format!("{PROMPTS}{guild_id}");
        self.fetched.insert(
            key.clone(),
            json!({
                "enabled": true,
                "prompts": [
                    {
                        "id": "9001",
                        "title": "Pick your favorite games & interests",
                        "in_onboarding": true,
                        "single_select": false,
                        "required": false,
                        "options": [
                            { "id": "9011", "title": "Valorant", "description": "Match alerts & squads" },
                            { "id": "9012", "title": "Creative Art", "description": "Weekly showcases" }
                        ]
                    }
                ],
                "connections": [
                    { "connection_type": 1, "provider_id": "twitch", "description": "" },
                    { "connection_type": 1, "provider_id": "youtube", "description": "" },
                    { "connection_type": 0, "application_id": "Riot Games Verify", "description": "Verify your Riot account for ranked channels." }
                ]
            }),
        );
        self.fetched.insert(
            "connections".to_owned(),
            json!([{ "type": "twitch", "name": "lorean" }]),
        );
        self.onboarding_prompts_fetched(&key);
        // Straight to the connections step: the cover would move on (or complete onboarding) by itself.
        self.onboarding_flow = Some(OnboardingFlow::new(
            guild_id,
            self.channel,
            FlowStep::Connections,
        ));
        cx.notify();
        format!("onboarding-connections: opened for guild {guild_id}")
    }

    /// Capture harness: `onboarding-flow [cover|connections|prompt|dropdown|dropdown-open|rules]` opens the member
    /// onboarding flow of the open server on that step, over prompts (one MULTIPLE_CHOICE, one DROPDOWN),
    /// connections and rules held in memory. The cover's wait is not started and nothing is sent; `dropdown-open`
    /// picks one answer and opens the combobox's list.
    #[cfg(feature = "capture")]
    pub(crate) fn script_onboarding_flow(
        &mut self,
        arg: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> String {
        let Some(guild) = self.guild else {
            return "onboarding-flow: no server open".to_owned();
        };
        let key = format!("{PROMPTS}{guild}");
        self.fetched.insert(
            key.clone(),
            json!({
                "enabled": true,
                "prompts": [
                    {
                        "id": "9001",
                        "type": 0,
                        "title": "What brings you here?",
                        "single_select": false,
                        "required": true,
                        "in_onboarding": true,
                        "options": [
                            { "id": "90011", "title": "Chat & hang out", "description": "General text & voice channels", "emoji": { "name": "💬" } },
                            { "id": "90012", "title": "Updates & announcements", "description": "Release news and changelogs", "emoji": { "name": "📢" } }
                        ]
                    },
                    {
                        "id": "9002",
                        "type": 1,
                        "title": "Which games do you play?",
                        "single_select": false,
                        "required": false,
                        "in_onboarding": true,
                        "options": [
                            { "id": "90021", "title": "Valorant", "description": "", "emoji": { "name": "🎯" } },
                            { "id": "90022", "title": "Minecraft", "description": "", "emoji": { "name": "⛏️" } },
                            { "id": "90023", "title": "Rocket League", "description": "" },
                            { "id": "90024", "title": "Stardew Valley", "description": "" },
                            { "id": "90025", "title": "Elden Ring", "description": "" },
                            { "id": "90026", "title": "Tetris", "description": "" }
                        ]
                    }
                ],
                "connections": [
                    { "connection_type": 1, "provider_id": "twitch", "description": "" },
                    { "connection_type": 1, "provider_id": "youtube", "description": "" }
                ]
            }),
        );
        self.fetched.insert(
            "connections".to_owned(),
            json!([{ "type": "twitch", "name": "fixture" }]),
        );
        self.onboarding_prompts_fetched(&key);
        self.onboarding_prompts.verification_forms.insert(
            guild,
            json!({
                "version": "1",
                "description": "",
                "form_fields": [{
                    "field_type": "TERMS",
                    "label": "Read and agree to the server rules",
                    "required": true,
                    "values": ["Be respectful.", "No spam or self-promotion.", "Keep channels on topic."]
                }]
            }),
        );
        let step = match arg {
            "cover" => FlowStep::Cover,
            "connections" => FlowStep::Connections,
            "dropdown" | "dropdown-open" => FlowStep::Prompt(1),
            "rules" => FlowStep::Rules,
            _ => FlowStep::Prompt(0),
        };
        self.drop_combobox();
        self.onboarding_flow = Some(OnboardingFlow::new(guild, self.channel, step));
        if arg == "dropdown-open" {
            self.onboarding_prompts.select_option(guild, 9002, 90022, true);
            self.combobox_focus(&"onboarding-flow-dropdown:9002".into(), window, cx);
        }
        cx.notify();
        format!("onboarding-flow: {arg} for guild {guild}")
    }

    /// Start Onboarding (140354 `f`): `sy` of 817818 marks the start in the client's store, then 197463 fetches the
    /// prompts (`h9`) and opens `GuildOnboardingPage` (`215764`) on its cover.
    fn start_member_onboarding(&mut self, guild: Id, cx: &mut Context<Self>) {
        if let Some(known) = self.stores.guilds.iter_mut().find(|g| g.id == guild) {
            known.my_flags |= STARTED_ONBOARDING;
        }
        self.fetch_onboarding_prompts(guild);
        self.onboarding_flow = Some(OnboardingFlow::new(guild, self.channel, FlowStep::Cover));
        self.onboarding_cover_wait(cx);
        cx.notify();
    }

    /// Capture harness: `onboarding-blocked` puts the open server in the blocked state, in memory only (the feature,
    /// STARTED without COMPLETED, joined now). Seeds sample prompts if none are fetched so Start Onboarding can also
    /// be exercised offline. Nothing is sent.
    #[cfg(feature = "capture")]
    pub(crate) fn script_onboarding_blocked(&mut self) -> String {
        let now = chrono::Utc::now().to_rfc3339();
        let Some(guild) = self.guild else {
            return "onboarding-blocked: no server open".to_owned();
        };
        if let Some(known) = self
            .stores
            .guilds
            .iter_mut()
            .find(|known| known.id == guild)
        {
            if !known
                .features
                .iter()
                .any(|feature| feature == "GUILD_ONBOARDING")
            {
                known.features.push("GUILD_ONBOARDING".to_owned());
            }
            known.my_flags = (known.my_flags | STARTED_ONBOARDING) & !COMPLETED_ONBOARDING;
            known.joined_at = now;
        }
        let key = format!("{PROMPTS}{guild}");
        self.fetched.entry(key.clone()).or_insert_with(|| {
            json!({
                "enabled": true,
                "prompts": [
                    {
                        "id": "9001",
                        "title": "What brings you here?",
                        "single_select": false,
                        "required": true,
                        "in_onboarding": true,
                        "options": [
                            { "id": "90011", "title": "Chat & hang out", "description": "General text & voice channels", "emoji": { "name": "💬" } },
                            { "id": "90012", "title": "Updates & announcements", "description": "Release news and changelogs", "emoji": { "name": "📢" } }
                        ]
                    }
                ]
            })
        });
        self.onboarding_prompts_fetched(&key);
        format!(
            "onboarding-blocked: guild={guild} channel={:?} shown={}",
            self.channel,
            self.onboarding_blocked()
        )
    }
}

/// Module 164048 (`386784.A`): `GET /guilds/{guildId}/roles/member-counts`.
#[allow(dead_code)]
pub(crate) fn fetch_role_member_counts_request(guild_id: Id) -> crate::net::Request {
    crate::net::Request::Fetch {
        key: format!("guild-role-member-counts:{guild_id}"),
        route: format!("/guilds/{guild_id}/roles/member-counts"),
    }
}

/// Module 164048: returns the maximum member count across an onboarding option's `roleIds` (0 if empty).
#[allow(dead_code)]
pub(crate) fn max_role_member_count(role_ids: &[Id], counts: &HashMap<Id, u32>) -> u32 {
    role_ids
        .iter()
        .filter_map(|id| counts.get(id).copied())
        .max()
        .unwrap_or(0)
}

/// Module 164048 (`EgKsZA`): `"**+{memberCount}** people in common"` plain text for the 3s pill.
#[allow(dead_code)]
pub(crate) fn format_common_member_count(member_count: u32) -> String {
    dc_intl::format(
        "EgKsZA",
        &[("memberCount", dc_intl::Arg::Num(f64::from(member_count)))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guild(features: &[&str], flags: u64, joined_at: &str) -> Guild {
        Guild {
            features: features
                .iter()
                .map(|feature| (*feature).to_owned())
                .collect(),
            my_flags: flags,
            joined_at: joined_at.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn blocked_needs_the_feature_a_late_join_and_started_without_completed() {
        let late = "2026-11-01T00:00:00+00:00";
        assert!(blocked(&guild(&["GUILD_ONBOARDING"], 8, late)));
        // Other flag bits do not matter.
        assert!(blocked(&guild(
            &["COMMUNITY", "GUILD_ONBOARDING"],
            8 | 1 | 32,
            late
        )));
        // Completed (10 = started + completed), only completed, never started.
        assert!(!blocked(&guild(&["GUILD_ONBOARDING"], 10, late)));
        assert!(!blocked(&guild(&["GUILD_ONBOARDING"], 2, late)));
        assert!(!blocked(&guild(&["GUILD_ONBOARDING"], 0, late)));
        // No onboarding on the server.
        assert!(!blocked(&guild(&["COMMUNITY"], 8, late)));
        // No join date (a lurker) or one that does not parse.
        assert!(!blocked(&guild(&["GUILD_ONBOARDING"], 8, "")));
        assert!(!blocked(&guild(&["GUILD_ONBOARDING"], 8, "soon")));
    }

    #[test]
    fn the_cutoff_instant_is_blocked_and_a_moment_before_is_not() {
        assert_eq!(
            chrono::DateTime::parse_from_rfc3339("2023-04-26T06:00:00Z")
                .unwrap()
                .timestamp_millis(),
            CUTOFF_MS
        );
        assert!(blocked(&guild(
            &["GUILD_ONBOARDING"],
            8,
            "2023-04-26T06:00:00Z"
        )));
        assert!(!blocked(&guild(
            &["GUILD_ONBOARDING"],
            8,
            "2023-04-26T05:59:59.999Z"
        )));
        assert!(!blocked(&guild(
            &["GUILD_ONBOARDING"],
            8,
            "2020-01-01T00:00:00+00:00"
        )));
    }

    #[test]
    fn the_fallback_art_parses() {
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        assert!(renderer.parse_svg(FALLBACK_SVG.as_bytes()).is_ok());
    }

    #[test]
    fn flow_buttons_and_paddings_follow_215764() {
        const { assert!(SHOW_BLOCKED_PAGE) };
        let finish = format!("{} \u{1F389}", dc_intl::t("8SuVoE"));
        assert_eq!(flow_next_label(true, false), (finish.clone(), true));
        assert_eq!(flow_next_label(true, true), (finish, false));
        assert_eq!(
            flow_next_label(false, true),
            (dc_intl::t("5Wxrcd").to_owned(), false)
        );
        assert_eq!(
            flow_next_label(false, false),
            (dc_intl::t("PDTjLN").to_owned(), true)
        );
        // `clamp(24px, 8vh, 80px)` and friends.
        assert_eq!(clamp_share(200., 0.08, 24., 80.), 24.);
        assert_eq!(clamp_share(800., 0.08, 24., 80.), 64.);
        assert_eq!(clamp_share(2000., 0.10, 24., 100.), 100.);
        let g = Guild {
            id: 42,
            splash: Some("abc123".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            guild_splash_url(&g).as_deref(),
            Some("https://cdn.discordapp.com/splashes/42/abc123.png?size=2048")
        );
    }

    #[test]
    fn the_steps_follow_215764() {
        // `ee`: the connections first, else the first question; with nothing to show onboarding is completed.
        assert_eq!(cover_next(true, true, 2, 1), Some(FlowStep::Connections));
        assert_eq!(cover_next(true, true, 2, 0), Some(FlowStep::Prompt(0)));
        assert_eq!(cover_next(true, true, 0, 1), Some(FlowStep::Connections));
        assert_eq!(cover_next(true, true, 0, 0), None);
        assert_eq!(cover_next(true, false, 2, 1), None);
        assert_eq!(cover_next(false, true, 2, 1), None);
        // The connections' `onComplete`.
        assert_eq!(connections_next(3, true), Some(FlowStep::Prompt(0)));
        assert_eq!(connections_next(0, true), Some(FlowStep::Rules));
        assert_eq!(connections_next(0, false), None);
        // `_`, `lastPrompt`, `s>0||o` and `b` of the questions.
        assert_eq!(prompt_next(0, 2, false), Some(FlowStep::Prompt(1)));
        assert_eq!(prompt_next(1, 2, true), Some(FlowStep::Rules));
        assert_eq!(prompt_next(1, 2, false), None);
        assert!(prompt_is_last(1, 2, false));
        assert!(!prompt_is_last(1, 2, true));
        assert!(!prompt_is_last(0, 2, false));
        assert!(!prompt_has_back(0, 0));
        assert!(prompt_has_back(0, 1));
        assert!(prompt_has_back(1, 0));
        assert_eq!(prompt_back(0, 1), FlowStep::Connections);
        assert_eq!(prompt_back(2, 1), FlowStep::Prompt(1));
        assert_eq!(prompt_back(0, 0), FlowStep::Prompt(0));
        // `previousPromptIndex` of the rules: no Back after the cover.
        assert_eq!(rules_back(3, 1), Some(FlowStep::Prompt(2)));
        assert_eq!(rules_back(0, 1), Some(FlowStep::Connections));
        assert_eq!(rules_back(0, 0), None);
    }

    #[test]
    fn the_rules_step_needs_a_terms_field_and_no_review_by_hand() {
        let form = json!({"version": "2024", "form_fields": [
            {"field_type": "TEXT_INPUT", "label": "Why", "required": true},
            {"field_type": "TERMS", "label": "Read", "values": ["Be kind", "No spam"], "required": true}
        ]});
        let rules = rules_field(&form);
        assert_eq!(
            rules.map(|rules| &rules["values"][1]),
            Some(&json!("No spam"))
        );
        let gate = "MEMBER_VERIFICATION_GATE_ENABLED";
        let manual = "MEMBER_VERIFICATION_MANUAL_APPROVAL";
        assert!(rules_shown(&guild(&[gate], 0, ""), rules));
        assert!(rules_shown(&guild(&[manual], 0, ""), rules));
        assert!(!rules_shown(&guild(&[gate, manual], 0, ""), rules));
        assert!(!rules_shown(&guild(&[gate], 0, ""), None));
        assert_eq!(rules_field(&json!({"form_fields": []})), None);
        // `ea` fetches the form only for a gate without review by hand.
        assert!(fetches_form(&guild(&[gate], 0, "")));
        assert!(!fetches_form(&guild(&[gate, manual], 0, "")));
        assert!(!fetches_form(&guild(&[], 0, "")));
    }

    #[test]
    fn the_join_form_is_kept_as_60175_keeps_it() {
        let empty = merged_form(None, None);
        assert_eq!(
            empty,
            json!({"version": "", "description": "", "form_fields": []})
        );
        let fetched =
            json!({"version": "v", "description": "d", "form_fields": [{"field_type": "TERMS"}]});
        let form = merged_form(Some(&empty), Some(&fetched));
        assert_eq!(form["version"], "v");
        assert_eq!(form["form_fields"][0]["field_type"], "TERMS");
        // A failed fetch, or an answer without a body, keeps what was there.
        assert_eq!(merged_form(Some(&form), None), form);
        assert_eq!(merged_form(Some(&form), Some(&Value::Null)), form);
    }

    #[test]
    fn the_requests_follow_408213_and_669953() {
        let form = json!({"version": "2024-01-01", "description": "", "form_fields": [
            {"field_type": "TEXT_INPUT", "label": "Why"},
            {"field_type": "TERMS", "label": "Read", "values": ["Be kind"], "required": true, "response": false}
        ]});
        let rules = rules_field(&form).expect("a rules field");
        let crate::net::Request::Rest {
            key,
            method,
            route,
            body,
        } = rules_request(7, &form, rules, true)
        else {
            panic!("the rules go over REST");
        };
        assert_eq!(key.as_deref(), Some("member-onboarding-rules:7"));
        assert_eq!(method, reqwest::Method::PUT);
        assert_eq!(route, "/guilds/7/requests/@me");
        let body = body.expect("a body");
        assert_eq!(body["version"], "2024-01-01");
        let fields = body["form_fields"].as_array().expect("the fields");
        assert_eq!(fields.len(), 1, "the rules field alone");
        assert_eq!(fields[0]["field_type"], "TERMS");
        assert_eq!(fields[0]["values"][0], "Be kind");
        assert_eq!(fields[0]["response"], true);

        let crate::net::Request::Rest {
            key,
            method,
            route,
            body,
        } = form_request(7, None)
        else {
            panic!("the form comes over REST");
        };
        assert_eq!(key.as_deref(), Some("member-onboarding-form:7"));
        assert_eq!(method, reqwest::Method::GET);
        assert_eq!(route, "/guilds/7/member-verification?with_guild=false");
        assert!(body.is_none());
        // The invite's base code, without its event.
        let crate::net::Request::Rest { route, .. } = form_request(7, Some("abc?event=12")) else {
            panic!("the form comes over REST");
        };
        assert_eq!(
            route,
            "/guilds/7/member-verification?with_guild=false&invite_code=abc"
        );

        let answers = json!({"onboarding_responses": ["1"], "onboarding_prompts_seen": {}, "onboarding_responses_seen": {}});
        let crate::net::Request::Rest {
            key,
            method,
            route,
            body,
        } = completion_request(7, answers.clone())
        else {
            panic!("the completion goes over REST");
        };
        assert_eq!(key.as_deref(), Some("member-onboarding-submit:7"));
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(route, "/guilds/7/onboarding-responses");
        assert_eq!(body, Some(answers));
    }

    #[test]
    fn an_accepted_invite_brings_its_join_form() {
        let invite = json!({
            "code": "abc",
            "guild": {"id": "42"},
            "member_verification_form": {
                "version": "v1",
                "description": null,
                "form_fields": [{"field_type": "TERMS", "values": ["Be kind"]}]
            }
        });
        let (guild, form) = accepted_form(&invite).expect("a form");
        assert_eq!(guild, 42);
        assert_eq!(form["description"], "");
        assert_eq!(
            rules_field(&form).map(|rules| &rules["values"][0]),
            Some(&json!("Be kind"))
        );
        assert_eq!(accepted_form(&json!({"guild": {"id": "42"}})), None);
        assert_eq!(invite_guild(&json!({"guild": null})), None);
    }

    #[test]
    fn the_rules_answer_follows_408213() {
        let request = json!({"id": "9", "application_status": "APPROVED"});
        assert_eq!(
            rules_answer(&json!({"ok": true, "status": 200, "body": request.clone()})),
            RulesAnswer::Request(request)
        );
        assert_eq!(
            rules_answer(&json!({"ok": false, "status": 429, "body": {}})),
            RulesAnswer::TooMany
        );
        assert_eq!(
            rules_answer(&json!({"ok": false, "status": 403, "body": {}})),
            RulesAnswer::Failed
        );
        for key in ["MmIrpf", "yjpDQ3", "XNGT1O"] {
            assert!(dc_intl::has_key(key), "{key}");
        }
    }

    #[test]
    fn the_cover_icon_and_strings_follow_215764() {
        // `M.Iv(guild, 135, false, true)`: `kr(135 * devicePixelRatio)`, a still lossless WebP.
        assert_eq!(super::super::cdn::side_for(COVER_ICON, 1.), 160);
        assert_eq!(super::super::cdn::side_for(COVER_ICON, 1.5), 240);
        assert_eq!(
            cover_icon_url(5, "abc", 160),
            "https://cdn.discordapp.com/icons/5/abc.webp?size=160&quality=lossless"
        );
        for key in [
            "j59F/c", "Alcl/e", "kI6UoD", "b1JC+l", "prJqwT", "arAe3I", "D0CVAc", "eDVMrA",
            "BozOXu", "ZTNur7",
        ] {
            assert!(dc_intl::has_key(key), "{key}");
        }
        assert_eq!(
            dc_intl::format("j59F/c", &[("guildName", "Lobby".into())]),
            "Welcome to Lobby"
        );
    }

    #[test]
    fn onboarding_option_pill_164048_member_count_and_intl() {
        assert!(dc_intl::has_key("EgKsZA"));
        let counts = HashMap::from([(10_u64, 14_u32), (11_u64, 42_u32)]);
        assert_eq!(max_role_member_count(&[10, 11], &counts), 42);
        assert_eq!(max_role_member_count(&[], &counts), 0);
        let copy = format_common_member_count(42);
        assert!(copy.contains("42"));
        assert!(matches!(
            fetch_role_member_counts_request(99),
            crate::net::Request::Fetch { route, .. } if route == "/guilds/99/roles/member-counts"
        ));
    }
}
