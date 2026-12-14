//! The connection of the pinned client's Chromium (152, under Electron 44) for every request and socket to a Discord
//! host: its TLS ClientHello, ALPN, HTTP/2 settings, priorities and pseudo-header order, as wreq-util's Chrome 152
//! profile builds them, and the header order Chromium writes a `fetch()` in. Requests to any other host keep the plain
//! client ([`crate::plain`]).
//!
//! Adapted from Serein (MIT OR Apache-2.0), crates/client-core/src/fingerprint/transport.rs.

use dc_proto::pin;
use std::borrow::Cow;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tracing::info;
use wreq::Uri;
use wreq::header::{HeaderValue, OrigHeaderMap};

const COMPACT_CURVES: &str = "X25519:P-256:P-384";
const COMPACT_SIGALGS: &str = "ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:rsa_pkcs1_sha256:\
                               ecdsa_secp384r1_sha384:rsa_pss_rsae_sha384:rsa_pkcs1_sha384:\
                               rsa_pss_rsae_sha512:rsa_pkcs1_sha512";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WS_COMPACT_HEDGE_AFTER: Duration = Duration::from_millis(1000);
const WS_RETRY_HEDGE_AFTER: Duration = Duration::from_millis(1500);
const TLS_PROFILE_TTL_SECS: u64 = 14 * 24 * 60 * 60;

static COMPACT_TLS_FALLBACK: AtomicBool = AtomicBool::new(false);
static DOH_FALLBACK: AtomicBool = AtomicBool::new(false);
static TLS_PROFILE_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();
static DNS_ROTATION: AtomicUsize = AtomicUsize::new(0);

const DOH_TIMEOUT: Duration = Duration::from_secs(3);
const DOH_MIN_TTL_SECS: u64 = 60;
const DOH_MAX_TTL_SECS: u64 = 600;
/// Direct-IP DoH endpoints with valid IP-SAN TLS certificates so resolving Discord hosts never touches
/// poisoned UDP:53 or IPv6 ISP router DNS servers.
const DOH_ENDPOINTS: &[&str] = &["https://1.1.1.1/dns-query", "https://8.8.8.8/resolve"];

struct DohCacheEntry {
    addrs: Vec<SocketAddr>,
    expires_at: Instant,
}

fn doh_cache() -> &'static Mutex<HashMap<String, DohCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, DohCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Whether Discord host resolution has switched to DNS-over-HTTPS after system DNS connect/TLS failures.
pub fn doh_fallback_active() -> bool {
    DOH_FALLBACK.load(Ordering::Relaxed)
}

/// Switches Discord connection pools in this session to resolve Discord hosts via direct-IP DoH
/// (`1.1.1.1` / `8.8.8.8`), bypassing ISP DNS poisoning on IPv4/IPv6 router DNS.
pub fn enable_doh_fallback() -> bool {
    let was = DOH_FALLBACK.swap(true, Ordering::Relaxed);
    if !was {
        info!("enabled DNS-over-HTTPS fallback for Discord hosts after system DNS connect failure");
        return true;
    }
    false
}

fn is_routable_ipv4(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast())
}

