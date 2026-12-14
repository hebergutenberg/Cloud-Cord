//! The CAPTCHA retry flow of authenticated REST requests (a quest reward claim, an enrollment, an Orbs bounty, a
//! checkout): module 198725's modal (`showCaptchaAsync` of module 165508), the graphic modal 772707 at `size: "sm"`
//! with the blue gradient, the `a1c385fb82c39bab.svg` graphic, `FpoiHe` and `/CidxO`, and hCaptcha's own widget in its
//! body. The widget is the captcha page of `dc-webhost` in a surface over the modal's slot, as the login dialog shows
//! it; where no surface can show it (no WebView2 Runtime, a page that fails or never shows the widget) the same widget
//! opens in the system browser from a one-time loopback page. The solved token goes back on the same request with
//! `X-Captcha-Key`, `X-Captcha-Rqtoken` and `X-Captcha-Session-Id`.

use super::login::{heading, text_button};
use super::{Root, color, icon};
use crate::net::Request;
use dc_auth::CaptchaChallenge;
use dc_webhost::{
    Area, BrowserCaptcha, CaptchaEvent, HostEvent, Placement, Runtime, WebHost, captcha_event,
};
use gpui::{AnyElement, Context, Window, deferred, div, img, prelude::*, px, rgba};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub(super) enum CaptchaContext {
    QuestClaim { quest_id: String },
    QuestBountyClaim { bounty_id: String },
    QuestEnroll { quest_id: String },
    ShopPurchase,
    NitroPurchase,
    BoostPurchase,
    GiftRedeem,
    GameGiftRedeem,
    /// A friend request or an accept, by its request key (`relationship_write.rs`).
    Relationship {
        key: String,
    },
    /// An invite accepted or a server joined, by its request key (`guild_join.rs`).
    GuildJoin {
        key: String,
    },
    /// A group DM create by its request key (`group_dm_create.rs`).
    GroupDm {
        key: String,
    },
}

#[derive(Clone, Debug)]
pub(super) struct PendingRestRequest {
    pub key: String,
    pub method: reqwest::Method,
    pub route: String,
    pub body: Option<Value>,
    pub rest_context: Option<Value>,
    pub context: CaptchaContext,
}

/// Where the open captcha is solved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SolveIn {
    /// hCaptcha's widget in a surface over the modal's slot.
    App,
    /// The loopback page in the system browser.
    Browser,
}

/// Which page an answer came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    App,
    Browser,
}

/// What an answer asks of the flow.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Nothing to show.
    Wait,
    /// The modal or the surface changed.
    Redraw,
    /// A person solved it: the request goes again with this token.
    Retry(String),
    /// The widget cannot be shown in the app: the browser takes over.
    FallBack,
    /// The challenge of an invisible captcha closed unsolved: the modal closes as the official one does.
    Cancel,
}

/// What the watch on the surface asks for.
#[derive(Debug, PartialEq, Eq)]
enum HostWatch {
    Wait,
    /// hCaptcha's script has not arrived: the page is loaded once more.
    Reload,
    /// The widget never showed: the surface counts as failed.
    Fail,
}

/// How long hCaptcha's script may take to arrive before the captcha page is loaded once more (the login dialog's).
const SCRIPT_WAIT: Duration = Duration::from_secs(10);
/// How long the surface may take to show the widget before it counts as failed (the login dialog's).
const RENDER_WAIT: Duration = Duration::from_secs(30);
/// How long an unsolved captcha waits before the modal also offers the browser (the login dialog's).
const BROWSER_OFFER: Duration = Duration::from_secs(10);

/// The modal: 400 wide (`size-sm`, `max-width: 400px`) and 380 high, as `design/dom/login/captcha.json` measures it.
const MODAL_W: f32 = 400.;
const MODAL_H: f32 = 380.;
/// The widget's slot inside the modal (left, top, width, height): hCaptcha's 302 x 76 frame plus its border.
const SLOT: (f32, f32, f32, f32) = (49., 268.5, 302., 78.);
/// The header's gradient band behind the graphic.
const HEADER_H: f32 = 160.;
/// The `tip_anchors` keys the slot's box and the modal's layer record their painted bounds under.
const SLOT_ANCHOR: &str = "rest-captcha-slot";
const LAYER_ANCHOR: &str = "rest-captcha-layer";
/// Module 198725's graphic (`/assets/a1c385fb82c39bab.svg`).
const GRAPHIC: &str = "a1c385fb82c39bab.svg";

/// What the slot says once the widget is in the browser, and what it says when the app cannot show it.
const IN_BROWSER: &str = "Finish the captcha in your browser, then come back.";
const OPEN_AGAIN: &str = "Open it again";
const OFFER_BROWSER: &str = "Trouble? Solve it in your browser";

pub(super) struct RestCaptchaState {
    pub challenge: CaptchaChallenge,
    pub pending: PendingRestRequest,
    solve_in: SolveIn,
    /// The widget's surface while it is solved in the app, and where it was last placed.
    host: Option<WebHost>,
    host_bounds: Placement,
    /// The surface could not be made: the frame does not try again.
    host_failed: bool,
    /// When the surface was made; whether hCaptcha's script arrived, the widget showed, and the page was reloaded.
    opened: Option<Instant>,
    script: bool,
    rendered: bool,
    reloaded: bool,
    /// hCaptcha's image challenge is open: the surface covers the window.
    challenge_open: bool,
    /// The way to the browser under the slot is up.
    offered: bool,
    browser: Option<BrowserCaptcha>,
    _poll: Option<gpui::Task<()>>,
    pub retry_note: Option<String>,
}

