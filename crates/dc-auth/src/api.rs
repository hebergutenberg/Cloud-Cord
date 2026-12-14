//! The auth REST calls, from `login`, `loginMFAv2`, `forgotPassword` and the remote auth screen of the pinned build
//! (modules 830215 and 785161; routes in module 652215: `LOGIN`, `LOGIN_MFA`, `LOGIN_SMS_SEND`, `FORGOT_PASSWORD`,
//! `REMOTE_AUTH_LOGIN`, `LOGOUT`). The headers are the pinned identity's.
//!
//! No call here carries an `authorization` header except `logout`, and no log line carries a body.

use crate::errors::{CaptchaAnswer, Failure, classify};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dc_proto::identity::Identity;
use dc_proto::pin;
use dc_proto::secrets::Token;
use reqwest::Method;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::Mutex;
use tracing::debug;
use zeroize::Zeroizing;

/// What the form holds. The password is wiped when this is dropped.
pub struct LoginRequest {
    pub login: String,
    pub password: Zeroizing<String>,
    pub undelete: bool,
}

/// `ea()` in module 46653: the methods the account offers, in the order the dialog starts with.
#[derive(Clone, PartialEq)]
pub struct MfaChallenge {
    pub ticket: String,
    pub methods: Vec<MfaMethod>,
    pub login_instance_id: Option<String>,
}

/// The ticket is a bearer of the half-finished login: it stays out of `{:?}`.
impl std::fmt::Debug for MfaChallenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MfaChallenge")
            .field(
                "methods",
                &self
                    .methods
                    .iter()
                    .map(MfaMethod::route)
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MfaMethod {
    /// The WebAuthn challenge, a JSON document.
    WebAuthn(String),
    Totp,
    Backup,
    Sms,
}

impl MfaMethod {
    /// The route segment of `LOGIN_MFA(type)`.
    pub fn route(&self) -> &'static str {
        match self {
            Self::WebAuthn(_) => "webauthn",
            Self::Totp => "totp",
            Self::Backup => "backup",
            Self::Sms => "sms",
        }
    }
}

/// How a `/auth/mfa/{type}` call is addressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MfaKind {
    Totp,
    Sms,
    Backup,
    WebAuthn,
}

impl MfaKind {
    fn route(self) -> &'static str {
        match self {
            Self::Totp => "totp",
            Self::Sms => "sms",
            Self::Backup => "backup",
            Self::WebAuthn => "webauthn",
        }
    }
}

pub enum LoginOutcome {
    Token(Token),
    Mfa(MfaChallenge),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForgotOutcome {
    /// Instructions were mailed to the address typed.
    Sent,
    /// The account signs in from a mailed link instead (`ONE_TIME_LOGIN`).
    OneTimeLogin,
}

/// `X-Context-Properties` of the login page's `GET /experiments`: base64 of `{"location":"Login"}`.
const LOGIN_CONTEXT: &str = "eyJsb2NhdGlvbiI6IkxvZ2luIn0=";

/// The page the logged-out client shows (`/login`), the `Referer` of its requests.
const LOGIN_PAGE: &str = "/login";

/// Where the logged-out desktop client's page lives: a clean profile of the pinned client opens
/// `https://discord.com/login` and sends its requests to that host, with that page as `Referer`
/// (`design/snapshot/TRAFFIC/login-page-logged-out.json`).
pub const LOGGED_OUT_ORIGIN: &str = "https://discord.com";
/// The REST root of the logged-out page.
pub const LOGGED_OUT_API_BASE: &str = "https://discord.com/api/v9";

/// The state of the logged-out page's initial `/experiments` (and `/apex/experiments` fallback) bootstrap.
/// Once settled (`Done`), it does not run again on this client, so a failed `/experiments` cannot succeed later
/// between a first login request and its captcha resend.
enum Bootstrap {
    Pending,
    Done { fingerprint: Option<String> },
}

/// The identity headers captured on a first request and reused on its captcha resend so `X-Fingerprint`,
/// `X-Installation-ID` and `X-Super-Properties` stay byte-for-byte identical even if window focus or process-wide
/// installation state changes while the captcha is being solved.
#[derive(Clone, Debug, PartialEq, Eq)]
struct IdentitySnapshot {
    fingerprint: Option<String>,
    installation_id: Option<String>,
    super_properties: String,
    cookies: Vec<(String, String)>,
}

/// The fields decoded from `X-Super-Properties` for comparing send #1 and send #2 in the debug log without printing
/// any id value.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SuperPropertiesFields {
    client_launch_id: Option<String>,
    launch_signature: Option<String>,
    client_heartbeat_session_id: Option<String>,
    client_app_state: Option<String>,
}

impl SuperPropertiesFields {
    fn decode(header: &str) -> Option<Self> {
        let bytes = STANDARD.decode(header).ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        let field = |name: &str| {
            value[name]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            client_launch_id: field("client_launch_id"),
            launch_signature: field("launch_signature"),
            client_heartbeat_session_id: field("client_heartbeat_session_id"),
            client_app_state: field("client_app_state"),
        })
    }
}

fn yes_no(present: bool) -> &'static str {
    if present { "yes" } else { "no" }
}