fn parse_doh_ipv4_answers(body: &serde_json::Value) -> Option<(Vec<SocketAddr>, Duration)> {
    if body["Status"].as_u64() != Some(0) {
        return None;
    }
    let answers = body["Answer"].as_array()?;
    let mut addrs = Vec::new();
    let mut min_ttl = DOH_MAX_TTL_SECS;
    for answer in answers {
        if answer["type"].as_u64() != Some(1) {
            continue;
        }
        let Some(data) = answer["data"].as_str() else {
            continue;
        };
        let Ok(ip) = data.parse::<Ipv4Addr>() else {
            continue;
        };
        if !is_routable_ipv4(ip) {
            continue;
        }
        if let Some(ttl) = answer["TTL"].as_u64() {
            min_ttl = min_ttl.min(ttl);
        }
        let addr = SocketAddr::new(IpAddr::V4(ip), 0);
        if !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    if addrs.is_empty() {
        return None;
    }
    let ttl = min_ttl.clamp(DOH_MIN_TTL_SECS, DOH_MAX_TTL_SECS);
    Some((addrs, Duration::from_secs(ttl)))
}

async fn resolve_discord_doh(host: &str) -> Option<Vec<SocketAddr>> {
    if !crate::plain::is_discord_host(host) {
        return None;
    }
    let key = host.trim_end_matches('.').to_ascii_lowercase();
    if let Some(entry) = doh_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        && Instant::now() < entry.expires_at
    {
        return Some(entry.addrs.clone());
    }
    let client = crate::plain::client();
    for endpoint in DOH_ENDPOINTS {
        let Ok(response) = client
            .get(*endpoint)
            .query(&[("name", key.as_str()), ("type", "A")])
            .header(reqwest::header::ACCEPT, "application/dns-json")
            .timeout(DOH_TIMEOUT)
            .send()
            .await
        else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(body) = response.json::<serde_json::Value>().await else {
            continue;
        };
        if let Some((addrs, ttl)) = parse_doh_ipv4_answers(&body) {
            doh_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
                key,
                DohCacheEntry {
                    addrs: addrs.clone(),
                    expires_at: Instant::now() + ttl,
                },
            );
            return Some(addrs);
        }
    }
    None
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn load_compact_tls_flag(path: &std::path::Path, now_secs: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    value["compact_tls_until"]
        .as_u64()
        .is_some_and(|until| until > now_secs)
}

fn save_compact_tls_flag(path: &std::path::Path, until_secs: u64) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = serde_json::json!({ "compact_tls_until": until_secs });
    let Ok(text) = serde_json::to_string(&payload) else {
        return;
    };
    let partial = path.with_extension("partial");
    if std::fs::write(&partial, text).is_ok() {
        let _ = std::fs::rename(&partial, path);
    }
}

/// Restores a recently needed compact single-packet TLS preference from `path` (valid for 14 days) and records any
/// fallback switch there for future launches. Only the first call counts.
pub fn keep_tls_profile_in(path: std::path::PathBuf) {
    if TLS_PROFILE_FILE.get().is_some() {
        return;
    }
    let force_pq = std::env::var_os("GRAVECORD_FORCE_PQ_TLS").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    if !force_pq && load_compact_tls_flag(&path, now_unix_secs()) {
        COMPACT_TLS_FALLBACK.store(true, Ordering::Relaxed);
        info!("restored compact single-packet Discord TLS profile from previous session");
    }
    let _ = TLS_PROFILE_FILE.set(path);
}

/// Whether the process switched to the single-packet TLS ClientHello profile after a PQ handshake stall.
pub fn compact_tls_active() -> bool {
    COMPACT_TLS_FALLBACK.load(Ordering::Relaxed)
}

/// Switches new Discord connection pools and WebSockets to the single-packet TLS ClientHello profile.
pub fn enable_compact_tls_fallback() -> bool {
    let was = COMPACT_TLS_FALLBACK.swap(true, Ordering::Relaxed);
    if !was {
        info!(
            "switching Discord TLS handshake to compact single-packet profile after PQ handshake stall"
        );
        if let Some(path) = TLS_PROFILE_FILE.get() {
            save_compact_tls_flag(path, now_unix_secs().saturating_add(TLS_PROFILE_TTL_SECS));
        }
        return true;
    }
    false
}

/// Restores the default Chrome 152 PQ TLS profile when compact TLS fails to connect and PQ succeeds.
pub fn disable_compact_tls_fallback() -> bool {
    let was = COMPACT_TLS_FALLBACK.swap(false, Ordering::Relaxed);
    if was {
        info!("restoring default Chrome 152 TLS profile after compact TLS connect failure");
        if let Some(path) = TLS_PROFILE_FILE.get() {
            let _ = std::fs::remove_file(path);
        }
        return true;
    }
    false
}

pub(crate) fn chrome_152_emulation() -> wreq::Emulation {
    let mut emulation = wreq::IntoEmulation::into_emulation(
        wreq_util::Emulation::builder()
            .profile(wreq_util::Profile::Chrome152)
            .platform(wreq_util::Platform::Windows)
            .headers(false)
            .build(),
    );
    if let Some(tls) = &mut emulation.tls_options {
        tls.trust_anchors = None;
    }
    emulation
}

/// Chrome 152 without the large post-quantum key share, ECH GREASE, post-quantum sigalgs, session ticket
/// pre-shared keys, or extension permutation, so the ClientHello fits cleanly in a single TCP segment with a
/// predictable SNI offset across strict DPI / low-MTU paths.
pub fn emulation_compact() -> wreq::Emulation {
    let mut emulation = chrome_152_emulation();
    if let Some(tls) = &mut emulation.tls_options {
        tls.curves_list = Some(Cow::Borrowed(COMPACT_CURVES));
        tls.sigalgs_list = Some(Cow::Borrowed(COMPACT_SIGALGS));
        tls.enable_ech_grease = false;
        tls.permute_extensions = Some(false);
        tls.pre_shared_key = false;
        tls.grease_sigalgs_enabled = Some(false);
    }
    emulation
}

