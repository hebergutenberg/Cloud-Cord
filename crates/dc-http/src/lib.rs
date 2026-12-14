//! REST client with the pinned header set from `TRAFFIC/identify.json`.

use dc_proto::identity::Identity;
use dc_proto::pin;
use dc_proto::secrets::Token;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use thiserror::Error;
use tracing::{debug, info, warn};

pub mod chromium;
pub mod download;
pub mod plain;
pub mod redact;
pub mod spotify;
mod upload;
mod webhook;

pub use bytes::Bytes;
pub use upload::{Progress, UploadPosition, upload_failure_is_retried, upload_failure_status};
/// The connection a WebSocket of [`chromium::websocket`] runs on.
pub use wreq::Upgraded;

/// Solved CAPTCHA challenge headers sent alongside retried authenticated REST requests.
#[derive(Clone, PartialEq, Eq)]
pub struct CaptchaHeaders {
    pub key: String,
    pub rqtoken: Option<String>,
    pub session_id: Option<String>,
    pub super_properties_override: Option<String>,
}

impl std::fmt::Debug for CaptchaHeaders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CaptchaHeaders(<redacted>)")
    }
}

/// The answer of [`Client::fetch_public_timed`].
#[derive(Debug)]
pub struct PublicFetch {
    pub bytes: Vec<u8>,
    /// It went through the Discord client ([`chromium`]) rather than the plain one.
    pub discord: bool,
    /// The HTTP version of the answer (`HTTP/2.0`, `HTTP/1.1`).
    pub version: String,
    /// The answer came from another address than the one asked for.
    pub redirected: bool,
    /// From the request to its answer's headers.
    pub headers_after: Duration,
    /// From the request to the end of the body.
    pub total: Duration,
    /// The protocol announced where the body ends (a `Content-Length`, a chunked transfer, an HTTP/2 or later
    /// stream), and it arrived to that end: a body cut short would have been an error. `false` for an HTTP/1 body
    /// that ran until the connection closed, which may have closed early.
    pub framed: bool,
}

/// The address an answer came from, in one spelling for both clients, to tell a followed redirect.
trait AnsweredFrom {
    fn answered_from(&self) -> String;
}

impl AnsweredFrom for reqwest::Response {
    fn answered_from(&self) -> String {
        self.url().to_string()
    }
}

impl AnsweredFrom for wreq::Response {
    fn answered_from(&self) -> String {
        normalized_url(&self.uri().to_string())
    }
}

fn normalized_url(url: &str) -> String {
    reqwest::Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.to_string())
}

/// The answer of [`Client::fetch_public_limited`].
#[derive(Debug)]
pub enum LimitedGet {
    Body(Vec<u8>),
    /// An error status, with its reason phrase.
    Status(u16, String),
    /// The body is over the limit.
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConditionalGet {
    NotModified {
        etag: Option<String>,
    },
    Ok {
        etag: Option<String>,
        bytes: Vec<u8>,
    },
}

const MAX_RATE_LIMIT_RETRIES: u32 = 5;

/// Every network test runs under this bound, so a mock server that stops answering fails the test instead of
/// holding the test binary forever.
#[cfg(test)]
pub(crate) async fn test_bound<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), future)
        .await
        .expect("the test did not finish within 60 seconds")
}

/// Whether a request spends money or changes a paid plan: a purchase (`POST /store/skus/{sku}/purchase`), a
/// subscription made, changed or paid (`/users/@me/billing/subscriptions` and below, previews left out), a billing
/// order, a gift card redeemed, Boosts applied. Such a request is sent once: no rate limit retry here and no
/// transport retry in the client ([`Client::send`]); a second copy could charge twice.
pub fn spends_money(method: &Method, route: &str) -> bool {
    if *method == Method::GET {
        return false;
    }
    let path = route.split('?').next().unwrap_or(route);
    if path.ends_with("/preview") {
        return false;
    }
    (path.starts_with("/store/skus/") && path.ends_with("/purchase"))
        || path.starts_with("/users/@me/billing/subscriptions")
        || path.starts_with("/billing/")
        || path.starts_with("/users/@me/billing/invoices")
        || (path.starts_with("/guilds/") && path.ends_with("/premium/subscriptions"))
}

fn single_shot(method: &Method, route: &str) -> bool {
    if spends_money(method, route) {
        return true;
    }
    if *method == Method::GET {
        return false;
    }
    let path = route.split('?').next().unwrap_or(route);
    path.starts_with("/quests/") && (path.ends_with("/claim-reward") || path.ends_with("/enroll"))
}

/// A friend request or an accept (`sendRequest` / `addRelationship` of module 49229): the pinned client answers a 429
/// with its "too quickly" alert instead of sending it again.
fn relationship_write(method: &Method, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or(route);
    match path.strip_prefix("/users/@me/relationships") {
        Some("") => *method == Method::POST,
        Some(rest) => {
            *method == Method::PUT
                && rest
                    .strip_prefix('/')
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        }
        None => false,
    }
}

/// A route as the debug log writes it: the path only. Queries can carry what the user typed (a search) or a
/// refresh token, and debug logs leave the machine in bug reports.
fn log_path(route: &str) -> &str {
    route.split_once('?').map_or(route, |(path, _)| path)
}

fn diagnostic_route(route: &str) -> &str {
    match route.split_once('?') {
        Some((path, query))
            if query
                .split('&')
                .any(|pair| pair.starts_with("refresh_token=")) =>
        {
            path
        }
        _ => route,
    }
}

fn transport_error(error: wreq::Error, route: &str) -> Error {
    Error::Transport(Transport::Chromium(if diagnostic_route(route) != route {
        error.without_uri()
    } else {
        redact::chromium_error(error)
    }))
}

/// A request error keeps only the scheme, host and path of its address ([`redact::error`]), so neither its text nor
/// its debug form can show a query.
impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Error::Transport(Transport::Plain(redact::error(error)))
    }
}

impl From<wreq::Error> for Error {
    fn from(error: wreq::Error) -> Self {
        Error::Transport(Transport::Chromium(redact::chromium_error(error)))
    }
}

/// The failure of a request on the wire: from the Discord client ([`chromium`]) or the plain one ([`plain`]).
#[derive(Debug, Error)]
pub enum Transport {
    #[error(transparent)]
    Chromium(wreq::Error),
    #[error(transparent)]
    Plain(reqwest::Error),
}

impl Transport {
    /// The status of an answer the request was refused with (`error_for_status`).
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Transport::Chromium(error) => error.status(),
            Transport::Plain(error) => error.status(),
        }
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("request failed: {0}")]
    Transport(#[source] Transport),
    /// The text names the route's path only; `route` itself keeps its query for the caller.
    #[error("{} returned {status}", redact::url(route))]
    Status {
        route: String,
        status: StatusCode,
        body: Value,
    },
    /// Every attempt was answered 429. `retry_after` is what the last answer asked to wait, in seconds as the body
    /// carries it (`retry_after`), so a caller can hold off as the official client does.
    #[error("{} stayed rate limited", redact::url(route))]
    RateLimited {
        route: String,
        retry_after: Option<f64>,
    },
    #[error("invalid header value")]
    Header,
}

pub struct Client {
    /// Connection pool for `discordapp.com` API routes, kept strictly isolated from CDN/media hosts so image stalls
    /// or resets never interrupt message fetches or API requests.
    api_pool: Arc<std::sync::Mutex<PoolSlot>>,
    /// Per-host CDN/media connection pools (`cdn.discordapp.com`, `media.discordapp.net`, etc.), each with its own
    /// independent HTTP/2 connection and generation counter for coalesced hedging.
    cdn_pools: std::sync::RwLock<std::collections::HashMap<String, Arc<std::sync::Mutex<PoolSlot>>>>,
    /// Replaced when the account's token is renewed (`UPDATE_TOKEN`, module 631670 `KD`).
    token: std::sync::RwLock<Token>,
    identity: Identity,
    /// Called when Discord answers 401: the session is gone (`401` in `interceptResponse`, module 596339).
    unauthorized: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Called for a 4xx answer whose code says the account has limited access (module 30076: 340000 to 349999).
    limited_access: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Where routes are sent; a test points it at a local server.
    api_base: String,
    /// Fallback API base (`https://discord.com/api/v9`) tried automatically when the primary origin (`discordapp.com`)
    /// fails TCP/TLS connect (e.g. ISP DPI or split-tunnel rules that only allow `discord.com`).
    alt_api_base: Option<String>,
    /// Whether `alt_api_base` is currently active for this client after a connect failure on `api_base`.
    alt_api_origin: AtomicBool,
    /// Snapshot of the `x-super-properties` header sent when a route returned a 400 CAPTCHA challenge, so the
    /// retry sends the exact same client properties even if solving the CAPTCHA shifted window focus.
    captcha_super_properties: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

const ALT_WEBAPP_ORIGIN: &str = "https://discord.com";
const ALT_API_BASE: &str = "https://discord.com/api/v9";

#[derive(Clone, Copy)]
struct PoolProfile {
    keep_alive_interval: Duration,
    keep_alive_timeout: Duration,
    idle_timeout: Duration,
    max_idle_per_host: usize,
}

const API_POOL: PoolProfile = PoolProfile {
    keep_alive_interval: Duration::from_secs(20),
    keep_alive_timeout: Duration::from_secs(10),
    idle_timeout: Duration::from_secs(15),
    max_idle_per_host: 6,
};

const CDN_POOL: PoolProfile = PoolProfile {
    keep_alive_interval: Duration::from_secs(30),
    keep_alive_timeout: Duration::from_secs(15),
    idle_timeout: Duration::from_secs(15),
    max_idle_per_host: 8,
};

const COMPACT_PROBE_HEDGE_AFTER: Duration = Duration::from_millis(1000);
const COLD_API_HEDGE_AFTER: Duration = Duration::from_millis(1800);
const DEFAULT_CDN_HEDGE: Duration = Duration::from_secs(2);
const COLD_POOL_WAIT: Duration = Duration::from_secs(3);
const LIVE_POOL_PROTECT: Duration = Duration::from_secs(5);

struct PoolSlot {
    client: wreq::Client,
    generation: u64,
    compact_tls: bool,
    doh: bool,
    warm: bool,
    warming: bool,
    warm_notify: Arc<tokio::sync::Notify>,
    last_ok: Option<std::time::Instant>,
    last_reset: Option<std::time::Instant>,
    /// Coalesced hedge client for `generation`, preventing N stalled requests from spawning N competing pools.
    hedge: Option<(u64, wreq::Client, bool)>,
    #[cfg(test)]
    hedge_builds: usize,
}

impl PoolSlot {
    fn new(client: wreq::Client, compact_tls: bool) -> Self {
        Self {
            client,
            generation: 0,
            compact_tls,
            doh: chromium::doh_fallback_active(),
            warm: false,
            warming: false,
            warm_notify: Arc::new(tokio::sync::Notify::new()),
            last_ok: None,
            last_reset: None,
            hedge: None,
            #[cfg(test)]
            hedge_builds: 0,
        }
    }

    fn replace_client(&mut self, fresh: wreq::Client, compact_tls: bool, doh: bool, warm_now: bool) {
        self.client = fresh;
        self.compact_tls = compact_tls;
        self.doh = doh;
        self.generation = self.generation.saturating_add(1);
        self.warm = warm_now;
        self.warming = false;
        self.last_ok = warm_now.then(std::time::Instant::now);
        self.hedge = None;
        self.warm_notify.notify_waiters();
    }

    fn snapshot_state(
        &mut self,
        identity: &Identity,
        profile: PoolProfile,
    ) -> (wreq::Client, u64, bool, bool) {
        let want_compact = chromium::compact_tls_active();
        let want_doh = chromium::doh_fallback_active();
        if (want_compact != self.compact_tls || want_doh != self.doh)
            && let Ok(fresh) = build_pool_with_dns(identity, profile, want_compact, want_doh)
        {
            self.replace_client(fresh, want_compact, want_doh, false);
        }
        (
            self.client.clone(),
            self.generation,
            self.compact_tls,
            self.warm,
        )
    }

    fn snapshot(
        &mut self,
        identity: &Identity,
        profile: PoolProfile,
    ) -> (wreq::Client, u64, bool) {
        let (client, gen_id, compact, _) = self.snapshot_state(identity, profile);
        (client, gen_id, compact)
    }

    fn mark_ok(&mut self, expected_gen: u64) {
        if self.generation == expected_gen {
            self.warm = true;
            self.warming = false;
            self.last_ok = Some(std::time::Instant::now());
            self.warm_notify.notify_waiters();
        }
    }

    fn shared_hedge(
        &mut self,
        expected_gen: u64,
        use_compact: bool,
        identity: &Identity,
        profile: PoolProfile,
    ) -> Result<(wreq::Client, bool), Error> {
        if self.generation != expected_gen {
            return Ok((self.client.clone(), self.compact_tls));
        }
        if let Some((hedge_gen, client, compact)) = &self.hedge
            && *hedge_gen == expected_gen
            && (*compact || !use_compact)
        {
            return Ok((client.clone(), *compact));
        }
        let compact = use_compact || chromium::compact_tls_active();
        let client = build_pool(identity, profile, compact)?;
        #[cfg(test)]
        {
            self.hedge_builds += 1;
        }
        self.hedge = Some((expected_gen, client.clone(), compact));
        Ok((client, compact))
    }

    fn adopt_if_gen(&mut self, expected_gen: u64, fresh: wreq::Client, compact_tls: bool) -> bool {
        if self.generation == expected_gen {
            self.replace_client(fresh, compact_tls, chromium::doh_fallback_active(), true);
            true
        } else {
            false
        }
    }

    fn reset_debounced(&mut self, identity: &Identity, profile: PoolProfile) -> bool {
        let now = std::time::Instant::now();
        if self
            .last_reset
            .is_some_and(|prev| now.duration_since(prev) < LIVE_POOL_PROTECT)
        {
            return false;
        }
        self.last_reset = Some(now);
        let compact = chromium::compact_tls_active();
        let doh = chromium::doh_fallback_active();
        if let Ok(fresh) = build_pool_with_dns(identity, profile, compact, doh) {
            self.replace_client(fresh, compact, doh, false);
            return true;
        }
        false
    }