/// Summarises the identity headers of an auth send for the debug log without printing any header, id or cookie value.
fn format_identity_log(
    route: &str,
    current: &IdentitySnapshot,
    first: Option<&IdentitySnapshot>,
) -> String {
    let decoded = SuperPropertiesFields::decode(&current.super_properties);
    let cookie_names: Vec<&str> = current
        .cookies
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    let sp_present = !current.super_properties.is_empty();
    let has_launch = decoded
        .as_ref()
        .is_some_and(|fields| fields.client_launch_id.is_some());
    let has_signature = decoded
        .as_ref()
        .is_some_and(|fields| fields.launch_signature.is_some());
    let has_heartbeat = decoded
        .as_ref()
        .is_some_and(|fields| fields.client_heartbeat_session_id.is_some());
    let app_state = decoded
        .as_ref()
        .and_then(|fields| fields.client_app_state.as_deref())
        .unwrap_or("none");

    match first {
        None => format!(
            "{route}: identity headers: X-Fingerprint={}, X-Installation-ID={}, X-Super-Properties={} (client_launch_id={}, launch_signature={}, client_heartbeat_session_id={}, client_app_state={app_state}), cookies={cookie_names:?}",
            yes_no(current.fingerprint.is_some()),
            yes_no(current.installation_id.is_some()),
            yes_no(sp_present),
            yes_no(has_launch),
            yes_no(has_signature),
            yes_no(has_heartbeat),
        ),
        Some(first) => {
            let first_decoded = SuperPropertiesFields::decode(&first.super_properties);
            let fp_same = current.fingerprint == first.fingerprint;
            let inst_same = current.installation_id == first.installation_id;
            let sp_same = current.super_properties == first.super_properties;
            let launch_same = decoded.as_ref().map(|fields| &fields.client_launch_id)
                == first_decoded
                    .as_ref()
                    .map(|fields| &fields.client_launch_id);
            let sig_same = decoded.as_ref().map(|fields| &fields.launch_signature)
                == first_decoded
                    .as_ref()
                    .map(|fields| &fields.launch_signature);
            let hb_same = decoded
                .as_ref()
                .map(|fields| &fields.client_heartbeat_session_id)
                == first_decoded
                    .as_ref()
                    .map(|fields| &fields.client_heartbeat_session_id);
            let state_same = decoded.as_ref().map(|fields| &fields.client_app_state)
                == first_decoded
                    .as_ref()
                    .map(|fields| &fields.client_app_state);
            let cookies_same = current.cookies == first.cookies;
            format!(
                "{route}: identity headers: X-Fingerprint={} (same={fp_same}), X-Installation-ID={} (same={inst_same}), X-Super-Properties={} (same={sp_same}, client_launch_id={}/same={launch_same}, launch_signature={}/same={sig_same}, client_heartbeat_session_id={}/same={hb_same}, client_app_state={app_state}/same={state_same}), cookies={cookie_names:?} (same={cookies_same})",
                yes_no(current.fingerprint.is_some()),
                yes_no(current.installation_id.is_some()),
                yes_no(sp_present),
                yes_no(has_launch),
                yes_no(has_signature),
                yes_no(has_heartbeat),
            )
        }
    }
}

pub struct AuthApi {
    http: wreq::Client,
    base: String,
    identity: Identity,
    bootstrap: Mutex<Bootstrap>,
    /// The identity snapshot carried by the last non-captcha POST to each route, reused on its captcha resend.
    captcha_context: std::sync::Mutex<HashMap<String, IdentitySnapshot>>,
    /// The page the requests come from: [`LOGGED_OUT_ORIGIN`] for the logged-out REST root, the web app's origin for
    /// any other.
    page: &'static str,
}