fn order_compact_addrs(addrs: Vec<SocketAddr>, rotation: usize) -> Vec<SocketAddr> {
    let (mut v4, mut v6): (Vec<SocketAddr>, Vec<SocketAddr>) =
        addrs.into_iter().partition(SocketAddr::is_ipv4);
    if v4.len() > 1 {
        let shift = rotation % v4.len();
        v4.rotate_left(shift);
    }
    if v6.len() > 1 {
        let shift = rotation % v6.len();
        v6.rotate_left(shift);
    }
    v4.extend(v6);
    v4
}

/// DNS resolver for Discord connections: puts rotated IPv4 addresses ahead of IPv6 and resolves Discord hosts via
/// direct-IP DoH (`1.1.1.1` / `8.8.8.8`) when `force_doh` or `doh_fallback_active()` is enabled.
#[derive(Clone, Default)]
pub(crate) struct CompactDnsResolver {
    force_doh: bool,
}

impl CompactDnsResolver {
    pub(crate) fn system() -> Self {
        Self { force_doh: false }
    }

    pub(crate) fn doh() -> Self {
        Self { force_doh: true }
    }
}

impl wreq::dns::Resolve for CompactDnsResolver {
    fn resolve(&self, name: wreq::dns::Name) -> wreq::dns::Resolving {
        let force_doh = self.force_doh;
        Box::pin(async move {
            let rotation = DNS_ROTATION.fetch_add(1, Ordering::Relaxed);
            let use_doh = force_doh || doh_fallback_active();
            let addrs = if use_doh
                && let Some(doh_addrs) = resolve_discord_doh(name.as_str()).await
            {
                doh_addrs
            } else {
                tokio::net::lookup_host((name.as_str(), 0))
                    .await?
                    .collect()
            };
            let ordered = order_compact_addrs(addrs, rotation);
            Ok(Box::new(ordered.into_iter()) as wreq::dns::Addrs)
        })
    }
}

pub(crate) fn compact_dns_resolver() -> CompactDnsResolver {
    CompactDnsResolver::system()
}

pub(crate) fn doh_dns_resolver() -> CompactDnsResolver {
    CompactDnsResolver::doh()
}

/// The Chromium of the pinned build (`Chrome/152.0.7977.169`, `pin::USER_AGENT`) on Windows. wreq-util's profile for
/// that major version, less the `trust_anchors` extension: Chrome 152 sends it, the Electron 44 desktop client does
/// not (Serein's recording of the desktop client). Its headers are left out: they describe a page navigation, and
/// each request here carries its own.
pub fn emulation() -> wreq::Emulation {
    if compact_tls_active() {
        emulation_compact()
    } else {
        chrome_152_emulation()
    }
}

/// The header order of a `fetch()` from the web app's page. The page's own headers, from `sec-ch-ua-platform` to
/// `content-type`, are in the order Blink hands them over, as the recorded `requestHeaders` of `TRAFFIC` list them
/// (`X-Context-Properties` between the time zone and the client information in `gif-send.json` and
/// `thread-create.json`), without `Referer` and `Accept-Language`, which the network stack sets. Not recorded: where
/// `content-length`, `x-fingerprint`, `x-captcha-*` and `x-audit-log-reason` go, and the order of the headers the
/// network stack adds (`accept` to `priority`; the recordings list those alphabetically). Those follow Chromium's
/// usual HTTP/2 request. A header not listed goes after these.
pub const FETCH_ORDER: &[&str] = &[
    "content-length",
    "sec-ch-ua-platform",
    "authorization",
    "x-installation-id",
    "x-debug-options",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "x-discord-timezone",
    "x-context-properties",
    "x-super-properties",
    "x-discord-locale",
    "x-fingerprint",
    "x-captcha-key",
    "x-captcha-rqtoken",
    "x-captcha-session-id",
    "x-audit-log-reason",
    "user-agent",
    "content-type",
    "accept",
    "origin",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
    "referer",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
];

/// [`FETCH_ORDER`] as wreq takes it.
pub fn fetch_order() -> OrigHeaderMap {
    let mut order = OrigHeaderMap::new();
    for name in FETCH_ORDER {
        order.insert(*name);
    }
    order
}

