//! The login screen: the page the pinned client shows with no token. Measured in `design/dom/login/*.json` and
//! compared with `design/golden/windows/login/*@1.png`. Everything that talks to Discord is `dc-auth`; this file only
//! draws the states it reports and turns clicks and typing into its commands.
//!
//! The passkey sign in and the WebAuthn second factor run the system's prompt through `dc-webauthn`, as the desktop
//! build runs its native WebAuthn module. The captcha is hCaptcha's own widget in a `dc-webhost` surface over the
//! dialog's slot; where no surface can show it (no WebView2 Runtime, or one that fails), the slot says so and the same
//! widget opens in the system browser from a one-time loopback page instead.

use super::{color, editor_style, icon, window_controls};
use crate::editor::{Editor, EditorEvent};
use crate::login_art::ArtBytes;
use crate::ui::motion::Posed as _;
use dc_auth::errors::classify;
use dc_auth::flow::{Command, Event, login_event};
use dc_auth::qr::{self, Matrix};
use dc_auth::{
    CaptchaAnswer, CaptchaChallenge, Failure, FormErrors, MfaChallenge, MfaKind, MfaMethod,
    RemoteEvent,
};
use dc_proto::secrets::Token;
use dc_webhost::{
    Area, BrowserCaptcha, CaptchaEvent, HostEvent, Placement, Runtime, WebHost, captcha_event,
};
use gpui::{
    Animation, AnimationExt as _, AnyElement, Bounds, Context, Entity, EventEmitter, FocusHandle,
    Focusable as _, FontWeight, HighlightStyle, Image, ImageFormat, IntoElement, KeyDownEvent,
    ObjectFit, Pixels, Render, SharedString, StyledText, Window, WindowControlArea, canvas,
    deferred, div, fill, img, prelude::*, px, rgba, size,
};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use zeroize::Zeroizing;

/// What the screen reports to the shell.
pub enum LoginEvent {
    Success(Token),
}

impl EventEmitter<LoginEvent> for LoginView {}

/// The images of the page, decoded.
#[derive(Default)]
pub struct Art {
    artwork: Option<Arc<Image>>,
    logo: Option<Arc<Image>>,
    qr_logo: Option<Arc<Image>>,
    default_avatar: Option<Arc<Image>>,
    mascot: Option<Arc<Image>>,
}

impl Art {
    pub fn from_bytes(bytes: ArtBytes) -> Self {
        let svg = |bytes: Option<Vec<u8>>| {
            bytes.map(|b| Arc::new(Image::from_bytes(ImageFormat::Svg, b)))
        };
        let png = |bytes: Option<Vec<u8>>| {
            bytes.map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)))
        };
        Self {
            artwork: svg(bytes.artwork),
            logo: svg(bytes.logo),
            qr_logo: png(bytes.qr_logo),
            default_avatar: png(bytes.default_avatar),
            mascot: svg(bytes.mascot),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum QrState {
    /// Connecting, or between two sessions.
    Initializing,
    Code(Matrix),
    /// A phone scanned the code: the name it shows, and the avatar once fetched.
    Scanned {
        name: String,
        user: String,
        avatar_hash: Option<String>,
    },
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Select,
    /// The security key slide: one button that starts the platform's WebAuthn dialog (`Z` in module 397404).
    WebAuthn,
    Totp,
    /// "Slow down! Are you sure?" before the backup code field.
    BackupWarning,
    Backup,
    Sms,
}

struct Mfa {
    challenge: MfaChallenge,
    step: Step,
    error: Option<String>,
    busy: bool,
    phone: Option<String>,
    /// Seconds left on the backup code warning.
    countdown: u32,
}

enum Dialog {
    None,
    Mfa(Mfa),
    ForgotSent(String),
    /// `forgotPassword` answered `ONE_TIME_LOGIN` (module 365225): a login link went out instead.
    OneTimeLogin,
    Captcha(CaptchaChallenge),
    Disabled,
    Deletion,
    /// Code 70007: the account wants a phone verification this client cannot do natively.
    PhoneVerification,
    Suspended,
}

pub struct LoginView {
    commands: UnboundedSender<Command>,
    email: Entity<Editor>,
    password: Entity<Editor>,
    code: Entity<Editor>,
    show_password: bool,
    login_error: Option<String>,
    password_error: Option<String>,
    busy: bool,
    qr: QrState,
    dialog: Dialog,
    art: Art,
    avatar: Option<Arc<Image>>,
    /// Bytes of the scanned user's avatar, fetched off the UI thread.
    avatar_requests: Option<UnboundedSender<(String, String)>>,
    /// The message the shell shows after a rejected token (the official "invalid token" wording is none: the page just
    /// shows the form), kept for tests.
    focus: FocusHandle,
    /// A focus change asked for outside a render, done on the next one.
    want_focus: Option<Wanted>,
    /// A `--login <state>` capture: the backup warning's countdown holds still.
    frozen: bool,
    /// The captcha widget's surface, up while the dialog is, and the bounds it was last placed at.
    captcha_host: Option<WebHost>,
    captcha_bounds: Placement,
    /// The captcha's loopback page, while it is solved in the system browser instead.
    captcha_browser: Option<BrowserCaptcha>,
    /// No WebView2 Runtime was found when the captcha opened.
    captcha_no_runtime: bool,
    /// When the open captcha came up, and whether its widget said it is on screen.
    captcha_opened: Option<std::time::Instant>,
    captcha_rendered: bool,
    /// hCaptcha's script arrived on the page, and whether the page was loaded again for want of it.
    captcha_script: bool,
    captcha_reloaded: bool,
    /// Where captchas are solved ([`CaptchaMode`]).
    captcha_mode: CaptchaMode,
    /// The browser page served for the web view (`loopback-webview`): its answers come over the loopback.
    captcha_loopback: Option<BrowserCaptcha>,
    /// What the QR panel says in place of its description (`errorMessage`), after a refused captcha.
    qr_notice: Option<&'static str>,
    /// hCaptcha's image challenge is open: the surface grows to hold it.
    captcha_challenge: bool,
    /// The way to the browser under the slot is up (an unsolved captcha after [`CAPTCHA_BROWSER_OFFER`]).
    captcha_offered: bool,
    /// A passkey sign in is under way: the button does nothing until it ends (`getIsPasswordlessActive`).
    passkey_active: bool,
    /// The window the passkey prompt belongs to, taken when the button was pressed.
    passkey_window: isize,
    captcha_failed: bool,
    captcha_poll: Option<gpui::Task<()>>,
    /// The Multi-Factor dialog a captcha interrupted, put back when the captcha is done.
    captcha_behind: Option<Mfa>,
    /// The open captcha is the QR ticket exchange's: solving it leaves the form as it is.
    captcha_for_qr: bool,
    /// Module 916226 (`EmailOrPhoneInput`): selected country index into `phone_countries::COUNTRIES`.
    country_idx: usize,
    /// Module 916226 (`CountryCodePopout`): whether the 220x240 searchable country picker is open.
    country_popout_open: bool,
    /// Module 916226: search query editor inside the country code popout (`hGOODh`).
    country_query: Entity<Editor>,
    /// Drawn inside the Add Account dialog (module 365225) instead of as the page.
    embedded: bool,
}

/// Module 916226 / `628387.Vl`: detects phone-like login input (`len >= 3 && /^[-() \d]+$/`).
pub(crate) fn is_phone_like(value: &str) -> bool {
    value.len() >= 3
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'(' | b')' | b' '))
}

/// Module 916226 / `91871`: case-insensitive subsequence match for country code picker search.
pub(crate) fn fuzzy_country_match(query: &str, name: &str, code: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    let matches_subseq = |haystack: &str| {
        let mut needle = q.chars();
        let Some(mut target) = needle.next() else {
            return true;
        };
        for ch in haystack.chars().flat_map(char::to_lowercase) {
            if ch == target {
                match needle.next() {
                    Some(next) => target = next,
                    None => return true,
                }
            }
        }
        false
    };
    matches_subseq(name) || matches_subseq(code)
}

fn default_country_index() -> usize {
    super::settings::phone_countries::COUNTRIES
        .iter()
        .position(|c| c.alpha2 == "US")
        .unwrap_or(0)
}

fn country_dial_prefix(idx: usize) -> &'static str {
    let countries = super::settings::phone_countries::COUNTRIES;
    let code = countries
        .get(idx)
        .or_else(|| countries.first())
        .map_or("+1", |c| c.code);
    code.split(' ').next().unwrap_or(code)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Email,
    Password,
    Code,
}

/// Requests for the avatar of the account that scanned the code, and the bytes that come back.
pub type AvatarChannels = (
    UnboundedSender<(String, String)>,
    UnboundedReceiver<Vec<u8>>,
);

const REQUIRED: &str = "This field is required";
/// `xSCvBf`: what the security key slide shows when the key step fails (module 397404 `Z`).
const WEBAUTHN_FAILED: &str = "An error occurred. Please try again.";

/// The QR panel's line after Discord refused a solved captcha, which also ends the code's ticket.
const QR_CAPTCHA_REFUSED: &str =
    "Discord didn’t accept the captcha. Scan the new code to try again.";

/// How long hCaptcha's script may take to arrive before the captcha page is loaded once more.
const CAPTCHA_SCRIPT_WAIT: Duration = Duration::from_secs(10);
/// How long the captcha's web view may take to show the widget before the slot treats it as failed.
const CAPTCHA_RENDER_WAIT: Duration = Duration::from_secs(30);
/// How long an unsolved captcha waits before the dialog also offers the browser, for a widget that shows nothing
/// although its page says it is there.
const CAPTCHA_BROWSER_OFFER: Duration = Duration::from_secs(10);

/// Where the captcha is solved. The system browser by default: Discord accepts the tokens solved there, and refuses
/// the ones solved in a WebView2 view of the same page with the same cookies and headers. `CLOUDCORD_CAPTCHA_MODE`
/// picks one of the web view variants instead, for comparing them:
/// - `webview`: the app's page at discord.com in the web view, with the client's user agent;
/// - `no-ua`: the same page with WebView2's own user agent;
/// - `loopback-webview`: the browser page (127.0.0.1) shown in the web view, over the window;
/// - `browser` (the default): the browser page opened in the system browser at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptchaMode {
    WebView,
    NoUserAgent,
    LoopbackWebView,
    Browser,
}

impl CaptchaMode {
    fn from_env() -> Self {
        match std::env::var("CLOUDCORD_CAPTCHA_MODE").as_deref() {
            Ok("webview") => Self::WebView,
            Ok("no-ua") => Self::NoUserAgent,
            Ok("loopback-webview") => Self::LoopbackWebView,
            _ => Self::Browser,
        }
    }
}

/// What the captcha slot offers in place of the widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptchaAction {
    /// Serve the captcha on a loopback page and open it in the system browser (again).
    Browser,
    /// Open Microsoft's WebView2 Runtime download page.
    GetRuntime,
}