fn token_of(body: &Value) -> Option<Token> {
    body["token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .map(Token::new)
}

impl AuthApi {
    /// `base` is the REST root, `pin::API_BASE` outside tests.
    pub fn new(base: impl Into<String>, identity: Identity) -> Result<Self, dc_http::Error> {
        // The Discord client's handshake, header order and cookies (`dc_http::chromium`), with the header set every
        // request of the page carries.
        // Never sent twice by the client itself: a captcha answer is good for one request only.
        let http = dc_http::chromium::builder()
            .default_headers(dc_http::fixed_headers(&identity)?)
            .retry(wreq::retry::Policy::never())
            .build()?;
        let base = base.into().trim_end_matches('/').to_owned();
        let page = if base.starts_with(LOGGED_OUT_ORIGIN) {
            LOGGED_OUT_ORIGIN
        } else {
            pin::WEBAPP_ORIGIN
        };
        Ok(Self {
            http,
            base,
            identity,
            bootstrap: Mutex::new(Bootstrap::Pending),
            captcha_context: std::sync::Mutex::new(HashMap::new()),
            page,
        })
    }

    pub fn pinned(identity: Identity) -> Result<Self, dc_http::Error> {
        Self::new(pin::API_BASE, identity)
    }

    /// The system language the requests carry, for the QR login's socket.
    pub(crate) fn locale(&self) -> &str {
        &self.identity.system.locale
    }

    fn current_identity(&self, fingerprint: Option<String>, url: &str) -> IdentitySnapshot {
        IdentitySnapshot {
            fingerprint,
            installation_id: dc_http::installation_id(),
            super_properties: self
                .identity
                .logged_out_super_properties_header(dc_http::focused()),
            cookies: dc_http::chromium::cookie_snapshot(url),
        }
    }

    /// A request of the logged-out page (module 596339's `prepareRequest`): `X-Super-Properties` without a heartbeat
    /// session, `X-Fingerprint` and `X-Installation-ID` from `identity`, the page's `Origin` (not on a `GET`) and the
    /// login page as its `Referer`.
    fn request_with(
        &self,
        method: Method,
        url: String,
        identity: &IdentitySnapshot,
    ) -> wreq::RequestBuilder {
        let mut request = self
            .http
            .request(method.clone(), url)
            .header("x-super-properties", &identity.super_properties)
            .header("referer", format!("{}{LOGIN_PAGE}", self.page));
        if let Some(fingerprint) = &identity.fingerprint
            && let Ok(value) = reqwest::header::HeaderValue::from_str(fingerprint)
        {
            request = request.header("x-fingerprint", value);
        }
        if let Some(installation) = &identity.installation_id
            && let Ok(value) = reqwest::header::HeaderValue::from_str(installation)
        {
            request = request.header("x-installation-id", value);
        }
        if dc_http::origin(&method).is_some() {
            request = request.header("origin", self.page);
        }
        request
    }

    /// Runs the logged-out page's initial `/experiments` request (and `/apex/experiments?surface=2` when no
    /// installation id is known yet), matching `AuthenticationStore.initialize` (module 46653). Safe to call from
    /// both the page-load warm-up and the first login request: later callers wait for the one in flight and reuse its
    /// settled result.
    pub async fn warm(&self) {
        let _ = self.prepare().await;
    }

    /// The installation id of this install (`installation_id_v3`): the logged-out page asks `GET /experiments` for
    /// it with the fingerprint, then `GET /apex/experiments?surface=2` when that gave none
    /// (`fetchInstallationExperiments`, module 620233). Known ids are kept ([`dc_http::set_installation_id`]).
    pub async fn installation(&self) -> Option<String> {
        if let Some(known) = dc_http::installation_id() {
            return Some(known);
        }
        let _ = self.prepare().await;
        dc_http::installation_id()
    }

    /// Fetches `X-Fingerprint` (and cookies / `X-Installation-ID`) once from `GET /experiments`, plus
    /// `GET /apex/experiments?surface=2` when no installation id is known yet, holding the bootstrap lock across both
    /// so no login request can race ahead. A failure settles as `None` and is not retried between a request and its
    /// captcha resend.
    async fn prepare(&self) -> Option<String> {
        let mut state = self.bootstrap.lock().await;
        if let Bootstrap::Done { fingerprint } = &*state {
            return fingerprint.clone();
        }
        let experiments_url = format!("{}/experiments?with_guild_experiments=true", self.base);
        let experiments_identity = self.current_identity(None, &experiments_url);
        let asked = std::time::Instant::now();
        let answer = self
            .request_with(Method::GET, experiments_url, &experiments_identity)
            // The login page's location, as it sends it (`{"location":"Login"}`,
            // TRAFFIC/login-page-logged-out.json).
            .header("x-context-properties", LOGIN_CONTEXT)
            .send()
            .await;
        dc_http::chromium::save_cookies();
        let mut fingerprint = None;
        let mut transport_ok = false;
        match answer {
            Ok(answer) => {
                transport_ok = true;
                let status = answer.status();
                debug!(
                    "experiments: {} after {}ms",
                    status.as_u16(),
                    asked.elapsed().as_millis()
                );
                if status.is_success()
                    && let Ok(body) = answer.json::<Value>().await
                {
                    if let Some(id) = body["installation"].as_str().filter(|id| !id.is_empty()) {
                        dc_http::set_installation_id(id);
                    }
                    fingerprint = body["fingerprint"]
                        .as_str()
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned);
                }
            }
            Err(error) => {
                debug!(
                    "experiments: no answer after {}ms: {error}",
                    asked.elapsed().as_millis()
                );
            }
        }
        if transport_ok && dc_http::installation_id().is_none() {
            let apex_url = format!("{}/apex/experiments?surface=2", self.base);
            let apex_identity = self.current_identity(fingerprint.clone(), &apex_url);
            let apex_asked = std::time::Instant::now();
            match self
                .request_with(Method::GET, apex_url, &apex_identity)
                .send()
                .await
            {
                Ok(answer) => {
                    dc_http::chromium::save_cookies();
                    let status = answer.status();
                    debug!(
                        "apex experiments: {} after {}ms",
                        status.as_u16(),
                        apex_asked.elapsed().as_millis()
                    );
                    if status.is_success()
                        && let Ok(body) = answer.json::<Value>().await
                        && let Some(id) = body["installation"].as_str().filter(|id| !id.is_empty())
                    {
                        dc_http::set_installation_id(id);
                    }
                }
                Err(error) => {
                    debug!(
                        "apex experiments: no answer after {}ms: {error}",
                        apex_asked.elapsed().as_millis()
                    );
                }
            }
        }
        *state = Bootstrap::Done {
            fingerprint: fingerprint.clone(),
        };
        fingerprint
    }

    async fn post(
        &self,
        route: &str,
        body: &Value,
        captcha: Option<&CaptchaAnswer>,
        token: Option<&Token>,
    ) -> Result<(u16, Value), Failure> {
        let url = format!("{}{route}", self.base);
        let (identity_headers, first_snapshot) = if captcha.is_some() {
            let saved = self
                .captcha_context
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(route)
                .cloned();
            match saved {
                Some(first) => {
                    let current = IdentitySnapshot {
                        fingerprint: first.fingerprint.clone(),
                        installation_id: first.installation_id.clone(),
                        super_properties: first.super_properties.clone(),
                        cookies: dc_http::chromium::cookie_snapshot(&url),
                    };
                    (current, Some(first))
                }
                None => {
                    let fingerprint = self.prepare().await;
                    (self.current_identity(fingerprint, &url), None)
                }
            }
        } else {
            let fingerprint = self.prepare().await;
            let current = self.current_identity(fingerprint, &url);
            self.captcha_context
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(route.to_owned(), current.clone());
            (current, None)
        };
        debug!(
            "{}",
            format_identity_log(route, &identity_headers, first_snapshot.as_ref())
        );

        let mut headers = HeaderMap::new();
        let mut put = |name: &'static str, value: &str| {
            if let (Ok(name), Ok(value)) = (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        };
        if let Some(answer) = captcha {
            let chars: Vec<char> = answer.key.chars().collect();
            tracing::debug!(
                "{route}: X-Captcha-Key {} chars, {}...{}, rqtoken {}, session {}",
                chars.len(),
                chars.iter().take(6).collect::<String>(),
                chars[chars.len().saturating_sub(6)..]
                    .iter()
                    .collect::<String>(),
                answer.rqtoken.is_some(),
                answer.session_id.is_some()
            );
            put("x-captcha-key", &answer.key);
            if let Some(rqtoken) = &answer.rqtoken {
                put("x-captcha-rqtoken", rqtoken);
            }
            if let Some(session) = &answer.session_id {
                put("x-captcha-session-id", session);
            }
        }
        if let Some(token) = token {
            put("authorization", token.expose());
        }
        let mut request = self
            .request_with(Method::POST, url, &identity_headers)
            .headers(headers);
        // `Value::Null` is a request with no body at all, as the page sends one without `body`.
        if !body.is_null() {
            request = request.json(body);
        }
        let answer = request.send().await.map_err(|_| Failure::Network)?;
        let status = answer.status().as_u16();
        dc_http::chromium::save_cookies();
        let text = answer.text().await.map_err(|_| Failure::Network)?;
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        if !(status == 400 && value["captcha_key"].is_array()) {
            self.captcha_context
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(route);
        }
        Ok((status, value))
    }

    /// `POST /auth/login`.
    pub async fn login(
        &self,
        request: &LoginRequest,
        captcha: Option<&CaptchaAnswer>,
    ) -> Result<LoginOutcome, Failure> {
        let body = json!({
            "login": request.login,
            "password": request.password.as_str(),
            "undelete": request.undelete,
            "login_source": null,
            "gift_code_sku_id": null,
        });
        let (status, answer) = self.post("/auth/login", &body, captcha, None).await?;
        if let Some(codes) = answer["captcha_key"].as_array() {
            tracing::debug!(
                "login: {status} with captcha codes {codes:?} {}",
                captcha_shape(&answer)
            );
        }
        if !(200..300).contains(&status) {
            return Err(classify(status, &answer));
        }
        if answer["mfa"].as_bool().unwrap_or(false) {
            return Ok(LoginOutcome::Mfa(challenge(&answer)));
        }
        token_of(&answer)
            .map(LoginOutcome::Token)
            .ok_or(Failure::Other {
                status,
                message: None,
            })
    }

    /// `POST /auth/mfa/{type}` with the ticket the login gave.
    pub async fn mfa(
        &self,
        kind: MfaKind,
        code: &str,
        challenge: &MfaChallenge,
        captcha: Option<&CaptchaAnswer>,
    ) -> Result<Token, Failure> {
        let body = json!({
            "code": code,
            "ticket": challenge.ticket,
            "login_source": null,
            "gift_code_sku_id": null,
            "login_instance_id": challenge.login_instance_id,
        });
        let route = format!("/auth/mfa/{}", kind.route());
        let (status, answer) = match self.post(&route, &body, captcha, None).await {
            Ok(answer) => answer,
            // The dialog of the pinned client shows the request error's own text under the field.
            Err(Failure::Network) => return Err(Failure::MfaInvalid(NETWORK_MESSAGE.to_owned())),
            Err(other) => return Err(other),
        };
        if (200..300).contains(&status) {
            return token_of(&answer).ok_or(Failure::Other {
                status,
                message: None,
            });
        }
        // A captcha demand is the HTTP layer's (400 only) and a suspended token the action's; everything else is
        // the sentence the dialog shows under the code field.
        if status != 429 {
            match classify(status, &answer) {
                Failure::Captcha(challenge) => return Err(Failure::Captcha(challenge)),
                Failure::Suspended => return Err(Failure::Suspended),
                _ => {}
            }
        }
        Err(Failure::MfaInvalid(mfa_message(
            kind, &route, status, &answer,
        )))
    }

    /// `POST /auth/mfa/sms/send`: the masked number the code went to.
    pub async fn send_sms(&self, challenge: &MfaChallenge) -> Result<String, Failure> {
        let body = json!({"ticket": challenge.ticket});
        let (status, answer) = match self.post("/auth/mfa/sms/send", &body, None, None).await {
            Ok(answer) => answer,
            Err(Failure::Network) => {
                return Err(Failure::Other {
                    status: 0,
                    message: Some(NETWORK_MESSAGE.to_owned()),
                });
            }
            Err(other) => return Err(other),
        };
        if (200..300).contains(&status) {
            return Ok(answer["phone"].as_str().unwrap_or_default().to_owned());
        }
        // `rejectWithError: false`: the rejection is the raw answer, so the dialog shows `body.message` (nothing when
        // the answer has none), a rate limit's included.
        if status != 429
            && let Failure::Captcha(challenge) = classify(status, &answer)
        {
            return Err(Failure::Captcha(challenge));
        }
        Err(Failure::Other {
            status,
            message: answer["message"].as_str().map(str::to_owned),
        })
    }

    /// `POST /auth/forgot`.
    pub async fn forgot_password(&self, login: &str) -> Result<ForgotOutcome, Failure> {
        let (status, answer) = self
            .post("/auth/forgot", &json!({"login": login}), None, None)
            .await?;
        if (200..300).contains(&status) {
            return Ok(if answer["method"].as_str() == Some("one_time_login") {
                ForgotOutcome::OneTimeLogin
            } else {
                ForgotOutcome::Sent
            });
        }
        Err(classify(status, &answer))
    }

    /// `POST /users/@me/remote-auth/login`: the encrypted token the scanned QR code was approved with, sent again
    /// with the answer when it asked for a captcha.
    /// Every exchange sent is numbered in the debug log, so a second send of one answer would show there.
    pub async fn remote_auth_login(
        &self,
        ticket: &str,
        captcha: Option<&CaptchaAnswer>,
    ) -> Result<String, Failure> {
        if captcha.is_none() {
            self.warm().await;
        }
        static SENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let url = format!("{}/users/@me/remote-auth/login", self.base);
        tracing::debug!(
            "remote auth login: send #{number}, with a captcha answer: {}, cookies {:?}",
            captcha.is_some(),
            dc_http::chromium::cookie_names(&url)
        );
        let (status, answer) = self
            .post(
                "/users/@me/remote-auth/login",
                &json!({"ticket": ticket}),
                captcha,
                None,
            )
            .await?;
        if (200..300).contains(&status) {
            return answer["encrypted_token"]
                .as_str()
                .map(str::to_owned)
                .ok_or(Failure::Other {
                    status,
                    message: None,
                });
        }
        // The captcha codes only ("captcha-required", "invalid-response"...): whether a token was refused or a new
        // challenge is wanted. They carry nothing of the account.
        if let Some(codes) = answer["captcha_key"].as_array() {
            tracing::debug!(
                "remote auth login: {status} with captcha codes {codes:?} {}",
                captcha_shape(&answer)
            );
        }
        Err(classify(status, &answer))
    }

    /// `POST /auth/passwordless/start` (`WEBAUTHN_PASSWORDLESS_CHALLENGE`, `YS` in module 917136), sent with no body:
    /// the WebAuthn options of a sign in with any passkey of discord.com, and the ticket that finishes it.
    pub async fn passkey_start(
        &self,
        captcha: Option<&CaptchaAnswer>,
    ) -> Result<PasskeyChallenge, Failure> {
        let (status, answer) = self
            .post("/auth/passwordless/start", &Value::Null, captcha, None)
            .await?;
        if !(200..300).contains(&status) {
            return Err(classify(status, &answer));
        }
        PasskeyChallenge::parse(&answer).ok_or(Failure::Other {
            status,
            message: None,
        })
    }

    /// `POST /auth/conditional/finish` (`WEBAUTHN_CONDITIONAL_UI_LOGIN`, `loginWebAuthn` in module 830215): the
    /// credential JSON of the system prompt and the ticket of [`AuthApi::passkey_start`]. The button of the login page
    /// passes no `source` and no `giftCodeSKUId`, so the body holds only these two. The request is tried twice
    /// (`retries: 1`) when no answer comes.
    pub async fn passkey_finish(
        &self,
        ticket: &str,
        credential: &str,
        captcha: Option<&CaptchaAnswer>,
    ) -> Result<Token, Failure> {
        let body = json!({"credential": credential, "ticket": ticket});
        let mut tries = 0;
        let (status, answer) = loop {
            tries += 1;
            match self
                .post("/auth/conditional/finish", &body, captcha, None)
                .await
            {
                Err(Failure::Network) if tries < 2 => continue,
                other => break other?,
            }
        };
        if !(200..300).contains(&status) {
            return Err(classify(status, &answer));
        }
        token_of(&answer).ok_or(Failure::Other {
            status,
            message: None,
        })
    }

    /// `POST /auth/logout`, with the token being retired. Best effort: the local token is dropped either way.
    pub async fn logout(&self, token: &Token) -> Result<(), Failure> {
        let body =
            json!({"provider": null, "token": null, "voip_provider": null, "voip_token": null});
        let (status, answer) = self.post("/auth/logout", &body, None, Some(token)).await?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        Err(classify(status, &answer))
    }
}