/// The cookies Discord's hosts set (Cloudflare's `__cfruid` and `_cfuvid`, Discord's `__dcfduid` and `__sdcfduid`),
/// kept for the run and sent back to the hosts they belong to, as the browser's cookie store does. Shared by every
/// Discord client of the process, so a new pool (`get_hedged`) and the login client send the same ones.
pub fn cookies() -> Arc<wreq::cookie::Jar> {
    static JAR: OnceLock<Arc<wreq::cookie::Jar>> = OnceLock::new();
    JAR.get_or_init(|| Arc::new(wreq::cookie::Jar::default()))
        .clone()
}

/// Discord's own long-lived cookies, which the browser keeps between launches (Cloudflare's are for one visit).
const KEPT_COOKIES: [&str; 2] = ["__dcfduid", "__sdcfduid"];
/// The pages whose Discord cookies are kept and synchronized across browser/API origins.
const COOKIE_ORIGIN: &str = "https://discord.com/";
const API_COOKIE_ORIGIN: &str = "https://discordapp.com/";

static COOKIE_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();

fn mirror_kept_cookies(jar: &wreq::cookie::Jar) -> Vec<String> {
    let mut kept = std::collections::BTreeMap::<String, String>::new();
    for origin in [COOKIE_ORIGIN, API_COOKIE_ORIGIN] {
        for cookie in jar.matches(origin) {
            if KEPT_COOKIES.contains(&cookie.name()) {
                kept.entry(cookie.name().to_owned())
                    .or_insert_with(|| cookie.to_string());
            }
        }
    }
    for origin in [COOKIE_ORIGIN, API_COOKIE_ORIGIN] {
        for cookie_str in kept.values() {
            jar.add(cookie_str.clone(), origin);
        }
    }
    kept.into_values().collect()
}

/// Synchronizes kept Discord cookies between `discord.com` and `discordapp.com` and saves them to disk.
pub fn sync_kept_cookies() {
    let jar = cookies();
    let kept = mirror_kept_cookies(&jar);
    if kept.is_empty() {
        return;
    }
    let Some(path) = COOKIE_FILE.get() else {
        return;
    };
    let Ok(text) = serde_json::to_string(&kept) else {
        return;
    };
    let partial = path.with_extension("partial");
    if std::fs::write(&partial, text).is_ok() {
        let _ = std::fs::rename(&partial, path);
    }
}

/// Keeps Discord's own cookies in `path` from now on, and puts back the ones kept there by an earlier launch, as the
/// browser's profile does for the login page. Only the first call counts.
pub fn keep_cookies_in(path: std::path::PathBuf) {
    if COOKIE_FILE.get().is_some() {
        return;
    }
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(kept) = serde_json::from_str::<Vec<String>>(&text)
    {
        let jar = cookies();
        for cookie in kept {
            jar.add(cookie.clone(), COOKIE_ORIGIN);
            jar.add(cookie, API_COOKIE_ORIGIN);
        }
    }
    let _ = COOKIE_FILE.set(path);
}

/// Writes Discord's own cookies to the file [`keep_cookies_in`] named, replacing it whole. Nothing when none is named.
pub fn save_cookies() {
    sync_kept_cookies();
}

/// The names of the cookies a request to `url` carries, for the debug log (never their values).
pub fn cookie_names(url: &str) -> Vec<String> {
    cookies()
        .matches(url)
        .map(|cookie| cookie.name().to_owned())
        .collect()
}

/// The `(name, value)` pairs of the cookies a request to `url` carries, sorted by name, for comparing two sends
/// without logging any cookie value.
pub fn cookie_snapshot(url: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = cookies()
        .matches(url)
        .map(|cookie| (cookie.name().to_owned(), cookie.value().to_owned()))
        .collect();
    pairs.sort();
    pairs
}

/// Whether a client carrying the Discord identity may follow a redirect from `previous` to `next`: to another Discord
/// host, or to the same host and port. A hop to any other host is refused, so the identity never reaches a site
/// outside Discord through a redirect.
pub fn may_follow(previous: &Uri, next: &Uri) -> bool {
    fn port(uri: &Uri) -> Option<u16> {
        uri.port_u16().or(match uri.scheme_str() {
            Some("https" | "wss") => Some(443),
            Some("http" | "ws") => Some(80),
            _ => None,
        })
    }
    next.host().is_some_and(crate::plain::is_discord_host)
        || (next.host().is_some() && next.host() == previous.host() && port(next) == port(previous))
}