/// What the captcha slot says when the widget is not shown there: why, in plain words, and what can be done. `None`
/// while the widget is (or may still be) on its way.
fn captcha_notice(
    failed: bool,
    no_runtime: bool,
    in_browser: bool,
) -> Option<(&'static str, &'static [(CaptchaAction, &'static str)])> {
    if in_browser {
        return Some((
            "Finish the captcha in your browser, then come back.",
            &[(CaptchaAction::Browser, "Open it again")],
        ));
    }
    if no_runtime {
        return Some((
            "This system has no WebView2 Runtime to show the captcha.",
            &[
                (CaptchaAction::Browser, "Solve it in your browser"),
                (CaptchaAction::GetRuntime, "Get WebView2"),
            ],
        ));
    }
    if failed {
        return Some((
            "The captcha could not load here.",
            &[(CaptchaAction::Browser, "Solve it in your browser")],
        ));
    }
    None
}

/// Opens `url` in the system browser. Tests and capture builds never open one: the call is noted instead.
fn open_external(url: &str, cx: &mut gpui::App) {
    if cfg!(test) || cfg!(feature = "capture") {
        crate::inert::note("skipped opening the browser");
        return;
    }
    cx.open_url(url);
}

impl LoginView {
    pub fn new(
        commands: UnboundedSender<Command>,
        events: UnboundedReceiver<Event>,
        avatar_requests: Option<AvatarChannels>,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |cx: &mut Context<Self>, masked: bool| {
            let editor = cx.new(|cx| {
                let mut editor = Editor::new(editor_style(), cx);
                editor.set_keeps_text(true);
                editor.set_masked(masked);
                // The form's `<input>`s are in the tab order: Tab from the email reaches the password, also where the
                // window's own Tab handling moves the focus (the Add Account dialog).
                editor.set_tab_stop(true, cx);
                editor
            });
            cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| match event {
                EditorEvent::Submit(_) => this.submit_focused(cx),
                EditorEvent::Edited => cx.notify(),
                EditorEvent::Cancel => {}
            })
            .detach();
            editor
        };
        let email = field(cx, false);
        let password = field(cx, true);
        let code = field(cx, false);
        let country_query = cx.new(|cx| {
            let mut style = editor_style();
            style.size = 13.;
            style.line_height = 18.;
            let mut editor = Editor::new(style, cx);
            editor.set_keeps_text(true);
            editor.set_reports_all_edits(true);
            editor.set_placeholder(dc_intl::t("hGOODh").to_owned());
            editor
        });
        cx.subscribe(&country_query, |_, _, _: &EditorEvent, cx| cx.notify())
            .detach();
        let (avatar_tx, avatar_rx) = match avatar_requests {
            Some((tx, rx)) => (Some(tx), Some(rx)),
            None => (None, None),
        };
        let this = Self {
            commands,
            email,
            password,
            code,
            show_password: false,
            login_error: None,
            password_error: None,
            busy: false,
            qr: QrState::Initializing,
            dialog: Dialog::None,
            art: Art::default(),
            avatar: None,
            avatar_requests: avatar_tx,
            focus: cx.focus_handle(),
            want_focus: Some(Wanted::Email),
            frozen: false,
            captcha_host: None,
            captcha_bounds: Placement::default(),
            captcha_browser: None,
            captcha_no_runtime: false,
            captcha_opened: None,
            captcha_rendered: false,
            captcha_script: false,
            captcha_reloaded: false,
            captcha_challenge: false,
            qr_notice: None,
            captcha_mode: CaptchaMode::from_env(),
            captcha_loopback: None,
            captcha_offered: false,
            passkey_active: false,
            passkey_window: 0,
            captcha_failed: false,
            captcha_poll: None,
            captcha_behind: None,
            captcha_for_qr: false,
            country_idx: default_country_index(),
            country_popout_open: false,
            country_query,
            embedded: false,
        };
        this.send(Command::StartQr);
        cx.spawn(async move |this, cx| {
            let mut events = events;
            while let Some(event) = events.recv().await {
                if this.update(cx, |this, cx| this.apply(event, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        if let Some(mut avatars) = avatar_rx {
            cx.spawn(async move |this, cx| {
                while let Some(bytes) = avatars.recv().await {
                    let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
                    if this
                        .update(cx, |this, cx| {
                            tracing::debug!("login: the scanned account's picture applied");
                            this.avatar = Some(image);
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            })
            .detach();
        }
        this
    }

    pub fn set_art(&mut self, art: Art, cx: &mut Context<Self>) {
        self.art = art;
        cx.notify();
    }

    /// Where the keyboard starts: the email field.
    pub fn focus_first(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.email.focus_handle(cx), cx);
    }

    /// Module 365225 (`isMultiAccount`): the form is drawn as the Add Account dialog's body, its other steps (the
    /// Multi-Factor slide, a disabled account) take the dialog's place, and nothing of the page is drawn.
    pub fn embed(&mut self) {
        self.embedded = true;
    }

    /// The Add Account dialog shows its title and buttons round the form: false while a step of its own (the
    /// Multi-Factor slide, a disabled or deleted account) stands in for the dialog.
    pub fn shows_form(&self) -> bool {
        !matches!(
            self.dialog,
            Dialog::Mfa(_) | Dialog::Disabled | Dialog::Deletion
        )
    }

    /// A login is on its way (Continue shows its loading dots).
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// Continue (`handleLogin`).
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        self.log_in(cx);
    }

    pub fn has_art(&self) -> bool {
        self.art.artwork.is_some()
    }

    /// A capture of one state with no network (`--login <state>`): the same events the controller would send, and
    /// typed test values.
    pub fn preview(&mut self, state: &str, cx: &mut Context<Self>) {
        self.frozen = true;
        // A capture draws the dialog as the official one looks, with the widget in its slot.
        if std::env::var_os("CLOUDCORD_CAPTCHA_MODE").is_none() {
            self.captcha_mode = CaptchaMode::WebView;
        }
        let fill = |this: &mut Self, cx: &mut Context<Self>| {
            this.email
                .update(cx, |editor, _| editor.set_text("tester@example.invalid"));
            this.password
                .update(cx, |editor, _| editor.set_text("test-value-only"));
        };
        let challenge = |methods: Vec<MfaMethod>| MfaChallenge {
            ticket: "test-ticket".to_owned(),
            methods,
            login_instance_id: None,
        };
        let all = vec![MfaMethod::Totp, MfaMethod::Backup, MfaMethod::Sms];
        let invalid = || {
            let mut errors = FormErrors::default();
            errors.fields.insert(
                "login".to_owned(),
                "Login or password is invalid.".to_owned(),
            );
            errors.fields.insert(
                "password".to_owned(),
                "Login or password is invalid.".to_owned(),
            );
            errors
        };
        let sample = "aZ3-xQ_kLm9pR2sT7vW1yB4cD6eF8gH0jN5uOaZ3xQk".to_owned();
        match state {
            "qr-loading" => self.apply_qr(RemoteEvent::Initializing),
            "qr-ticket" => {
                self.apply_qr(RemoteEvent::Scanned(dc_auth::RemoteUser {
                    id: "123456789012345678".to_owned(),
                    discriminator: "0".to_owned(),
                    avatar: None,
                    username: "TestUser".to_owned(),
                }));
            }
            _ => self.apply_qr(RemoteEvent::Code {
                fingerprint: sample,
            }),
        }
        match state {
            "filled-error" => {
                fill(self, cx);
                self.apply(Event::Fields(invalid()), cx);
            }
            "logging-in" => {
                fill(self, cx);
                self.apply(Event::LoggingIn, cx);
            }
            // The answer of the login route, run through the real mapping (`classify`, `login_event`), as a person
            // sees it after the button stops loading: nothing under the fields for a rate limit, a dead network and a
            // 5xx, the typed login and password still in the boxes.
            "rate-limited" | "answer-429" => {
                fill(self, cx);
                self.preview_login_answer(
                    429,
                    serde_json::json!({"message": "You are being rate limited.", "retry_after": 2.5, "global": false}),
                    cx,
                );
            }
            "answer-network" => {
                fill(self, cx);
                self.apply(Event::LoggingIn, cx);
                self.apply(login_event(Failure::Network), cx);
            }
            "answer-500" => {
                fill(self, cx);
                self.preview_login_answer(500, serde_json::Value::Null, cx);
            }
            "answer-invalid-form" => {
                fill(self, cx);
                self.preview_login_answer(
                    400,
                    serde_json::json!({"code": 50035, "message": "Invalid Form Body", "errors": {
                        "login": {"_errors": [{"code": "INVALID_LOGIN", "message": "Login or password is invalid."}]},
                        "password": {"_errors": [{"code": "INVALID_LOGIN", "message": "Login or password is invalid."}]}}}),
                    cx,
                );
            }
            // A form error under the login only, as `BASE_TYPE_REQUIRED` answers for an empty field.
            "answer-login-field" => {
                fill(self, cx);
                self.preview_login_answer(
                    400,
                    serde_json::json!({"code": 50035, "message": "Invalid Form Body", "errors": {
                        "login": {"_errors": [{"code": "EMAIL_TYPE_INVALID_EMAIL", "message": "Not a well formed email address."}]}}}),
                    cx,
                );
            }
            // A failed captcha solution is a 400 with `captcha_key` again: the dialog asks once more.
            "answer-captcha-invalid" => {
                fill(self, cx);
                self.preview_login_answer(
                    400,
                    serde_json::json!({"captcha_key": ["invalid-response"], "captcha_service": "hcaptcha", "captcha_sitekey": "test"}),
                    cx,
                );
            }
            "answer-mfa-429" | "answer-mfa-500" | "answer-mfa-network" | "answer-mfa-sms-429" => {
                self.apply(Event::Mfa(challenge(all.clone())), cx);
                let (kind, route) = if state == "answer-mfa-sms-429" {
                    self.goto_step(Step::Sms, cx);
                    (MfaKind::Sms, "/auth/mfa/sms")
                } else {
                    (MfaKind::Totp, "/auth/mfa/totp")
                };
                let message = match state {
                    "answer-mfa-network" => dc_auth::api::NETWORK_MESSAGE.to_owned(),
                    "answer-mfa-500" => {
                        dc_auth::api::mfa_message(kind, route, 500, &serde_json::Value::Null)
                    }
                    _ => dc_auth::api::mfa_message(
                        kind,
                        route,
                        429,
                        &serde_json::json!({"message": "You are being rate limited.", "retry_after": 2.5}),
                    ),
                };
                self.code.update(cx, |editor, _| editor.set_text("123456"));
                self.want_focus = None;
                self.apply(Event::MfaFailed(message), cx);
            }
            "mfa-webauthn"
            | "mfa-webauthn-failed"
            | "mfa-webauthn-waiting"
            | "mfa-webauthn-only"
            | "mfa-select-webauthn" => {
                let key = MfaMethod::WebAuthn("{}".to_owned());
                let methods = if state == "mfa-webauthn-only" {
                    vec![key]
                } else {
                    vec![key, MfaMethod::Totp, MfaMethod::Backup, MfaMethod::Sms]
                };
                self.apply(Event::Mfa(challenge(methods)), cx);
                match state {
                    // The state after the prompt closed without a credential (the stub answers on a timer, which a
                    // frame taken at once would miss).
                    "mfa-webauthn-failed" => {
                        self.key_answered(Err(dc_webauthn::Error::Cancelled), cx)
                    }
                    // The prompt is open: the button waits.
                    "mfa-webauthn-waiting" => self.authenticate_with_key(0, cx),
                    "mfa-select-webauthn" => self.goto_step(Step::Select, cx),
                    _ => {}
                }
            }
            "password-shown" => {
                fill(self, cx);
                self.show_password = true;
            }
            "forgot-empty" => self.login_error = Some(REQUIRED.to_owned()),
            "forgot-sent" => {
                self.email
                    .update(cx, |editor, _| editor.set_text("tester@example.invalid"));
                self.apply(
                    Event::ForgotSent {
                        login: "tester@example.invalid".to_owned(),
                    },
                    cx,
                );
            }
            "one-time-login" => self.apply(Event::ForgotOneTimeLogin, cx),
            // `captcha-live`: the same dialog with the sitekey of Discord's login challenges, so the real widget loads.
            "captcha" | "captcha-live" => {
                fill(self, cx);
                self.apply(
                    Event::Captcha(CaptchaChallenge {
                        service: "hcaptcha".to_owned(),
                        sitekey: if state == "captcha" {
                            "test"
                        } else {
                            "a9b5fb07-92ff-493f-86fe-352a2803b3df"
                        }
                        .to_owned(),
                        session_id: None,
                        rqdata: None,
                        rqtoken: None,
                        serve_invisible: false,
                    }),
                    cx,
                );
            }
            "account-disabled" => self.apply(Event::AccountDisabled, cx),
            "account-deletion" => self.apply(Event::ScheduledForDeletion, cx),
            "mfa-select" => {
                self.apply(Event::Mfa(challenge(all)), cx);
                self.goto_step(Step::Select, cx);
            }
            "mfa-totp" => self.apply(Event::Mfa(challenge(all)), cx),
            "mfa-totp-error" => {
                self.apply(Event::Mfa(challenge(all)), cx);
                self.apply(Event::MfaFailed("Invalid two-factor code".to_owned()), cx);
                // The golden was taken after typing a code and clicking Confirm: filled, and focus left the field.
                self.code.update(cx, |editor, _| editor.set_text("123456"));
                self.want_focus = None;
            }
            "mfa-sms" => {
                self.apply(Event::Mfa(challenge(all)), cx);
                self.goto_step(Step::Sms, cx);
                self.apply(
                    Event::SmsSent {
                        phone: "+** *** *** ** 34".to_owned(),
                    },
                    cx,
                );
            }
            "mfa-backup" => {
                self.apply(Event::Mfa(challenge(all)), cx);
                self.goto_step(Step::BackupWarning, cx);
                if let Dialog::Mfa(mfa) = &mut self.dialog {
                    mfa.countdown = 9;
                }
            }
            "mfa-backup-code" => {
                self.apply(Event::Mfa(challenge(all)), cx);
                self.goto_step(Step::Backup, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// A capture's answer of the login route, mapped the way the controller maps a real one. Nothing is sent.
    fn preview_login_answer(
        &mut self,
        status: u16,
        body: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        self.apply(Event::LoggingIn, cx);
        self.apply(login_event(classify(status, &body)), cx);
        // The golden of a rate limit was taken after typing the password and pressing Enter there.
        if self.want_focus == Some(Wanted::Email) {
            self.want_focus = Some(Wanted::Password);
        }
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Typed credentials never outlive the form: wiped from the fields on success and on logout.
    pub fn clear_secrets(&mut self, cx: &mut Context<Self>) {
        for editor in [&self.password, &self.code] {
            editor.update(cx, |editor, _| editor.set_text(""));
        }
    }

    // ---- what the controller reports ----

    pub(crate) fn apply(&mut self, event: Event, cx: &mut Context<Self>) {
        if matches!(
            event,
            Event::Success(_) | Event::Suspended | Event::PasskeyFailed
        ) {
            self.passkey_active = false;
        }
        match event {
            Event::LoggingIn => {
                self.busy = true;
                self.login_error = None;
                self.password_error = None;
            }
            Event::Success(token) => {
                tracing::debug!("login: signed in, handing the token to the app");
                self.busy = false;
                self.dialog = Dialog::None;
                self.clear_secrets(cx);
                cx.emit(LoginEvent::Success(token));
            }
            Event::Fields(errors) => {
                self.busy = false;
                self.show_field_errors(&errors);
            }
            Event::Mfa(challenge) => {
                self.busy = false;
                // The dialog opens on the slide of the first method, WebAuthn's included (`methods[0]?.type ?? "select"`).
                let step = match challenge.methods.first() {
                    Some(MfaMethod::WebAuthn(_)) => Step::WebAuthn,
                    Some(MfaMethod::Totp) => Step::Totp,
                    Some(MfaMethod::Backup) => Step::BackupWarning,
                    Some(MfaMethod::Sms) => Step::Sms,
                    None => Step::Select,
                };
                self.code.update(cx, |editor, _| editor.set_text(""));
                if step == Step::Sms {
                    self.send(Command::SendSms);
                }
                self.dialog = Dialog::Mfa(Mfa {
                    challenge,
                    step,
                    error: None,
                    busy: false,
                    phone: None,
                    countdown: BACKUP_WAIT,
                });
                if step == Step::BackupWarning {
                    self.start_countdown(cx);
                }
                self.want_focus = Some(Wanted::Code);
            }
            Event::MfaFailed(message) => {
                if let Dialog::Mfa(mfa) = &mut self.dialog {
                    mfa.busy = false;
                    mfa.error = Some(message);
                }
            }
            Event::SmsSent { phone } => {
                if let Dialog::Mfa(mfa) = &mut self.dialog {
                    mfa.phone = Some(phone);
                    mfa.error = None;
                }
            }
            Event::SmsFailed(message) => {
                if let Dialog::Mfa(mfa) = &mut self.dialog {
                    mfa.error = (!message.is_empty()).then_some(message);
                }
            }
            Event::AccountDisabled => {
                self.busy = false;
                self.dialog = Dialog::Disabled;
            }
            Event::ScheduledForDeletion => {
                self.busy = false;
                self.dialog = Dialog::Deletion;
            }
            Event::PhoneVerificationRequired => {
                self.busy = false;
                self.dialog = Dialog::PhoneVerification;
            }
            Event::Suspended => {
                self.busy = false;
                self.dialog = Dialog::Suspended;
            }
            Event::Captcha(challenge) => {
                self.reset_captcha();
                self.busy = false;
                self.captcha_failed = false;
                self.captcha_for_qr = false;
                if let Dialog::Mfa(mfa) = std::mem::replace(&mut self.dialog, Dialog::None) {
                    self.captcha_behind = Some(mfa);
                }
                self.dialog = Dialog::Captcha(challenge);
            }
            // The official form shows nothing for a rate limit or a dead network: the button stops loading.
            Event::Quiet(_) => {
                self.busy = false;
                if let Dialog::Mfa(mfa) = &mut self.dialog {
                    mfa.busy = false;
                }
            }
            Event::ForgotSent { login } => self.dialog = Dialog::ForgotSent(login),
            Event::ForgotOneTimeLogin => self.dialog = Dialog::OneTimeLogin,
            Event::ForgotFields(errors) => self.show_field_errors(&errors),
            Event::Qr(event) => self.apply_qr(event),
            Event::PasskeyPrompt(options) => self.passkey_prompt(options, cx),
            Event::PasskeyFailed => self.busy = false,
        }
        cx.notify();
    }

    fn show_field_errors(&mut self, errors: &FormErrors) {
        self.login_error = errors
            .field("login")
            .or_else(|| errors.field("email"))
            .map(str::to_owned);
        self.password_error = errors.field("password").map(str::to_owned);
        // New field errors move the keyboard to the password field, else to the login field (the `useEffect` on
        // `errors` in the form of module 275941). Errors the form has no field for change nothing.
        if self.password_error.is_some() {
            self.want_focus = Some(Wanted::Password);
        } else if self.login_error.is_some() {
            self.want_focus = Some(Wanted::Email);
        }
    }

    fn apply_qr(&mut self, event: RemoteEvent) {
        tracing::debug!(
            "login: QR step {}",
            match &event {
                RemoteEvent::Initializing => "initializing",
                RemoteEvent::Code { .. } => "code",
                RemoteEvent::Scanned(_) => "scanned",
                RemoteEvent::Finishing => "finishing",
                RemoteEvent::Captcha(_) => "captcha",
                RemoteEvent::CaptchaRefused => "captcha refused",
                RemoteEvent::Token(_) => "token",
            }
        );
        self.qr = match event {
            RemoteEvent::Initializing => QrState::Initializing,
            RemoteEvent::Code { fingerprint } => qr::matrix(&qr::login_url(&fingerprint))
                .map(QrState::Code)
                .unwrap_or(QrState::Initializing),
            RemoteEvent::Scanned(user) => {
                self.qr_notice = None;
                self.avatar = None;
                if let (Some(hash), Some(requests)) = (&user.avatar, &self.avatar_requests) {
                    let _ = requests.send((user.id.clone(), hash.clone()));
                }
                QrState::Scanned {
                    name: user.tag(),
                    user: user.id.clone(),
                    avatar_hash: user.avatar.clone(),
                }
            }
            RemoteEvent::Finishing => QrState::Finishing,
            // The exchange waits behind the captcha dialog; the panel keeps its loading cubes.
            RemoteEvent::Captcha(challenge) => {
                if matches!(self.dialog, Dialog::None) {
                    self.captcha_failed = false;
                    self.captcha_for_qr = true;
                    self.dialog = Dialog::Captcha(challenge);
                } else {
                    // Another dialog is open: the exchange gives up and a new session starts.
                    self.send(Command::CaptchaDismissed);
                }
                QrState::Finishing
            }
            // `LoginEvent::Success` follows from the controller's own `Event::Success`.
            RemoteEvent::Token(_) => self.qr.clone(),
            // The session starts over; the panel says why under its title until a phone scans the new code.
            RemoteEvent::CaptchaRefused => {
                self.qr_notice = Some(QR_CAPTCHA_REFUSED);
                self.qr.clone()
            }
        };
    }

    fn start_countdown(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        let Dialog::Mfa(mfa) = &mut this.dialog else {
                            return false;
                        };
                        if mfa.step != Step::BackupWarning {
                            return false;
                        }
                        if this.frozen {
                            return false;
                        }
                        mfa.countdown = mfa.countdown.saturating_sub(1);
                        cx.notify();
                        mfa.countdown > 0
                    })
                    .unwrap_or(false);
                if !keep {
                    return;
                }
            }
        })
        .detach();
    }

    // ---- what the user does ----

    fn submit_focused(&mut self, cx: &mut Context<Self>) {
        match &self.dialog {
            Dialog::None => self.log_in(cx),
            Dialog::Mfa(mfa) if matches!(mfa.step, Step::Totp | Step::Backup | Step::Sms) => {
                self.confirm_mfa(cx)
            }
            _ => {}
        }
    }

    fn resolved_login_value(&self, cx: &Context<Self>) -> String {
        let raw = self.email.read(cx).text().trim().to_owned();
        if is_phone_like(&raw) {
            format!("{}{raw}", country_dial_prefix(self.country_idx))
        } else {
            raw
        }
    }

    fn log_in(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let login = self.resolved_login_value(cx);
        let password = Zeroizing::new(self.password.read(cx).text().to_owned());
        self.login_error = login.is_empty().then(|| REQUIRED.to_owned());
        self.password_error = password.is_empty().then(|| REQUIRED.to_owned());
        if login.is_empty() || password.is_empty() {
            cx.notify();
            return;
        }
        self.busy = true;
        self.send(Command::Login {
            login,
            password,
            undelete: false,
        });
        cx.notify();
    }

    fn forgot_password(&mut self, cx: &mut Context<Self>) {
        let login = self.resolved_login_value(cx);
        if login.is_empty() {
            self.login_error = Some(REQUIRED.to_owned());
            cx.notify();
            return;
        }
        self.login_error = None;
        self.send(Command::Forgot { login });
        cx.notify();
    }

    fn confirm_mfa(&mut self, cx: &mut Context<Self>) {
        let code = self.code.read(cx).text().trim().to_owned();
        let Dialog::Mfa(mfa) = &mut self.dialog else {
            return;
        };
        if mfa.busy || code.is_empty() {
            return;
        }
        let kind = match mfa.step {
            Step::Sms => MfaKind::Sms,
            Step::Backup => MfaKind::Backup,
            _ => MfaKind::Totp,
        };
        mfa.busy = true;
        mfa.error = None;
        let _ = self.commands.send(Command::Mfa { kind, code });
        cx.notify();
    }

    /// "Authenticate with a passkey or security key" (`Z` in module 397404): the challenge of the method goes to the
    /// system's prompt over `window` (a handle, 0 for none), and its credential goes back as the code of
    /// `POST /auth/mfa/webauthn`. A prompt that ends without a credential shows the slide's one error sentence.
    fn authenticate_with_key(&mut self, window: isize, cx: &mut Context<Self>) {
        let Dialog::Mfa(mfa) = &mut self.dialog else {
            return;
        };
        if mfa.busy {
            return;
        }
        let challenge = mfa
            .challenge
            .methods
            .iter()
            .find_map(|method| match method {
                MfaMethod::WebAuthn(challenge) => Some(challenge.clone()),
                _ => None,
            });
        let Some(challenge) = challenge else {
            mfa.error = Some(WEBAUTHN_FAILED.to_owned());
            cx.notify();
            return;
        };
        mfa.busy = true;
        mfa.error = None;
        let answer = crate::webauthn::start(crate::webauthn::Kind::Get, window, challenge);
        cx.spawn(async move |this, cx| {
            let answer = answer.await.unwrap_or(Err(dc_webauthn::Error::Cancelled));
            this.update(cx, |this, cx| this.key_answered(answer, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    /// The prompt closed: its credential is posted as the second factor, anything else ends the attempt.
    fn key_answered(&mut self, answer: crate::webauthn::Answer, cx: &mut Context<Self>) {
        let Dialog::Mfa(mfa) = &mut self.dialog else {
            return;
        };
        if mfa.step != Step::WebAuthn {
            // The person went elsewhere while the prompt was open.
            mfa.busy = false;
            return;
        }
        match answer {
            Ok(credential) => {
                let _ = self.commands.send(Command::Mfa {
                    kind: MfaKind::WebAuthn,
                    code: credential,
                });
            }
            Err(_) => {
                mfa.busy = false;
                mfa.error = Some(WEBAUTHN_FAILED.to_owned());
            }
        }
        cx.notify();
    }

    fn goto_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Dialog::Mfa(mfa) = &mut self.dialog else {
            return;
        };
        mfa.step = step;
        mfa.error = None;
        mfa.countdown = BACKUP_WAIT;
        self.code.update(cx, |editor, _| editor.set_text(""));
        match step {
            Step::Sms => self.send(Command::SendSms),
            Step::BackupWarning => self.start_countdown(cx),
            _ => {}
        }
        self.want_focus = Some(Wanted::Code);
        cx.notify();
    }

    /// The widget's answers: a person solved it (the token goes back with the resend), it expired, or it failed.
    fn poll_captcha(&mut self, cx: &mut Context<Self>) {
        for event in self.captcha_events(cx) {
            match event {
                CaptchaEvent::Solved(token) => {
                    tracing::debug!(
                        "captcha: token handed to the request: {}",
                        dc_webhost::token_print(&token)
                    );
                    let Dialog::Captcha(challenge) = &self.dialog else {
                        return;
                    };
                    let answer = CaptchaAnswer {
                        key: token,
                        rqtoken: challenge.rqtoken.clone(),
                        session_id: challenge.session_id.clone(),
                    };
                    self.captcha_host = None;
                    self.dialog = match self.captcha_behind.take() {
                        Some(mut mfa) => {
                            mfa.busy = true;
                            Dialog::Mfa(mfa)
                        }
                        None => {
                            self.busy = !std::mem::take(&mut self.captcha_for_qr);
                            Dialog::None
                        }
                    };
                    self.send(Command::CaptchaSolved(answer));
                    cx.notify();
                    return;
                }
                CaptchaEvent::Failed => {
                    self.captcha_failed = true;
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    /// What the widget in the surface and the page in the browser said since the last look. A surface that failed, or
    /// that has not shown the widget within [`CAPTCHA_RENDER_WAIT`], is dropped and counts as a failure, so the slot
    /// offers the browser instead of staying empty.
    fn captcha_events(&mut self, cx: &mut Context<Self>) -> Vec<CaptchaEvent> {
        let mut events = Vec::new();
        let mut failure = None;
        if let Some(host) = &self.captcha_host {
            for event in host.poll() {
                if let HostEvent::Failed(why) = &event {
                    failure = Some(why.clone());
                    continue;
                }
                match captcha_event(&event) {
                    Some(CaptchaEvent::Rendered) => self.captcha_rendered = true,
                    Some(CaptchaEvent::ScriptLoaded) => self.captcha_script = true,
                    Some(CaptchaEvent::Challenge(open)) => {
                        self.captcha_challenge = open;
                        cx.notify();
                    }
                    Some(CaptchaEvent::Failed) => {
                        failure = Some("the widget reported an error".to_owned())
                    }
                    Some(event) => events.push(event),
                    None => {}
                }
            }
            // A script request that hangs (no answer, no error) leaves the page waiting for good: one reload asks again.
            // The loopback page reports over the loopback, not to the view: no deadline for it here.
            let watched = self.captcha_loopback.is_none();
            if watched
                && !self.captcha_script
                && !self.captcha_reloaded
                && self
                    .captcha_opened
                    .is_some_and(|opened| opened.elapsed() >= CAPTCHA_SCRIPT_WAIT)
            {
                tracing::warn!(
                    "captcha: hCaptcha's script has not arrived in {}s, loading the page again",
                    CAPTCHA_SCRIPT_WAIT.as_secs()
                );
                self.captcha_reloaded = true;
                host.reload();
            }
            let waited = self
                .captcha_opened
                .is_some_and(|opened| opened.elapsed() >= CAPTCHA_RENDER_WAIT);
            if watched && failure.is_none() && !self.captcha_rendered && waited {
                failure = Some(format!(
                    "the widget did not show within {}s",
                    CAPTCHA_RENDER_WAIT.as_secs()
                ));
            }
        }
        if let Some(why) = failure {
            tracing::warn!("captcha: the web view cannot show it: {why}");
            self.captcha_host = None;
            self.captcha_failed = true;
            cx.notify();
        }
        if !self.captcha_offered
            && self
                .captcha_opened
                .is_some_and(|opened| opened.elapsed() >= CAPTCHA_BROWSER_OFFER)
        {
            self.captcha_offered = true;
            cx.notify();
        }
        if let Some(browser) = &self.captcha_browser {
            events.extend(browser.poll());
        }
        if let Some(loopback) = &self.captcha_loopback {
            events.extend(
                loopback
                    .poll()
                    .into_iter()
                    .filter(|event| !matches!(event, CaptchaEvent::Failed)),
            );
        }
        if events
            .iter()
            .any(|event| matches!(event, CaptchaEvent::Solved(_)))
        {
            self.captcha_browser = None;
            self.captcha_loopback = None;
        }
        // The browser page's own errors are shown there; the slot keeps saying where to look.
        if self.captcha_browser.is_some() {
            events.retain(|event| !matches!(event, CaptchaEvent::Failed));
        }
        events
    }

    /// Forgets everything about the last captcha before a new one opens.
    fn reset_captcha(&mut self) {
        self.captcha_host = None;
        self.captcha_browser = None;
        self.captcha_no_runtime = false;
        self.captcha_opened = None;
        self.captcha_rendered = false;
        self.captcha_script = false;
        self.captcha_reloaded = false;
        self.captcha_challenge = false;
        self.captcha_loopback = None;
        self.captcha_offered = false;
        self.captcha_poll = None;
    }

    /// Looks at the captcha's answers every 100 ms while its dialog is up.
    fn start_captcha_poll(&mut self, cx: &mut Context<Self>) {
        self.captcha_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if this.update(cx, |this, cx| this.poll_captcha(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// Serves the open captcha on a loopback page and opens it in the system browser. The surface goes: the captcha is
    /// solved in one place only.
    fn captcha_in_browser(&mut self, cx: &mut Context<Self>) {
        let Dialog::Captcha(challenge) = &self.dialog else {
            return;
        };
        match BrowserCaptcha::serve(
            &challenge.sitekey,
            challenge.rqdata.as_deref(),
            challenge.serve_invisible,
        ) {
            Ok(browser) => {
                open_external(browser.url(), cx);
                self.captcha_host = None;
                self.captcha_browser = Some(browser);
            }
            Err(error) => tracing::warn!("captcha: the loopback page could not start: {error}"),
        }
        cx.notify();
    }

    /// "Or sign in with a passkey" (`J` in module 785161): asks for a challenge unless a sign in is already under way.
    /// `window` is the handle the system prompt will belong to.
    fn start_passkey(&mut self, window: isize, cx: &mut Context<Self>) {
        if self.passkey_active {
            return;
        }
        self.passkey_active = true;
        self.passkey_window = window;
        self.send(Command::Passkey);
        cx.notify();
    }

    /// The challenge came: the system prompt asks for any passkey of discord.com. A credential finishes the sign in;
    /// a prompt closed without one ends it quietly, as the official button's `.catch(() => {})` does.
    fn passkey_prompt(&mut self, options: String, cx: &mut Context<Self>) {
        let answer =
            crate::webauthn::start(crate::webauthn::Kind::Get, self.passkey_window, options);
        cx.spawn(async move |this, cx| {
            let answer = answer.await.unwrap_or(Err(dc_webauthn::Error::Cancelled));
            this.update(cx, |this, cx| {
                match answer {
                    Ok(credential) => this.send(Command::PasskeyCredential(credential)),
                    Err(_) => {
                        this.send(Command::PasskeyCancelled);
                        this.passkey_active = false;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keeps the widget's surface matched to the dialog: made when the captcha dialog opens, placed over its slot,
    /// dropped when the dialog goes.
    fn sync_captcha(
        &mut self,
        window: &mut Window,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.dialog, Dialog::Captcha(_)) {
            self.reset_captcha();
            return;
        }
        if self.captcha_opened.is_none() {
            self.captcha_opened = Some(std::time::Instant::now());
            self.start_captcha_poll(cx);
            tracing::debug!("captcha: solved in mode {:?}", self.captcha_mode);
            if self.captcha_mode == CaptchaMode::Browser {
                self.captcha_in_browser(cx);
            }
            if let Runtime::Missing = dc_webhost::runtime() {
                tracing::warn!("captcha: no WebView2 Runtime is installed");
                self.captcha_no_runtime = true;
                self.captcha_failed = true;
            }
        }
        let Dialog::Captcha(challenge) = &self.dialog else {
            return;
        };
        // The dialog is 400 x 380 in the middle; the widget's 302 x 76 frame sits 49px in and 268.5px down. While the
        // image challenge is open the surface covers the window, dimmed as under hCaptcha's overlay, with the checkbox
        // kept in its slot (`slotAt`) and the challenge centred.
        let slot = ((width - 400.) / 2. + 49., (height - 380.) / 2. + 268.5);
        let bounds = if self.captcha_challenge || self.captcha_mode == CaptchaMode::LoopbackWebView
        {
            (0., 0., width, height)
        } else {
            (slot.0, slot.1, 302., 78.)
        };
        let bounds = Placement::whole(Area::logical(bounds, window.scale_factor()));
        if let Some(host) = &self.captcha_host {
            if self.captcha_bounds != bounds {
                host.set_placement(bounds);
                host.evaluate(&if self.captcha_challenge {
                    format!("slotAt({},{})", slot.0, slot.1)
                } else {
                    "slotAt()".to_owned()
                });
                self.captcha_bounds = bounds;
            }
            return;
        }
        if self.captcha_failed || self.captcha_browser.is_some() {
            return;
        }
        let Some(dir) = crate::storage::data_dir().map(|dir| dir.join("captcha")) else {
            self.captcha_failed = true;
            return;
        };
        let made = match self.captcha_mode {
            CaptchaMode::LoopbackWebView => {
                match BrowserCaptcha::serve(
                    &challenge.sitekey,
                    challenge.rqdata.as_deref(),
                    challenge.serve_invisible,
                ) {
                    Ok(loopback) => {
                        let made = WebHost::site(window, dir, bounds, loopback.url());
                        self.captcha_loopback = Some(loopback);
                        made
                    }
                    Err(error) => {
                        tracing::warn!("captcha: the loopback page could not start: {error}");
                        self.captcha_failed = true;
                        return;
                    }
                }
            }
            mode => WebHost::captcha(
                window,
                dir,
                bounds,
                &challenge.sitekey,
                challenge.rqdata.as_deref(),
                challenge.serve_invisible,
                (mode == CaptchaMode::WebView).then_some(dc_proto::pin::USER_AGENT),
            ),
        };
        match made {
            Ok(host) => {
                self.captcha_host = Some(host);
                self.captcha_bounds = bounds;
            }
            Err(error) => {
                tracing::warn!("captcha: no surface: {error}");
                self.captcha_failed = true;
            }
        }
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.dialog, Dialog::Captcha(_)) {
            self.send(Command::CaptchaDismissed);
            self.captcha_for_qr = false;
            self.captcha_host = None;
            self.dialog = match self.captcha_behind.take() {
                Some(mfa) => Dialog::Mfa(mfa),
                None => Dialog::None,
            };
            self.busy = false;
            cx.notify();
            return;
        } else {
            self.send(Command::Reset);
        }
        self.dialog = Dialog::None;
        self.busy = false;
        self.code.update(cx, |editor, _| editor.set_text(""));
        self.want_focus = Some(Wanted::Email);
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "tab" && matches!(self.dialog, Dialog::None) {
            let to_password = self.email.focus_handle(cx).is_focused(window);
            let next = if to_password == !event.keystroke.modifiers.shift {
                self.password.focus_handle(cx)
            } else {
                self.email.focus_handle(cx)
            };
            window.focus(&next, cx);
            cx.stop_propagation();
        } else if event.keystroke.key == "escape" && !matches!(self.dialog, Dialog::None) {
            self.close_dialog(cx);
            cx.stop_propagation();
        }
    }
}

/// Seconds the backup code warning holds its button (`countdown` in the dialog).
const BACKUP_WAIT: u32 = 10;

// ---- drawing ----

pub(super) fn heading(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(24.))
        .line_height(px(32.))
        .font_weight(FontWeight(600.))
        .text_color(color("--text-strong"))
        .child(text.into())
}

pub(super) fn body(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(16.))
        .line_height(px(20.))
        .text_color(color("--text-default"))
        .child(text.into())
}

/// A paragraph with one bold run.
pub(super) fn rich(text: &str, bold: Range<usize>) -> StyledText {
    StyledText::new(text.to_owned()).with_highlights(vec![(
        bold,
        HighlightStyle {
            font_weight: Some(FontWeight(600.)),
            ..Default::default()
        },
    )])
}

/// `textButton`: a link-colored 14px button.
pub(super) fn text_button(id: &'static str, label: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(px(14.))
        .line_height(px(18.))
        .text_color(color("--text-brand"))
        .hover(|style| style.underline())
        .child(label.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Primary,
    Secondary,
}

fn button(id: &'static str, label: &str, look: Look) -> gpui::Stateful<gpui::Div> {
    button_with(id, label.to_owned().into_any_element(), look)
}

fn button_with(id: &'static str, content: AnyElement, look: Look) -> gpui::Stateful<gpui::Div> {
    let (background, border, text) = match look {
        Look::Primary => (
            color("--control-primary-background-default"),
            color("--control-primary-border-default"),
            color("--white"),
        ),
        Look::Secondary => (
            color("--control-secondary-background-default"),
            color("--border-muted"),
            color("--control-secondary-text-default"),
        ),
    };
    div()
        .id(id)
        .w_full()
        .h(px(40.))
        .flex_none()
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(16.))
        .line_height(px(20.))
        .font_weight(FontWeight(500.))
        .text_color(text)
        .child(content)
}

/// The three dots of a button that waits (`spinner` in the official `Button`).
fn dots() -> AnyElement {
    let dot = |index: usize, diameter: f32| {
        div()
            .size(px(diameter))
            .rounded_full()
            .bg(color("--white"))
            .with_animation(
                SharedString::from(format!("login-dot-{index}")),
                Animation::new(Duration::from_millis(1200)).repeat(),
                move |element, delta| {
                    let phase = (delta + 1. - index as f32 * 0.25) % 1.;
                    element.opacity(0.35 + 0.65 * (1. - phase))
                },
            )
    };
    div()
        .flex()
        .items_center()
        .gap(px(1.))
        .child(dot(0, 6.))
        .child(dot(1, 5.))
        .child(dot(2, 4.))
        .into_any_element()
}

/// The message row under a field: a 16px icon and 12px text in the critical color.
fn field_error(message: &str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(icon("login_error", 16., "--text-feedback-critical"))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(color("--text-feedback-critical"))
                .child(message.to_owned()),
        )
}

pub(super) fn label(text: &str, required: bool) -> gpui::Div {
    div()
        .h(px(20.))
        .flex()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text.to_owned()),
        )
        .when(required, |this| {
            this.child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-feedback-critical"))
                    .child("*"),
            )
        })
}

impl LoginView {
    fn background(&self, width: f32, height: f32) -> AnyElement {
        // `preserveAspectRatio="xMinYMin slice"` on a 1440 x 900 viewBox: scaled to cover, anchored top left.
        let scale = (width / 1440.).max(height / 900.);
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(color("--background-base-lowest"))
            .children(self.art.artwork.clone().map(|artwork| {
                img(artwork)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(1440. * scale))
                    .h(px(900. * scale))
                    .object_fit(ObjectFit::Fill)
            }))
            .children(
                (if crate::branding::selected() == crate::branding::IconSet::CloudCord {
                    Some(crate::branding::login_logo())
                } else {
                    self.art.logo.clone()
                })
                .map(|logo| {
                    img(logo)
                        .absolute()
                        .left(px(48.))
                        .top(px(48.))
                        .w(px(124.))
                        .h(px(24.))
                }),
            )
            .into_any_element()
    }

    fn input_box(
        &self,
        editor: &Entity<Editor>,
        height: f32,
        pad: f32,
        focused: bool,
        error: bool,
        focus: &str,
    ) -> gpui::Div {
        let border = if error {
            color("--border-feedback-critical")
        } else if focused {
            color(focus)
        } else {
            color("--input-border-default")
        };
        div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(color("--input-background-default"))
            .flex()
            .items_center()
            .px(px(pad))
            .child(div().flex_1().min_w(px(0.)).child(editor.clone()))
    }

    /// The email (or phone) and password fields with their labels and errors, as the page and the Add Account dialog
    /// draw them.
    fn form_fields(
        &mut self,
        label_gap: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Div) {
        let email_focused = self.email.focus_handle(cx).is_focused(window);
        let password_focused = self.password.focus_handle(cx).is_focused(window);
        let email_error = self.login_error.clone();
        let password_error = self.password_error.clone();
        let show = self.show_password;
        self.password
            .update(cx, |editor, _| editor.set_masked(!show));

        let email_text = self.email.read(cx).text().to_owned();
        let show_country = is_phone_like(&email_text);
        let countries = super::settings::phone_countries::COUNTRIES;
        let current_country = countries
            .get(self.country_idx)
            .or_else(|| countries.first());
        let country_chip_label = current_country.map_or_else(
            || "US +1".to_owned(),
            |c| format!("{} {}", c.alpha2, country_dial_prefix(self.country_idx)),
        );
        let country_popout = (show_country && self.country_popout_open).then(|| {
            let q = self.country_query.read(cx).text().to_owned();
            let matches: Vec<(usize, &'static super::settings::phone_countries::Country)> =
                countries
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| fuzzy_country_match(&q, c.name, c.code))
                    .collect();
            let list_el: AnyElement = if matches.is_empty() {
                div()
                    .py(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child(dc_intl::t("PoWNfe"))
                    .into_any_element()
            } else {
                div()
                    .id("login-country-scroller")
                    .h(px(184.))
                    .overflow_y_scroll()
                    .pb(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(matches.into_iter().map(|(idx, c)| {
                        let active = idx == self.country_idx;
                        div()
                            .id(SharedString::from(format!("login-country-{idx}")))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(3.))
                            .when(active, |d| d.bg(color("--background-mod-strong")))
                            .hover(|s| s.bg(color("--background-mod-subtle")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(13.))
                                    .line_height(px(18.))
                                    .text_color(color("--text-muted"))
                                    .child(c.name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(c.code),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.country_idx = idx;
                                this.country_popout_open = false;
                                cx.notify();
                            }))
                    }))
                    .into_any_element()
            };
            // `.phoneFieldPopout_iiqC5t`: 220x240 anchored above the input (`position="top"`).
            div()
                .id("login-country-popout")
                .occlude()
                .absolute()
                .bottom(px(48.))
                .left_0()
                .w(px(220.))
                .h(px(240.))
                .p(px(10.))
                .pb(px(0.))
                .rounded(px(5.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.35),
                    offset: gpui::point(px(0.), px(6.)),
                    blur_radius: px(16.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(30.))
                        .px(px(8.))
                        .rounded(px(4.))
                        .bg(color("--input-background-default"))
                        .border_1()
                        .border_color(color("--input-border-default"))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(self.country_query.clone()),
                        ),
                )
                .child(div().my(px(8.)).h(px(1.)).bg(color("--border-subtle")))
                .child(list_el)
        });

        // Module 916226 (`EmailOrPhoneInput`): 44px wrapper with animated country-code trigger + 1px divider when phone-like.
        let email_input = div()
            .relative()
            .child(
                div()
                    .w_full()
                    .h(px(44.))
                    .px(px(if show_country { 4. } else { 11. }))
                    .rounded(px(8.))
                    .bg(color("--input-background-default"))
                    .border(px(if email_error.is_some() { 2. } else { 1. }))
                    .border_color(if email_error.is_some() {
                        color("--text-feedback-critical")
                    } else if email_focused {
                        color("--text-link")
                    } else {
                        color("--input-border-default")
                    })
                    .flex()
                    .items_center()
                    .when(show_country, |row| {
                        row.child(
                            div()
                                .id("login-country-code-btn")
                                .px(px(8.))
                                .py(px(9.))
                                .rounded(px(4.))
                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                .cursor_pointer()
                                .flex_none()
                                .text_size(px(14.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(SharedString::from(country_chip_label))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.country_popout_open = !this.country_popout_open;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .w(px(1.))
                                .h(px(24.))
                                .mx(px(4.))
                                .bg(color("--border-subtle")),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .px(px(if show_country { 6. } else { 0. }))
                            .child(self.email.clone()),
                    ),
            )
            .children(country_popout);

        let email_field = div()
            .flex()
            .flex_col()
            .gap(px(label_gap))
            .child(label("Email or Phone Number", true))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(email_input)
                    .children(email_error.as_deref().map(field_error)),
            );
        let password_field = div()
            .flex()
            .flex_col()
            .gap(px(label_gap))
            .child(label("Password", true))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        self.input_box(
                            &self.password,
                            40.,
                            12.,
                            password_focused,
                            password_error.is_some(),
                            "--background-brand",
                        )
                        .child(
                            div()
                                .id("login-eye")
                                .absolute()
                                .right(px(3.))
                                .top(px(3.))
                                .size(px(32.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(icon(
                                    if show { "eye_slash" } else { "login_eye" },
                                    16.,
                                    "--text-strong",
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_password = !this.show_password;
                                    cx.notify();
                                })),
                        ),
                    )
                    .children(password_error.as_deref().map(field_error)),
            );

        (email_field, password_field)
    }

    /// The page's card, or the Add Account dialog's body when embedded.
    fn card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.embedded {
            self.add_account_body(window, cx)
        } else {
            self.login_card(window, cx)
        }
    }

    /// `renderDefault` of module 365225: the form beside the QR code, 32 apart, as the Add Account dialog's body
    /// (`design/dom/rail/accounts-modal-add-login`). Its title, Back and Continue are the dialog's.
    fn add_account_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (email_field, password_field) = self.form_fields(9., window, cx);
        let form = div()
            .w(px(358.))
            .pt(px(84.))
            .flex_none()
            .flex()
            .flex_col()
            .child(email_field.mb(px(19.)))
            .child(password_field)
            .child(
                div().mt(px(4.)).child(
                    text_button("add-account-forgot", "Forgot your password?")
                        .on_click(cx.listener(|this, _, _, cx| this.forgot_password(cx))),
                ),
            );
        div()
            .px(px(24.))
            .flex()
            .gap(px(32.))
            .child(form)
            .child(div().pt(px(16.)).child(self.qr_panel(cx)))
            .into_any_element()
    }

    fn login_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (email_field, password_field) = self.form_fields(8., window, cx);
        let log_in = button_with(
            "login-submit",
            if self.busy {
                dots()
            } else {
                "Log In".into_any_element()
            },
            Look::Primary,
        )
        .on_click(cx.listener(|this, _, _, cx| this.log_in(cx)));

        let main = div()
            .w(px(416.))
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(heading("Welcome back!"))
                    .child(body("We're so excited to see you again!")),
            )
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .child(email_field.mb(px(20.)))
                    .child(password_field)
                    .child(
                        div().mt(px(4.)).mb(px(20.)).h(px(19.)).flex().child(
                            text_button("login-forgot", "Forgot your password?")
                                .on_click(cx.listener(|this, _, _, cx| this.forgot_password(cx))),
                        ),
                    )
                    .child(div().mb(px(8.)).child(log_in))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(19.))
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(16.))
                                    .text_color(color("--text-muted"))
                                    .child("Need an account?"),
                            )
                            .child(
                                text_button("login-register", "Register").on_click(|_, _, cx| {
                                    cx.open_url("https://discord.com/register")
                                }),
                            ),
                    ),
            );

        div()
            .id("login-card")
            .occlude()
            .w(px(784.))
            .p(px(32.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.2),
                offset: gpui::point(px(0.), px(2.)),
                blur_radius: px(10.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .gap(px(64.))
            .child(main)
            .child(self.qr_panel(cx))
            .into_any_element()
    }

    fn qr_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let column = div()
            .w(px(240.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .justify_center();
        match &self.qr {
            QrState::Scanned { name, .. } => {
                let avatar = self
                    .avatar
                    .clone()
                    .or_else(|| self.art.default_avatar.clone());
                column
                    .child(self.scanned_avatar(avatar))
                    .child(div().mt(px(32.)).child(heading("Check your phone!")))
                    .child(
                        div()
                            .mt(px(7.))
                            .child(body(format!("Logging in as {name}"))),
                    )
                    .child(div().mt(px(18.)).child(
                        text_button("login-start-over", "Not me, start over").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.qr = QrState::Initializing;
                                this.send(Command::RestartQr);
                                cx.notify();
                            }),
                        ),
                    ))
                    .into_any_element()
            }
            state => {
                let matrix = match state {
                    QrState::Code(matrix) => Some(matrix.clone()),
                    _ => None,
                };
                let loading = matrix.is_none();
                let code = div()
                    .relative()
                    .size(px(176.))
                    .flex_none()
                    .rounded(px(4.))
                    .when(loading, |this| {
                        this.flex()
                            .items_center()
                            .justify_center()
                            .child(wandering_cubes())
                    })
                    .when_some(matrix, |this, matrix| {
                        this.bg(rgba(0xffffffff))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(8.))
                                    .top(px(8.))
                                    .size(px(160.))
                                    .child(draw_matrix(matrix)),
                            )
                            .children(
                                (if crate::branding::selected()
                                    == crate::branding::IconSet::CloudCord
                                {
                                    Some(crate::branding::qr_logo())
                                } else {
                                    self.art.qr_logo.clone()
                                })
                                .map(|logo| {
                                    img(logo)
                                        .absolute()
                                        .left(px(63.))
                                        .top(px(63.))
                                        .size(px(50.))
                                }),
                            )
                    });
                column
                    .child(code)
                    .child(div().mt(px(32.)).child(heading("Log in with QR Code")))
                    .child(
                        div()
                            .mt(px(8.))
                            .w(px(240.))
                            .text_center()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color(if self.qr_notice.is_some() {
                                "--text-feedback-critical"
                            } else {
                                "--text-default"
                            }))
                            // The panel's `errorMessage` takes the description's place (module 785161).
                            .child(match self.qr_notice {
                                Some(notice) => notice.into_any_element(),
                                None => rich(
                                    "Scan this with the Discord mobile app to log in instantly.",
                                    19..37,
                                )
                                .into_any_element(),
                            }),
                    )
                    .child(div().w(px(256.)).p(px(8.)).flex().justify_center().child(
                        text_button("login-passkey", "Or sign in with a passkey").on_click(
                            cx.listener(|this, _, window, cx| {
                                let parent = crate::webauthn::parent(window);
                                this.start_passkey(parent, cx)
                            }),
                        ),
                    ))
                    .into_any_element()
            }
        }
    }

    /// The avatar of the account that scanned the code, with the "online via mobile" badge cut out of its corner.
    fn scanned_avatar(&self, avatar: Option<Arc<Image>>) -> AnyElement {
        div()
            .relative()
            .size(px(120.))
            .flex_none()
            .children(avatar.map(|avatar| {
                img(avatar)
                    .size(px(120.))
                    .rounded_full()
                    .object_fit(ObjectFit::Cover)
            }))
            // The cut-out in the card's own color, then the phone.
            .child(
                div()
                    .absolute()
                    .left(px(80.))
                    .top(px(68.))
                    .w(px(40.))
                    .h(px(52.))
                    .rounded(px(8.))
                    .bg(color("--background-surface-high")),
            )
            .child(
                div()
                    .absolute()
                    .left(px(88.))
                    .top(px(76.))
                    .w(px(24.))
                    .h(px(36.))
                    .rounded(px(4.))
                    .bg(rgba(0x45a366ff))
                    .child(
                        div()
                            .absolute()
                            .left(px(3.))
                            .top(px(7.))
                            .size(px(18.))
                            .bg(color("--background-surface-high")),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(10.))
                            .top(px(28.))
                            .size(px(4.))
                            .rounded_full()
                            .bg(color("--background-surface-high")),
                    ),
            )
            .into_any_element()
    }
}

/// Draws the modules as filled runs. No quiet zone: the card around it is the white.
/// The `wanderingCubes` spinner (module 193433's `spinner-wandering-cubes`): two 10px cubes in a 32px box, 1.8s,
/// the second half a turn behind. Each key frame is eased in and out (`ease-in-out`).
pub(super) fn wandering_cubes() -> impl IntoElement {
    // (percent, x, y, turns' degrees, scale)
    const FRAMES: [(f32, f32, f32, f32, f32); 5] = [
        (0., 0., 0., 0., 1.),
        (0.25, 22., 0., -90., 0.5),
        (0.5, 22., 22., -180., 1.),
        (0.75, 0., 22., -270., 0.5),
        (1., 0., 0., -360., 1.),
    ];
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    let ease = |t: f32| {
        // cubic-bezier(.42, 0, .58, 1), solved for x by bisection.
        let bezier = |u: f32, a: f32, b: f32| {
            3. * (1. - u) * (1. - u) * u * a + 3. * (1. - u) * u * u * b + u * u * u
        };
        let (mut low, mut high) = (0f32, 1f32);
        for _ in 0..24 {
            let mid = (low + high) / 2.;
            if bezier(mid, 0.42, 0.58) < t {
                low = mid;
            } else {
                high = mid;
            }
        }
        bezier((low + high) / 2., 0., 1.)
    };
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let elapsed = START.elapsed().as_secs_f32();
            let origin = bounds.origin;
            for delay in [0f32, 0.9] {
                let phase = ((elapsed + delay) % 1.8) / 1.8;
                let at = FRAMES
                    .iter()
                    .rposition(|frame| frame.0 <= phase)
                    .unwrap_or(0)
                    .min(3);
                let (from, to) = (FRAMES[at], FRAMES[at + 1]);
                let t = ease((phase - from.0) / (to.0 - from.0));
                let lerp = |a: f32, b: f32| a + (b - a) * t;
                let (x, y, degrees, scale) = (
                    lerp(from.1, to.1),
                    lerp(from.2, to.2),
                    lerp(from.3, to.3),
                    lerp(from.4, to.4),
                );
                let (sin, cos) = degrees.to_radians().sin_cos();
                // The cube's corners around its center (5, 5), turned and scaled, then moved.
                let corner = |cx: f32, cy: f32| {
                    let (cx, cy) = (cx * scale, cy * scale);
                    gpui::point(
                        origin.x + px(5. + x + cx * cos - cy * sin),
                        origin.y + px(5. + y + cx * sin + cy * cos),
                    )
                };
                let mut path = gpui::PathBuilder::fill();
                path.move_to(corner(-5., -5.));
                path.line_to(corner(5., -5.));
                path.line_to(corner(5., 5.));
                path.line_to(corner(-5., 5.));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, color("--brand-400"));
                }
            }
            window.request_animation_frame();
        },
    )
    .size(px(32.))
    .flex_none()
}