/// Where a new challenge is solved: in the app, unless a token solved there for the same request was just refused
/// (Discord has refused tokens solved in a WebView2 view of the login page), no WebView2 Runtime is installed, or the
/// service is not hCaptcha, the only widget the app's page renders.
pub(super) fn solve_in(refused_after_app: bool, runtime: bool, service: &str) -> SolveIn {
    let hcaptcha = service.is_empty() || service == "hcaptcha";
    if refused_after_app || !runtime || !hcaptcha {
        SolveIn::Browser
    } else {
        SolveIn::App
    }
}

/// Whether a challenge answers a token solved in the app: the last token from the app went with this request, and the
/// server asks again, whether it lists `invalid-response` or only `captcha-required`.
fn refused_after_app(app_key: Option<&str>, key: &str) -> bool {
    app_key == Some(key)
}

/// A box in the window's logical pixels: `(x, y, width, height)`.
type Rect = (f32, f32, f32, f32);

/// Forgets that `key`'s last token came from the app once its answer is anything but a new challenge (it went
/// through, or failed for another reason): a later challenge for the same key opens in the app again.
fn forget_app_key(app_key: &mut Option<String>, key: &str, body: &Value) {
    if app_key.as_deref() == Some(key) && parse_captcha_response(body).is_none() {
        *app_key = None;
    }
}

/// Where the surface goes, from the painted bounds of the modal's slot and of the layer (the window), each `(x, y,
/// w, h)`: over the slot (hCaptcha's 302 x 76 frame and its border, one pixel out from the slot's box), or over the
/// whole layer while the challenge is open, with the slot's place in it for the page's `slotAt`.
fn surface_bounds(slot: Rect, layer: Rect, challenge_open: bool) -> (Rect, Option<(f32, f32)>) {
    let (x, y) = (slot.0 + 1., slot.1 + 1.);
    if challenge_open {
        (layer, Some((x - layer.0, y - layer.1)))
    } else {
        ((x, y, SLOT.2, SLOT.3), None)
    }
}

/// The surface's deadlines: one reload for a script that never arrives, then a failure for a widget never shown.
fn host_watch(elapsed: Duration, script: bool, rendered: bool, reloaded: bool) -> HostWatch {
    if !script && !reloaded && elapsed >= SCRIPT_WAIT {
        HostWatch::Reload
    } else if !rendered && elapsed >= RENDER_WAIT {
        HostWatch::Fail
    } else {
        HostWatch::Wait
    }
}

/// The same request again, with the solved token and the challenge's rqtoken and session id.
pub(super) fn retry_request(
    challenge: CaptchaChallenge,
    pending: PendingRestRequest,
    token: String,
) -> Request {
    Request::RestWithCaptcha {
        key: Some(pending.key),
        method: pending.method,
        route: pending.route,
        body: pending.body,
        captcha: dc_http::CaptchaHeaders {
            key: token,
            rqtoken: challenge.rqtoken,
            session_id: challenge.session_id,
            super_properties_override: None,
        },
        context: pending.rest_context,
    }
}

impl RestCaptchaState {
    fn new(
        challenge: CaptchaChallenge,
        pending: PendingRestRequest,
        solve_in: SolveIn,
        retry_note: Option<String>,
    ) -> Self {
        Self {
            challenge,
            pending,
            solve_in,
            host: None,
            host_bounds: Placement::default(),
            host_failed: false,
            opened: None,
            script: false,
            rendered: false,
            reloaded: false,
            challenge_open: false,
            offered: false,
            browser: None,
            _poll: None,
            retry_note,
        }
    }

    /// Applies one answer of the widget or the browser page.
    fn step(&mut self, source: Source, event: CaptchaEvent) -> Outcome {
        match (source, event) {
            (_, CaptchaEvent::Solved(token)) => Outcome::Retry(token),
            (Source::App, CaptchaEvent::Challenge(open)) => {
                self.challenge_open = open;
                // `onClose` of module 198725: an invisible captcha's challenge closing ends the modal.
                if !open && self.challenge.serve_invisible {
                    Outcome::Cancel
                } else {
                    Outcome::Redraw
                }
            }
            (Source::App, CaptchaEvent::Rendered) => {
                self.rendered = true;
                Outcome::Wait
            }
            (Source::App, CaptchaEvent::ScriptLoaded) => {
                self.script = true;
                Outcome::Wait
            }
            (Source::App, CaptchaEvent::Failed) => Outcome::FallBack,
            // hCaptcha resets its own checkbox when a token expires.
            (Source::App, CaptchaEvent::Expired) => Outcome::Wait,
            (Source::Browser, CaptchaEvent::Expired) => {
                self.browser = None;
                self.retry_note =
                    Some("Verification expired. Click \"Open it again\" to try again.".to_owned());
                Outcome::Redraw
            }
            (Source::Browser, CaptchaEvent::Failed) => {
                self.browser = None;
                self.retry_note = Some(
                    "Verification failed to load. Click \"Open it again\" to try again.".to_owned(),
                );
                Outcome::Redraw
            }
            (Source::Browser, _) => Outcome::Wait,
        }
    }