/// What `POST /auth/passwordless/start` answers: `{challenge, ticket}`. The challenge is the JSON document the system
/// prompt takes (`{"publicKey": {...}}`); the ticket is a bearer of the half-finished sign in and stays out of `{:?}`.
#[derive(Clone, PartialEq, Eq)]
pub struct PasskeyChallenge {
    pub challenge: String,
    pub ticket: String,
}

impl PasskeyChallenge {
    fn parse(answer: &Value) -> Option<Self> {
        let text = |name: &str| {
            answer[name]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            challenge: text("challenge")?,
            ticket: text("ticket")?,
        })
    }
}

impl std::fmt::Debug for PasskeyChallenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasskeyChallenge").finish_non_exhaustive()
    }
}

/// The text of a request that never got an answer: superagent's `crossDomainError` (module 333405), which the
/// pinned client's dialogs show as `e.message`. The line break is collapsed the way a web page's text collapses it.
pub const NETWORK_MESSAGE: &str = "Request has been terminated Possible causes: the network is offline, Origin is not allowed by Access-Control-Allow-Origin, the page is being unloaded, etc.";

/// Which parts of a captcha demand came, for the debug log: the service, the invisible mode and whether each value
/// is there, never the values.
fn captcha_shape(answer: &Value) -> String {
    let has = |name: &str| answer[name].as_str().is_some_and(|value| !value.is_empty());
    format!(
        "(service {:?}, invisible {}, rqdata {}, rqtoken {}, session {})",
        answer["captcha_service"].as_str().unwrap_or_default(),
        answer["should_serve_invisible"].as_bool().unwrap_or(false),
        has("captcha_rqdata"),
        has("captcha_rqtoken"),
        has("captcha_session_id")
    )
}