/// The QR component of module 414121 as the two-factor dialog uses it: `side` square on white, `padding` all round
/// (`qrCodeContainer_d4-PpI`: `--space-8`) and corners of `radius` (`--radius-xs`, 4).
pub(in crate::ui) fn qr_code_card(
    text: &str,
    side: f32,
    padding: f32,
    radius: f32,
) -> Option<AnyElement> {
    let matrix = qr::matrix(text)?;
    Some(
        div()
            .flex_none()
            .size(px(side))
            .p(px(padding))
            .rounded(px(radius))
            .bg(rgba(0xffffffff))
            .child(draw_matrix(matrix))
            .into_any_element(),
    )
}

pub(super) fn draw_matrix(matrix: Matrix) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let side = f32::from(bounds.size.width) / matrix.size as f32;
            for y in 0..matrix.size {
                let mut x = 0;
                while x < matrix.size {
                    if !matrix.is_dark(x, y) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < matrix.size && matrix.is_dark(x, y) {
                        x += 1;
                    }
                    window.paint_quad(fill(
                        Bounds::new(
                            bounds.origin
                                + gpui::point(px(start as f32 * side), px(y as f32 * side)),
                            size(px((x - start) as f32 * side), px(side)),
                        ),
                        rgba(0x000000ff),
                    ));
                }
            }
        },
    )
    .size_full()
}