/// Ten hops as a browser allows, never off Discord ([`may_follow`]).
pub fn redirects(limit: usize) -> wreq::redirect::Policy {
    wreq::redirect::Policy::custom(move |attempt| {
        if attempt.previous.len() > limit {
            attempt.error("too many redirects")
        } else if attempt
            .previous
            .last()
            .is_some_and(|previous| may_follow(previous, &attempt.uri))
        {
            attempt.follow()
        } else {
            attempt.error("redirect away from Discord refused")
        }
    })
}

/// The `Accept-Encoding` Chromium sends (`TRAFFIC/identify.json`); wreq's own lists the same codings in another order.
pub const ACCEPT_ENCODING: &str = "gzip, deflate, br, zstd";

/// A builder for a client that talks to Discord with a chosen [`wreq::Emulation`] profile: the header order, the
/// pinned user agent and `Accept-Encoding`, the shared cookie store, redirects kept on Discord, and a connect timeout
/// that covers TCP and TLS. Callers add their own headers, timeouts and pool settings.
pub fn builder_with(emulation: wreq::Emulation) -> wreq::ClientBuilder {
    let mut headers = wreq::header::HeaderMap::new();
    headers.insert(
        wreq::header::ACCEPT_ENCODING,
        HeaderValue::from_static(ACCEPT_ENCODING),
    );
    wreq::Client::builder()
        .emulation(emulation)
        .orig_headers(fetch_order())
        .default_headers(headers)
        .user_agent(pin::USER_AGENT)
        .cookie_provider(cookies())
        .redirect(redirects(10))
        .connect_timeout(CONNECT_TIMEOUT)
}

/// A builder for a client that talks to Discord, choosing either the single-packet compact TLS + IPv4-first profile
/// (`compact = true`) or the default Chromium TLS profile.
pub fn builder_for(compact: bool) -> wreq::ClientBuilder {
    let builder = if compact {
        builder_with(emulation_compact())
    } else {
        builder_with(chrome_152_emulation())
    };
    if compact || doh_fallback_active() {
        builder.dns_resolver(CompactDnsResolver::system())
    } else {
        builder
    }
}

/// A builder for a client that talks to Discord: the Chromium handshake and header order, the pinned user agent and
/// `Accept-Encoding`, the shared cookie store, redirects kept on Discord, a connect timeout that covers TCP and TLS.
/// Callers add their own headers, timeouts and pool settings.
pub fn builder() -> wreq::ClientBuilder {
    builder_for(compact_tls_active())
}

const SHARED_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(15);

/// The shared client for a file from a Discord host outside the API routes (an attachment, a sound, a video).
pub fn client() -> wreq::Client {
    static CLIENT: OnceLock<Mutex<(wreq::Client, bool, bool)>> = OnceLock::new();
    let cache = CLIENT.get_or_init(|| {
        let compact = compact_tls_active();
        let doh = doh_fallback_active();
        let built = builder_for(compact)
            .pool_idle_timeout(SHARED_POOL_IDLE_TIMEOUT)
            .pool_max_idle_per_host(8)
            .build()
            .unwrap_or_else(|_| wreq::Client::new());
        Mutex::new((built, compact, doh))
    });
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let want_compact = compact_tls_active();
    let want_doh = doh_fallback_active();
    if (guard.1 != want_compact || guard.2 != want_doh)
        && let Ok(fresh) = builder_for(want_compact)
            .pool_idle_timeout(SHARED_POOL_IDLE_TIMEOUT)
            .pool_max_idle_per_host(8)
            .build()
    {
        *guard = (fresh, want_compact, want_doh);
    }
    guard.0.clone()
}

/// The header names of the browser's HTTP/1.1 WebSocket upgrade, in its order and casing (Serein's recording of the
/// desktop client). Cloudflare answers the gateway's upgrade with 403 when `Origin` arrives lowercased.
const WEBSOCKET_ORDER: &[&str] = &[
    "Host",
    "Connection",
    "Pragma",
    "Cache-Control",
    "User-Agent",
    "Upgrade",
    "Origin",
    "Sec-WebSocket-Version",
    "Accept-Encoding",
    "Accept-Language",
    "Sec-WebSocket-Key",
    "Sec-WebSocket-Extensions",
];

/// Why a WebSocket could not be opened: the connection, the TLS handshake or the upgrade failed.
pub type SocketError = wreq::Error;