    /// Drops the surface and moves the captcha to the browser; the caller serves the page.
    fn move_to_browser(&mut self) {
        self.host = None;
        self.challenge_open = false;
        self.solve_in = SolveIn::Browser;
    }
}

/// Parses an HTTP 400 CAPTCHA challenge returned inside `Request::Rest`'s envelope.
/// Returns `(challenge, is_invalid_retry)`.
pub(super) fn parse_captcha_response(wrapper: &Value) -> Option<(CaptchaChallenge, bool)> {
    if wrapper["status"].as_u64() != Some(400) {
        return None;
    }
    let body = &wrapper["body"];
    let challenge = CaptchaChallenge::parse(body)?;
    if challenge.sitekey.is_empty() {
        return None;
    }
    let invalid_retry = body["captcha_key"].as_array().is_some_and(|keys| {
        keys.iter().any(|k| {
            matches!(
                k.as_str(),
                Some(
                    "invalid-response"
                        | "invalid-input-response"
                        | "timeout-or-duplicate"
                        | "sitekey-secret-mismatch"
                )
            )
        })
    });
    Some((challenge, invalid_retry))
}

fn first_nested_error_message(value: &Value) -> Option<String> {
    if let Some(errs) = value.get("_errors").and_then(Value::as_array) {
        for err in errs {
            if let Some(msg) = err["message"].as_str().filter(|s| !s.is_empty()) {
                return Some(msg.to_owned());
            }
        }
    }
    match value {
        Value::Object(map) => map.values().find_map(first_nested_error_message),
        Value::Array(items) => items.iter().find_map(first_nested_error_message),
        _ => None,
    }
}

/// Returns the warning text when a previous CAPTCHA token was rejected.
pub(super) fn invalid_retry_note(invalid_retry: bool) -> Option<String> {
    invalid_retry.then(|| "Verification was not accepted. Please try again.".to_owned())
}

/// Extracts the first human-readable message from an un-nested `oldFormErrors` flat body (`{"field": ["msg"]}`).
pub(crate) fn extract_flat_field_error(body: &Value) -> Option<String> {
    let map = body.as_object()?;
    let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
    keys.sort_unstable();
    for key in keys {
        if matches!(
            key,
            "code"
                | "retry_after"
                | "global"
                | "payment_id"
                | "captcha_service"
                | "captcha_sitekey"
                | "captcha_rqdata"
                | "captcha_rqtoken"
                | "captcha_session_id"
                | "should_serve_invisible"
                | "captcha_key"
        ) {
            continue;
        }
        let val = &map[key];
        if let Some(arr) = val.as_array()
            && let Some(first) = arr
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        {
            return Some(if key == "_misc" || first.contains(' ') {
                first.to_owned()
            } else {
                format!("{key}: {first}")
            });
        }
        if val.is_object()
            && let Some(msg) = first_nested_error_message(val)
        {
            return Some(msg);
        }
    }
    None
}

/// Extracts a human-readable REST failure message from `Request::Rest`'s wrapper envelope.
pub(super) fn extract_rest_error_message(wrapper: &Value, fallback: &str) -> String {
    let payload = &wrapper["body"];
    let top_msg = payload["message"].as_str().filter(|s| !s.is_empty());
    let nested = first_nested_error_message(&payload["errors"]);
    if top_msg == Some("Invalid Form Body")
        && let Some(msg) = nested
    {
        return msg;
    }
    if let Some(msg) = top_msg {
        return msg.to_owned();
    }
    if let Some(msg) = nested {
        return msg;
    }
    if let Some(msg) = extract_flat_field_error(payload) {
        return msg;
    }
    if let Some(keys) = payload["captcha_key"].as_array() {
        let joined: Vec<&str> = keys
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        if !joined.is_empty() {
            return format!("CAPTCHA verification failed: {}", joined.join(", "));
        }
    }
    let status = wrapper["status"].as_u64().unwrap_or(0);
    let code = payload["code"].as_u64();
    match (status > 0, code) {
        (true, Some(c)) => format!("{fallback} (HTTP {status}, code {c})"),
        (true, None) => format!("{fallback} (HTTP {status})"),
        (false, _) => fallback.to_owned(),
    }
}

/// No surface, browser or poll in tests and capture runs.
fn live() -> bool {
    !cfg!(test) && !crate::storage::is_capture_run()
}