/// `authBox` as a dialog: 480 wide on the card color.
fn dialog_box() -> gpui::Stateful<gpui::Div> {
    div()
        .id("login-dialog")
        .occlude()
        .w(px(480.))
        .rounded(px(8.))
        .bg(color("--background-surface-high"))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.2),
            offset: gpui::point(px(0.), px(2.)),
            blur_radius: px(10.),
            spread_radius: px(0.),
            inset: false,
        }])
}

impl LoginView {
    fn close_button(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(id)
            .absolute()
            .top(px(12.))
            .right(px(12.))
            .size(px(40.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon("login_close", 20., "--control-icon-only-icon-default"))
            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
            .into_any_element()
    }

    fn mfa_dialog(&self, mfa: &Mfa, cx: &mut Context<Self>) -> AnyElement {
        let has = |wanted: &MfaMethod| mfa.challenge.methods.iter().any(|method| method == wanted);
        let title = heading("Multi-Factor Authentication");
        // "Verify with something else" only exists when the account has more than one method (`y` in module 397404).
        let several = mfa.challenge.methods.len() > 1;
        let verify_else = button("mfa-else", "Verify with something else", Look::Secondary)
            .on_click(cx.listener(|this, _, _, cx| this.goto_step(Step::Select, cx)));
        let confirm_enabled = !mfa.busy && !self.code.read(cx).text().trim().is_empty();
        let confirm = button_with(
            "mfa-confirm",
            if mfa.busy {
                dots()
            } else {
                "Confirm".into_any_element()
            },
            Look::Primary,
        )
        .when(!confirm_enabled, |this| this.opacity(0.5))
        .on_click(cx.listener(|this, _, _, cx| this.confirm_mfa(cx)));
        let code_field =
            |text: &str, placeholder: &str, editor: &Entity<Editor>, cx: &mut Context<Self>| {
                editor.update(cx, |editor, _| {
                    editor.set_placeholder(placeholder.to_owned())
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_center()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child(text.to_owned()),
                    )
                    .child(self.input_box(editor, 40., 12., true, false, "--background-brand"))
            };
        let error = mfa.error.clone().map(|message| {
            div()
                .mt(px(8.))
                .text_center()
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color("--text-feedback-critical"))
                .child(message)
        });
        let sub = |text: &str| {
            div()
                .mt(px(8.))
                .text_size(px(20.))
                .line_height(px(24.))
                .font_weight(FontWeight(600.))
                .text_color(color("--text-strong"))
                .child(text.to_owned())
        };

        let inner: AnyElement = match mfa.step {
            Step::Select => {
                let item = |id: &'static str, text: &str, step: Step, cx: &mut Context<Self>| {
                    div()
                        .id(id)
                        .h(px(50.))
                        .px(px(16.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--background-base-low"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(text.to_owned())
                        .child(icon("login_arrow", 20., "--text-muted"))
                        .on_click(cx.listener(move |this, _, _, cx| this.goto_step(step, cx)))
                };
                div()
                    .px(px(24.))
                    .pt(px(24.))
                    .pb(px(33.))
                    .child(title)
                    .child(sub("This extra step shows it's really you."))
                    .child(
                        div()
                            .mt(px(25.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .when(
                                mfa.challenge
                                    .methods
                                    .iter()
                                    .any(|method| matches!(method, MfaMethod::WebAuthn(_))),
                                |this| {
                                    this.child(item(
                                        "mfa-pick-webauthn",
                                        "Use a passkey or security key",
                                        Step::WebAuthn,
                                        cx,
                                    ))
                                },
                            )
                            .when(has(&MfaMethod::Totp), |this| {
                                this.child(item(
                                    "mfa-pick-totp",
                                    "Use your authenticator app",
                                    Step::Totp,
                                    cx,
                                ))
                            })
                            .when(has(&MfaMethod::Backup), |this| {
                                this.child(item(
                                    "mfa-pick-backup",
                                    "Use a backup code",
                                    Step::BackupWarning,
                                    cx,
                                ))
                            })
                            .when(has(&MfaMethod::Sms), |this| {
                                this.child(item(
                                    "mfa-pick-sms",
                                    "Use a code sent to your phone",
                                    Step::Sms,
                                    cx,
                                ))
                            }),
                    )
                    .into_any_element()
            }
            Step::BackupWarning => {
                let waiting = mfa.countdown > 0;
                let para = |text: StyledText, top: f32, height: f32| {
                    div()
                        .mt(px(top))
                        .h(px(height))
                        .text_center()
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .text_color(color("--text-default"))
                        .child(text)
                };
                let last = if waiting {
                    let head = "If you do not have access to any other methods, the button below will activate in ";
                    let seconds = mfa.countdown.to_string();
                    rich(
                        &format!("{head}{seconds} seconds."),
                        head.len()..head.len() + seconds.len(),
                    )
                } else {
                    StyledText::new(
                        "If you do not have access to any other methods, use the other button below to proceed.",
                    )
                };
                let sure = button_with(
                    "mfa-sure",
                    if waiting {
                        dots()
                    } else {
                        "I'm sure, use a backup code".into_any_element()
                    },
                    Look::Primary,
                )
                .when(waiting, |this| this.opacity(0.5))
                .on_click(cx.listener(|this, _, _, cx| {
                    if matches!(&this.dialog, Dialog::Mfa(mfa) if mfa.countdown == 0) {
                        this.goto_step(Step::Backup, cx);
                    }
                }));
                div()
                    .px(px(24.))
                    .pt(px(24.))
                    .pb(px(24.))
                    .child(title)
                    .child(sub("Slow down! Are you sure?"))
                    .child(para(
                        StyledText::new("Backup codes can only be used one time each and are for emergency access to your account!"),
                        23.,
                        41.,
                    ))
                    .child(para(
                        StyledText::new("If you have access to any of your other methods, select \u{201c}Verify with something else\u{201d} to go back."),
                        13.,
                        40.,
                    ))
                    .child(para(last, 0., 41.))
                    .child(
                        div()
                            .mt(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .children(several.then_some(verify_else))
                            .child(sure),
                    )
                    .into_any_element()
            }
            Step::WebAuthn => {
                // The button waits (`loading`) while the system prompt is open.
                let authenticate = button_with(
                    "mfa-webauthn",
                    if mfa.busy {
                        dots()
                    } else {
                        "Authenticate with a passkey or security key".into_any_element()
                    },
                    Look::Primary,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let parent = crate::webauthn::parent(window);
                    this.authenticate_with_key(parent, cx)
                }));
                div()
                    .child(div().px(px(24.)).pt(px(24.)).child(title))
                    .children(error.map(|error| div().px(px(24.)).pt(px(16.)).child(error)))
                    .child(
                        div()
                            .px(px(24.))
                            .pt(px(24.))
                            .pb(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .children(several.then_some(verify_else))
                            .child(authenticate),
                    )
                    .into_any_element()
            }
            step => {
                let (text, placeholder, header) = match step {
                    Step::Backup => ("Enter Discord Backup Code", "8-digit backup code", None),
                    Step::Sms => (
                        "Enter Discord SMS Code",
                        "6-digit authentication code",
                        Some(mfa.phone.clone()),
                    ),
                    _ => (
                        "Enter Discord Auth Code",
                        "6-digit authentication code",
                        None,
                    ),
                };
                let field = code_field(text, placeholder, &self.code, cx);
                let field = if step == Step::Sms {
                    // The input and its "Resend SMS?" button share a row.
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .child(text.to_owned()),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().flex_1().child(self.input_box(
                                    &self.code,
                                    40.,
                                    12.,
                                    true,
                                    false,
                                    "--background-brand",
                                )))
                                .child(
                                    button("mfa-resend", "Resend SMS?", Look::Secondary)
                                        .w(px(125.62))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.send(Command::SendSms);
                                            cx.notify();
                                        })),
                                ),
                        )
                } else {
                    field
                };
                div()
                    .child(
                        div()
                            .px(px(24.))
                            .pt(px(24.))
                            .child(title)
                            .children(header.map(|phone| {
                                let text = match phone {
                                    Some(phone) => format!("We've sent a message to {phone}.  Please enter the code you received."),
                                    None => "Sending a message to your phone.".to_owned(),
                                };
                                div()
                                    .mt(px(8.))
                                    .text_center()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(text)
                            })),
                    )
                    .child(div().px(px(24.)).pt(px(24.)).pb(px(24.)).child(field).children(error))
                    .child(
                        div()
                            .px(px(24.))
                            .pb(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .children(several.then_some(verify_else))
                            .child(confirm),
                    )
                    .into_any_element()
            }
        };
        dialog_box()
            .relative()
            .child(inner)
            .child(self.close_button("mfa-close", cx))
            .into_any_element()
    }