    fn reset_if_gen(
        &mut self,
        expected_gen: u64,
        identity: &Identity,
        profile: PoolProfile,
    ) -> bool {
        if self.generation != expected_gen {
            return false;
        }
        if self
            .last_ok
            .is_some_and(|ok| ok.elapsed() < LIVE_POOL_PROTECT)
        {
            return false;
        }
        self.reset_debounced(identity, profile)
    }
}

/// Ensures at most one HTTPS request warms a cold `PoolSlot` before concurrent siblings pile on, so startup API
/// and CDN bursts share one HTTP/2 socket instead of opening many simultaneous TLS handshakes.
struct WarmLeaderGuard {
    slot: Arc<std::sync::Mutex<PoolSlot>>,
    generation: u64,
}

impl Drop for WarmLeaderGuard {
    fn drop(&mut self) {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.generation == self.generation && guard.warming {
            guard.warming = false;
            guard.warm_notify.notify_waiters();
        }
    }
}

async fn acquire_cold_gate(
    slot: &Arc<std::sync::Mutex<PoolSlot>>,
    is_https: bool,
) -> Option<WarmLeaderGuard> {
    if !is_https {
        return None;
    }
    for attempt in 0..2 {
        let notified = {
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            if guard.warm {
                return None;
            }
            if !guard.warming {
                guard.warming = true;
                return Some(WarmLeaderGuard {
                    slot: Arc::clone(slot),
                    generation: guard.generation,
                });
            }
            if attempt == 1 {
                return None;
            }
            Arc::clone(&guard.warm_notify).notified_owned()
        };
        let _ = tokio::time::timeout(COLD_POOL_WAIT, notified).await;
    }
    None
}

/// Module 30076 `O`: a 4xx answer with a code from `USER_LIMITED_ACCESS_DEFAULT` (340000) to `USER_LIMITED_ACCESS_MAX`
/// (349999).
fn is_limited_access(status: StatusCode, body: &Value) -> bool {
    status.is_client_error()
        && body["code"]
            .as_u64()
            .is_some_and(|code| (340_000..=349_999).contains(&code))
}

/// The header set every request of the pinned client carries, shared with the login client (`dc-auth`): what module
/// 596339's `prepareRequest` sets, and what Chromium adds to a same-origin `fetch()` (`TRAFFIC/identify.json`).
/// `origin` and `referer` depend on the request ([`origin`], [`referer`]), so they are not in it.
pub fn fixed_headers(identity: &Identity) -> Result<HeaderMap, Error> {
    let mut headers = HeaderMap::new();
    let mut add = |name: &'static str, value: &str| -> Result<(), Error> {
        let value = HeaderValue::from_str(value).map_err(|_| Error::Header)?;
        headers.insert(HeaderName::from_static(name), value);
        Ok(())
    };
    add("accept", "*/*")?;
    add("accept-language", &identity.system.locale)?;
    add("sec-ch-ua", pin::SEC_CH_UA)?;
    add("sec-ch-ua-mobile", "?0")?;
    add("sec-ch-ua-platform", "\"Windows\"")?;
    add("sec-fetch-dest", "empty")?;
    add("sec-fetch-mode", "cors")?;
    add("sec-fetch-site", "same-origin")?;
    add("priority", "u=1, i")?;
    add("x-debug-options", "bugReporterEnabled")?;
    add("x-discord-locale", &identity.system.locale)?;
    add("x-discord-timezone", &identity.system.timezone)?;
    Ok(headers)
}

/// The `Origin` of a request from the web app's page: Chromium sends it on every request but a `GET` or `HEAD` from
/// the same origin (the recorded GETs carry none, the POST, PATCH, PUT and DELETE requests carry
/// `https://discordapp.com`).
pub fn origin(method: &Method) -> Option<&'static str> {
    (method != Method::GET && method != Method::HEAD).then_some(pin::WEBAPP_ORIGIN)
}

static FOCUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether the app's window has focus: `client_app_state` of the client information of every request
/// (`focused` or `unfocused`, as the recorded requests of an unfocused client carry it).
pub fn set_focused(focused: bool) {
    FOCUSED.store(focused, std::sync::atomic::Ordering::Relaxed);
}

pub fn focused() -> bool {
    FOCUSED.load(std::sync::atomic::Ordering::Relaxed)
}

static INSTALLATION: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);
static LOCATION: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);
static LOCALE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// `getInstallationForTracking` of `AuthenticationStore` (module 46653): the installation id Discord handed out (the
/// `installation` of `GET /experiments`, `GET /apex/experiments` or READY's `apex_experiments`), kept in
/// `installation_id_v3`. Every API request carries it as `X-Installation-ID` once it is known; the first one wins
/// (`INSTALLATION_ID` keeps a known id).
pub fn set_installation_id(id: &str) {
    if id.is_empty() {
        return;
    }
    let mut known = INSTALLATION.write().unwrap_or_else(|e| e.into_inner());
    if known.is_none() {
        *known = Some(id.to_owned());
    }
}