/// What the Multi-Factor dialog shows under the code field after a refused `/auth/mfa/{type}`. `loginMFAv2` (module
/// 830215) rethrows code 60008 as `Error(body.message)` and every other refusal as the `HTTPResponseError` (module
/// 620632), whose `message` is `METHOD url [status]`. The authenticator and backup slides (module 397404) show
/// `e.body?.message ?? e.message`; the SMS slide shows `e.message ?? e.body?.message`, which is always the former.
pub fn mfa_message(kind: MfaKind, route: &str, status: u16, body: &Value) -> String {
    let message = body["message"].as_str();
    if body["code"].as_u64() == Some(crate::errors::CODE_MFA_INVALID_CODE) {
        return message.unwrap_or_default().to_owned();
    }
    // The routes hold no digits, so the `\d+` -> `xxx` rewrite of the message changes nothing here.
    let request_error = format!("POST {route} [{status}]");
    match (kind, message) {
        (MfaKind::Sms, _) | (_, None) => request_error,
        (_, Some(message)) => message.to_owned(),
    }
}

fn challenge(answer: &Value) -> MfaChallenge {
    let mut methods = Vec::new();
    if let Some(webauthn) = answer["webauthn"].as_str() {
        methods.push(MfaMethod::WebAuthn(webauthn.to_owned()));
    }
    if answer["totp"].as_bool().unwrap_or(false) {
        methods.push(MfaMethod::Totp);
    }
    if answer["backup"].as_bool().unwrap_or(false) {
        methods.push(MfaMethod::Backup);
    }
    if answer["sms"].as_bool().unwrap_or(false) {
        methods.push(MfaMethod::Sms);
    }
    MfaChallenge {
        ticket: answer["ticket"].as_str().unwrap_or_default().to_owned(),
        methods,
        login_instance_id: answer["login_instance_id"].as_str().map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_code_shows_the_servers_sentence() {
        let body = json!({"code": 60008, "message": "Invalid two-factor code"});
        for kind in [MfaKind::Totp, MfaKind::Backup, MfaKind::Sms] {
            assert_eq!(
                mfa_message(kind, "/auth/mfa/totp", 400, &body),
                "Invalid two-factor code"
            );
        }
    }

    #[test]
    fn a_rate_limited_code_shows_the_message_except_for_sms() {
        let body = json!({"message": "You are being rate limited.", "retry_after": 2.5});
        assert_eq!(
            mfa_message(MfaKind::Totp, "/auth/mfa/totp", 429, &body),
            "You are being rate limited."
        );
        assert_eq!(
            mfa_message(MfaKind::Backup, "/auth/mfa/backup", 429, &body),
            "You are being rate limited."
        );
        // The SMS slide reads `e.message` first, and the request error's message is never empty.
        assert_eq!(
            mfa_message(MfaKind::Sms, "/auth/mfa/sms", 429, &body),
            "POST /auth/mfa/sms [429]"
        );
    }

    #[test]
    fn an_answer_without_a_message_shows_the_request_error() {
        assert_eq!(
            mfa_message(MfaKind::Totp, "/auth/mfa/totp", 502, &Value::Null),
            "POST /auth/mfa/totp [502]"
        );
        assert_eq!(
            mfa_message(MfaKind::Backup, "/auth/mfa/backup", 500, &json!({"x": 1})),
            "POST /auth/mfa/backup [500]"
        );
    }

    #[test]
    fn methods_keep_the_dialogs_order() {
        let answer = json!({"mfa": true, "ticket": "t", "sms": true, "backup": true, "totp": true,
            "webauthn": "{\"challenge\":1}", "login_instance_id": "i"});
        let found = challenge(&answer);
        assert_eq!(
            found
                .methods
                .iter()
                .map(MfaMethod::route)
                .collect::<Vec<_>>(),
            ["webauthn", "totp", "backup", "sms"]
        );
        assert_eq!(found.login_instance_id.as_deref(), Some("i"));
    }

    #[test]
    fn a_passkey_challenge_needs_both_fields() {
        let found = PasskeyChallenge::parse(
            &json!({"challenge": "{\"publicKey\":{}}", "ticket": "SECRET-TICKET"}),
        )
        .expect("challenge");
        assert_eq!(found.challenge, "{\"publicKey\":{}}");
        assert_eq!(found.ticket, "SECRET-TICKET");
        assert!(!format!("{found:?}").contains("SECRET-TICKET"));
        assert!(PasskeyChallenge::parse(&json!({"challenge": "x"})).is_none());
        assert!(PasskeyChallenge::parse(&json!({"challenge": "", "ticket": "t"})).is_none());
    }

    #[test]
    fn an_empty_token_is_no_token() {
        assert!(token_of(&json!({"token": ""})).is_none());
        assert!(token_of(&json!({"token": null})).is_none());
        assert!(token_of(&json!({"token": "a.b.c"})).is_some());
    }

    #[test]
    fn identity_log_summary_prints_no_secret_values() {
        let identity = Identity::new();
        let super_properties = identity.logged_out_super_properties_header(true);
        let first = IdentitySnapshot {
            fingerprint: Some("123456.SECRET-FP-VALUE".to_owned()),
            installation_id: Some("SECRET-INSTALL-ID".to_owned()),
            super_properties: super_properties.clone(),
            cookies: vec![
                ("__dcfduid".to_owned(), "SECRET-DC-COOKIE".to_owned()),
                ("_cfuvid".to_owned(), "SECRET-CF-COOKIE".to_owned()),
            ],
        };
        let second = first.clone();

        let line1 = format_identity_log("/users/@me/remote-auth/login", &first, None);
        let line2 = format_identity_log("/users/@me/remote-auth/login", &second, Some(&first));

        assert!(line1.contains("X-Fingerprint=yes"), "{line1}");
        assert!(line1.contains("X-Installation-ID=yes"), "{line1}");
        assert!(line1.contains("X-Super-Properties=yes"), "{line1}");
        assert!(line1.contains("client_launch_id=yes"), "{line1}");
        assert!(line1.contains("launch_signature=yes"), "{line1}");
        assert!(line1.contains("client_heartbeat_session_id=no"), "{line1}");
        assert!(line1.contains("client_app_state=focused"), "{line1}");
        assert!(line1.contains("[\"__dcfduid\", \"_cfuvid\"]"), "{line1}");

        assert!(line2.contains("X-Fingerprint=yes (same=true)"), "{line2}");
        assert!(
            line2.contains("X-Installation-ID=yes (same=true)"),
            "{line2}"
        );
        assert!(
            line2.contains(
                "X-Super-Properties=yes (same=true, client_launch_id=yes/same=true, launch_signature=yes/same=true, client_heartbeat_session_id=no/same=true, client_app_state=focused/same=true)"
            ),
            "{line2}"
        );
        assert!(
            line2.contains("cookies=[\"__dcfduid\", \"_cfuvid\"] (same=true)"),
            "{line2}"
        );

        for secret in [
            "SECRET-FP-VALUE",
            "SECRET-INSTALL-ID",
            "SECRET-DC-COOKIE",
            "SECRET-CF-COOKIE",
            identity.launch.client_launch_id.as_str(),
            identity.launch.launch_signature.as_str(),
            identity.launch.client_heartbeat_session_id.as_str(),
            super_properties.as_str(),
        ] {
            assert!(!line1.contains(secret), "{secret} leaked in {line1}");
            assert!(!line2.contains(secret), "{secret} leaked in {line2}");
        }
    }

    #[tokio::test]
    async fn failed_experiments_keeps_first_and_captcha_retry_headers_identical() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex as StdMutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        #[derive(Clone, Debug)]
        struct Recorded {
            path: String,
            headers: Vec<(String, String)>,
            body: Value,
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(StdMutex::new(Vec::<Recorded>::new()));
        let exp_calls = Arc::new(AtomicUsize::new(0));
        let log = seen.clone();
        let exp_counter = exp_calls.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let log = log.clone();
                let exp_counter = exp_counter.clone();
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    loop {
                        let (head, rest) = loop {
                            if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                                let rest = buffer.split_off(at + 4);
                                break (String::from_utf8_lossy(&buffer).into_owned(), rest);
                            }
                            let mut chunk = [0u8; 4096];
                            match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let mut lines = head.split("\r\n");
                        let mut first = lines.next().unwrap().split(' ');
                        let _method = first.next().unwrap();
                        let path = first.next().unwrap().split('?').next().unwrap().to_owned();
                        let headers: Vec<(String, String)> = lines
                            .filter_map(|line| line.split_once(": "))
                            .map(|(k, v)| (k.to_ascii_lowercase(), v.to_owned()))
                            .collect();
                        let length: usize = headers
                            .iter()
                            .find(|(k, _)| k == "content-length")
                            .and_then(|(_, v)| v.parse().ok())
                            .unwrap_or(0);
                        let mut body = rest;
                        while body.len() < length {
                            let mut chunk = [0u8; 4096];
                            match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => body.extend_from_slice(&chunk[..n]),
                            }
                        }
                        buffer = body.split_off(length);
                        let parsed = serde_json::from_slice(&body).unwrap_or(Value::Null);
                        let has_captcha = headers.iter().any(|(k, _)| k == "x-captcha-key");
                        log.lock().unwrap().push(Recorded {
                            path: path.clone(),
                            headers,
                            body: parsed,
                        });
                        let (status, extra_headers, answer) = match path.as_str() {
                            "/fail-exp/experiments" => {
                                let n = exp_counter.fetch_add(1, Ordering::SeqCst);
                                if n == 0 {
                                    (500, "", json!({"message": "Internal Server Error"}))
                                } else {
                                    (
                                        200,
                                        "set-cookie: _cfuvid=late-cookie; Path=/fail-exp\r\n",
                                        json!({"fingerprint": "999.late-fp", "installation": "late-install"}),
                                    )
                                }
                            }
                            "/fail-exp/apex/experiments" => (500, "", json!({"message": "err"})),
                            "/fail-exp/users/@me/remote-auth/login" if !has_captcha => (
                                400,
                                "",
                                json!({
                                    "captcha_key": ["captcha-required"],
                                    "captcha_service": "hcaptcha",
                                    "captcha_sitekey": "TEST-SITEKEY",
                                    "captcha_session_id": "TEST-SESSION",
                                    "captcha_rqdata": "TEST-RQDATA",
                                    "captcha_rqtoken": "TEST-RQTOKEN"
                                }),
                            ),
                            "/fail-exp/users/@me/remote-auth/login" => {
                                (200, "", json!({"encrypted_token": "ENC-TOKEN"}))
                            }
                            _ => (404, "", json!({})),
                        };
                        let text = answer.to_string();
                        let reply = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{extra_headers}content-length: {}\r\n\r\n{text}",
                            text.len()
                        );
                        if stream.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        dc_http::set_focused(true);
        let api = AuthApi::new(format!("http://{addr}/fail-exp"), Identity::new()).unwrap();
        let err = api
            .remote_auth_login("TICKET-1", None)
            .await
            .expect_err("first send asks for captcha");
        let Failure::Captcha(challenge) = err else {
            panic!("expected captcha, got {err:?}");
        };

        // Simulate window unfocusing (user switched to the browser) and a late global installation id arriving
        // before send #2.
        dc_http::set_focused(false);
        dc_http::set_installation_id("late-global-install");

        let answer = CaptchaAnswer {
            key: "TEST-CAPTCHA-TOKEN".to_owned(),
            rqtoken: challenge.rqtoken,
            session_id: challenge.session_id,
        };
        let encrypted = api
            .remote_auth_login("TICKET-1", Some(&answer))
            .await
            .expect("second send succeeds");
        dc_http::set_focused(true);
        assert_eq!(encrypted, "ENC-TOKEN");
        assert_eq!(
            exp_calls.load(Ordering::SeqCst),
            1,
            "/experiments must not be retried between send #1 and send #2"
        );

        let login_posts: Vec<Recorded> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|req| req.path == "/fail-exp/users/@me/remote-auth/login")
            .cloned()
            .collect();
        assert_eq!(login_posts.len(), 2);
        assert_eq!(login_posts[0].body, login_posts[1].body);

        let to_map = |headers: &[(String, String)]| -> BTreeMap<String, Vec<String>> {
            let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (k, v) in headers {
                map.entry(k.clone()).or_default().push(v.clone());
            }
            map
        };
        let first = to_map(&login_posts[0].headers);
        let mut second = to_map(&login_posts[1].headers);
        assert!(!first.contains_key("x-fingerprint"));
        assert!(!second.contains_key("x-fingerprint"));
        assert!(!first.contains_key("x-installation-id"));
        assert!(!second.contains_key("x-installation-id"));
        assert_eq!(
            second.remove("x-captcha-key"),
            Some(vec!["TEST-CAPTCHA-TOKEN".to_owned()])
        );
        assert_eq!(
            second.remove("x-captcha-rqtoken"),
            Some(vec!["TEST-RQTOKEN".to_owned()])
        );
        assert_eq!(
            second.remove("x-captcha-session-id"),
            Some(vec!["TEST-SESSION".to_owned()])
        );
        assert_eq!(
            first, second,
            "every non-captcha header must be identical between send #1 and send #2"
        );
    }
}