/// Opens a WebSocket to a Discord host from the web app's page (`origin`, `pin::WEBAPP_ORIGIN` for the gateway and
/// voice) with the Chromium handshake, as the browser opens one: no proxy, no redirect, no retry. The upgraded
/// connection is handed to tungstenite with the caller's frame limits. `ws://` (a local test server) works the same.
pub async fn websocket(
    url: &str,
    origin: &str,
    accept_language: &str,
    config: WebSocketConfig,
) -> Result<WebSocketStream<wreq::Upgraded>, SocketError> {
    open(url, origin, accept_language, config, None).await
}

/// [`websocket`] to addresses already looked up for the url's host (the voice server's, whose lookup is timed on
/// its own), instead of a lookup of its own.
pub async fn websocket_to(
    url: &str,
    resolved: (&str, &[std::net::SocketAddr]),
    origin: &str,
    accept_language: &str,
    config: WebSocketConfig,
) -> Result<WebSocketStream<wreq::Upgraded>, SocketError> {
    open(url, origin, accept_language, config, Some(resolved)).await
}

async fn open_with(
    url: &str,
    origin: &str,
    accept_language: &str,
    config: WebSocketConfig,
    resolved: Option<(&str, &[std::net::SocketAddr])>,
    compact: bool,
) -> Result<WebSocketStream<wreq::Upgraded>, SocketError> {
    let mut casing = OrigHeaderMap::new();
    for name in WEBSOCKET_ORDER {
        casing.insert(*name);
    }
    let emulation = if compact {
        emulation_compact()
    } else {
        chrome_152_emulation()
    };
    let mut builder = wreq::Client::builder()
        .emulation(emulation)
        .no_proxy()
        .tcp_nodelay(true)
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(wreq::redirect::Policy::none())
        .retry(wreq::retry::Policy::never());
    if let Some((host, addrs)) = resolved {
        builder = builder.resolve_to_addrs(host.to_owned(), addrs.iter().copied());
    } else if compact || doh_fallback_active() {
        builder = builder.dns_resolver(CompactDnsResolver::system());
    }
    let mut request = builder
        .build()?
        .websocket(url)
        .header(wreq::header::USER_AGENT, pin::USER_AGENT)
        .header(wreq::header::CACHE_CONTROL, "no-cache")
        .header(wreq::header::PRAGMA, "no-cache")
        .header(wreq::header::ACCEPT_ENCODING, ACCEPT_ENCODING)
        .orig_headers(casing);
    if let Ok(origin) = HeaderValue::from_str(origin) {
        request = request.header(wreq::header::ORIGIN, origin);
    }
    if let Ok(language) = HeaderValue::from_str(accept_language) {
        request = request.header(wreq::header::ACCEPT_LANGUAGE, language);
    }
    let socket = request.send().await?.into_websocket().await?;
    Ok(WebSocketStream::from_raw_socket(socket.into_inner(), Role::Client, Some(config)).await)
}