pub fn installation_id() -> Option<String> {
    INSTALLATION
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// The path of the page the app shows (`/channels/@me`, `/channels/<guild>/<channel>`): Chromium sends the page's
/// address as the `Referer` of its requests.
pub fn set_location(path: &str) {
    let mut location = LOCATION.write().unwrap_or_else(|e| e.into_inner());
    if location.as_deref() != Some(path) {
        *location = Some(path.to_owned());
    }
}

/// The `Referer` of an API request: the web app's address of the page shown (`https://discordapp.com/channels/@me`
/// until a page is known).
pub fn referer() -> String {
    let location = LOCATION.read().unwrap_or_else(|e| e.into_inner());
    format!(
        "{}{}",
        pin::WEBAPP_ORIGIN,
        location.as_deref().unwrap_or("/channels/@me")
    )
}

/// Updates the active UI locale carried on API requests as `X-Discord-Locale`.
/// Uses a read lock fast path because the UI applies the locale each frame.
pub fn set_locale(code: &str) {
    if code.is_empty() {
        return;
    }
    if LOCALE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_deref()
        == Some(code)
    {
        return;
    }
    let mut slot = LOCALE.write().unwrap_or_else(|e| e.into_inner());
    if slot.as_deref() != Some(code) {
        *slot = Some(code.to_owned());
    }
}

/// Active UI locale override for `X-Discord-Locale`, if set by the UI.
pub fn locale() -> Option<String> {
    LOCALE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The connection pool of a client. Every request to a host rides one HTTP/2 connection: one that stops answering (a
/// sleep, a changed network) is found by its pings and dropped, so the next requests open a new one instead of waiting
/// on it. The connect timeout covers the TCP connect and the TLS handshake.
fn build_pool(identity: &Identity, profile: PoolProfile, compact: bool) -> Result<wreq::Client, Error> {
    build_pool_with_dns(identity, profile, compact, chromium::doh_fallback_active())
}

fn build_pool_with_dns(
    identity: &Identity,
    profile: PoolProfile,
    compact: bool,
    force_doh: bool,
) -> Result<wreq::Client, Error> {
    pool_builder_with_dns(identity, profile, compact, force_doh)
        .map(|builder| builder.build())?
        .map_err(Into::into)
}

/// [`build_pool`] with its own retry policy, for the requests that must go out once ([`spends_money`]).
fn pool_with(identity: &Identity, retry: wreq::retry::Policy) -> Result<wreq::Client, Error> {
    Ok(
        pool_builder_with_dns(
            identity,
            API_POOL,
            chromium::compact_tls_active(),
            chromium::doh_fallback_active(),
        )?
        .retry(retry)
        .build()?,
    )
}

fn pool_builder_with_dns(
    identity: &Identity,
    profile: PoolProfile,
    compact: bool,
    force_doh: bool,
) -> Result<wreq::ClientBuilder, Error> {
    let mut emulation = if compact {
        chromium::emulation_compact()
    } else {
        chromium::chrome_152_emulation()
    };
    if let Some(http2) = &mut emulation.http2_options {
        http2.keep_alive_interval = Some(profile.keep_alive_interval);
        http2.keep_alive_timeout = profile.keep_alive_timeout;
        http2.keep_alive_while_idle = true;
    }
    let mut builder = chromium::builder_with(emulation)
        .default_headers(fixed_headers(identity)?)
        .tcp_nodelay(true)
        .pool_idle_timeout(profile.idle_timeout)
        .pool_max_idle_per_host(profile.max_idle_per_host);
    if force_doh {
        builder = builder.dns_resolver(chromium::doh_dns_resolver());
    } else if compact || chromium::doh_fallback_active() {
        builder = builder.dns_resolver(chromium::compact_dns_resolver());
    }
    Ok(builder)
}

fn cdn_host(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "cdn".to_owned())
}

fn is_connect_or_timeout_transport(error: &Error) -> bool {
    matches!(
        error,
        Error::Transport(Transport::Chromium(inner)) if inner.is_connect() || inner.is_timeout()
    )
}

fn is_retryable_transport(error: &Error) -> bool {
    matches!(error, Error::Transport(_))
}

fn is_http_reply_error(error: &Error) -> bool {
    !matches!(error, Error::Transport(_))
}

fn should_hedge_compact_https(is_https: bool, primary_used_compact: bool) -> bool {
    is_https && !primary_used_compact && !chromium::compact_tls_active()
}

fn slot_snapshot_short(
    slot: &std::sync::Mutex<PoolSlot>,
    identity: &Identity,
    profile: PoolProfile,
) -> (wreq::Client, u64, bool) {
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .snapshot(identity, profile)
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    redact::text(&text).into_owned()
}

/// The client of a request outside the API routes: the pinned one for a Discord host, the plain one for any other.
enum Http {
    Chromium(wreq::Client),
    Plain(reqwest::Client),
}

/// Runs `$body` with `$client` bound to whichever client `$http` holds: the two have the same request API.
macro_rules! with_http {
    ($http:expr, |$client:ident| $body:expr) => {
        match $http {
            Http::Chromium($client) => $body,
            Http::Plain($client) => $body,
        }
    };
}

/// A `multipart/form-data` request (`Client::post_form`).
#[derive(Clone, Debug)]
pub struct Form {
    pub fields: Vec<(String, String)>,
    pub file_field: String,
    pub file_name: String,
    pub file_type: String,
    pub file: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

/// Completes a public fetch response (`wreq::Response` or `reqwest::Response`), recording it for replay.
macro_rules! finish_public_response {
    ($url:expr, $target:expr, $asked:expr, $discord:expr, $response:expr) => {{
        let response = $response;
        let headers_after = $asked.elapsed();
        let version = format!("{:?}", response.version());
        let redirected = response.answered_from() != normalized_url($target);
        let status = response.status();
        let content_type = content_type(response.headers());
        let framed = body_is_framed(&version, response.headers());
        let response = match response.error_for_status() {
            Ok(response) => response,
            Err(error) => {
                dc_proto::replay::record_http(
                    "GET",
                    $url,
                    status.as_u16(),
                    content_type.as_deref(),
                    $asked.elapsed(),
                    &[],
                );
                return Err(error.into());
            }
        };
        let bytes = response.bytes().await?.to_vec();
        dc_proto::replay::record_http(
            "GET",
            $url,
            status.as_u16(),
            content_type.as_deref(),
            $asked.elapsed(),
            &bytes,
        );
        Ok(PublicFetch {
            bytes,
            discord: $discord,
            version,
            redirected,
            headers_after,
            total: $asked.elapsed(),
            framed,
        })
    }};
}

enum HedgeOutcome<T> {
    Primary(T),
    Hedged {
        value: T,
        client: wreq::Client,
        compact: bool,
    },
}

impl Client {
    pub fn new(token: Token, identity: Identity) -> Result<Self, Error> {
        let compact = chromium::compact_tls_active();
        let api = build_pool(&identity, API_POOL, compact)?;
        Ok(Self {
            api_pool: Arc::new(std::sync::Mutex::new(PoolSlot::new(api, compact))),
            cdn_pools: std::sync::RwLock::new(std::collections::HashMap::new()),
            token: std::sync::RwLock::new(token),
            identity,
            unauthorized: None,
            limited_access: None,
            api_base: pin::API_BASE.to_owned(),
            alt_api_base: Some(ALT_API_BASE.to_owned()),
            alt_api_origin: AtomicBool::new(false),
            captcha_super_properties: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    fn use_alt_origin(&self) -> bool {
        self.alt_api_base.is_some() && self.alt_api_origin.load(Ordering::Relaxed)
    }

    fn has_alt_api_origin(&self) -> bool {
        self.alt_api_base.is_some()
    }

    fn api_base_for(&self, alt: bool) -> &str {
        if alt
            && let Some(alt_base) = self.alt_api_base.as_deref()
        {
            alt_base
        } else {
            &self.api_base
        }
    }

    fn current_api_base(&self) -> &str {
        self.api_base_for(self.use_alt_origin())
    }

    fn webapp_origin_for(&self, alt: bool) -> &'static str {
        if alt && self.api_base == pin::API_BASE {
            ALT_WEBAPP_ORIGIN
        } else {
            pin::WEBAPP_ORIGIN
        }
    }

    fn referer_for(&self, alt: bool) -> String {
        let location = LOCATION.read().unwrap_or_else(|e| e.into_inner());
        format!(
            "{}{}",
            self.webapp_origin_for(alt),
            location.as_deref().unwrap_or("/channels/@me")
        )
    }

    fn origin_for(&self, method: &Method, alt: bool) -> Option<&'static str> {
        (method != Method::GET && method != Method::HEAD).then_some(self.webapp_origin_for(alt))
    }

    fn set_alt_api_origin(&self, alt: bool) {
        if !self.has_alt_api_origin() {
            return;
        }
        let prev = self.alt_api_origin.swap(alt, Ordering::Relaxed);
        if prev != alt {
            info!(
                "switched Discord API origin to {} after connect failure",
                self.api_base_for(alt)
            );
        }
    }

    fn effective_public_url<'a>(&self, url: &'a str) -> Cow<'a, str> {
        if self.use_alt_origin()
            && let Some(rest) = url.strip_prefix("https://discordapp.com/")
        {
            return Cow::Owned(format!("https://discord.com/{rest}"));
        }
        Cow::Borrowed(url)
    }

    fn alternate_public_url(url: &str) -> Option<String> {
        if let Some(rest) = url.strip_prefix("https://discordapp.com/") {
            Some(format!("https://discord.com/{rest}"))
        } else {
            url.strip_prefix("https://discord.com/")
                .map(|rest| format!("https://discordapp.com/{rest}"))
        }
    }

    fn http(&self) -> wreq::Client {
        self.api_http().0
    }

    fn snapshot_slot(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        profile: PoolProfile,
    ) -> (wreq::Client, u64, bool, bool) {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot_state(&self.identity, profile)
    }

    fn slot_hedge(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        profile: PoolProfile,
        expected_gen: u64,
        use_compact: bool,
    ) -> Result<(wreq::Client, bool), Error> {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .shared_hedge(expected_gen, use_compact, &self.identity, profile)
    }

    fn mark_slot_ok(&self, slot: &std::sync::Mutex<PoolSlot>, expected_gen: u64) {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_ok(expected_gen);
    }

    fn promote_slot(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        expected_gen: u64,
        http: wreq::Client,
        compact_tls: bool,
        primary_compact: bool,
        is_https: bool,
    ) {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .adopt_if_gen(expected_gen, http, compact_tls);
        if is_https && compact_tls != primary_compact {
            if compact_tls {
                chromium::enable_compact_tls_fallback();
            } else {
                chromium::disable_compact_tls_fallback();
            }
        }
    }

    fn reset_slot_debounced(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        profile: PoolProfile,
    ) -> bool {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_debounced(&self.identity, profile)
    }

    fn reset_slot_if_gen(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        profile: PoolProfile,
        expected_gen: u64,
    ) -> bool {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_if_gen(expected_gen, &self.identity, profile)
    }

    fn api_http(&self) -> (wreq::Client, u64, bool) {
        slot_snapshot_short(&self.api_pool, &self.identity, API_POOL)
    }

    fn cdn_slot(&self, url: &str) -> Result<Arc<std::sync::Mutex<PoolSlot>>, Error> {
        let host = cdn_host(url);
        if let Some(slot) = self
            .cdn_pools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&host)
            .cloned()
        {
            return Ok(slot);
        }
        let compact = chromium::compact_tls_active();
        let client = build_pool(&self.identity, CDN_POOL, compact)?;
        let mut pools = self.cdn_pools.write().unwrap_or_else(|e| e.into_inner());
        Ok(pools
            .entry(host)
            .or_insert_with(|| Arc::new(std::sync::Mutex::new(PoolSlot::new(client, compact))))
            .clone())
    }

    #[cfg(test)]
    fn snapshot_cdn(&self, slot: &std::sync::Mutex<PoolSlot>) -> (wreq::Client, u64, bool) {
        slot_snapshot_short(slot, &self.identity, CDN_POOL)
    }

    #[cfg(test)]
    fn cdn_hedge(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        expected_gen: u64,
        use_compact: bool,
    ) -> Result<(wreq::Client, bool), Error> {
        self.slot_hedge(slot, CDN_POOL, expected_gen, use_compact)
    }

    /// The client for a request to `url` outside the API routes: the host-isolated pinned client for a Discord host,
    /// the plain one ([`plain`]) for every other host. Decided on the address the app asked for, before a replay run
    /// rewrites it onto the local server.
    fn public_http(&self, url: &str) -> Http {
        if plain::is_discord_url(url) {
            let client = self
                .cdn_slot(url)
                .map(|slot| self.snapshot_slot(&slot, CDN_POOL).0)
                .unwrap_or_else(|_| self.http());
            Http::Chromium(client)
        } else {
            Http::Plain(plain::client())
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn race_slot_hedged<T, E, F, Fut>(
        &self,
        slot: &std::sync::Mutex<PoolSlot>,
        profile: PoolProfile,
        is_https: bool,
        hedge_after: Duration,
        label: &str,
        make: F,
        is_retryable: fn(&E) -> bool,
        is_http_reply_err: fn(&E) -> bool,
    ) -> Result<T, E>
    where
        E: std::fmt::Display,
        F: Fn(wreq::Client) -> Fut,
        Fut: std::future::Future<Output = Result<T, E>>,
    {
        let (first_http, generation, primary_compact, _) = self.snapshot_slot(slot, profile);
        let effective_after = if should_hedge_compact_https(is_https, primary_compact) {
            hedge_after.min(COMPACT_PROBE_HEDGE_AFTER)
        } else {
            hedge_after
        };
        let first = make(first_http);
        tokio::pin!(first);
        let first_err = tokio::select! {
            result = &mut first => match result {
                Ok(value) => {
                    self.mark_slot_ok(slot, generation);
                    return Ok(value);
                }
                Err(error) if !is_retryable(&error) => {
                    if is_http_reply_err(&error) {
                        self.mark_slot_ok(slot, generation);
                    }
                    return Err(error);
                }
                Err(error) => Some(error),
            },
            () = tokio::time::sleep(effective_after) => {
                debug!(
                    "{label}: no headers after {} ms, asking again on a new connection",
                    effective_after.as_millis()
                );
                None
            }
        };
        let want_compact = should_hedge_compact_https(is_https, primary_compact);
        let Ok((fresh_http, hedge_compact)) =
            self.slot_hedge(slot, profile, generation, want_compact)
        else {
            return match first_err {
                Some(error) => {
                    self.reset_slot_if_gen(slot, profile, generation);
                    Err(error)
                }
                None => match first.await {
                    Ok(value) => {
                        self.mark_slot_ok(slot, generation);
                        Ok(value)
                    }
                    Err(error) => {
                        if is_http_reply_err(&error) {
                            self.mark_slot_ok(slot, generation);
                        } else {
                            self.reset_slot_if_gen(slot, profile, generation);
                        }
                        Err(error)
                    }
                },
            };
        };
        let second = make(fresh_http.clone());
        let outcome = if let Some(error) = first_err {
            debug!("{label} failed early ({error}), retrying on fresh connection");
            match second.await {
                Ok(value) => Ok(HedgeOutcome::Hedged {
                    value,
                    client: fresh_http,
                    compact: hedge_compact,
                }),
                Err(_) => Err(error),
            }
        } else {
            tokio::pin!(second);
            tokio::select! {
                result = &mut first => match result {
                    Ok(value) => Ok(HedgeOutcome::Primary(value)),
                    Err(err) if !is_retryable(&err) => {
                        if is_http_reply_err(&err) {
                            self.mark_slot_ok(slot, generation);
                        }
                        return Err(err);
                    }
                    Err(_) => match second.await {
                        Ok(value) => Ok(HedgeOutcome::Hedged {
                            value,
                            client: fresh_http,
                            compact: hedge_compact,
                        }),
                        Err(err) => Err(err),
                    },
                },
                result = &mut second => match result {
                    Ok(value) => Ok(HedgeOutcome::Hedged {
                        value,
                        client: fresh_http,
                        compact: hedge_compact,
                    }),
                    Err(_) => first.await.map(HedgeOutcome::Primary),
                },
            }
        };
        match outcome {
            Ok(HedgeOutcome::Primary(value)) => {
                self.mark_slot_ok(slot, generation);
                Ok(value)
            }
            Ok(HedgeOutcome::Hedged {
                value,
                client,
                compact,
            }) => {
                self.promote_slot(slot, generation, client, compact, primary_compact, is_https);
                Ok(value)
            }
            Err(error) => {
                if is_http_reply_err(&error) {
                    self.mark_slot_ok(slot, generation);
                } else {
                    self.reset_slot_if_gen(slot, profile, generation);
                }
                Err(error)
            }
        }
    }

    /// `GET` for a request the screen waits on (the open channel's page or scroll fetches). With HTTP/2 every request to
    /// a host shares one connection, so a connection that stopped answering or stalled on a PQ handshake would hold it
    /// until the connect timeout or pings give up. When no answer has come after `after` (or immediately on a
    /// transport error), the request is raced on a coalesced fresh connection (using compact TLS if needed) and the
    /// winning pool is adopted for later requests. If the primary origin (`discordapp.com`) still fails to connect,
    /// transparently fails over to the alternate Discord origin (`discord.com`) and/or opposite TLS profile.
    pub async fn get_hedged(&self, route: &str, after: Duration) -> Result<Value, Error> {
        let primary_alt = self.use_alt_origin();
        let url = format!("{}{route}", self.api_base_for(primary_alt));
        let is_https = dc_proto::replay::rewrite(&url).starts_with("https://");
        let _leader = acquire_cold_gate(&self.api_pool, is_https).await;
        let primary_compact = self.snapshot_slot(&self.api_pool, API_POOL).2;
        let label = format!("GET {}", log_path(route));
        match self
            .race_slot_hedged(
                &self.api_pool,
                API_POOL,
                is_https,
                after,
                &label,
                |http| async move {
                    self.request_on_origin(&http, Method::GET, route, primary_alt, None, None, None)
                        .await
                },
                is_retryable_transport,
                is_http_reply_error,
            )
            .await
        {
            Ok(value) => Ok(value),
            Err(error) if is_connect_or_timeout_transport(&error) => {
                match self
                    .try_alt_api_get(route, primary_alt, primary_compact, is_https)
                    .await
                {
                    Some(result) => result,
                    None => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn failover_candidates(
        &self,
        primary_alt: bool,
        primary_compact: bool,
        is_https: bool,
    ) -> Vec<(bool, bool, bool)> {
        let mut out = Vec::with_capacity(6);
        let doh_active = chromium::doh_fallback_active();
        if is_https && !doh_active {
            // Try direct-IP DoH (1.1.1.1 / 8.8.8.8) first so ISP IPv4/IPv6 DNS poisoning recovers immediately.
            out.push((primary_alt, primary_compact, true));
            if self.has_alt_api_origin() {
                out.push((!primary_alt, primary_compact, true));
                out.push((!primary_alt, !primary_compact, true));
            }
        }
        if self.has_alt_api_origin() {
            out.push((!primary_alt, primary_compact, doh_active));
            if is_https {
                out.push((!primary_alt, !primary_compact, doh_active));
            }
        }
        if is_https && primary_compact {
            out.push((primary_alt, false, doh_active));
        }
        out
    }

    fn adopt_failover_pool(
        &self,
        fresh: wreq::Client,
        alt: bool,
        compact: bool,
        used_doh: bool,
        primary_compact: bool,
        is_https: bool,
    ) {
        self.api_pool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace_client(fresh, compact, used_doh, true);
        if is_https && used_doh {
            chromium::enable_doh_fallback();
        }
        if is_https && compact != primary_compact {
            if compact {
                chromium::enable_compact_tls_fallback();
            } else {
                chromium::disable_compact_tls_fallback();
            }
        }
        self.set_alt_api_origin(alt);
    }

    async fn try_alt_api_get(
        &self,
        route: &str,
        primary_alt: bool,
        primary_compact: bool,
        is_https: bool,
    ) -> Option<Result<Value, Error>> {
        for (alt, compact, use_doh) in
            self.failover_candidates(primary_alt, primary_compact, is_https)
        {
            let Ok(fresh) = build_pool_with_dns(&self.identity, API_POOL, compact, use_doh) else {
                continue;
            };
            debug!(
                "GET {} failing over to {} (compact_tls={compact}, doh={use_doh})",
                log_path(route),
                self.api_base_for(alt)
            );
            match self
                .request_on_origin(&fresh, Method::GET, route, alt, None, None, None)
                .await
            {
                Ok(value) => {
                    self.adopt_failover_pool(
                        fresh,
                        alt,
                        compact,
                        use_doh,
                        primary_compact,
                        is_https,
                    );
                    return Some(Ok(value));
                }
                Err(err) if !is_connect_or_timeout_transport(&err) => {
                    if is_http_reply_error(&err) {
                        self.adopt_failover_pool(
                            fresh,
                            alt,
                            compact,
                            use_doh,
                            primary_compact,
                            is_https,
                        );
                    }
                    return Some(Err(err));
                }
                Err(_) => {}
            }
        }
        None
    }

    /// Replaces every pool after disconnects or gateway reconnects, debounced to at most once every 5s per slot.
    pub fn reset_pool(&self) -> bool {
        let mut rotated = self.reset_slot_debounced(&self.api_pool, API_POOL);
        let slots: Vec<Arc<std::sync::Mutex<PoolSlot>>> = self
            .cdn_pools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for slot in slots {
            rotated |= self.reset_slot_debounced(&slot, CDN_POOL);
        }
        rotated
    }

    /// Replaces only the CDN connection pool for `url`'s host, debounced to at most once every 5s (and skipped while
    /// the host responded recently), without interrupting the API pool or other CDN hosts.
    pub fn reset_host_pool(&self, url: &str) -> bool {
        if !plain::is_discord_url(url) {
            return false;
        }
        let Ok(slot) = self.cdn_slot(url) else {
            return false;
        };
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .last_ok
            .is_some_and(|ok| ok.elapsed() < LIVE_POOL_PROTECT)
        {
            return false;
        }
        guard.reset_debounced(&self.identity, CDN_POOL)
    }

    /// Sends every route to `base` instead of the API (for tests against a local server).
    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into();
        self.alt_api_base = None;
        self.alt_api_origin = AtomicBool::new(false);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_alt_api_base(mut self, alt_base: impl Into<String>) -> Self {
        self.alt_api_base = Some(alt_base.into());
        self
    }

    /// Every request after this one carries the new token: `PATCH /users/@me` answers a password change with one
    /// (`UPDATE_TOKEN`, module 631670 `KD`) and the old one is dead.
    pub fn set_token(&self, token: Token) {
        *self.token.write().unwrap_or_else(|e| e.into_inner()) = token;
    }

    fn authorization(&self) -> String {
        self.token
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .expose()
            .to_owned()
    }

    /// Runs `hook` whenever a request comes back 401 (not a step-up request), so the app can drop the stored login.
    pub fn on_unauthorized(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.unauthorized = Some(Arc::new(hook));
        self
    }

    /// Runs `hook` when a request comes back refused because the account has limited access (module 596339's
    /// `interceptResponse` opens the notice of module 218642 then).
    pub fn on_limited_access(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.limited_access = Some(Arc::new(hook));
        self
    }

    fn note_status(&self, status: StatusCode, body: &Value) {
        if is_limited_access(status, body)
            && let Some(hook) = &self.limited_access
        {
            hook();
        }
        // Only the plain answer to a token the server no longer accepts (`{"message": "401: Unauthorized",
        // "code": 0}`, or no code at all) ends the login. A 401 with any other code is about that one request (a
        // step-up, a route's own refusal) and must not throw away the stored login of the account.
        if status == StatusCode::UNAUTHORIZED
            && body["code"].as_u64().unwrap_or(0) == 0
            && let Some(hook) = &self.unauthorized
        {
            hook();
        }
    }

    /// An API request of the account with what `prepareRequest` (module 596339) adds to it: `Authorization` (unless
    /// the caller set its own), `X-Super-Properties`, `X-Installation-ID` once known, and the page's `Origin` and
    /// `Referer`.
    fn api_request(
        &self,
        method: Method,
        url: &str,
        authorization: Option<String>,
        super_properties: Option<&str>,
    ) -> wreq::RequestBuilder {
        self.api_request_on_origin(
            &self.http(),
            method,
            url,
            self.use_alt_origin(),
            authorization,
            super_properties,
        )
    }

    fn api_request_on_origin(
        &self,
        client: &wreq::Client,
        method: Method,
        url: &str,
        alt_origin: bool,
        authorization: Option<String>,
        super_properties: Option<&str>,
    ) -> wreq::RequestBuilder {
        let super_props = super_properties
            .map(str::to_owned)
            .unwrap_or_else(|| self.identity.super_properties_header(focused()));
        let mut request = client
            .request(method.clone(), url)
            .header(
                "authorization",
                authorization.unwrap_or_else(|| self.authorization()),
            )
            .header("x-super-properties", super_props)
            .header("referer", self.referer_for(alt_origin));
        if let Some(installation) = installation_id() {
            request = request.header("x-installation-id", installation);
        }
        if let Some(locale) = locale() {
            request = request.header("x-discord-locale", locale);
        }
        if let Some(origin) = self.origin_for(&method, alt_origin) {
            request = request.header("origin", origin);
        }
        request
    }

    fn resolve_super_properties(&self, route: &str, captcha: Option<&CaptchaHeaders>) -> String {
        let diag = diagnostic_route(route);
        if let Some(captcha) = captcha {
            if let Some(override_props) = captcha.super_properties_override.as_deref() {
                return override_props.to_owned();
            }
            if let Some(saved) = self
                .captcha_super_properties
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(diag)
                .cloned()
            {
                return saved;
            }
            return self.identity.super_properties_header(true);
        }
        self.identity.super_properties_header(focused())
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_on_origin(
        &self,
        client: Option<&wreq::Client>,
        method: &Method,
        route: &str,
        alt_origin: bool,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
        super_properties: Option<&str>,
    ) -> Result<wreq::Response, Error> {
        let (route, reason) = split_audit_reason(route);
        let url = format!("{}{route}", self.api_base_for(alt_origin));
        let url = dc_proto::replay::rewrite(&url).into_owned();
        let mut request = if let Some(client) = client {
            self.api_request_on_origin(
                client,
                method.clone(),
                &url,
                alt_origin,
                None,
                super_properties,
            )
        } else if single_shot(method, &route) || captcha.is_some() {
            // A pool of its own with wreq's protocol-NACK retries turned off: the request goes out once.
            let once = pool_with(&self.identity, wreq::retry::Policy::never())?;
            self.api_request_on_origin(
                &once,
                method.clone(),
                &url,
                alt_origin,
                None,
                super_properties,
            )
        } else {
            self.api_request(method.clone(), &url, None, super_properties)
        };
        if let Some(captcha) = captcha {
            request = request.header("x-captcha-key", &captcha.key);
            if let Some(rqtoken) = &captcha.rqtoken {
                request = request.header("x-captcha-rqtoken", rqtoken);
            }
            if let Some(session_id) = &captcha.session_id {
                request = request.header("x-captcha-session-id", session_id);
            }
        }
        if let Some(context) = context {
            request = request.header("x-context-properties", context);
        }
        if let Some(reason) = reason {
            // `reason` of the bundle's request options (module 620632) travels as this header, percent-encoded.
            request = request.header("x-audit-log-reason", reason);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        request
            .send()
            .await
            .map_err(|error| transport_error(error, &route))
    }

    async fn send(
        &self,
        method: &Method,
        route: &str,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
    ) -> Result<wreq::Response, Error> {
        self.send_with_connect_recovery(method, route, body, context, captcha, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn try_alt_api_send(
        &self,
        method: &Method,
        route: &str,
        primary_alt: bool,
        primary_compact: bool,
        is_https: bool,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
        super_properties: Option<&str>,
    ) -> Option<Result<wreq::Response, Error>> {
        for (alt, compact, use_doh) in
            self.failover_candidates(primary_alt, primary_compact, is_https)
        {
            let Ok(fresh) = build_pool_with_dns(&self.identity, API_POOL, compact, use_doh) else {
                continue;
            };
            debug!(
                "{method} {} failing over to {} (compact_tls={compact}, doh={use_doh})",
                log_path(route),
                self.api_base_for(alt)
            );
            match self
                .send_on_origin(
                    Some(&fresh),
                    method,
                    route,
                    alt,
                    body,
                    context,
                    captcha,
                    super_properties,
                )
                .await
            {
                Ok(response) => {
                    self.adopt_failover_pool(
                        fresh,
                        alt,
                        compact,
                        use_doh,
                        primary_compact,
                        is_https,
                    );
                    return Some(Ok(response));
                }
                Err(err) if !is_connect_or_timeout_transport(&err) => {
                    return Some(Err(err));
                }
                Err(_) => {}
            }
        }
        None
    }

    async fn send_with_connect_recovery(
        &self,
        method: &Method,
        route: &str,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
        super_properties: Option<&str>,
    ) -> Result<wreq::Response, Error> {
        let primary_alt = self.use_alt_origin();
        if single_shot(method, route) || captcha.is_some() {
            return self
                .send_on_origin(
                    None,
                    method,
                    route,
                    primary_alt,
                    body,
                    context,
                    captcha,
                    super_properties,
                )
                .await;
        }
        let url = format!("{}{route}", self.api_base_for(primary_alt));
        let is_https = dc_proto::replay::rewrite(&url).starts_with("https://");
        let _leader = acquire_cold_gate(&self.api_pool, is_https).await;
        let (primary, generation, primary_compact, was_warm) =
            self.snapshot_slot(&self.api_pool, API_POOL);
        let hedge_on_cold_get = matches!(*method, Method::GET | Method::HEAD)
            && is_https
            && (!was_warm || should_hedge_compact_https(is_https, primary_compact));
        if hedge_on_cold_get {
            let label = format!("{method} {}", log_path(route));
            let never_http_reply = |_: &Error| false;
            return match self
                .race_slot_hedged(
                    &self.api_pool,
                    API_POOL,
                    is_https,
                    COLD_API_HEDGE_AFTER,
                    &label,
                    |http| async move {
                        self.send_on_origin(
                            Some(&http),
                            method,
                            route,
                            primary_alt,
                            body,
                            context,
                            captcha,
                            super_properties,
                        )
                        .await
                    },
                    is_connect_or_timeout_transport,
                    never_http_reply,
                )
                .await
            {
                Ok(response) => Ok(response),
                Err(error) if is_connect_or_timeout_transport(&error) => {
                    match self
                        .try_alt_api_send(
                            method,
                            route,
                            primary_alt,
                            primary_compact,
                            is_https,
                            body,
                            context,
                            captcha,
                            super_properties,
                        )
                        .await
                    {
                        Some(result) => result,
                        None => Err(error),
                    }
                }
                Err(error) => Err(error),
            };
        }
        match self
            .send_on_origin(
                Some(&primary),
                method,
                route,
                primary_alt,
                body,
                context,
                captcha,
                super_properties,
            )
            .await
        {
            Ok(response) => {
                self.mark_slot_ok(&self.api_pool, generation);
                Ok(response)
            }
            Err(error) if is_connect_or_timeout_transport(&error) => {
                debug!(
                    "{method} {} connect failed ({}), retrying on fresh connection",
                    log_path(route),
                    error_chain(&error)
                );
                let want_compact = should_hedge_compact_https(is_https, primary_compact);
                let hedged = match self.slot_hedge(
                    &self.api_pool,
                    API_POOL,
                    generation,
                    want_compact,
                ) {
                    Ok((hedge, hedge_compact)) => {
                        match self
                            .send_on_origin(
                                Some(&hedge),
                                method,
                                route,
                                primary_alt,
                                body,
                                context,
                                captcha,
                                super_properties,
                            )
                            .await
                        {
                            Ok(response) => {
                                self.promote_slot(
                                    &self.api_pool,
                                    generation,
                                    hedge,
                                    hedge_compact,
                                    primary_compact,
                                    is_https,
                                );
                                return Ok(response);
                            }
                            Err(_) => {
                                self.reset_slot_if_gen(&self.api_pool, API_POOL, generation);
                                Err(error)
                            }
                        }
                    }
                    Err(_) => {
                        self.reset_slot_if_gen(&self.api_pool, API_POOL, generation);
                        Err(error)
                    }
                };
                match hedged {
                    Ok(response) => Ok(response),
                    Err(error) => match self
                        .try_alt_api_send(
                            method,
                            route,
                            primary_alt,
                            primary_compact,
                            is_https,
                            body,
                            context,
                            captcha,
                            super_properties,
                        )
                        .await
                    {
                        Some(result) => result,
                        None => Err(error),
                    },
                }
            }
            Err(error) => Err(error),
        }
    }

    pub async fn request(
        &self,
        method: Method,
        route: &str,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        self.request_in(method, route, body, None, None).await
    }

    pub async fn request_with_captcha(
        &self,
        method: Method,
        route: &str,
        body: Option<&Value>,
        captcha: &CaptchaHeaders,
    ) -> Result<Value, Error> {
        self.request_in(method, route, body, None, Some(captcha))
            .await
    }

    /// [`Client::request`] with `X-Context-Properties`: the base64 JSON of the request's `context` (module 620632
    /// `context`), which the official client sends with the requests it makes from a known place (`chat_input` for
    /// a message from the composer).
    pub async fn request_with_context(
        &self,
        method: Method,
        route: &str,
        body: Option<&Value>,
        context: &Value,
    ) -> Result<Value, Error> {
        let encoded = context_properties(context);
        self.request_in(method, route, body, Some(&encoded), None)
            .await
    }

    /// [`Client::request`] with both `X-Context-Properties` and hCaptcha challenge headers.
    pub async fn request_with_context_and_captcha(
        &self,
        method: Method,
        route: &str,
        body: Option<&Value>,
        context: &Value,
        captcha: &CaptchaHeaders,
    ) -> Result<Value, Error> {
        let encoded = context_properties(context);
        self.request_in(method, route, body, Some(&encoded), Some(captcha))
            .await
    }

    async fn request_in(
        &self,
        method: Method,
        route: &str,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
    ) -> Result<Value, Error> {
        self.request_with_client(None, method, route, self.use_alt_origin(), body, context, captcha)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_on_origin(
        &self,
        client: &wreq::Client,
        method: Method,
        route: &str,
        alt_origin: bool,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
    ) -> Result<Value, Error> {
        self.request_with_client(Some(client), method, route, alt_origin, body, context, captcha)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_with_client(
        &self,
        client: Option<&wreq::Client>,
        method: Method,
        route: &str,
        alt_origin: bool,
        body: Option<&Value>,
        context: Option<&str>,
        captcha: Option<&CaptchaHeaders>,
    ) -> Result<Value, Error> {
        let diagnostic = diagnostic_route(route);
        let super_props = self.resolve_super_properties(route, captcha);
        let mut last_retry_after = None;
        for attempt in 0..=MAX_RATE_LIMIT_RETRIES {
            let asked = std::time::Instant::now();
            let response = match client {
                Some(client) => {
                    self.send_on_origin(
                        Some(client),
                        &method,
                        route,
                        alt_origin,
                        body,
                        context,
                        captcha,
                        Some(&super_props),
                    )
                    .await?
                }
                None => {
                    self.send_with_connect_recovery(
                        &method,
                        route,
                        body,
                        context,
                        captcha,
                        Some(&super_props),
                    )
                    .await?
                }
            };
            let status = response.status();
            let has_set_cookie = response.headers().contains_key(reqwest::header::SET_COOKIE);
            let content_type = content_type(response.headers());
            debug!("{method} {}: {status}", log_path(route));
            if has_set_cookie {
                chromium::sync_kept_cookies();
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let body: Value = response.json().await.unwrap_or(Value::Null);
                if single_shot(&method, route) || captcha.is_some() || relationship_write(&method, route) {
                    // A purchase, quest claim/enroll, solved CAPTCHA token or friend request is never sent a second
                    // time.
                    return Err(Error::RateLimited {
                        route: diagnostic.to_owned(),
                        retry_after: body["retry_after"].as_f64(),
                    });
                }
                if slowmode_rejection(&body) {
                    return Err(Error::Status {
                        route: diagnostic.to_owned(),
                        status,
                        body,
                    });
                }
                last_retry_after = body["retry_after"].as_f64();
                let wait = retry_after(&body);
                warn!(
                    "{} rate limited for {wait:?}, attempt {attempt}",
                    log_path(route)
                );
                if attempt == MAX_RATE_LIMIT_RETRIES {
                    // No attempt follows; the caller gets the wait instead.
                    break;
                }
                tokio::time::sleep(wait).await;
                continue;
            }
            let text = response
                .text()
                .await
                .map_err(|error| transport_error(error, route))?;
            dc_proto::replay::record_http(
                method.as_str(),
                &format!("{}{}", self.api_base, split_audit_reason(route).0),
                status.as_u16(),
                content_type.as_deref(),
                asked.elapsed(),
                text.as_bytes(),
            );
            let value = if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text).unwrap_or(Value::Null)
            };
            if status.is_success() {
                self.captcha_super_properties
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(diagnostic);
                return Ok(value);
            }
            if status == StatusCode::BAD_REQUEST && value.get("captcha_key").is_some() {
                self.captcha_super_properties
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(diagnostic.to_owned(), super_props);
            }
            self.note_status(status, &value);
            return Err(Error::Status {
                route: diagnostic.to_owned(),
                status,
                body: value,
            });
        }
        Err(Error::RateLimited {
            route: diagnostic.to_owned(),
            retry_after: last_retry_after,
        })
    }

    /// `GET` with an application's own OAuth2 access token as the bearer, for the Embedded App SDK's `AUTHENTICATE`
    /// (`GET /oauth2/@me`). The account's token is never sent: this is the activity's token, which the page handed over.
    pub async fn get_as_bearer(&self, route: &str, bearer: &str) -> Result<Value, Error> {
        let url = format!("{}{route}", self.current_api_base());
        let url = dc_proto::replay::rewrite(&url).into_owned();
        let response = self
            .api_request(Method::GET, &url, Some(format!("Bearer {bearer}")), None)
            .send()
            .await?;
        let status = response.status();
        debug!("GET {} as bearer: {status}", log_path(route));
        let text = response.text().await?;
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            Ok(value)
        } else {
            Err(Error::Status {
                route: route.to_owned(),
                status,
                body: value,
            })
        }
    }

    /// `POST` with a form: its text fields, then one file. A rate limited attempt is sent again, so the form is rebuilt
    /// each time.
    pub async fn post_form(&self, route: &str, form: &Form) -> Result<Value, Error> {
        let url = format!("{}{route}", self.current_api_base());
        let url = dc_proto::replay::rewrite(&url).into_owned();
        let mut last_retry_after = None;
        for attempt in 0..=MAX_RATE_LIMIT_RETRIES {
            let file = wreq::multipart::Part::bytes(form.file.clone())
                .file_name(form.file_name.clone())
                .mime_str(&form.file_type)?;
            let mut body = wreq::multipart::Form::new();
            for (name, value) in &form.fields {
                body = body.text(name.clone(), value.clone());
            }
            let mut request = self
                .api_request(Method::POST, &url, None, None)
                .multipart(body.part(form.file_field.clone(), file));
            for (name, value) in &form.headers {
                request = request.header(name.as_str(), value.as_str());
            }
            let response = request.send().await?;
            let status = response.status();
            debug!("POST {}: {status}", log_path(route));
            if status == StatusCode::TOO_MANY_REQUESTS {
                let body: Value = response.json().await.unwrap_or(Value::Null);
                last_retry_after = body["retry_after"].as_f64();
                let wait = retry_after(&body);
                warn!(
                    "{} rate limited for {wait:?}, attempt {attempt}",
                    log_path(route)
                );
                if attempt == MAX_RATE_LIMIT_RETRIES {
                    break;
                }
                tokio::time::sleep(wait).await;
                continue;
            }
            let text = response.text().await?;
            let value = if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text).unwrap_or(Value::Null)
            };
            if status.is_success() {
                return Ok(value);
            }
            return Err(Error::Status {
                route: route.to_owned(),
                status,
                body: value,
            });
        }
        Err(Error::RateLimited {
            route: route.to_owned(),
            retry_after: last_retry_after,
        })
    }

    /// `POST` several files as one `multipart/form-data` body, each as a part named after its file (the official
    /// debug log upload, `attachments` of `uploadDebugFiles`). One attempt: a rate limited upload fails, as there.
    pub async fn post_files(
        &self,
        route: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<Value, Error> {
        let url = format!("{}{route}", self.current_api_base());
        let url = dc_proto::replay::rewrite(&url).into_owned();
        let mut body = wreq::multipart::Form::new();
        for (name, bytes) in files {
            let part = wreq::multipart::Part::bytes(bytes.clone())
                .file_name(name.clone())
                .mime_str("application/octet-stream")?;
            body = body.part(name.clone(), part);
        }
        let response = self
            .api_request(Method::POST, &url, None, None)
            .multipart(body)
            .send()
            .await?;
        let status = response.status();
        debug!("POST {}: {status}", log_path(route));
        let text = response.text().await?;
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        if status.is_success() {
            return Ok(value);
        }
        Err(Error::Status {
            route: route.to_owned(),
            status,
            body: value,
        })
    }

    /// A public asset: no authorization, so tokens never reach a CDN.
    pub async fn fetch_public(&self, url: &str) -> Result<Vec<u8>, Error> {
        self.fetch_public_timed(url)
            .await
            .map(|fetched| fetched.bytes)
    }

    /// Reads a [`wreq::Response`] body into [`PublicFetch`] and records it for replay.
    async fn finish_wreq_public_fetch(
        url: &str,
        target: &str,
        asked: std::time::Instant,
        discord: bool,
        response: wreq::Response,
    ) -> Result<PublicFetch, Error> {
        finish_public_response!(url, target, asked, discord, response)
    }

    async fn send_cdn_with_recovery(
        &self,
        url: &str,
        build: impl Fn(&wreq::Client) -> wreq::RequestBuilder,
    ) -> Result<(Arc<std::sync::Mutex<PoolSlot>>, u64, wreq::Response), Error> {
        let target = dc_proto::replay::rewrite(url);
        let is_https = target.starts_with("https://");
        let slot = self.cdn_slot(url)?;
        let _leader = acquire_cold_gate(&slot, is_https).await;
        let (first_http, generation, primary_compact, _) =
            self.snapshot_slot(&slot, CDN_POOL);
        match build(&first_http).send().await {
            Ok(response) => {
                self.mark_slot_ok(&slot, generation);
                Ok((slot, generation, response))
            }
            Err(error) if error.is_connect() || error.is_timeout() => {
                let want_compact = should_hedge_compact_https(is_https, primary_compact);
                let Ok((hedge, hedge_compact)) =
                    self.slot_hedge(&slot, CDN_POOL, generation, want_compact)
                else {
                    self.reset_slot_if_gen(&slot, CDN_POOL, generation);
                    return Err(error.into());
                };
                match build(&hedge).send().await {
                    Ok(response) => {
                        self.promote_slot(
                            &slot,
                            generation,
                            hedge,
                            hedge_compact,
                            primary_compact,
                            is_https,
                        );
                        Ok((slot, generation, response))
                    }
                    Err(_) => {
                        self.reset_slot_if_gen(&slot, CDN_POOL, generation);
                        Err(error.into())
                    }
                }
            }
            Err(error) => {
                if !error.is_builder() && !error.is_redirect() {
                    self.reset_slot_if_gen(&slot, CDN_POOL, generation);
                }
                Err(error.into())
            }
        }
    }

    async fn fetch_plain_timed(&self, url: &str) -> Result<PublicFetch, Error> {
        let asked = std::time::Instant::now();
        let target = dc_proto::replay::rewrite(url).into_owned();
        let response = plain::client().get(&target).send().await?;
        finish_public_response!(url, &target, asked, false, response)
    }

    /// [`Client::fetch_public`] with how the answer came: the client, the HTTP version, whether a redirect was
    /// followed and when the headers arrived.
    pub async fn fetch_public_timed(&self, url: &str) -> Result<PublicFetch, Error> {
        if plain::is_discord_url(url) {
            return self.fetch_public_hedged(url, DEFAULT_CDN_HEDGE).await;
        }
        self.fetch_plain_timed(url).await
    }

    /// Like [`Client::fetch_public_timed`], but uses a per-host CDN pool and, if headers do not arrive within
    /// `hedge_after` (or if the primary attempt fails early with a transport error), races a single coalesced fresh
    /// connection pool (with compact TLS fallback when PQ stalls) without disturbing `api_pool` or other CDN hosts.
    pub async fn fetch_public_hedged(
        &self,
        url: &str,
        hedge_after: Duration,
    ) -> Result<PublicFetch, Error> {
        if !plain::is_discord_url(url) {
            return self.fetch_plain_timed(url).await;
        }
        let primary_url = self.effective_public_url(url).into_owned();
        match self.fetch_public_hedged_on(url, &primary_url, hedge_after).await {
            Ok(fetched) => Ok(fetched),
            Err(error)
                if is_connect_or_timeout_transport(&error)
                    && let Some(alt_url) = Self::alternate_public_url(&primary_url) =>
            {
                debug!(
                    "CDN GET {} failing over to {}",
                    log_path(&primary_url),
                    log_path(&alt_url)
                );
                let fetched = self.fetch_public_hedged_on(url, &alt_url, hedge_after).await?;
                if alt_url.starts_with("https://discord.com/") {
                    self.set_alt_api_origin(true);
                }
                Ok(fetched)
            }
            Err(error) => Err(error),
        }
    }

    async fn fetch_public_hedged_on(
        &self,
        original_url: &str,
        fetch_url: &str,
        hedge_after: Duration,
    ) -> Result<PublicFetch, Error> {
        let target = dc_proto::replay::rewrite(fetch_url).into_owned();
        let is_https = target.starts_with("https://");
        let slot = self.cdn_slot(fetch_url)?;
        let _leader = acquire_cold_gate(&slot, is_https).await;
        let asked = std::time::Instant::now();
        let label = format!("CDN GET {}", log_path(fetch_url));
        let retryable = |err: &wreq::Error| !(err.is_builder() || err.is_redirect());
        let never_http_reply = |_: &wreq::Error| false;
        let response = self
            .race_slot_hedged(
                &slot,
                CDN_POOL,
                is_https,
                hedge_after,
                &label,
                |http| {
                    let target = target.clone();
                    async move { http.get(&target).send().await }
                },
                retryable,
                never_http_reply,
            )
            .await?;
        Self::finish_wreq_public_fetch(original_url, &target, asked, true, response)
            .await
            .inspect_err(|err| {
                if is_retryable_transport(err) {
                    let _ = self.reset_host_pool(fetch_url);
                }
            })
    }

    /// A public JSON POST: no authorization, so tokens never reach the other host.
    pub async fn post_public_json(&self, url: &str, body: &Value) -> Result<Vec<u8>, Error> {
        let effective = self.effective_public_url(url);
        with_http!(self.public_http(&effective), |http| {
            let mut request = http
                .post(effective.as_ref())
                .header(reqwest::header::ACCEPT, "application/json");
            if plain::is_discord_url(&effective) {
                request = request.header("origin", self.webapp_origin_for(self.use_alt_origin()));
            }
            let response = request.json(body).send().await?.error_for_status()?;
            Ok(response.bytes().await?.to_vec())
        })
    }

    /// Public GET (no authorization) reading at most `limit` bytes of the body: an error status, or a body over the
    /// limit (by its length header or as it streams), comes back as [`LimitedGet`] instead of the bytes.
    pub async fn fetch_public_limited(&self, url: &str, limit: usize) -> Result<LimitedGet, Error> {
        /// The status and announced length checked: `Some` ends the fetch before the body.
        fn early(status: StatusCode, length: Option<u64>, limit: usize) -> Option<LimitedGet> {
            if !status.is_success() {
                return Some(LimitedGet::Status(
                    status.as_u16(),
                    status.canonical_reason().unwrap_or_default().to_owned(),
                ));
            }
            length
                .is_some_and(|length| length > limit as u64)
                .then_some(LimitedGet::TooLarge)
        }
        let mut bytes = Vec::new();
        if plain::is_discord_url(url) {
            let effective = self.effective_public_url(url).into_owned();
            let target = dc_proto::replay::rewrite(&effective).into_owned();
            let (slot, generation, response) = self
                .send_cdn_with_recovery(&effective, |http| http.get(target.as_str()))
                .await?;
            if let Some(end) = early(response.status(), response.content_length(), limit) {
                return Ok(end);
            }
            let mut stream = std::pin::pin!(response.bytes_stream());
            while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
                let chunk = chunk.inspect_err(|_| {
                    self.reset_slot_if_gen(&slot, CDN_POOL, generation);
                })?;
                bytes.extend_from_slice(&chunk);
                if bytes.len() > limit {
                    return Ok(LimitedGet::TooLarge);
                }
            }
        } else {
            let mut response = plain::client().get(url).send().await?;
            if let Some(end) = early(response.status(), response.content_length(), limit) {
                return Ok(end);
            }
            while let Some(chunk) = response.chunk().await? {
                bytes.extend_from_slice(&chunk);
                if bytes.len() > limit {
                    return Ok(LimitedGet::TooLarge);
                }
            }
        }
        Ok(LimitedGet::Body(bytes))
    }

    /// Public CDN GET with optional `If-None-Match` validation (no authorization headers sent).
    pub async fn fetch_public_conditional(
        &self,
        url: &str,
        etag: Option<&str>,
    ) -> Result<ConditionalGet, Error> {
        macro_rules! finish_conditional_response {
            ($response:expr, $asked:expr) => {{
                let response = $response;
                let next_etag = response
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                if response.status() == StatusCode::NOT_MODIFIED {
                    dc_proto::replay::record_http("GET", url, 304, None, $asked.elapsed(), &[]);
                    return Ok(ConditionalGet::NotModified {
                        etag: next_etag.or_else(|| etag.map(str::to_owned)),
                    });
                }
                let status = response.status();
                let content_type = content_type(response.headers());
                let response = response.error_for_status()?;
                let bytes = response.bytes().await?.to_vec();
                dc_proto::replay::record_http(
                    "GET",
                    url,
                    status.as_u16(),
                    content_type.as_deref(),
                    $asked.elapsed(),
                    &bytes,
                );
                Ok(ConditionalGet::Ok {
                    etag: next_etag,
                    bytes,
                })
            }};
        }
        let asked = std::time::Instant::now();
        if plain::is_discord_url(url) {
            let effective = self.effective_public_url(url).into_owned();
            let target = dc_proto::replay::rewrite(&effective).into_owned();
            let (_, _, response) = self
                .send_cdn_with_recovery(&effective, |http| {
                    let mut req = http.get(target.as_str());
                    if let Some(tag) = etag {
                        req = req.header(reqwest::header::IF_NONE_MATCH, tag);
                    }
                    req
                })
                .await?;
            finish_conditional_response!(response, asked)
        } else {
            let target = dc_proto::replay::rewrite(url).into_owned();
            let mut req = plain::client().get(&target);
            if let Some(tag) = etag {
                req = req.header(reqwest::header::IF_NONE_MATCH, tag);
            }
            let response = req.send().await?;
            finish_conditional_response!(response, asked)
        }
    }

    /// Puts a file at the signed URL `POST /channels/{id}/attachments` handed out. The URL is the grant, so no
    /// authorization goes with it.
    pub async fn put_upload(&self, url: &str, bytes: Vec<u8>) -> Result<(), Error> {
        with_http!(self.public_http(url), |http| {
            http.put(dc_proto::replay::rewrite(url).as_ref())
                .header("content-type", "application/octet-stream")
                .body(bytes)
                .send()
                .await?
                .error_for_status()?;
            Ok(())
        })
    }

    pub async fn get(&self, route: &str) -> Result<Value, Error> {
        self.request(Method::GET, route, None).await
    }

    pub async fn post(&self, route: &str, body: &Value) -> Result<Value, Error> {
        self.request(Method::POST, route, Some(body)).await
    }

    /// Questify: completes an `ACHIEVEMENT_IN_ACTIVITY` quest on `https://{app_id}.discordsays.com` through the
    /// pinned Chromium client (official TLS/HTTP2 profile and headers, no Discord `Authorization` header, no
    /// redirects): exchanges `auth_code` at `/.proxy/acf/authorize` for a short-lived activity JWT and posts
    /// `{"progress": target, "quest_id": quest_id}` to `/.proxy/acf/quest/progress`.
    pub async fn quest_activity_complete(
        &self,
        app_id: &str,
        quest_id: &str,
        auth_code: &str,
        target: u64,
        proxy_ticket: Option<&str>,
    ) -> Result<Value, String> {
        if !is_quest_snowflake(app_id) {
            return Err("Invalid application ID.".to_owned());
        }
        let origin = format!("https://{app_id}.discordsays.com");
        self.quest_activity_complete_at(&origin, app_id, quest_id, auth_code, target, proxy_ticket)
            .await
    }

    /// Same as [`Client::quest_activity_complete`] against an explicit origin (used by mock tests).
    pub async fn quest_activity_complete_at(
        &self,
        base_origin: &str,
        app_id: &str,
        quest_id: &str,
        auth_code: &str,
        target: u64,
        proxy_ticket: Option<&str>,
    ) -> Result<Value, String> {
        if !is_quest_snowflake(app_id) {
            return Err("Invalid application ID.".to_owned());
        }
        if !is_quest_snowflake(quest_id) {
            return Err("Invalid quest ID.".to_owned());
        }
        if !is_quest_auth_code(auth_code) {
            return Err("Invalid authorization code.".to_owned());
        }
        if target == 0 {
            return Err("Invalid progress target.".to_owned());
        }
        let proxy_ticket = match proxy_ticket {
            Some(ticket) if !ticket.is_empty() => {
                if !is_quest_proxy_ticket(ticket) {
                    return Err("Invalid proxy ticket.".to_owned());
                }
                Some(ticket)
            }
            _ => None,
        };

        let mut headers = fixed_headers(&self.identity).map_err(|e| e.to_string())?;
        headers.insert(
            reqwest::header::ACCEPT_ENCODING,
            HeaderValue::from_static(chromium::ACCEPT_ENCODING),
        );
        let http = chromium::builder()
            .default_headers(headers)
            .redirect(wreq::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| redact_activity_error(&e.to_string(), auth_code, None, proxy_ticket))?;

        let origin = base_origin.trim_end_matches('/');
        let referer = proxy_ticket.map(|ticket| {
            format!(
                "{origin}/?instance_id=example-cl-instance&platform=desktop&discord_proxy_ticket={ticket}"
            )
        });

        let auth_url = dc_proto::replay::rewrite(&format!("{origin}/.proxy/acf/authorize"))
            .into_owned();
        let mut auth_req = http
            .post(&auth_url)
            .header("origin", origin)
            .header("x-auth-token", "")
            .header("x-discord-quest-id", quest_id);
        if let Some(ref referer) = referer {
            auth_req = auth_req.header("referer", referer.as_str());
        }
        let auth_resp = auth_req
            .json(&serde_json::json!({ "code": auth_code }))
            .send()
            .await
            .map_err(|e| redact_activity_error(&e.to_string(), auth_code, None, proxy_ticket))?;
        let auth_status = auth_resp.status();
        if auth_status.is_redirection() {
            return Err(format!(
                "Activity authorization redirect refused ({auth_status})."
            ));
        }
        let auth_text = auth_resp
            .text()
            .await
            .map_err(|e| redact_activity_error(&e.to_string(), auth_code, None, proxy_ticket))?;
        if !auth_status.is_success() {
            return Err(redact_activity_error(
                &format!("Activity authorization failed ({auth_status}): {auth_text}"),
                auth_code,
                None,
                proxy_ticket,
            ));
        }
        let auth_json: Value = serde_json::from_str(&auth_text)
            .map_err(|_| "Activity authorization returned invalid JSON.".to_owned())?;
        let token = auth_json["token"]
            .as_str()
            .filter(|t| is_quest_jwt_token(t))
            .ok_or_else(|| "Activity authorization did not return a valid token.".to_owned())?;

        let progress_url =
            dc_proto::replay::rewrite(&format!("{origin}/.proxy/acf/quest/progress")).into_owned();
        let mut progress_req = http
            .post(&progress_url)
            .header("origin", origin)
            .header("x-auth-token", token)
            .header("x-discord-quest-id", quest_id);
        if let Some(ref referer) = referer {
            progress_req = progress_req.header("referer", referer.as_str());
        }
        let progress_resp = progress_req
            .json(&serde_json::json!({ "progress": target, "quest_id": quest_id }))
            .send()
            .await
            .map_err(|e| {
                redact_activity_error(&e.to_string(), auth_code, Some(token), proxy_ticket)
            })?;
        let progress_status = progress_resp.status();
        if progress_status.is_redirection() {
            return Err(format!(
                "Activity progress redirect refused ({progress_status})."
            ));
        }
        let progress_text = progress_resp.text().await.map_err(|e| {
            redact_activity_error(&e.to_string(), auth_code, Some(token), proxy_ticket)
        })?;
        if !progress_status.is_success() {
            return Err(redact_activity_error(
                &format!("Activity progress failed ({progress_status}): {progress_text}"),
                auth_code,
                Some(token),
                proxy_ticket,
            ));
        }
        let progress_json: Value = serde_json::from_str(&progress_text)
            .map_err(|_| "Activity progress returned invalid JSON.".to_owned())?;
        if progress_json["status"].as_str() != Some("ok") {
            return Err("Activity progress did not return status ok.".to_owned());
        }
        Ok(progress_json)
    }
}

fn is_quest_snowflake(value: &str) -> bool {
    (17..=22).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

fn is_quest_auth_code(value: &str) -> bool {
    (1..=256).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

fn is_quest_jwt_token(value: &str) -> bool {
    (1..=4096).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_quest_proxy_ticket(value: &str) -> bool {
    (1..=4096).contains(&value.len())
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
        })
}

fn redact_activity_error(
    text: &str,
    auth_code: &str,
    token: Option<&str>,
    proxy_ticket: Option<&str>,
) -> String {
    let mut out = text.replace(auth_code, "[redacted]");
    if let Some(token) = token {
        out = out.replace(token, "[redacted]");
    }
    if let Some(ticket) = proxy_ticket {
        out = out.replace(ticket, "[redacted]");
    }
    out
}

/// `X-Context-Properties`: the request's context as base64 of its JSON (module 620632).
pub fn context_properties(context: &Value) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(context.to_string())
}

/// The answer's `content-type`, for the replay recorder.
/// Whether an answer of `version` (as `PublicFetch::version` spells it) with `headers` says where its body ends. A
/// decompressed answer has lost its `Content-Length`, so it counts as not framed unless it was chunked.
fn body_is_framed(version: &str, headers: &HeaderMap) -> bool {
    if !version.starts_with("HTTP/1") && !version.starts_with("HTTP/0") {
        return true;
    }
    headers.contains_key(reqwest::header::CONTENT_LENGTH)
        || headers
            .get_all(reqwest::header::TRANSFER_ENCODING)
            .iter()
            .any(|value| {
                value
                    .to_str()
                    .is_ok_and(|value| value.to_ascii_lowercase().contains("chunked"))
            })
}

fn content_type(headers: &HeaderMap) -> Option<String> {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn retry_after(body: &Value) -> Duration {
    Duration::from_secs_f64(body["retry_after"].as_f64().unwrap_or(1.0).clamp(0.0, 60.0))
}

// Module 138399 handles this in the composer; retrying it here would send a held message later.
fn slowmode_rejection(body: &Value) -> bool {
    body["code"].as_u64() == Some(20016)
}

/// The query parameter that carries a moderation reason through a route string; `send` turns it into the
/// `X-Audit-Log-Reason` header the official client sets for `reason` (kick, ban, timeout and the like).
pub const AUDIT_REASON_PARAM: &str = "__audit_reason";

/// `text` percent-encoded the way `encodeURIComponent` does it.
pub fn percent_encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// `route` with `reason` attached as the audit reason, percent-encoded. An empty reason adds nothing.
pub fn with_audit_reason(route: &str, reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        return route.to_owned();
    }
    let joiner = if route.contains('?') { '&' } else { '?' };
    format!(
        "{route}{joiner}{AUDIT_REASON_PARAM}={}",
        percent_encode(reason)
    )
}

/// Takes the audit reason back out of a route: the route as it goes on the wire, and the header value.
fn split_audit_reason(route: &str) -> (String, Option<String>) {
    let Some((path, query)) = route.split_once('?') else {
        return (route.to_owned(), None);
    };
    let mut kept = Vec::new();
    let mut reason = None;
    for pair in query.split('&') {
        match pair
            .strip_prefix(AUDIT_REASON_PARAM)
            .and_then(|rest| rest.strip_prefix('='))
        {
            Some(value) => reason = Some(value.to_owned()),
            None => kept.push(pair),
        }
    }
    if kept.is_empty() {
        (path.to_owned(), reason)
    } else {
        (format!("{path}?{}", kept.join("&")), reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_proto::identity::{Launch, System};
    use serde_json::json;

    #[test]
    fn an_audit_reason_rides_the_route_and_leaves_as_a_header() {
        let route = with_audit_reason("/guilds/1/bans/2", "spam & more");
        assert_eq!(route, "/guilds/1/bans/2?__audit_reason=spam%20%26%20more");
        assert_eq!(
            split_audit_reason(&route),
            (
                "/guilds/1/bans/2".to_owned(),
                Some("spam%20%26%20more".to_owned())
            )
        );
        assert_eq!(with_audit_reason("/a", "  "), "/a");
        let with_query = with_audit_reason("/guilds/1/members/2?x=1", "r");
        assert_eq!(
            split_audit_reason(&with_query),
            ("/guilds/1/members/2?x=1".to_owned(), Some("r".to_owned()))
        );
        assert_eq!(split_audit_reason("/a"), ("/a".to_owned(), None));
    }

    fn identity() -> Identity {
        Identity {
            system: System {
                os: "Windows",
                os_version: "10.0.26200".into(),
                os_sdk_version: "26200".into(),
                os_build_revision: "9445".into(),
                arch: "x64",
                locale: "en-US".into(),
                timezone: "Europe/Istanbul".into(),
            },
            launch: Launch::new(),
        }
    }

    #[test]
    fn fixed_headers_match_the_recording() {
        let headers = fixed_headers(&identity()).unwrap();
        assert_eq!(headers["x-debug-options"], "bugReporterEnabled");
        assert_eq!(headers["x-discord-timezone"], "Europe/Istanbul");
        assert_eq!(headers["priority"], "u=1, i");
        // Per request: a GET from the page carries no origin, the other methods do.
        assert!(!headers.contains_key("origin"));
        assert_eq!(origin(&Method::GET), None);
        assert_eq!(origin(&Method::POST), Some("https://discordapp.com"));
        assert_eq!(origin(&Method::DELETE), Some("https://discordapp.com"));
        assert!(referer().starts_with("https://discordapp.com/channels/"));
    }

    #[test]
    fn context_properties_are_the_recorded_base64() {
        assert_eq!(
            context_properties(&json!({"location": "chat_input"})),
            "eyJsb2NhdGlvbiI6ImNoYXRfaW5wdXQifQ=="
        );
    }

    /// A local stand-in for a non-Discord host: answers `/start` with a redirect to `/next`, `/next` with a body, and
    /// keeps the head of every request it read.
    async fn third_party() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let heads = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let kept = kept.clone();
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let mut seen = Vec::new();
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let head = String::from_utf8_lossy(&seen).into_owned();
                        let answer = if head.starts_with("GET /start") {
                            "HTTP/1.1 302 Found\r\nlocation: /next\r\ncontent-length: 0\r\n\r\n"
                                .to_owned()
                        } else {
                            "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_owned()
                        };
                        kept.lock().unwrap().push(head);
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (format!("http://{address}"), heads)
    }

    /// The header names and values of a request head, lowercased names, without the request line.
    fn header_set(head: &str) -> std::collections::BTreeMap<String, String> {
        let head = head.split("\r\n\r\n").next().unwrap_or_default();
        head.lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect()
    }

    /// A public fetch from a host that is not Discord's carries the plain client's headers and nothing else, on the
    /// first request and on the redirect it follows: no Discord user agent, client information, language, time zone,
    /// origin, referer or cookie.
    #[tokio::test]
    async fn a_non_discord_host_gets_only_the_plain_headers() {
        let (base, heads) = third_party().await;
        let client = Client::new(Token::new("fixture-token"), identity()).unwrap();
        let body = client.fetch_public(&format!("{base}/start")).await.unwrap();
        assert_eq!(body, b"ok");
        client
            .fetch_public_limited(&format!("{base}/next"), 16)
            .await
            .unwrap();
        client
            .fetch_public_conditional(&format!("{base}/next"), Some("\"tag\""))
            .await
            .unwrap();
        client
            .post_public_json(&format!("{base}/next"), &json!({"q": 1}))
            .await
            .unwrap();
        client
            .put_upload(&format!("{base}/next"), b"file".to_vec())
            .await
            .unwrap();
        let heads = heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 6, "{heads:#?}");
        let allowed = [
            "host",
            "user-agent",
            "accept",
            "accept-encoding",
            "if-none-match",
            "content-type",
            "content-length",
        ];
        for head in &heads {
            let headers = header_set(head);
            assert_eq!(headers["user-agent"], plain::user_agent(), "{head}");
            for name in headers.keys() {
                assert!(allowed.contains(&name.as_str()), "{name} sent: {head}");
            }
            let lower = head.to_ascii_lowercase();
            for leak in [
                "discord",
                "electron",
                "europe/istanbul",
                "en-us",
                "fixture-token",
                "referer",
                "origin",
                "cookie",
                "sec-ch-ua",
                "x-super-properties",
            ] {
                assert!(!lower.contains(leak), "{leak} sent: {head}");
            }
        }
        // The redirect was followed without telling the next address where it came from.
        assert!(heads[1].starts_with("GET /next"));
    }

    /// An API request carries the page's header set in Chromium's order: no origin on a GET, the origin on a POST,
    /// the page as referer, the installation id once known, and a cookie a Discord answer set.
    #[tokio::test]
    async fn api_requests_carry_the_pages_headers_in_chromiums_order() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let heads = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let kept = kept.clone();
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 8192];
                    loop {
                        let mut seen = Vec::new();
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let head = String::from_utf8_lossy(&seen).into_owned();
                        kept.lock().unwrap().push(head);
                        let answer = "HTTP/1.1 200 OK\r\nset-cookie: __dcfduid=fixture; Path=/\r\n\
                                      content-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        set_installation_id("1.fixture");
        set_location("/channels/1/2");
        let client = Client::new(Token::new("fixture-token"), identity())
            .unwrap()
            .with_api_base(format!("http://{address}/api/v9"));
        let bound = Duration::from_secs(10);
        let got = tokio::time::timeout(bound, client.get("/users/@me")).await;
        assert!(
            matches!(got, Ok(Ok(_))),
            "{got:?} {:#?}",
            heads.lock().unwrap()
        );
        let posted = tokio::time::timeout(
            bound,
            client.post("/channels/2/messages", &json!({"content": "x"})),
        )
        .await;
        assert!(
            matches!(posted, Ok(Ok(_))),
            "{posted:?} {:#?}",
            heads.lock().unwrap()
        );
        let heads = heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 2, "{heads:#?}");
        let names = |head: &str| -> Vec<String> {
            let head = head.split("\r\n\r\n").next().unwrap_or_default();
            head.lines()
                .skip(1)
                .filter_map(|line| {
                    line.split_once(':')
                        .map(|(name, _)| name.to_ascii_lowercase())
                })
                .filter(|name| name != "host")
                .collect()
        };
        for head in &heads {
            let names = names(head);
            let ordered: Vec<String> = chromium::FETCH_ORDER
                .iter()
                .map(|name| name.to_string())
                .filter(|name| names.contains(name))
                .collect();
            assert_eq!(names, ordered, "{head}");
            let headers = header_set(head);
            assert_eq!(headers["referer"], "https://discordapp.com/channels/1/2");
            assert_eq!(headers["x-installation-id"], "1.fixture");
            assert_eq!(headers["priority"], "u=1, i");
            assert_eq!(headers["accept-encoding"], "gzip, deflate, br, zstd");
            assert_eq!(headers["user-agent"], pin::USER_AGENT);
        }
        let (get, post) = (header_set(&heads[0]), header_set(&heads[1]));
        assert!(!get.contains_key("origin"), "{}", heads[0]);
        assert!(!get.contains_key("content-type"));
        assert_eq!(post["origin"], "https://discordapp.com");
        assert_eq!(post["content-type"], "application/json");
        assert_eq!(post["cookie"], "__dcfduid=fixture");
    }

    /// The pinned client follows a redirect on its own host, and refuses one to another host that is not Discord's,
    /// which then receives nothing.
    #[tokio::test]
    async fn the_pinned_client_never_follows_a_redirect_off_discord() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (elsewhere, reached) = third_party().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let elsewhere = elsewhere.clone();
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let mut seen = Vec::new();
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let head = String::from_utf8_lossy(&seen).into_owned();
                        let answer = if head.starts_with("GET /away") {
                            format!(
                                "HTTP/1.1 302 Found\r\nlocation: {elsewhere}/next\r\ncontent-length: 0\r\n\r\n"
                            )
                        } else if head.starts_with("GET /here") {
                            "HTTP/1.1 302 Found\r\nlocation: /done\r\ncontent-length: 0\r\n\r\n"
                                .to_owned()
                        } else {
                            "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}".to_owned()
                        };
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let client = Client::new(Token::new("fixture-token"), identity())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        assert!(client.get("/here").await.is_ok());
        assert!(client.get("/away").await.is_err());
        assert!(reached.lock().unwrap().is_empty());
    }

    /// What a failed request's error shows in a log line: the path, never the query.
    #[tokio::test]
    async fn an_error_names_the_address_without_its_query() {
        let status = Error::Status {
            route: "/guilds/1/messages/search?content=private%20words".to_owned(),
            status: StatusCode::BAD_REQUEST,
            body: Value::Null,
        };
        assert_eq!(
            status.to_string(),
            "/guilds/1/messages/search returned 400 Bad Request"
        );
        let limited = Error::RateLimited {
            route: "/x?q=private".to_owned(),
            retry_after: None,
        };
        assert_eq!(limited.to_string(), "/x stayed rate limited");
        // A transport error from a real request: nothing listens on the port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = Client::new(Token::new("fixture"), identity()).unwrap();
        let failed = client
            .fetch_public(&format!("http://{address}/search?q=private#frag"))
            .await
            .unwrap_err();
        for shown in [
            format!("{failed}"),
            format!("{failed:?}"),
            anyhow_like(&failed),
        ] {
            assert!(!shown.contains("private"), "{shown}");
            assert!(!shown.contains("frag"), "{shown}");
        }
        assert!(format!("{failed:?}").contains(&format!("{address}/search")));
    }

    /// The error with its whole source chain, as `{:#}` of an `anyhow::Error` prints it.
    fn anyhow_like(error: &Error) -> String {
        let mut text = error.to_string();
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            text.push_str(&format!(": {cause}"));
            source = cause.source();
        }
        text
    }

    #[test]
    fn inventory_refresh_queries_are_removed_from_diagnostics() {
        let route = "/content-inventory/users/@me?feature=inbox&refresh_token=fixture-cursor&for_game_profile=false";
        assert_eq!(diagnostic_route(route), "/content-inventory/users/@me");
        assert_eq!(diagnostic_route("/messages?limit=50"), "/messages?limit=50");
        let error = wreq::Client::new()
            .get("https://example.invalid/")
            .header("invalid\nheader", "value")
            .build()
            .unwrap_err()
            .with_uri(format!("https://example.invalid{route}").parse().unwrap());
        let safe = transport_error(error, route);
        assert!(!format!("{safe:?}").contains("fixture-cursor"));
        assert!(!format!("{safe}").contains("fixture-cursor"));
    }

    #[test]
    fn limited_access_is_a_4xx_with_a_code_in_its_range() {
        assert!(is_limited_access(
            StatusCode::FORBIDDEN,
            &json!({"code": 340000})
        ));
        assert!(is_limited_access(
            StatusCode::BAD_REQUEST,
            &json!({"code": 349999})
        ));
        assert!(!is_limited_access(
            StatusCode::FORBIDDEN,
            &json!({"code": 350000})
        ));
        assert!(!is_limited_access(
            StatusCode::FORBIDDEN,
            &json!({"code": 50013})
        ));
        assert!(!is_limited_access(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({"code": 340001})
        ));
    }

    #[test]
    fn unauthorized_hook_ignores_step_up_requests() {
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let seen = calls.clone();
        let client = Client::new(Token::new("t"), identity())
            .unwrap()
            .on_unauthorized(move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
        client.note_status(StatusCode::UNAUTHORIZED, &json!({"code": 60003}));
        client.note_status(StatusCode::UNAUTHORIZED, &json!({"code": 50014}));
        client.note_status(StatusCode::FORBIDDEN, &json!({}));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        client.note_status(
            StatusCode::UNAUTHORIZED,
            &json!({"message": "401: Unauthorized", "code": 0}),
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn retry_after_is_bounded() {
        assert_eq!(
            retry_after(&json!({"retry_after": 2.5})),
            Duration::from_millis(2500)
        );
        assert_eq!(
            retry_after(&json!({"retry_after": 9000})),
            Duration::from_secs(60)
        );
        assert_eq!(retry_after(&json!({})), Duration::from_secs(1));
    }

    #[test]
    fn slowmode_is_not_an_automatic_http_retry() {
        assert!(slowmode_rejection(&json!({"code":20016,"retry_after":5})));
        assert!(!slowmode_rejection(&json!({"retry_after":5,"global":true})));
        assert!(!slowmode_rejection(&json!({"code":20028,"retry_after":5})));
    }

    #[test]
    fn a_renewed_token_replaces_the_one_requests_carry() {
        let client = Client::new(Token::new("fixture-old"), Identity::new()).unwrap();
        assert_eq!(client.authorization(), "fixture-old");
        client.set_token(Token::new("fixture-new"));
        assert_eq!(client.authorization(), "fixture-new");
    }

    #[test]
    fn client_debug_cannot_show_the_token() {
        assert!(!format!("{:?}", Token::new("secret")).contains("secret"));
    }

    /// A local server that answers every request 429: the error that ends the retries carries the last wait.
    #[tokio::test]
    async fn a_page_held_by_a_connection_that_never_answers_is_asked_again_on_a_new_one() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        // The first connection is accepted and never answered (as one routed to a dead address); the next ones are.
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            let mut connections = 0;
            while let Ok((mut stream, _)) = listener.accept().await {
                connections += 1;
                if connections == 1 {
                    held.push(stream);
                    continue;
                }
                // Every request on the connection is answered (the client keeps it for the next one).
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let mut seen = Vec::new();
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let body = r#"[{"id":"1"}]"#;
                        let answer = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let started = std::time::Instant::now();
        let page = client.get_hedged("/channels/1/messages?limit=50", Duration::from_millis(300));
        let page = tokio::time::timeout(Duration::from_secs(10), page)
            .await
            .expect("the page answers within the test's bound")
            .unwrap();
        assert_eq!(page[0]["id"], "1");
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(3),
            "answered after the hedge, not after a timeout: {took:?}"
        );
        // The pool that answered is the one the next requests use: they never wait on the silent connection.
        let again = std::time::Instant::now();
        let page = tokio::time::timeout(Duration::from_secs(3), client.get("/channels/1/messages"))
            .await
            .expect("the next request does not wait on the silent connection")
            .unwrap();
        assert_eq!(page[0]["id"], "1");
        assert!(again.elapsed() < Duration::from_secs(2));
        server.abort();
    }

    #[tokio::test]
    async fn a_page_that_answers_in_time_is_asked_for_once() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = requests.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let counted = counted.clone();
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let mut seen = Vec::new();
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let body = "[]";
                        let answer = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let page = client.get_hedged("/channels/1/messages?limit=50", Duration::from_secs(2));
        let page = tokio::time::timeout(Duration::from_secs(10), page)
            .await
            .expect("the page answers within the test's bound")
            .unwrap();
        assert!(page.is_array());
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
        server.abort();
    }

    #[test]
    fn purchases_and_plan_changes_are_money_requests() {
        assert!(spends_money(&Method::POST, "/store/skus/1/purchase"));
        assert!(!spends_money(
            &Method::GET,
            "/store/skus/1/purchase?gift=true"
        ));
        assert!(spends_money(
            &Method::POST,
            "/users/@me/billing/subscriptions"
        ));
        assert!(spends_money(
            &Method::PATCH,
            "/users/@me/billing/subscriptions/7"
        ));
        assert!(!spends_money(
            &Method::POST,
            "/users/@me/billing/subscriptions/preview"
        ));
        assert!(!spends_money(
            &Method::PATCH,
            "/users/@me/billing/subscriptions/7/preview"
        ));
        assert!(spends_money(
            &Method::PUT,
            "/guilds/1/premium/subscriptions"
        ));
        assert!(spends_money(&Method::POST, "/billing/gift-card/redeem"));
        assert!(!spends_money(&Method::POST, "/channels/1/messages"));
        assert!(!spends_money(
            &Method::GET,
            "/users/@me/billing/subscriptions"
        ));
    }

    #[tokio::test]
    async fn a_rate_limited_purchase_is_not_sent_again() {
        crate::test_bound(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let answered = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let count = answered.clone();
            let server = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mut seen = Vec::new();
                    let mut buffer = [0_u8; 4096];
                    while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                        let read = stream.read(&mut buffer).await.unwrap();
                        if read == 0 {
                            break;
                        }
                        seen.extend_from_slice(&buffer[..read]);
                    }
                    let body = r#"{"message":"You are being rate limited.","retry_after":0.01,"global":false}"#;
                    let answer = format!(
                        "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(answer.as_bytes()).await.unwrap();
                    count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
            let client = Client::new(Token::new("fixture"), Identity::new())
                .unwrap()
                .with_api_base(format!("http://{address}"));
            let error = client
                .request(
                    Method::POST,
                    "/store/skus/1/purchase",
                    Some(&json!({"gift": true})),
                )
                .await
                .unwrap_err();
            assert!(matches!(error, Error::RateLimited { .. }), "{error:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(answered.load(std::sync::atomic::Ordering::SeqCst), 1);
            server.abort();
        })
        .await
    }

    #[tokio::test]
    async fn a_route_that_stays_rate_limited_reports_the_last_retry_after() {
        crate::test_bound(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let mut answered = 0;
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mut seen = Vec::new();
                    let mut buffer = [0_u8; 4096];
                    while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                        let read = stream.read(&mut buffer).await.unwrap();
                        if read == 0 {
                            break;
                        }
                        seen.extend_from_slice(&buffer[..read]);
                    }
                    let body = r#"{"message":"You are being rate limited.","retry_after":0.01,"global":false}"#;
                    let answer = format!(
                        "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(answer.as_bytes()).await.unwrap();
                    answered += 1;
                    if answered > MAX_RATE_LIMIT_RETRIES {
                        break;
                    }
                }
                answered
            });
            let client = Client::new(Token::new("fixture"), Identity::new())
                .unwrap()
                .with_api_base(format!("http://{address}"));
            let error = client.get("/streams/call:1:2/preview").await.unwrap_err();
            let Error::RateLimited { retry_after, .. } = error else {
                panic!("{error:?}");
            };
            assert_eq!(retry_after, Some(0.01));
            assert_eq!(server.await.unwrap(), MAX_RATE_LIMIT_RETRIES + 1);
        })
        .await
    }

    #[tokio::test]
    async fn quest_activity_complete_sends_official_headers_and_never_sends_authorization() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_requests = captured.clone();

        let server = tokio::spawn(async move {
            let mut handled = 0;
            while handled < 2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                loop {
                    let mut raw = Vec::new();
                    let mut buf = [0_u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut buf).await else {
                            break None;
                        };
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(header_end) = header_end else {
                        break;
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
                    let content_length: usize = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())?
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_length {
                        let n = stream.read(&mut buf).await.unwrap();
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let req_text = String::from_utf8_lossy(&raw).to_string();
                    seen_requests.lock().unwrap().push(req_text.clone());
                    let body = if head.starts_with("POST /.proxy/acf/authorize ") {
                        r#"{"token":"eyJ.activity.jwt"}"#
                    } else if head.starts_with("POST /.proxy/acf/quest/progress ") {
                        r#"{"status":"ok"}"#
                    } else {
                        r#"{"error":"unexpected"}"#
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(reply.as_bytes()).await.unwrap();
                    handled += 1;
                    if handled >= 2 {
                        break;
                    }
                }
            }
        });

        let client = Client::new(Token::new("SECRET_DISCORD_TOKEN"), Identity::new()).unwrap();
        let result = client
            .quest_activity_complete_at(
                &format!("http://{address}"),
                "123456789012345678",
                "987654321098765432",
                "oauth_code_123",
                15,
                Some("proxy-ticket-xyz"),
            )
            .await
            .expect("activity complete succeeds against mock server");
        assert_eq!(result["status"], "ok");
        server.await.unwrap();

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for req in requests.iter() {
            let lower = req.to_ascii_lowercase();
            assert!(
                !lower.contains("\r\nauthorization:"),
                "must never leak Discord Authorization header: {req}"
            );
            assert!(
                !req.contains("SECRET_DISCORD_TOKEN"),
                "must never leak Discord token: {req}"
            );
            assert!(lower.contains("sec-ch-ua:"));
            assert!(lower.contains("x-discord-locale:"));
            assert!(lower.contains("x-discord-timezone:"));
            assert!(lower.contains("x-discord-quest-id: 987654321098765432"));
            assert!(lower.contains("discord_proxy_ticket=proxy-ticket-xyz"));
        }
        assert!(requests[0].contains(r#""code":"oauth_code_123""#));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("x-auth-token: eyj.activity.jwt")
        );
        assert!(requests[1].contains(r#""progress":15"#));
        assert!(requests[1].contains(r#""quest_id":"987654321098765432""#));
    }

    #[tokio::test]
    async fn quest_activity_complete_rejects_redirects_and_invalid_inputs() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let client = Client::new(Token::new("fixture"), Identity::new()).unwrap();
        assert!(
            client
                .quest_activity_complete_at("http://127.0.0.1:1", "not-a-snowflake", "987654321098765432", "code", 1, None)
                .await
                .is_err()
        );
        assert!(
            client
                .quest_activity_complete_at("http://127.0.0.1:1", "123456789012345678", "987654321098765432", "bad code!", 1, None)
                .await
                .is_err()
        );
        assert!(
            client
                .quest_activity_complete_at("http://127.0.0.1:1", "123456789012345678", "987654321098765432", "code", 0, None)
                .await
                .is_err()
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 4096];
            let _ = stream.read(&mut buf).await;
            let reply = "HTTP/1.1 302 Found\r\nlocation: https://evil.example/steal\r\ncontent-length: 0\r\n\r\n";
            let _ = stream.write_all(reply.as_bytes()).await;
        });

        let err = client
            .quest_activity_complete_at(
                &format!("http://{address}"),
                "123456789012345678",
                "987654321098765432",
                "secret_auth_code",
                5,
                None,
            )
            .await
            .unwrap_err();
        assert!(err.contains("redirect refused"), "{err}");
        assert!(!err.contains("secret_auth_code"));
        server.await.unwrap();
    }

    #[test]
    fn set_locale_updates_and_preserves_non_empty_locale() {
        let prev = locale();
        set_locale("tr");
        assert_eq!(locale().as_deref(), Some("tr"));
        set_locale("");
        assert_eq!(locale().as_deref(), Some("tr"));
        if let Some(prev) = prev {
            set_locale(&prev);
        } else if let Ok(mut slot) = LOCALE.write() {
            *slot = None;
        }
    }

    #[test]
    fn reset_pool_is_debounced_within_five_seconds() {
        let client = Client::new(Token::new("fixture"), Identity::new()).unwrap();
        assert!(client.reset_pool());
        assert!(!client.reset_pool());
    }

    #[tokio::test]
    async fn request_with_captcha_sends_captcha_headers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let captcha = CaptchaHeaders {
            key: "SECRET_CAPTCHA_TOKEN".to_owned(),
            rqtoken: Some("SECRET_RQTOKEN".to_owned()),
            session_id: Some("SECRET_SESSION".to_owned()),
            super_properties_override: None,
        };
        assert_eq!(format!("{captcha:?}"), "CaptchaHeaders(<redacted>)");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(std::sync::Mutex::new(String::new()));
        let seen = captured.clone();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut buf = [0_u8; 4096];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            *seen.lock().unwrap() = String::from_utf8_lossy(&raw).into_owned();
            let reply = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\n\r\n{\"ok\":true}";
            let _ = stream.write_all(reply.as_bytes()).await;
        });

        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let value = client
            .request_with_captcha(
                Method::POST,
                "/quests/42/claim-reward",
                Some(&serde_json::json!({"platform": 0})),
                &captcha,
            )
            .await
            .expect("captcha retry succeeds");
        assert_eq!(value["ok"], serde_json::json!(true));
        server.await.unwrap();

        let raw_headers = captured.lock().unwrap().to_ascii_lowercase();
        assert!(raw_headers.contains("x-captcha-key: secret_captcha_token"));
        assert!(raw_headers.contains("x-captcha-rqtoken: secret_rqtoken"));
        assert!(raw_headers.contains("x-captcha-session-id: secret_session"));
    }

    #[tokio::test]
    async fn request_with_context_and_captcha_sends_both_headers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let captcha = CaptchaHeaders {
            key: "SECRET_CAPTCHA_TOKEN".to_owned(),
            rqtoken: Some("SECRET_RQTOKEN".to_owned()),
            session_id: Some("SECRET_SESSION".to_owned()),
            super_properties_override: None,
        };
        let context = serde_json::json!({ "load_id": "ld_1" });
        let expected_context = context_properties(&context).to_ascii_lowercase();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(std::sync::Mutex::new(String::new()));
        let seen = captured.clone();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut buf = [0_u8; 4096];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            *seen.lock().unwrap() = String::from_utf8_lossy(&raw).into_owned();
            let reply = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\n\r\n{\"ok\":true}";
            let _ = stream.write_all(reply.as_bytes()).await;
        });

        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let value = client
            .request_with_context_and_captcha(
                Method::POST,
                "/store/skus/1/purchase",
                Some(&serde_json::json!({"gift": false})),
                &context,
                &captcha,
            )
            .await
            .expect("context + captcha retry succeeds");
        assert_eq!(value["ok"], serde_json::json!(true));
        server.await.unwrap();

        let raw_headers = captured.lock().unwrap().to_ascii_lowercase();
        assert!(raw_headers.contains(&format!("x-context-properties: {expected_context}")));
        assert!(raw_headers.contains("x-captcha-key: secret_captcha_token"));
        assert!(raw_headers.contains("x-captcha-rqtoken: secret_rqtoken"));
        assert!(raw_headers.contains("x-captcha-session-id: secret_session"));
    }

    /// One request read whole (head and `content-length` body), answered `reply`.
    async fn capture_one(listener: tokio::net::TcpListener, reply: &'static str) -> (String, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut buf = [0_u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..end]).into_owned();
                let length = header(&head, "content-length")
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if raw.len() >= end + 4 + length {
                    let body = String::from_utf8_lossy(&raw[end + 4..end + 4 + length]).into_owned();
                    let _ = stream.write_all(reply.as_bytes()).await;
                    return (head, body);
                }
            }
        }
        (String::from_utf8_lossy(&raw).into_owned(), String::new())
    }

    /// A header's value in a raw request head, its name matched without case.
    fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    #[tokio::test]
    async fn a_friend_request_carries_its_location() {
        use base64::Engine as _;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(capture_one(
            listener,
            "HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n",
        ));
        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let context = serde_json::json!({"location": "Add Friend"});
        client
            .request_with_context(
                Method::POST,
                "/users/@me/relationships",
                Some(&serde_json::json!({"username": "wumpus", "discriminator": null})),
                &context,
            )
            .await
            .expect("the request is answered");
        let (head, body) = server.await.unwrap();
        assert!(head.starts_with("POST /users/@me/relationships HTTP/1.1"), "{head}");
        let sent = header(&head, "x-context-properties").expect("context header");
        assert_eq!(sent, "eyJsb2NhdGlvbiI6IkFkZCBGcmllbmQifQ==");
        let decoded = base64::engine::general_purpose::STANDARD.decode(sent).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&decoded).unwrap(),
            serde_json::json!({"location": "Add Friend"})
        );
        assert!(header(&head, "x-super-properties").is_some());
        assert!(header(&head, "x-captcha-key").is_none());
        assert_eq!(body, r#"{"username":"wumpus","discriminator":null}"#);
    }

    #[tokio::test]
    async fn a_friend_request_retried_after_a_captcha_keeps_its_location() {
        use base64::Engine as _;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(capture_one(
            listener,
            "HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n",
        ));
        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let context = serde_json::json!({"location": "ContextMenu"});
        let captcha = CaptchaHeaders {
            key: "SOLVED".to_owned(),
            rqtoken: Some("RQTOKEN".to_owned()),
            session_id: Some("SESSION".to_owned()),
            super_properties_override: None,
        };
        client
            .request_with_context_and_captcha(
                Method::PUT,
                "/users/@me/relationships/41",
                Some(&serde_json::json!({})),
                &context,
                &captcha,
            )
            .await
            .expect("the retry is answered");
        let (head, body) = server.await.unwrap();
        assert!(head.starts_with("PUT /users/@me/relationships/41 HTTP/1.1"), "{head}");
        let sent = header(&head, "x-context-properties").expect("context header");
        let decoded = base64::engine::general_purpose::STANDARD.decode(sent).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&decoded).unwrap(),
            serde_json::json!({"location": "ContextMenu"})
        );
        assert_eq!(header(&head, "x-captcha-key"), Some("SOLVED"));
        assert_eq!(header(&head, "x-captcha-rqtoken"), Some("RQTOKEN"));
        assert_eq!(header(&head, "x-captcha-session-id"), Some("SESSION"));
        assert_eq!(body, "{}");
    }

    #[test]
    fn cdn_host_reset_does_not_reset_api_pool() {
        let client = Client::new(Token::new("fixture"), identity()).unwrap();
        let initial_api_gen = client.api_http().1;
        assert!(client.reset_host_pool("https://media.discordapp.net/attachments/1/2/a.png"));
        assert_eq!(client.api_http().1, initial_api_gen);
        assert!(!client.reset_host_pool("https://media.discordapp.net/attachments/3/4/b.png"));
        assert!(client.reset_host_pool("https://cdn.discordapp.com/emojis/1.png"));
        assert_eq!(client.api_http().1, initial_api_gen);
    }

    #[tokio::test]
    async fn get_hedged_retries_immediately_when_first_attempt_fails_to_connect() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut connections = 0;
            while let Ok((mut stream, _)) = listener.accept().await {
                connections += 1;
                if connections == 1 {
                    drop(stream);
                    continue;
                }
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let mut seen = Vec::new();
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let body = r#"[{"id":"recovered"}]"#;
                        let answer = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let client = Client::new(Token::new("fixture"), identity())
            .unwrap()
            .with_api_base(format!("http://{address}"));
        let started = std::time::Instant::now();
        let page = tokio::time::timeout(
            Duration::from_secs(3),
            client.get_hedged("/channels/1/messages", Duration::from_secs(5)),
        )
        .await
        .expect("should recover before the 5s hedge delay")
        .unwrap();
        assert_eq!(page[0]["id"], "recovered");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "early connect error took {:?}",
            started.elapsed()
        );
        server.abort();
    }

    #[test]
    fn concurrent_hedges_on_same_host_share_one_fresh_pool() {
        let client = Client::new(Token::new("fixture"), identity()).unwrap();
        let slot = client
            .cdn_slot("https://media.discordapp.net/attachments/1/2/a.png")
            .unwrap();
        let (_, generation, _) = client.snapshot_cdn(&slot);
        let (first_hedge, _) = client.cdn_hedge(&slot, generation, false).unwrap();
        let (second_hedge, _) = client.cdn_hedge(&slot, generation, false).unwrap();
        assert_eq!(slot.lock().unwrap().hedge_builds, 1);
        assert!(slot.lock().unwrap().adopt_if_gen(generation, first_hedge, false));
        assert!(!slot.lock().unwrap().adopt_if_gen(generation, second_hedge, false));
        assert_eq!(slot.lock().unwrap().generation, generation + 1);
    }

    #[test]
    fn stale_generation_reset_does_not_nuke_newer_or_live_pool() {
        let id = identity();
        let initial = build_pool(&id, CDN_POOL, false).unwrap();
        let replacement = build_pool(&id, CDN_POOL, false).unwrap();
        let mut slot = PoolSlot::new(initial, false);
        assert!(slot.adopt_if_gen(0, replacement, false));
        assert_eq!(slot.generation, 1);

        // Stale generation 0 cannot reset generation 1.
        assert!(!slot.reset_if_gen(0, &id, CDN_POOL));
        assert_eq!(slot.generation, 1);

        // Matching generation 1 cannot reset while last_ok is within LIVE_POOL_PROTECT.
        slot.mark_ok(1);
        assert!(!slot.reset_if_gen(1, &id, CDN_POOL));
        assert_eq!(slot.generation, 1);

        // Once last_ok is expired (or cleared), matching generation 1 resets cleanly.
        slot.last_ok = Some(std::time::Instant::now() - LIVE_POOL_PROTECT - Duration::from_secs(1));
        assert!(slot.reset_if_gen(1, &id, CDN_POOL));
        assert_eq!(slot.generation, 2);
        assert!(!slot.warm);
    }

    #[tokio::test]
    async fn cold_pool_leader_gate_coalesces_waiters_and_releases_on_drop() {
        let id = identity();
        let pool = Arc::new(std::sync::Mutex::new(PoolSlot::new(
            build_pool(&id, CDN_POOL, false).unwrap(),
            false,
        )));

        // Non-HTTPS traffic bypasses the cold gate immediately.
        assert!(acquire_cold_gate(&pool, false).await.is_none());

        // First HTTPS caller becomes the cold warmup leader.
        let leader = acquire_cold_gate(&pool, true)
            .await
            .expect("first caller leads cold pool");

        let pool_waiter = Arc::clone(&pool);
        let waiter = tokio::spawn(async move { acquire_cold_gate(&pool_waiter, true).await });
        tokio::task::yield_now().await;

        // Dropping the leader without mark_ok wakes the waiter as the next leader without deadlock.
        drop(leader);
        let next_leader = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter must wake on leader drop")
            .unwrap()
            .expect("next caller becomes leader when pool is still cold");

        let pool_warm_waiter = Arc::clone(&pool);
        let warm_waiter =
            tokio::spawn(async move { acquire_cold_gate(&pool_warm_waiter, true).await });
        tokio::task::yield_now().await;

        // Once mark_ok succeeds, waiters wake immediately and see None (pool is warm).
        pool.lock().unwrap().mark_ok(0);
        drop(next_leader);
        let waited_res = tokio::time::timeout(Duration::from_secs(1), warm_waiter)
            .await
            .expect("warm waiter must wake immediately on mark_ok")
            .unwrap();
        assert!(waited_res.is_none());
    }

    #[test]
    fn single_shot_applies_to_quest_enroll_and_claim_routes() {
        assert!(single_shot(&Method::POST, "/quests/123456/claim-reward"));
        assert!(single_shot(&Method::POST, "/quests/123456/enroll"));
        assert!(single_shot(
            &Method::POST,
            "/quests/123456/claim-reward?platform=0"
        ));
        assert!(!single_shot(&Method::GET, "/quests/@me"));
        assert!(!single_shot(&Method::POST, "/channels/123/messages"));
    }

    #[test]
    fn a_rate_limited_friend_request_is_not_sent_again() {
        assert!(relationship_write(&Method::POST, "/users/@me/relationships"));
        assert!(relationship_write(&Method::PUT, "/users/@me/relationships/41"));
        assert!(!relationship_write(&Method::GET, "/users/@me/relationships"));
        assert!(!relationship_write(&Method::DELETE, "/users/@me/relationships/41"));
        assert!(!relationship_write(&Method::PATCH, "/users/@me/relationships/41"));
        assert!(!relationship_write(&Method::PUT, "/users/@me/relationships/41/ignore"));
        // Only the 429 retry changes: the request keeps the ordinary pool and its connection recovery.
        assert!(!single_shot(&Method::POST, "/users/@me/relationships"));
    }

    #[test]
    fn resolve_super_properties_replays_saved_and_override_headers() {
        let client = Client::new(Token::new("fixture"), Identity::new()).unwrap();
        let focused_props = client.identity.super_properties_header(true);
        let unfocused_props = client.identity.super_properties_header(false);
        assert_ne!(focused_props, unfocused_props);

        client
            .captcha_super_properties
            .lock()
            .unwrap()
            .insert("/quests/999/claim-reward".to_owned(), unfocused_props.clone());

        let plain_captcha = CaptchaHeaders {
            key: "tok".to_owned(),
            rqtoken: None,
            session_id: None,
            super_properties_override: None,
        };
        assert_eq!(
            client.resolve_super_properties("/quests/999/claim-reward", Some(&plain_captcha)),
            unfocused_props
        );

        let override_captcha = CaptchaHeaders {
            key: "tok".to_owned(),
            rqtoken: None,
            session_id: None,
            super_properties_override: Some("custom-props".to_owned()),
        };
        assert_eq!(
            client.resolve_super_properties("/quests/999/claim-reward", Some(&override_captcha)),
            "custom-props"
        );
    }

    #[test]
    fn sync_kept_cookies_mirrors_cf_uid_pairs_between_discord_origins() {
        let jar = chromium::cookies();
        jar.add("__dcfduid=test_dcfd; Path=/; Secure; HttpOnly", "https://discord.com/");
        jar.add("__sdcfduid=test_sdcfd; Path=/; Secure; HttpOnly", "https://discordapp.com/");
        chromium::sync_kept_cookies();
        let com_names = chromium::cookie_names("https://discord.com/");
        let app_names = chromium::cookie_names("https://discordapp.com/");
        assert!(com_names.iter().any(|n| n == "__dcfduid"));
        assert!(com_names.iter().any(|n| n == "__sdcfduid"));
        assert!(app_names.iter().any(|n| n == "__dcfduid"));
        assert!(app_names.iter().any(|n| n == "__sdcfduid"));
    }

    #[tokio::test]
    async fn api_origin_failover_switches_on_connect_error_and_sticks_for_post_and_get() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Reserve a port and close it immediately so TCP connect fails deterministically.
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let live_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_addr = live_listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = live_listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await.unwrap();
                let body = r#"{"ok":true}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });

        let client = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(format!("http://{dead_addr}/api/v9"))
            .with_alt_api_base(format!("http://{live_addr}/api/v9"));

        assert!(!client.use_alt_origin());
        let got = client
            .get_hedged("/channels/1/messages", Duration::from_millis(200))
            .await
            .expect("get_hedged must fail over to alt origin on connect error");
        assert_eq!(got["ok"], true);
        assert!(client.use_alt_origin());

        let posted = client
            .post("/channels/1/messages", &serde_json::json!({"content": "hi"}))
            .await
            .expect("subsequent POST must stay on promoted alt origin");
        assert_eq!(posted["ok"], true);

        server.await.unwrap();
    }

    #[test]
    fn alt_origin_rewrites_webapp_assets_and_same_origin_headers() {
        let client = Client::new(Token::new("fixture"), Identity::new()).unwrap();
        assert_eq!(
            client.effective_public_url("https://discordapp.com/assets/test.svg"),
            "https://discordapp.com/assets/test.svg"
        );
        assert_eq!(
            client.origin_for(&Method::POST, false),
            Some("https://discordapp.com")
        );
        assert_eq!(
            client.origin_for(&Method::POST, true),
            Some("https://discord.com")
        );
        assert!(client.referer_for(true).starts_with("https://discord.com/"));

        client.set_alt_api_origin(true);
        assert_eq!(
            client.effective_public_url("https://discordapp.com/assets/test.svg"),
            "https://discord.com/assets/test.svg"
        );
        assert_eq!(
            client.effective_public_url("https://cdn.discordapp.com/avatars/1/a.png"),
            "https://cdn.discordapp.com/avatars/1/a.png"
        );
        assert_eq!(
            Client::alternate_public_url("https://discordapp.com/assets/x.js").as_deref(),
            Some("https://discord.com/assets/x.js")
        );
        assert_eq!(
            Client::alternate_public_url("https://cdn.discordapp.com/avatars/1/a.png"),
            None
        );
    }
}