    /// "Account Disabled" and "Account Scheduled for Deletion": a 480 card with the way back and the way to restore.
    fn account_dialog(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let (title, text) = if disabled {
            ("Account Disabled", "You cannot use it while it's disabled.")
        } else {
            (
                "Account Scheduled for Deletion",
                "Your account is scheduled to self-destruct soon.",
            )
        };
        dialog_box()
            .p(px(32.))
            .flex()
            .flex_col()
            .items_center()
            .child(heading(title))
            .child(div().mt(px(7.)).child(body(text)))
            .child(
                div().mt(px(20.)).w_full().child(
                    button("account-return", "Return to Login", Look::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                ),
            )
            .child(
                div()
                    .mt(px(7.))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-muted"))
                    .child("Change your mind?")
                    .child(text_button("account-restore", "Restore Account").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.dialog = Dialog::None;
                            this.send(Command::RestoreAccount);
                            cx.notify();
                        }),
                    )),
            )
            .into_any_element()
    }

    /// A message dialog over the card: title, text and one button, on the 400 wide `size-sm` modal.
    fn notice(
        &self,
        id: &'static str,
        title: &str,
        text: AnyElement,
        ok: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .occlude()
            .w(px(400.))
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
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .pt(px(16.))
                    .px(px(24.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .h(px(24.))
                            .text_size(px(20.))
                            .line_height(px(24.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(title.to_owned()),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-subtle"))
                            .child(text),
                    ),
            )
            .child(
                div().pt(px(16.)).px(px(24.)).pb(px(8.)).flex().child(
                    button("notice-ok", ok, Look::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                ),
            )
            .child(
                div()
                    .id("notice-close")
                    .absolute()
                    .top(px(12.))
                    .right(px(12.))
                    .size(px(40.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon("login_close", 20., "--control-icon-only-icon-default"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
            )
            .into_any_element()
    }

    /// "Wait! Are you human?": the 400 x 380 dialog. The widget itself is hCaptcha's own page in a surface that sits over
    /// the slot (`sync_captcha`); only what it cannot show is drawn here: why the widget is missing and the way to
    /// solve it in the browser, and, under the slot of a captcha left unsolved for a while, the same way out.
    fn captcha_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let notice = captcha_notice(
            self.captcha_failed,
            self.captcha_no_runtime,
            self.captcha_browser.is_some(),
        );
        let offer = notice.is_none() && !self.frozen && self.captcha_offered;
        let action = |id: &'static str, label: &'static str, action: CaptchaAction| {
            text_button(id, label).on_click(cx.listener(move |this, _, _, cx| match action {
                CaptchaAction::Browser => this.captcha_in_browser(cx),
                CaptchaAction::GetRuntime => open_external(dc_webhost::WEBVIEW2_DOWNLOAD, cx),
            }))
        };
        div()
            .id("captcha-dialog")
            .occlude()
            .relative()
            .w(px(400.))
            .h(px(380.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .overflow_hidden()
            .child(div().absolute().top_0().left_0().w_full().h(px(160.)).bg(
                gpui::linear_gradient(
                    160.,
                    gpui::linear_color_stop(rgba(0x333764ff), 0.),
                    gpui::linear_color_stop(color("--background-surface-high"), 1.),
                ),
            ))
            .children(self.art.mascot.clone().map(|mascot| {
                img(mascot)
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
                    .child(heading("Wait! Are you human?")),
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
                    .child("Please confirm you\u{2019}re not a robot."),
            )
            .child(
                div()
                    .absolute()
                    .left(px(48.))
                    .top(px(267.5))
                    .w(px(302.))
                    .h(px(76.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(16.))
                    .text_center()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color(if self.captcha_browser.is_some() {
                        "--text-default"
                    } else {
                        "--text-feedback-critical"
                    }))
                    .when_some(notice, |this, (text, actions)| {
                        this.flex_col().gap(px(8.)).child(text).child(
                            div()
                                .flex()
                                .gap(px(16.))
                                .children(actions.iter().enumerate().map(
                                    |(index, (kind, label))| {
                                        action(
                                            if index == 0 {
                                                "captcha-action-0"
                                            } else {
                                                "captcha-action-1"
                                            },
                                            label,
                                            *kind,
                                        )
                                    },
                                )),
                        )
                    }),
            )
            .when(offer, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(350.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(action(
                            "captcha-offer-browser",
                            "Trouble? Solve it in your browser",
                            CaptchaAction::Browser,
                        )),
                )
            })
            .child(
                div()
                    .id("captcha-close")
                    .absolute()
                    .top(px(7.))
                    .right(px(7.))
                    .size(px(40.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon("login_close", 20., "--control-icon-only-icon-default"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
            )
            .into_any_element()
    }
}

impl Render for LoginView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.want_focus.take() {
            Some(Wanted::Email) => window.focus(&self.email.focus_handle(cx), cx),
            Some(Wanted::Password) => window.focus(&self.password.focus_handle(cx), cx),
            Some(Wanted::Code) => window.focus(&self.code.focus_handle(cx), cx),
            None => {}
        }
        let (width, height) = (
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
        );
        self.sync_captcha(window, width, height, cx);
        let (center, overlay): (AnyElement, Option<AnyElement>) = match &self.dialog {
            Dialog::None => (self.card(window, cx), None),
            Dialog::Mfa(mfa) => (self.mfa_dialog(mfa, cx), None),
            Dialog::Disabled => (self.account_dialog(true, cx), None),
            Dialog::Deletion => (self.account_dialog(false, cx), None),
            Dialog::ForgotSent(login) => {
                let head = "We sent instructions to change your password to ";
                let text = format!("{head}{login}, please check both your inbox and spam folder.");
                let text = div().child(rich(&text, head.len()..head.len() + login.len()));
                let note = self.notice(
                    "forgot-sent",
                    "Instructions Sent",
                    text.into_any_element(),
                    "Okay",
                    cx,
                );
                (self.card(window, cx), Some(note))
            }
            // Module 365225's ONE_TIME_LOGIN modal (189213): the title, the body in body-md (`--text-default`) and Okay.
            Dialog::OneTimeLogin => {
                let note = self.notice(
                    "one-time-login",
                    dc_intl::t("6Ecyts"),
                    div()
                        .text_color(color("--text-default"))
                        .child(dc_intl::t("iAcrqV"))
                        .into_any_element(),
                    dc_intl::t("BddRzS"),
                    cx,
                );
                (self.card(window, cx), Some(note))
            }
            Dialog::Captcha(_) => (self.card(window, cx), Some(self.captcha_dialog(cx))),
            Dialog::PhoneVerification => {
                let note = self.notice(
                    "phone-verification",
                    "Verify your account",
                    div()
                        .child("This account asks for a phone verification. Sign in with the QR code on the page's right side instead.")
                        .into_any_element(),
                    "Okay",
                    cx,
                );
                (self.card(window, cx), Some(note))
            }
            Dialog::Suspended => {
                let note = self.notice(
                    "suspended",
                    "Account Suspended",
                    div()
                        .child("This account is suspended. Its standing page is on discord.com.")
                        .into_any_element(),
                    "Okay",
                    cx,
                );
                (self.card(window, cx), Some(note))
            }
        };
        if self.embedded {
            let pose = crate::ui::motion::modal_pose("login-dialog");
            if overlay.is_some() && (pose.opacity < 1. || pose.scrim < 1.) {
                window.request_animation_frame();
            }
            return div()
                .id("login")
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .font_family(super::SANS)
                .font_features(super::kerning())
                .text_size(px(16.))
                .line_height(px(22.))
                .text_color(color("--text-default"))
                .child(center)
                .children(overlay.map(|dialog| {
                    // The form sits in the dialog's body: the scrim starts at the window's origin, not the body's.
                    deferred(
                        gpui::anchored()
                            .position(gpui::point(px(0.), px(0.)))
                            .child(
                                div()
                                    .id("login-scrim")
                                    .occlude()
                                    .w(px(width))
                                    .h(px(height))
                                    .bg(pose.dim(rgba(0x000000b8)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                                    .child(div().posed(pose).child(dialog)),
                            ),
                    )
                    .with_priority(3)
                }))
                .into_any_element();
        }
        div()
            .id("login")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .size_full()
            .overflow_hidden()
            .font_family(super::SANS)
            .font_features(super::kerning())
            .text_size(px(16.))
            .line_height(px(22.))
            .text_color(color("--text-default"))
            .child(self.background(width, height))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(center),
            )
            .children(overlay.map(|dialog| {
                let pose = crate::ui::motion::modal_pose("login-dialog");
                // The login screen has no motion driver of its own (the main view's `motion::driver` is not in this
                // tree): while the dialog comes in, the next frame is asked for here.
                if pose.opacity < 1. || pose.scrim < 1. {
                    window.request_animation_frame();
                }
                deferred(
                    div()
                        .id("login-scrim")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .bg(pose.dim(rgba(0x000000b8)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                        .child(div().posed(pose).child(dialog)),
                )
                .with_priority(1)
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(32.))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(div().absolute().top_0().right_0().child(window_controls()))
            .into_any_element()
    }
}

#[cfg(test)]
mod email_or_phone_tests {
    use super::*;

    #[test]
    fn email_or_phone_916226_detection_and_country_fuzzy_search() {
        assert!(!is_phone_like("12"));
        assert!(is_phone_like("555"));
        assert!(is_phone_like("(555) 123-4567"));
        assert!(!is_phone_like("user@example.com"));
        assert!(!is_phone_like("+15551234567"));

        assert!(fuzzy_country_match("", "Turkey", "+90"));
        assert!(fuzzy_country_match("trk", "Turkey", "+90"));
        assert!(fuzzy_country_match("+90", "Turkey", "+90"));
        assert!(!fuzzy_country_match("xyz", "Turkey", "+90"));
        assert_eq!(dc_intl::t("hGOODh"), "Search a country");
        assert_eq!(dc_intl::t("PoWNfe"), "None");
    }
}

#[cfg(test)]
mod captcha_notice_tests {
    use super::{CaptchaAction, captcha_notice};

    #[test]
    fn the_widget_on_its_way_needs_no_notice() {
        assert_eq!(captcha_notice(false, false, false), None);
    }

    #[test]
    fn a_missing_runtime_says_so_and_offers_the_browser_and_the_download() {
        let (text, actions) = captcha_notice(true, true, false).expect("a notice");
        assert!(text.contains("WebView2 Runtime"));
        assert_eq!(
            actions
                .iter()
                .map(|(action, _)| *action)
                .collect::<Vec<_>>(),
            [CaptchaAction::Browser, CaptchaAction::GetRuntime]
        );
    }

    #[test]
    fn a_failed_web_view_offers_the_browser() {
        let (text, actions) = captcha_notice(true, false, false).expect("a notice");
        assert!(text.contains("could not load"));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, CaptchaAction::Browser);
    }

    #[test]
    fn a_captcha_in_the_browser_says_where_to_finish_it() {
        for (failed, no_runtime) in [(false, false), (true, false), (true, true)] {
            let (text, actions) = captcha_notice(failed, no_runtime, true).expect("a notice");
            assert!(text.contains("browser"));
            assert_eq!(actions, &[(CaptchaAction::Browser, "Open it again")]);
        }
    }
}

// gpui's test context comes with the capture feature's `test-support`.
#[cfg(all(test, feature = "capture"))]
mod add_account_tests {
    use super::*;

    fn embedded(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<LoginView>,
        &mut gpui::VisualTestContext,
        UnboundedReceiver<Command>,
    ) {
        let (commands, sent) = tokio::sync::mpsc::unbounded_channel();
        let (_events, events) = tokio::sync::mpsc::unbounded_channel();
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut login = LoginView::new(commands, events, None, cx);
            login.embed();
            login
        });
        cx.run_until_parked();
        (view, cx, sent)
    }

    /// The Add Account dialog's form takes the keyboard: the email field has the focus once drawn, typing lands in
    /// it, Tab moves to the password, and Continue sends both to the auth controller.
    #[gpui::test]
    fn the_add_account_form_takes_typing_and_logs_in(cx: &mut gpui::TestAppContext) {
        let (view, cx, mut sent) = embedded(cx);
        assert!(matches!(sent.try_recv(), Ok(Command::StartQr)));
        cx.simulate_input("me@example.com");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("hunter2");
        view.update(cx, |login, cx| {
            assert_eq!(login.email.read(cx).text(), "me@example.com");
            assert_eq!(login.password.read(cx).text(), "hunter2");
            assert!(login.shows_form());
            login.submit(cx);
            assert!(login.is_busy());
        });
        match sent.try_recv() {
            Ok(Command::Login {
                login,
                password,
                undelete,
            }) => {
                assert_eq!(login, "me@example.com");
                assert_eq!(password.as_str(), "hunter2");
                assert!(!undelete);
            }
            _ => panic!("Continue sent no login"),
        }
    }

    /// Continue with an empty form marks both fields required and sends nothing.
    #[gpui::test]
    fn an_empty_add_account_form_is_not_sent(cx: &mut gpui::TestAppContext) {
        let (view, cx, mut sent) = embedded(cx);
        let _ = sent.try_recv();
        view.update(cx, |login, cx| {
            login.submit(cx);
            assert_eq!(login.login_error.as_deref(), Some(REQUIRED));
            assert_eq!(login.password_error.as_deref(), Some(REQUIRED));
            assert!(!login.is_busy());
        });
        assert!(sent.try_recv().is_err());
    }
}