async fn open(
    url: &str,
    origin: &str,
    accept_language: &str,
    config: WebSocketConfig,
    resolved: Option<(&str, &[std::net::SocketAddr])>,
) -> Result<WebSocketStream<wreq::Upgraded>, SocketError> {
    let primary_compact = compact_tls_active();
    if !url.starts_with("wss://") {
        return open_with(url, origin, accept_language, config, resolved, primary_compact).await;
    }
    let hedge_after = if primary_compact {
        WS_RETRY_HEDGE_AFTER
    } else {
        WS_COMPACT_HEDGE_AFTER
    };
    let promote_compact = || {
        if !primary_compact {
            enable_compact_tls_fallback();
        }
    };
    let first = open_with(url, origin, accept_language, config, resolved, primary_compact);
    tokio::pin!(first);
    tokio::select! {
        res = &mut first => match res {
            Ok(sock) => Ok(sock),
            Err(err) if err.is_connect() || err.is_timeout() => {
                match open_with(url, origin, accept_language, config, resolved, true).await {
                    Ok(sock) => {
                        promote_compact();
                        Ok(sock)
                    }
                    Err(_) => Err(err),
                }
            }
            Err(err) => Err(err),
        },
        () = tokio::time::sleep(hedge_after) => {
            let second = open_with(url, origin, accept_language, config, resolved, true);
            tokio::pin!(second);
            tokio::select! {
                res = &mut first => match res {
                    Ok(sock) => Ok(sock),
                    Err(err) => {
                        if let Ok(sock) = second.await {
                            promote_compact();
                            Ok(sock)
                        } else {
                            Err(err)
                        }
                    }
                },
                res = &mut second => match res {
                    Ok(sock) => {
                        promote_compact();
                        Ok(sock)
                    }
                    Err(_) => first.await,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_stay_on_discord() {
        let uri = |text: &str| text.parse::<Uri>().unwrap();
        let cdn = uri("https://cdn.discordapp.com/attachments/1/2/a.png");
        assert!(may_follow(&cdn, &uri("https://media.discordapp.net/a.png")));
        assert!(may_follow(&cdn, &uri("https://discord.com/a")));
        assert!(!may_follow(&cdn, &uri("https://example.com/a.png")));
        assert!(!may_follow(&cdn, &uri("https://evildiscordapp.net/a")));
        let local = uri("http://127.0.0.1:4000/a");
        assert!(may_follow(&local, &uri("http://127.0.0.1:4000/b")));
        assert!(!may_follow(&local, &uri("http://127.0.0.1:4001/b")));
        assert!(!may_follow(&local, &uri("http://localhost:4000/b")));
    }

    #[test]
    fn the_profile_is_the_pinned_chromium() {
        assert!(pin::USER_AGENT.contains(" Chrome/152."));
        let emulation = emulation();
        assert!(emulation.tls_options.is_some());
        assert!(emulation.http2_options.is_some());
        assert!(emulation.headers.is_empty());
    }

    #[test]
    fn compact_emulation_disables_pq_key_share_and_ech_grease() {
        let compact = emulation_compact();
        let tls = compact.tls_options.expect("tls options present");
        assert_eq!(tls.curves_list.as_deref(), Some(COMPACT_CURVES));
        assert_eq!(tls.sigalgs_list.as_deref(), Some(COMPACT_SIGALGS));
        assert!(!tls.enable_ech_grease);
        assert_eq!(tls.permute_extensions, Some(false));
        assert!(!tls.pre_shared_key);
        assert_eq!(tls.grease_sigalgs_enabled, Some(false));
        assert!(tls.trust_anchors.is_none());
        assert!(compact.http2_options.is_some());
    }

    #[test]
    fn compact_dns_resolver_prefers_ipv4_and_rotates_order() {
        let a4: SocketAddr = "1.1.1.1:443".parse().unwrap();
        let b4: SocketAddr = "2.2.2.2:443".parse().unwrap();
        let c4: SocketAddr = "3.3.3.3:443".parse().unwrap();
        let a6: SocketAddr = "[2001:db8::1]:443".parse().unwrap();
        let b6: SocketAddr = "[2001:db8::2]:443".parse().unwrap();

        let mixed = vec![a6, a4, b6, b4, c4];
        assert_eq!(
            order_compact_addrs(mixed.clone(), 0),
            vec![a4, b4, c4, a6, b6]
        );
        assert_eq!(order_compact_addrs(mixed, 1), vec![b4, c4, a4, b6, a6]);

        let v6_only = vec![a6, b6];
        assert_eq!(order_compact_addrs(v6_only.clone(), 0), vec![a6, b6]);
        assert_eq!(order_compact_addrs(v6_only, 1), vec![b6, a6]);
    }

    #[test]
    fn tls_profile_persistence_roundtrip_and_expiry() {
        let unique = format!(
            "dc-http-tls-profile-{}-{}",
            std::process::id(),
            now_unix_secs()
        );
        let dir = std::env::temp_dir().join(unique);
        let path = dir.join("tls_profile.json");
        assert!(!load_compact_tls_flag(&path, 1_000));
        save_compact_tls_flag(&path, 2_000);
        assert!(load_compact_tls_flag(&path, 1_999));
        assert!(!load_compact_tls_flag(&path, 2_000));
        assert!(!load_compact_tls_flag(&path, 2_500));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn compact_client_hello_fits_single_packet_and_is_smaller_than_pq() {
        use tokio::io::AsyncReadExt;

        async fn capture_client_hello(emulation: wreq::Emulation) -> Vec<u8> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let accept = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut record = vec![0_u8; 5];
                stream.read_exact(&mut record).await.unwrap();
                let len = u16::from_be_bytes([record[3], record[4]]) as usize;
                let mut body = vec![0_u8; len];
                stream.read_exact(&mut body).await.unwrap();
                record.extend_from_slice(&body);
                record
            });
            let client = builder_with(emulation)
                .resolve("discord.com", address)
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap();
            let _ = client.get(format!("https://discord.com:{}/", address.port())).send().await;
            accept.await.unwrap()
        }

        let pq = capture_client_hello(chrome_152_emulation()).await;
        let compact = capture_client_hello(emulation_compact()).await;
        assert_eq!(pq[0], 0x16);
        assert_eq!(compact[0], 0x16);
        assert_eq!(compact[5], 0x01);
        assert!(
            pq.len() > 1200,
            "expected PQ ClientHello to exceed 1200 bytes, got {}",
            pq.len()
        );
        assert!(
            compact.len() <= 600,
            "expected compact ClientHello to fit single segment (<= 600 bytes), got {}",
            compact.len()
        );
        assert!(compact.len() * 2 < pq.len());
    }

    /// A local server reads the upgrade as it arrives on the wire, answers it, and echoes one frame: the browser's
    /// header names, casing and order, the page's origin and language, and a working socket over `ws://`.
    #[tokio::test]
    async fn the_socket_upgrade_is_the_browsers() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.unwrap();
                seen.extend_from_slice(&buffer[..read]);
            }
            let head = String::from_utf8_lossy(&seen).into_owned();
            let key = head
                .lines()
                .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap()
                .trim()
                .to_owned();
            let accept =
                tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                         Sec-WebSocket-Accept: {accept}\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
            if let Some(Ok(message)) = socket.next().await {
                socket.send(message).await.unwrap();
            }
            head
        });
        let mut socket = websocket(
            &format!("ws://{address}/?v=10"),
            pin::WEBAPP_ORIGIN,
            "en-US",
            WebSocketConfig::default(),
        )
        .await
        .unwrap();
        socket.send(Message::text("ping")).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), Message::text("ping"));
        let head = server.await.unwrap();
        let names: Vec<&str> = head
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':').map(|(name, _)| name))
            .collect();
        let order: Vec<&str> = WEBSOCKET_ORDER
            .iter()
            .copied()
            .filter(|name| names.contains(name))
            .collect();
        assert_eq!(names, order, "{head}");
        assert!(head.starts_with("GET /?v=10 HTTP/1.1\r\n"), "{head}");
        assert!(
            head.contains("\r\nOrigin: https://discordapp.com\r\n"),
            "{head}"
        );
        assert!(head.contains(&format!("\r\nUser-Agent: {}\r\n", pin::USER_AGENT)));
        assert!(head.contains("\r\nAccept-Language: en-US\r\n"), "{head}");
        assert!(head.contains("\r\nPragma: no-cache\r\n"), "{head}");
        assert!(
            head.contains("\r\nAccept-Encoding: gzip, deflate, br, zstd\r\n"),
            "{head}"
        );
    }

    #[test]
    fn parse_doh_ipv4_answers_filters_non_routable_and_clamps_ttl() {
        let valid = serde_json::json!({
            "Status": 0,
            "Answer": [
                {"name": "discord.com", "type": 5, "TTL": 300, "data": "alias.example"},
                {"name": "discord.com", "type": 1, "TTL": 15, "data": "127.0.0.1"},
                {"name": "discord.com", "type": 1, "TTL": 15, "data": "10.0.0.1"},
                {"name": "discord.com", "type": 1, "TTL": 15, "data": "162.159.135.232"},
                {"name": "discord.com", "type": 1, "TTL": 900, "data": "162.159.136.232"},
                {"name": "discord.com", "type": 1, "TTL": 900, "data": "162.159.135.232"}
            ]
        });
        let (addrs, ttl) = parse_doh_ipv4_answers(&valid).expect("valid DoH answers");
        assert_eq!(
            addrs,
            vec![
                "162.159.135.232:0".parse::<SocketAddr>().unwrap(),
                "162.159.136.232:0".parse::<SocketAddr>().unwrap(),
            ]
        );
        assert_eq!(ttl, Duration::from_secs(DOH_MIN_TTL_SECS));

        let nxdomain = serde_json::json!({
            "Status": 3,
            "Answer": [{"name": "discord.com", "type": 1, "TTL": 120, "data": "162.159.135.232"}]
        });
        assert!(parse_doh_ipv4_answers(&nxdomain).is_none());

        let private_only = serde_json::json!({
            "Status": 0,
            "Answer": [{"name": "discord.com", "type": 1, "TTL": 120, "data": "192.168.1.1"}]
        });
        assert!(parse_doh_ipv4_answers(&private_only).is_none());
    }
}