impl Root {
    pub(super) fn open_rest_captcha(
        &mut self,
        challenge: CaptchaChallenge,
        pending: PendingRestRequest,
        retry_note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let app_key = self.rest_captcha_app_key.take();
        let refused = refused_after_app(app_key.as_deref(), &pending.key);
        {
            let mut anchors = self.tip_anchors.borrow_mut();
            anchors.remove(SLOT_ANCHOR);
            anchors.remove(LAYER_ANCHOR);
        }
        let runtime = live() && !matches!(dc_webhost::runtime(), Runtime::Missing);
        let place = solve_in(refused, runtime || !live(), &challenge.service);
        tracing::debug!(
            "rest_captcha: solved in {place:?} (a refused app token: {refused}, runtime: {runtime})"
        );
        let mut state = RestCaptchaState::new(challenge, pending, place, retry_note);
        state._poll = live().then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let cont = this.update(cx, |this, cx| this.poll_rest_captcha(cx));
                    if !matches!(cont, Ok(true)) {
                        return;
                    }
                }
            })
        });
        self.rest_captcha = Some(state);
        if place == SolveIn::Browser {
            self.rest_captcha_in_browser(cx);
        }
        let key = super::platform_presence::asset_key(GRAPHIC);
        if self.images.get(&key).is_none() {
            self.want_image(key, super::platform_presence::asset_url(GRAPHIC), cx);
        }
        cx.notify();
    }

    /// Called every frame: makes the widget's surface while the captcha is solved in the app, keeps it over the
    /// modal's slot (the whole window while hCaptcha's challenge is open), and drops it with the modal.
    pub(super) fn rest_captcha_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !live() {
            return;
        }
        // Where the last frame painted the slot and the layer; nothing is placed before the modal was painted once.
        let painted = {
            let anchors = self.tip_anchors.borrow();
            let as_tuple = |bounds: &gpui::Bounds<gpui::Pixels>| {
                (
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                )
            };
            anchors
                .get(SLOT_ANCHOR)
                .map(as_tuple)
                .zip(anchors.get(LAYER_ANCHOR).map(as_tuple))
        };
        let Some(state) = self.rest_captcha.as_mut() else {
            return;
        };
        if state.solve_in != SolveIn::App || state.host_failed {
            return;
        }
        let Some((slot, layer)) = painted else {
            return;
        };
        let (bounds, slot_at) = surface_bounds(slot, layer, state.challenge_open);
        let bounds = Placement::whole(Area::logical(bounds, window.scale_factor()));
        if let Some(host) = &state.host {
            if state.host_bounds != bounds {
                host.set_placement(bounds);
                host.evaluate(&match slot_at {
                    Some((x, y)) => format!("slotAt({x},{y})"),
                    None => "slotAt()".to_owned(),
                });
                state.host_bounds = bounds;
            }
            return;
        }
        let made = match crate::storage::data_dir().map(|dir| dir.join("captcha")) {
            Some(dir) => WebHost::captcha(
                window,
                dir,
                bounds,
                &state.challenge.sitekey,
                state.challenge.rqdata.as_deref(),
                state.challenge.serve_invisible,
                Some(dc_proto::pin::USER_AGENT),
            )
            .map_err(|error| error.to_string()),
            None => Err("no data folder".to_owned()),
        };
        match made {
            Ok(host) => {
                state.host = Some(host);
                state.host_bounds = bounds;
                state.opened = Some(Instant::now());
            }
            Err(error) => {
                tracing::warn!("rest_captcha: no surface for the widget: {error}");
                state.host_failed = true;
                self.rest_captcha_fall_back(cx);
            }
        }
    }

    /// The answers since the last look, from the surface and the browser page, with the surface's deadlines.
    fn rest_captcha_answers(&mut self, cx: &mut Context<Self>) -> Vec<(Source, CaptchaEvent)> {
        let Some(state) = self.rest_captcha.as_mut() else {
            return Vec::new();
        };
        let mut answers = Vec::new();
        let mut failure = None;
        if let Some(host) = &state.host {
            for event in host.poll() {
                if let HostEvent::Failed(why) = &event {
                    failure = Some(why.clone());
                    continue;
                }
                if let Some(event) = captcha_event(&event) {
                    answers.push((Source::App, event));
                }
            }
            let elapsed = state
                .opened
                .map_or(Duration::ZERO, |opened| opened.elapsed());
            match host_watch(elapsed, state.script, state.rendered, state.reloaded) {
                HostWatch::Reload => {
                    tracing::warn!(
                        "rest_captcha: hCaptcha's script has not arrived in {}s, loading the page again",
                        SCRIPT_WAIT.as_secs()
                    );
                    state.reloaded = true;
                    host.reload();
                }
                HostWatch::Fail if failure.is_none() => {
                    failure = Some(format!(
                        "the widget did not show within {}s",
                        RENDER_WAIT.as_secs()
                    ));
                }
                _ => {}
            }
            if !state.offered && elapsed >= BROWSER_OFFER {
                state.offered = true;
                cx.notify();
            }
        }
        if let Some(why) = failure {
            tracing::warn!("rest_captcha: the app cannot show the widget: {why}");
            answers.push((Source::App, CaptchaEvent::Failed));
        }
        if let Some(browser) = &state.browser {
            answers.extend(
                browser
                    .poll()
                    .into_iter()
                    .map(|event| (Source::Browser, event)),
            );
        }
        answers
    }

    fn poll_rest_captcha(&mut self, cx: &mut Context<Self>) -> bool {
        for (source, event) in self.rest_captcha_answers(cx) {
            let Some(state) = self.rest_captcha.as_mut() else {
                return false;
            };
            match state.step(source, event) {
                Outcome::Wait => {}
                Outcome::Redraw => cx.notify(),
                Outcome::Retry(token) => {
                    tracing::debug!(
                        "rest_captcha: token from the {source:?} page handed to the request: {}",
                        dc_webhost::token_print(&token)
                    );
                    self.rest_captcha_solved(source, token, cx);
                    return false;
                }
                Outcome::FallBack => self.rest_captcha_fall_back(cx),
                Outcome::Cancel => {
                    self.cancel_rest_captcha(cx);
                    return false;
                }
            }
        }
        // The surface is made by a frame after the modal was painted: ask for one until it is.
        if self.rest_captcha.as_ref().is_some_and(|state| {
            state.solve_in == SolveIn::App && state.host.is_none() && !state.host_failed
        }) {
            cx.notify();
        }
        self.rest_captcha.is_some()
    }

    /// A person solved it: the modal closes and the request goes again with the token.
    fn rest_captcha_solved(&mut self, source: Source, token: String, cx: &mut Context<Self>) {
        let Some(state) = self.rest_captcha.take() else {
            return;
        };
        self.rest_captcha_app_key = (source == Source::App).then(|| state.pending.key.clone());
        let _ = self
            .requests
            .send(retry_request(state.challenge, state.pending, token));
        cx.notify();
    }

    /// The widget cannot be shown in the app: the surface goes and the browser page opens.
    fn rest_captcha_fall_back(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.rest_captcha.as_mut() else {
            return;
        };
        state.move_to_browser();
        self.rest_captcha_in_browser(cx);
    }

    /// Serves the captcha on a loopback page and opens it in the system browser (again). The surface goes: the
    /// captcha is solved in one place only.
    fn rest_captcha_in_browser(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.rest_captcha.as_mut() else {
            return;
        };
        state.move_to_browser();
        if !live() {
            cx.notify();
            return;
        }
        if let Some(browser) = &state.browser {
            cx.open_url(browser.url());
            cx.notify();
            return;
        }
        match BrowserCaptcha::serve(
            &state.challenge.sitekey,
            state.challenge.rqdata.as_deref(),
            state.challenge.serve_invisible,
        ) {
            Ok(served) => {
                cx.open_url(served.url());
                state.browser = Some(served);
            }
            Err(error) => {
                tracing::warn!("rest_captcha: loopback page could not start: {error}");
                state.retry_note = Some(format!("Verification page could not start ({error})."));
            }
        }
        cx.notify();
    }

    /// Every REST answer: the retry of a token solved in the app that is answered without a new challenge clears the
    /// marker that sends the next challenge for its key to the browser.
    pub(super) fn rest_captcha_answered(&mut self, key: &str, body: &Value) {
        forget_app_key(&mut self.rest_captcha_app_key, key, body);
    }

    pub(super) fn cancel_rest_captcha_silent(&mut self) -> bool {
        let Some(state) = self.rest_captcha.take() else {
            return false;
        };
        self.rest_captcha_app_key = None;
        match &state.pending.context {
            CaptchaContext::QuestClaim { quest_id } => {
                self.quests.pending_claims.remove(quest_id);
                // Module 639852: the reward modal turns to its error state when the captcha modal closes unsolved.
                super::quests::rollback_quest_claim(
                    &mut self.quests.store.quests,
                    &mut self.quest_reward_modal,
                    quest_id,
                    None,
                );
            }
            CaptchaContext::QuestBountyClaim { bounty_id } => {
                self.quests.pending_bounty_claims.remove(bounty_id);
            }
            CaptchaContext::QuestEnroll { quest_id } => {
                self.quests.pending_enrolls.remove(quest_id);
            }
            CaptchaContext::ShopPurchase => {
                if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                    checkout.submitting = false;
                    checkout.last_purchase_request = None;
                }
            }
            CaptchaContext::NitroPurchase => {
                if let Some(purchase) = self.nitro.purchase.as_mut() {
                    purchase.submitting = false;
                    purchase.last_submit_request = None;
                }
            }
            CaptchaContext::BoostPurchase => {
                if let Some(modal) = self.boost_purchase.as_mut() {
                    modal.submitting = false;
                    modal.last_submit_request = None;
                }
            }
            CaptchaContext::GiftRedeem => {
                if let Some(modal) = self.settings_extra.gift.modal.as_mut() {
                    modal.accepting = false;
                }
            }
            CaptchaContext::GameGiftRedeem => {
                if let Some(modal) = self.game_gift_redeem_modal.as_mut() {
                    modal.busy = false;
                }
            }
            CaptchaContext::Relationship { key } => self.relationship_write_cancelled(key),
            CaptchaContext::GuildJoin { key } => self.guild_join_cancelled(key),
            CaptchaContext::GroupDm { key } => self.group_dm_flow_cancelled(key),
        }
        true
    }

    pub(super) fn cancel_rest_captcha_if(&mut self, context: &CaptchaContext) {
        if self
            .rest_captcha
            .as_ref()
            .is_some_and(|state| &state.pending.context == context)
        {
            self.cancel_rest_captcha_silent();
        }
    }

    pub(super) fn cancel_rest_captcha(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.cancel_rest_captcha_silent();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Module 198725's modal: the gradient header with the graphic, "Wait! Are you human?" and "Please confirm you're
    /// not a robot.", then the widget's slot. The widget itself is the surface over the slot
    /// ([`Root::rest_captcha_frame`]); the slot draws only what the surface cannot show: that the captcha is in the
    /// browser, and the way back there.
    pub(super) fn rest_captcha_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.rest_captcha.as_ref()?;
        let in_browser = state.solve_in == SolveIn::Browser;
        let note = state.retry_note.clone();
        let app_note = note.clone().filter(|_| !in_browser && !state.offered);
        let offer = !in_browser && state.offered;
        let graphic = self
            .images
            .get(&super::platform_presence::asset_key(GRAPHIC))
            .cloned();
        let gradient = super::channel_status::header_gradient(
            color("--expressive-gradient-blue-start"),
            color("--expressive-gradient-blue-end"),
        );
        let browser_action = |id: &'static str, label: &'static str| {
            text_button(id, label).on_click(cx.listener(|this, _, _, cx| {
                // Opening it again starts over: the last page's note goes.
                if let Some(state) = this.rest_captcha.as_mut() {
                    state.retry_note = None;
                }
                this.rest_captcha_in_browser(cx);
            }))
        };
        let slot = div()
            .absolute()
            .left(px(SLOT.0 - 1.))
            .top(px(SLOT.1 - 1.))
            .w(px(SLOT.2))
            .h(px(SLOT.3 - 2.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(16.))
            .text_center()
            .text_size(px(14.))
            .line_height(px(18.))
            .child(self.anchor_probe(SLOT_ANCHOR))
            .when(in_browser, |slot| {
                slot.text_color(color(if note.is_some() {
                    "--text-feedback-critical"
                } else {
                    "--text-default"
                }))
                .child(note.clone().unwrap_or_else(|| IN_BROWSER.to_owned()))
                .child(browser_action("rest-captcha-open-browser", OPEN_AGAIN))
            });
        let panel = div()
            .id("rest-captcha-modal")
            .occlude()
            .relative()
            .w(px(MODAL_W))
            .h(px(MODAL_H))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(super::settings::client_theme::solid(
                "--background-surface-high",
            ))
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                img(gradient)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(HEADER_H))
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .children(graphic.map(|graphic| {
                img(graphic)
                    .absolute()
                    .left(px(99.86))
                    .top(px(43.5))
                    .w(px(198.28))
                    .h(px(108.))
            }))
            .child(
                div()
                    .absolute()
                    .top(px(175.5))
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(heading(dc_intl::t("FpoiHe"))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(214.5))
                    .w_full()
                    .flex()
                    .justify_center()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-subtle"))
                    .child(dc_intl::t("/CidxO")),
            )
            .child(slot)
            // Under the widget: why the last token was not accepted, or, once it has waited a while, the browser.
            .when_some(app_note, |panel, note| {
                panel.child(
                    div()
                        .absolute()
                        .top(px(350.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-feedback-critical"))
                        .child(note),
                )
            })
            .when(offer, |panel| {
                panel.child(
                    div()
                        .absolute()
                        .top(px(350.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(browser_action("rest-captcha-offer-browser", OFFER_BROWSER)),
                )
            })
            .child(
                div()
                    .id("rest-captcha-close")
                    .absolute()
                    .top(px(7.))
                    .right(px(7.))
                    .size(px(40.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon("modal_close", 20., "--control-icon-only-icon-default"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_rest_captcha(cx);
                    })),
            );
        Some(
            deferred(
                div()
                    .id("rest-captcha-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000b8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_rest_captcha(cx);
                    }))
                    .child(self.anchor_probe(LAYER_ANCHOR))
                    .child(panel),
            )
            .with_priority(105)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn challenge(invisible: bool) -> CaptchaChallenge {
        CaptchaChallenge {
            service: "hcaptcha".to_owned(),
            sitekey: "sitekey-123".to_owned(),
            session_id: Some("sess-999".to_owned()),
            rqdata: Some("rqdata-abc".to_owned()),
            rqtoken: Some("rqtoken-xyz".to_owned()),
            serve_invisible: invisible,
        }
    }

    fn pending() -> PendingRestRequest {
        PendingRestRequest {
            key: "quest-claim:1".to_owned(),
            method: reqwest::Method::POST,
            route: "/quests/1/claim-reward".to_owned(),
            body: Some(json!({"platform": 0})),
            rest_context: Some(json!({"location": "quest"})),
            context: CaptchaContext::QuestClaim {
                quest_id: "1".to_owned(),
            },
        }
    }

    fn state(invisible: bool, solve: SolveIn) -> RestCaptchaState {
        RestCaptchaState::new(challenge(invisible), pending(), solve, None)
    }

    #[test]
    fn parse_captcha_response_extracts_hcaptcha_400_and_retry_flag() {
        let first = json!({
            "ok": false,
            "status": 400,
            "body": {
                "captcha_key": ["captcha-required"],
                "captcha_service": "hcaptcha",
                "captcha_sitekey": "sitekey-123",
                "captcha_rqdata": "rqdata-abc",
                "captcha_rqtoken": "rqtoken-xyz",
                "captcha_session_id": "sess-999"
            }
        });
        let (challenge, invalid) = parse_captcha_response(&first).expect("valid challenge");
        assert!(!invalid);
        assert_eq!(challenge.service, "hcaptcha");
        assert_eq!(challenge.sitekey, "sitekey-123");
        assert_eq!(challenge.rqdata.as_deref(), Some("rqdata-abc"));
        assert_eq!(challenge.rqtoken.as_deref(), Some("rqtoken-xyz"));
        assert_eq!(challenge.session_id.as_deref(), Some("sess-999"));

        let retry = json!({
            "ok": false,
            "status": 400,
            "body": {
                "captcha_key": ["invalid-response"],
                "captcha_service": "hcaptcha",
                "captcha_sitekey": "sitekey-123"
            }
        });
        let (_, invalid_retry) = parse_captcha_response(&retry).expect("valid retry challenge");
        assert!(invalid_retry);

        let non_captcha_400 = json!({
            "ok": false,
            "status": 400,
            "body": { "message": "Invalid Form Body", "code": 50035 }
        });
        assert!(parse_captcha_response(&non_captcha_400).is_none());

        let wrong_status = json!({
            "ok": false,
            "status": 403,
            "body": first["body"].clone()
        });
        assert!(parse_captcha_response(&wrong_status).is_none());
    }

    #[test]
    fn extract_rest_error_message_reads_message_nested_errors_and_status_code() {
        let with_msg = json!({
            "ok": false,
            "status": 400,
            "body": { "message": "Quest reward expired" }
        });
        assert_eq!(
            extract_rest_error_message(&with_msg, "Fallback"),
            "Quest reward expired"
        );

        let nested = json!({
            "ok": false,
            "status": 400,
            "body": {
                "errors": {
                    "platform": {
                        "_errors": [{ "code": "BASE_TYPE_CHOICES", "message": "Value must be one of (0, 4)." }]
                    }
                }
            }
        });
        assert_eq!(
            extract_rest_error_message(&nested, "Fallback"),
            "Value must be one of (0, 4)."
        );

        let code_only = json!({
            "ok": false,
            "status": 403,
            "body": { "code": 50001 }
        });
        assert_eq!(
            extract_rest_error_message(&code_only, "Fallback"),
            "Fallback (HTTP 403, code 50001)"
        );

        let flat_field = json!({
            "ok": false,
            "status": 400,
            "body": { "expected_amount": ["Expected amount does not match."] }
        });
        assert_eq!(
            extract_rest_error_message(&flat_field, "Fallback"),
            "Expected amount does not match."
        );

        let transport = json!({ "ok": false, "status": 0, "body": null });
        assert_eq!(
            extract_rest_error_message(&transport, "Fallback"),
            "Fallback"
        );
    }

    #[test]
    fn a_challenge_opens_in_the_app_unless_the_app_cannot_take_it() {
        assert_eq!(solve_in(false, true, "hcaptcha"), SolveIn::App);
        assert_eq!(solve_in(false, true, ""), SolveIn::App);
        assert_eq!(
            solve_in(true, true, "hcaptcha"),
            SolveIn::Browser,
            "a token solved in the app was refused"
        );
        assert_eq!(
            solve_in(false, false, "hcaptcha"),
            SolveIn::Browser,
            "no WebView2 Runtime"
        );
        assert_eq!(
            solve_in(false, true, "recaptcha"),
            SolveIn::Browser,
            "the app's page renders hCaptcha only"
        );
    }

    #[test]
    fn a_refusal_counts_against_the_app_only_for_the_request_it_solved() {
        let key = "quest-claim:1";
        assert!(refused_after_app(Some(key), key));
        assert!(
            !refused_after_app(None, key),
            "a first challenge, or the browser solved the last one"
        );
        assert!(!refused_after_app(Some("quest-enroll:2"), key));
        // A refused app token, whatever codes the new challenge lists, sends the next try to the browser.
        let place = solve_in(refused_after_app(Some(key), key), true, "hcaptcha");
        assert_eq!(place, SolveIn::Browser);
    }

    #[test]
    fn an_answer_without_a_new_challenge_lets_the_next_one_open_in_the_app() {
        let key = "quest-claim:1";
        let challenge = json!({
            "ok": false,
            "status": 400,
            "body": {"captcha_key": ["captcha-required"], "captcha_service": "hcaptcha", "captcha_sitekey": "k"}
        });
        let mut app_key = Some(key.to_owned());
        forget_app_key(
            &mut app_key,
            "quest-enroll:2",
            &json!({"ok": true, "status": 200}),
        );
        assert_eq!(
            app_key.as_deref(),
            Some(key),
            "another request's answer changes nothing"
        );
        forget_app_key(&mut app_key, key, &challenge);
        assert_eq!(
            app_key.as_deref(),
            Some(key),
            "a new challenge is the refusal the next open reads"
        );
        forget_app_key(
            &mut app_key,
            key,
            &json!({"ok": true, "status": 200, "body": {}}),
        );
        assert_eq!(app_key, None, "the retry went through");
        assert_eq!(
            solve_in(refused_after_app(app_key.as_deref(), key), true, "hcaptcha"),
            SolveIn::App
        );

        let mut failed = Some(key.to_owned());
        forget_app_key(
            &mut failed,
            key,
            &json!({"ok": false, "status": 400, "body": {"message": "Quest reward expired"}}),
        );
        assert_eq!(
            failed, None,
            "a failure of another kind ends the marker too"
        );
    }

    #[test]
    fn a_challenge_from_the_server_opens_the_modal_in_the_app() {
        let body = json!({
            "ok": false,
            "status": 400,
            "body": {
                "captcha_key": ["captcha-required"],
                "captcha_service": "hcaptcha",
                "captcha_sitekey": "sitekey-123",
                "captcha_rqtoken": "rqtoken-xyz",
                "captcha_session_id": "sess-999"
            }
        });
        let (challenge, invalid) = parse_captcha_response(&body).expect("challenge");
        let note = invalid_retry_note(invalid);
        let pending = pending();
        let refused = refused_after_app(None, &pending.key);
        let place = solve_in(refused, true, &challenge.service);
        let state = RestCaptchaState::new(challenge, pending, place, note);
        assert_eq!(state.solve_in, SolveIn::App);
        assert!(state.retry_note.is_none());
        assert!(state.host.is_none() && state.browser.is_none());
    }

    #[test]
    fn a_solved_token_goes_back_on_the_same_request_with_the_captcha_headers() {
        for source in [Source::App, Source::Browser] {
            let mut state = state(false, SolveIn::App);
            assert_eq!(
                state.step(source, CaptchaEvent::Solved("FAKE-TEST-TOKEN".to_owned())),
                Outcome::Retry("FAKE-TEST-TOKEN".to_owned())
            );
        }
        let request = retry_request(challenge(false), pending(), "FAKE-TEST-TOKEN".to_owned());
        let Request::RestWithCaptcha {
            key,
            method,
            route,
            body,
            captcha,
            context,
        } = request
        else {
            panic!("the retry is a RestWithCaptcha request");
        };
        assert_eq!(key.as_deref(), Some("quest-claim:1"));
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(route, "/quests/1/claim-reward");
        assert_eq!(body, Some(json!({"platform": 0})));
        assert_eq!(context, Some(json!({"location": "quest"})));
        assert_eq!(
            captcha,
            dc_http::CaptchaHeaders {
                key: "FAKE-TEST-TOKEN".to_owned(),
                rqtoken: Some("rqtoken-xyz".to_owned()),
                session_id: Some("sess-999".to_owned()),
                super_properties_override: None,
            }
        );
    }

    #[test]
    fn a_widget_that_fails_in_the_app_falls_back_to_the_browser() {
        let mut state = state(false, SolveIn::App);
        assert_eq!(
            state.step(Source::App, CaptchaEvent::Failed),
            Outcome::FallBack
        );
        state.move_to_browser();
        assert_eq!(state.solve_in, SolveIn::Browser);
        assert!(state.host.is_none());
        assert!(!state.challenge_open);
    }

    #[test]
    fn the_surface_reloads_once_then_fails_a_widget_that_never_shows() {
        let early = Duration::from_secs(1);
        assert_eq!(host_watch(early, false, false, false), HostWatch::Wait);
        assert_eq!(
            host_watch(SCRIPT_WAIT, false, false, false),
            HostWatch::Reload
        );
        assert_eq!(host_watch(SCRIPT_WAIT, false, false, true), HostWatch::Wait);
        assert_eq!(host_watch(SCRIPT_WAIT, true, false, false), HostWatch::Wait);
        assert_eq!(host_watch(RENDER_WAIT, true, false, true), HostWatch::Fail);
        assert_eq!(host_watch(RENDER_WAIT, true, true, true), HostWatch::Wait);
    }

    #[test]
    fn the_challenge_spreads_the_surface_and_an_invisible_one_closing_cancels() {
        let mut visible = state(false, SolveIn::App);
        assert_eq!(
            visible.step(Source::App, CaptchaEvent::Challenge(true)),
            Outcome::Redraw
        );
        assert!(visible.challenge_open);
        assert_eq!(
            visible.step(Source::App, CaptchaEvent::Challenge(false)),
            Outcome::Redraw,
            "the checkbox stays for another try"
        );
        assert!(!visible.challenge_open);

        let mut invisible = state(true, SolveIn::App);
        invisible.step(Source::App, CaptchaEvent::Challenge(true));
        assert_eq!(
            invisible.step(Source::App, CaptchaEvent::Challenge(false)),
            Outcome::Cancel
        );
    }

    #[test]
    fn the_browser_page_expiring_or_failing_leaves_the_modal_open_with_a_note() {
        let mut state = state(false, SolveIn::Browser);
        assert_eq!(
            state.step(Source::Browser, CaptchaEvent::Expired),
            Outcome::Redraw
        );
        assert!(state.retry_note.is_some());
        assert!(state.browser.is_none());
        assert_eq!(
            state.step(Source::App, CaptchaEvent::Expired),
            Outcome::Wait,
            "hCaptcha resets its own checkbox"
        );
        assert_eq!(
            state.step(Source::Browser, CaptchaEvent::ScriptLoaded),
            Outcome::Wait
        );
    }

    #[test]
    fn the_surface_covers_the_slot_or_the_whole_layer_during_a_challenge() {
        // A 1280 x 720 window: the centred modal's slot box is painted at 488, 437.5.
        let slot = (488., 437.5, SLOT.2, SLOT.3 - 2.);
        let layer = (0., 0., 1280., 720.);
        assert_eq!(
            surface_bounds(slot, layer, false),
            ((489., 438.5, 302., 78.), None)
        );
        assert_eq!(
            surface_bounds(slot, layer, true),
            (layer, Some((489., 438.5)))
        );
        // A layer that does not start at the window's corner: `slotAt` is relative to it.
        let offset = (0., 32., 1280., 688.);
        assert_eq!(
            surface_bounds((488., 437.5, 302., 76.), offset, true).1,
            Some((489., 406.5))
        );
    }
}
