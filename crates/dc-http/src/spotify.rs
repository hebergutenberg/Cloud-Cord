//! Spotify playback transport (pinned modules 107750/272984).
//!
//! Credential/transport isolation follows Serein's `crates/discord-api/src/spotify.rs`
//! (Copyright 2026 Serein contributors, MIT): bounded bodies, an independent HTTPS client,
//! sensitive authorization headers and memory-only zeroized credentials. Playback behavior
//! and refresh rules come from the pinned client, rather than Serein's polling-only API.

use crate::Client;
use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, Response, StatusCode, header::HeaderValue};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_tungstenite::tungstenite::{
    self, Message, client::IntoClientRequest, protocol::WebSocketConfig,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};
use zeroize::Zeroizing;

const API: &str = "https://api.spotify.com/v1";
const DEALER: &str = "wss://dealer.spotify.com/";
const TOKEN_BYTES: usize = 16 * 1024;
const PLAYER_BYTES: usize = 256 * 1024;
const ERROR_BYTES: usize = 4 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_DELAY: Duration = Duration::from_secs(5);
const MIN_RETRY_AFTER: Duration = Duration::from_millis(250);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(300);
const PROACTIVE_REFRESH_AGE: Duration = Duration::from_secs(50 * 60);
const CLOCK_WINDOW: usize = 8;
const CLOCK_STEP_THRESHOLD_MS: i64 = 500;

static GLOBAL_DISCORD_OFFSET_MS: AtomicI64 = AtomicI64::new(0);
static GLOBAL_SPOTIFY_OFFSET_MS: AtomicI64 = AtomicI64::new(0);
static GLOBAL_RTT_MS: AtomicU64 = AtomicU64::new(0);
static GLOBAL_DISCORD_WINDOW: OnceLock<std::sync::Mutex<SkewWindow>> = OnceLock::new();

fn wall_utc_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_millis().min(i64::MAX as u128) as i64
        })
}

/// Latest estimated `discord_server_ms - local_wall_ms` from HTTP `Date` headers.
pub fn discord_offset_ms() -> i64 {
    GLOBAL_DISCORD_OFFSET_MS.load(Ordering::Relaxed)
}

/// Latest estimated `spotify_server_ms - local_wall_ms` from HTTP `Date` headers.
pub fn spotify_offset_ms() -> i64 {
    GLOBAL_SPOTIFY_OFFSET_MS.load(Ordering::Relaxed)
}

/// Latest RTT EWMA in milliseconds observed on Spotify/Discord transport requests.
pub fn rtt_ms() -> u64 {
    GLOBAL_RTT_MS.load(Ordering::Relaxed)
}

/// Estimated Discord server UTC timestamp in milliseconds (`local_utc_ms + discord_offset_ms()`).
pub fn server_now_ms() -> i64 {
    wall_utc_ms().saturating_add(discord_offset_ms())
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Civil calendar date to days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Parses an RFC 2822 / IMF-fixdate HTTP date header into Unix epoch milliseconds (whole seconds).
pub fn parse_http_date_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let rest = match trimmed.split_once(',') {
        Some((_, after)) => after.trim(),
        None => trimmed,
    };
    let mut parts = rest.split_ascii_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month = match parts.next()?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let year_str = parts.next()?;
    if year_str.len() != 4 || !year_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i64 = year_str.parse().ok()?;
    if !(1970..=9999).contains(&year) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    let mut hms = parts.next()?.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let minute: i64 = hms.next()?.parse().ok()?;
    let second_raw: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second_raw)
    {
        return None;
    }
    let second = second_raw.min(59);
    let tz = parts.next()?;
    let tz_offset_secs: i64 = match tz.to_ascii_uppercase().as_str() {
        "GMT" | "UTC" | "UT" | "Z" => 0,
        other if other.len() == 5 && (other.starts_with('+') || other.starts_with('-')) => {
            let sign = if other.starts_with('-') { -1 } else { 1 };
            let tz_h: i64 = other[1..3].parse().ok()?;
            let tz_m: i64 = other[3..5].parse().ok()?;
            if tz_h > 23 || tz_m > 59 {
                return None;
            }
            sign * (tz_h * 3600 + tz_m * 60)
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?;
    let utc_secs = local_secs.checked_sub(tz_offset_secs)?;
    utc_secs.checked_mul(1_000)
}

#[derive(Clone, Debug, Default)]
struct SkewWindow {
    /// Sliding window of offset intervals `[low_ms, high_ms]` for `server_ms - local_wall_ms`.
    intervals: VecDeque<(i64, i64)>,
    /// Last `(wall_utc_ms, monotonic)` anchor for detecting NTP steps or system sleep.
    anchor: Option<(i64, Instant)>,
    /// Smoothed round-trip time in milliseconds (`0.7 * prev + 0.3 * sample`).
    rtt_ewma_ms: Option<f64>,
}

impl SkewWindow {
    fn observe_rtt(&mut self, rtt_ms: u64) {
        let sample = rtt_ms as f64;
        self.rtt_ewma_ms = Some(match self.rtt_ewma_ms {
            Some(prev) => 0.7 * prev + 0.3 * sample,
            None => sample,
        });
    }

    fn record(
        &mut self,
        date_ms: Option<i64>,
        t0_utc: i64,
        t0_mono: Instant,
        t1_utc: i64,
        t1_mono: Instant,
    ) {
        let mono_rtt_ms = t1_mono
            .saturating_duration_since(t0_mono)
            .as_millis()
            .min(i64::MAX as u128) as i64;
        self.observe_rtt(mono_rtt_ms.max(0) as u64);

        // Detect an abrupt wall-clock jump within this single request (e.g. NTP step or resume from sleep).
        let wall_rtt_ms = t1_utc.saturating_sub(t0_utc);
        if wall_rtt_ms.saturating_sub(mono_rtt_ms).abs() > CLOCK_STEP_THRESHOLD_MS {
            self.intervals.clear();
            self.anchor = Some((t1_utc, t1_mono));
            return;
        }

        // Detect monotonic-vs-wall drift since the previous request.
        if let Some((prev_utc, prev_mono)) = self.anchor {
            let mono_elapsed = t1_mono
                .saturating_duration_since(prev_mono)
                .as_millis()
                .min(i64::MAX as u128) as i64;
            let expected_wall = prev_utc.saturating_add(mono_elapsed);
            if t1_utc.saturating_sub(expected_wall).abs() > CLOCK_STEP_THRESHOLD_MS {
                self.intervals.clear();
            }
        }
        self.anchor = Some((t1_utc, t1_mono));

        let Some(date_ms) = date_ms else {
            return;
        };
        let low = date_ms.saturating_sub(t1_utc);
        let high = date_ms.saturating_add(1_000).saturating_sub(t0_utc);
        if low > high {
            return;
        }
        if self.intervals.len() == CLOCK_WINDOW {
            self.intervals.pop_front();
        }
        self.intervals.push_back((low, high));
    }

    fn offset_ms(&self) -> i64 {
        if self.intervals.is_empty() {
            return 0;
        }
        let mut lo = i64::MIN;
        let mut hi = i64::MAX;
        for &(l, h) in &self.intervals {
            lo = lo.max(l);
            hi = hi.min(h);
        }
        if lo <= hi {
            return lo.saturating_add((hi - lo) / 2);
        }
        let mut mids: Vec<i64> = self
            .intervals
            .iter()
            .map(|&(l, h)| l.saturating_add((h - l) / 2))
            .collect();
        mids.sort_unstable();
        let n = mids.len();
        if n & 1 == 1 {
            mids[n / 2]
        } else {
            let a = mids[n / 2 - 1];
            let b = mids[n / 2];
            a.saturating_add((b - a) / 2)
        }
    }

    fn rtt_ms(&self) -> Option<u64> {
        self.rtt_ewma_ms.map(|v| v.max(0.0).round() as u64)
    }

    fn clear(&mut self) {
        self.intervals.clear();
        self.anchor = None;
    }
}

/// HTTP `Date` interval-intersection clock skew estimator with separate Discord and Spotify windows.
#[derive(Clone, Debug, Default)]
pub struct ClockSkew {
    discord: SkewWindow,
    spotify: SkewWindow,
}

impl ClockSkew {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_discord(
        &mut self,
        date_ms: Option<i64>,
        t0_utc: i64,
        t0_mono: Instant,
        t1_utc: i64,
        t1_mono: Instant,
    ) {
        self.discord.record(date_ms, t0_utc, t0_mono, t1_utc, t1_mono);
    }

    pub fn record_spotify(
        &mut self,
        date_ms: Option<i64>,
        t0_utc: i64,
        t0_mono: Instant,
        t1_utc: i64,
        t1_mono: Instant,
    ) {
        self.spotify.record(date_ms, t0_utc, t0_mono, t1_utc, t1_mono);
    }

    pub fn discord_offset_ms(&self) -> i64 {
        self.discord.offset_ms()
    }

    pub fn spotify_offset_ms(&self) -> i64 {
        self.spotify.offset_ms()
    }

    pub fn rtt_ms(&self) -> u64 {
        self.spotify
            .rtt_ms()
            .or_else(|| self.discord.rtt_ms())
            .unwrap_or(0)
    }

    pub fn server_now_ms(&self) -> i64 {
        wall_utc_ms().saturating_add(self.discord_offset_ms())
    }

    pub fn spotify_now_ms(&self) -> i64 {
        wall_utc_ms().saturating_add(self.spotify_offset_ms())
    }

    pub fn reset(&mut self) {
        self.discord.clear();
        self.spotify.clear();
    }
}

fn header_date_ms(headers: &reqwest::header::HeaderMap) -> Option<i64> {
    headers
        .get("date")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_http_date_ms)
}

/// Structured, privacy-safe Spotify Web API error reason parsed strictly from `error.reason`.
/// Never retains raw response text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotifyReason {
    NoActiveDevice,
    PremiumRequired,
    Restricted,
    CommandFailed,
}

impl SpotifyReason {
    fn from_wire(value: &str) -> Self {
        match value {
            "NO_ACTIVE_DEVICE" => Self::NoActiveDevice,
            "PREMIUM_REQUIRED" => Self::PremiumRequired,
            "REMOTE_CONTROL_DISALLOW"
            | "DEVICE_NOT_CONTROLLABLE"
            | "VOLUME_CONTROL_DISALLOW"
            | "PLAYER_COMMAND_RESTRICTED"
            | "RESTRICTED" => Self::Restricted,
            _ => Self::CommandFailed,
        }
    }
}

/// Parses strictly `{"error":{"reason":"..."}}` into a fieldless [`SpotifyReason`] enum variant.
pub fn parse_spotify_reason(bytes: &[u8]) -> Option<SpotifyReason> {
    #[derive(Deserialize)]
    struct Inner<'a> {
        #[serde(borrow)]
        reason: Option<&'a str>,
    }
    #[derive(Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)]
        error: Option<Inner<'a>>,
    }
    let parsed: Envelope<'_> = serde_json::from_slice(bytes).ok()?;
    parsed
        .error
        .and_then(|inner| inner.reason)
        .filter(|reason| !reason.is_empty())
        .map(SpotifyReason::from_wire)
}

/// Outcome of a playback mutation (`PUT`/`POST /me/player/*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Completed synchronously (`200 OK` / `204 No Content`).
    Completed,
    /// Queued asynchronously (`202 Accepted`) — returned immediately without sleeping or refreshing.
    Accepted,
}

/// Errors deliberately contain no response body, URL, account id or transport error text.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("Spotify request failed")]
    Transport,
    #[error("Spotify credential is invalid")]
    Credential,
    #[error("Spotify connection was revoked")]
    Revoked,
    #[error("Spotify request is rate limited")]
    RateLimited(Duration),
    #[error("Spotify response exceeds its size limit")]
    Capacity,
    #[error("Spotify response is invalid")]
    Protocol,
    #[error("Spotify returned HTTP {0}")]
    Status(u16),
    #[error("Spotify rejected command (HTTP {status}: {reason:?})")]
    Api { status: u16, reason: SpotifyReason },
}

impl Error {
    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::Status(code) | Self::Api { status: code, .. } => Some(*code),
            _ => None,
        }
    }

    pub fn reason(&self) -> Option<SpotifyReason> {
        match self {
            Self::Api { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}

#[derive(Default)]
struct AuthState {
    credential: Option<Zeroizing<String>>,
    fetched_at: Option<Instant>,
    generation: u64,
}

pub struct Spotify {
    discord: Arc<Client>,
    http: reqwest::Client,
    account: String,
    auth: Arc<tokio::sync::Mutex<AuthState>>,
    rate_limit_until: Arc<AtomicU64>,
    epoch: Instant,
    clock: Arc<std::sync::Mutex<ClockSkew>>,
    publish_global_clock: bool,
    on_credential: Option<Arc<dyn Fn() + Send + Sync>>,
    api: String,
    dealer: String,
    retry_delay: Duration,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LinkedAccount {
    pub id: String,
    #[serde(default)]
    pub show_activity: bool,
}

/// Refreshes only account metadata. Unknown fields, including credentials, are never copied out of the bounded body.
pub async fn connected_accounts(discord: &Client) -> Result<Vec<LinkedAccount>, Error> {
    tokio::time::timeout(TIMEOUT, async {
        let t0_utc = wall_utc_ms();
        let t0_mono = Instant::now();
        let response = discord
            .send(&Method::GET, "/users/@me/connections", None, None, None)
            .await
            .map_err(|_| Error::Transport)?;
        let t1_utc = wall_utc_ms();
        let t1_mono = Instant::now();
        let date_ms = header_date_ms(response.headers());
        if let Ok(mut window) = GLOBAL_DISCORD_WINDOW
            .get_or_init(|| std::sync::Mutex::new(SkewWindow::default()))
            .lock()
        {
            window.record(date_ms, t0_utc, t0_mono, t1_utc, t1_mono);
            if date_ms.is_some() {
                GLOBAL_DISCORD_OFFSET_MS.store(window.offset_ms(), Ordering::Relaxed);
            }
            if let Some(rtt) = window.rtt_ms()
                && GLOBAL_RTT_MS.load(Ordering::Relaxed) == 0
            {
                GLOBAL_RTT_MS.store(rtt, Ordering::Relaxed);
            }
        }
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited(retry_after(
                response.headers(),
                t1_utc,
            )));
        }
        if !status.is_success() {
            return Err(Error::Status(status.as_u16()));
        }
        #[derive(Deserialize)]
        struct WireAccount {
            id: Option<String>,
            #[serde(rename = "type")]
            kind: Option<String>,
            show_activity: Option<bool>,
        }
        let bytes = bounded_discord(response, PLAYER_BYTES).await?;
        let accounts: Vec<WireAccount> =
            serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?;
        Ok(accounts
            .into_iter()
            .filter(|account| account.kind.as_deref() == Some("spotify"))
            .filter_map(|account| {
                Some(LinkedAccount {
                    id: account.id?,
                    show_activity: account.show_activity.unwrap_or(false),
                })
            })
            .collect())
    })
    .await
    .map_err(|_| Error::Transport)?
}

async fn bounded(mut response: Response, limit: usize) -> Result<Zeroizing<Vec<u8>>, Error> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(Error::Capacity);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(Error::Capacity);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn bounded_prefix(mut response: Response, limit: usize) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(Vec::new());
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = limit.saturating_sub(bytes.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        bytes.extend_from_slice(&chunk[..take]);
        if bytes.len() >= limit {
            break;
        }
    }
    bytes
}

/// [`bounded`] for an answer of the Discord client.
async fn bounded_discord(
    response: wreq::Response,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(Error::Capacity);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    let mut stream = std::pin::pin!(response.bytes_stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| Error::Transport)?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(Error::Capacity);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Parses `Retry-After` (numeric seconds or RFC 2822 HTTP-date) clamped to `[250ms, 300s]`.
fn retry_after(headers: &reqwest::header::HeaderMap, now_utc_ms: i64) -> Duration {
    let Some(raw) = headers
        .get("retry-after")
        .and_then(|header| header.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return RETRY_DELAY;
    };
    if let Ok(seconds) = raw.parse::<f64>()
        && seconds.is_finite()
    {
        if seconds <= 0.0 {
            return MIN_RETRY_AFTER;
        }
        let capped = seconds.min(MAX_RETRY_AFTER.as_secs_f64());
        return Duration::try_from_secs_f64(capped)
            .unwrap_or(MAX_RETRY_AFTER)
            .clamp(MIN_RETRY_AFTER, MAX_RETRY_AFTER);
    }
    if let Some(target_ms) = parse_http_date_ms(raw) {
        let delta_ms = target_ms.saturating_sub(now_utc_ms).max(0) as u64;
        return Duration::from_millis(delta_ms).clamp(MIN_RETRY_AFTER, MAX_RETRY_AFTER);
    }
    RETRY_DELAY
}

fn account_component(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

impl Spotify {
    pub fn new(discord: Arc<Client>, account: String) -> Result<Self, Error> {
        let http = Self::http_client(true)?;
        Ok(Self {
            discord,
            http,
            account,
            auth: Arc::new(tokio::sync::Mutex::new(AuthState::default())),
            rate_limit_until: Arc::new(AtomicU64::new(0)),
            epoch: Instant::now(),
            clock: Arc::new(std::sync::Mutex::new(ClockSkew::new())),
            publish_global_clock: true,
            on_credential: None,
            api: API.into(),
            dealer: DEALER.into(),
            retry_delay: RETRY_DELAY,
        })
    }

    fn http_client(https_only: bool) -> Result<reqwest::Client, Error> {
        crate::plain::builder()
            .https_only(https_only)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| Error::Transport)
    }

    pub async fn clear_credential(&self) {
        let mut auth = self.auth.lock().await;
        auth.credential = None;
        auth.fetched_at = None;
    }

    pub fn on_credential(mut self, callback: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_credential = Some(Arc::new(callback));
        self
    }

    #[doc(hidden)]
    pub fn with_loopback_endpoints(
        mut self,
        api: String,
        dealer: String,
        retry_delay: Duration,
    ) -> Result<Self, Error> {
        if !api.starts_with("http://127.0.0.1:") || !dealer.starts_with("ws://127.0.0.1:") {
            return Err(Error::Protocol);
        }
        self.http = Self::http_client(false)?;
        self.api = api;
        self.dealer = dealer;
        self.retry_delay = retry_delay;
        self.publish_global_clock = false;
        Ok(self)
    }

    pub fn discord_offset_ms(&self) -> i64 {
        self.clock
            .lock()
            .map(|c| c.discord_offset_ms())
            .unwrap_or(0)
    }

    pub fn spotify_offset_ms(&self) -> i64 {
        self.clock
            .lock()
            .map(|c| c.spotify_offset_ms())
            .unwrap_or(0)
    }

    pub fn rtt_ms(&self) -> u64 {
        self.clock.lock().map(|c| c.rtt_ms()).unwrap_or(0)
    }

    pub fn server_now_ms(&self) -> i64 {
        wall_utc_ms().saturating_add(self.discord_offset_ms())
    }

    pub fn spotify_now_ms(&self) -> i64 {
        wall_utc_ms().saturating_add(self.spotify_offset_ms())
    }

    pub fn reset_clock(&self) {
        if let Ok(mut clock) = self.clock.lock() {
            clock.reset();
        }
    }

    fn mono_ms(&self, instant: Instant) -> u64 {
        instant
            .saturating_duration_since(self.epoch)
            .as_millis()
            .min(u64::MAX as u128) as u64
    }

    fn record_rate_limit(&self, wait: Duration) {
        let now = self.mono_ms(Instant::now());
        let add = wait.as_millis().min(u64::MAX as u128) as u64;
        self.rate_limit_until
            .fetch_max(now.saturating_add(add), Ordering::Relaxed);
    }

    pub fn rate_limit_remaining(&self) -> Option<Duration> {
        let now = self.mono_ms(Instant::now());
        let until = self.rate_limit_until.load(Ordering::Relaxed);
        (until > now).then(|| Duration::from_millis(until - now))
    }

    fn observe_discord_clock(
        &self,
        headers: &reqwest::header::HeaderMap,
        t0_utc: i64,
        t0_mono: Instant,
        t1_utc: i64,
        t1_mono: Instant,
    ) {
        let date_ms = header_date_ms(headers);
        if let Ok(mut clock) = self.clock.lock() {
            clock.record_discord(date_ms, t0_utc, t0_mono, t1_utc, t1_mono);
            if self.publish_global_clock {
                if date_ms.is_some() {
                    GLOBAL_DISCORD_OFFSET_MS.store(clock.discord_offset_ms(), Ordering::Relaxed);
                }
                let rtt = clock.rtt_ms();
                if rtt > 0 {
                    GLOBAL_RTT_MS.store(rtt, Ordering::Relaxed);
                }
            }
        }
    }

    fn observe_spotify_clock(
        &self,
        headers: &reqwest::header::HeaderMap,
        t0_utc: i64,
        t0_mono: Instant,
        t1_utc: i64,
        t1_mono: Instant,
    ) {
        let date_ms = header_date_ms(headers);
        if let Ok(mut clock) = self.clock.lock() {
            clock.record_spotify(date_ms, t0_utc, t0_mono, t1_utc, t1_mono);
            if self.publish_global_clock {
                if date_ms.is_some() {
                    GLOBAL_SPOTIFY_OFFSET_MS.store(clock.spotify_offset_ms(), Ordering::Relaxed);
                }
                let rtt = clock.rtt_ms();
                if rtt > 0 {
                    GLOBAL_RTT_MS.store(rtt, Ordering::Relaxed);
                }
            }
        }
    }

    async fn token_for_request(&self) -> Result<(Zeroizing<String>, u64), Error> {
        let stale_gen = {
            let auth = self.auth.lock().await;
            if let (Some(token), Some(fetched_at)) = (&auth.credential, auth.fetched_at)
                && fetched_at.elapsed() < PROACTIVE_REFRESH_AGE
            {
                return Ok((token.clone(), auth.generation));
            }
            auth.generation
        };
        self.refresh_if_generation(stale_gen).await
    }

    /// Single-flight credential refresh keyed by generation counter: concurrent 401s sharing
    /// `expected_gen` trigger only one Discord `/access-token` request.
    async fn refresh_if_generation(
        &self,
        expected_gen: u64,
    ) -> Result<(Zeroizing<String>, u64), Error> {
        let (token, generation) = {
            let mut auth = self.auth.lock().await;
            if auth.generation != expected_gen
                && let (Some(token), Some(fetched_at)) = (&auth.credential, auth.fetched_at)
                && fetched_at.elapsed() < PROACTIVE_REFRESH_AGE
            {
                return Ok((token.clone(), auth.generation));
            }
            auth.credential = None;
            auth.fetched_at = None;
            let route = format!(
                "/users/@me/connections/spotify/{}/access-token",
                account_component(&self.account)
            );
            let discord = self.discord.clone();
            let t0_utc = wall_utc_ms();
            let t0_mono = Instant::now();
            let fetched = tokio::time::timeout(TIMEOUT, async move {
                let response = discord
                    .send(&Method::GET, &route, None, None, None)
                    .await
                    .map_err(|_| Error::Transport)?;
                let t1_utc = wall_utc_ms();
                let t1_mono = Instant::now();
                let headers = response.headers().clone();
                let status = response.status();
                if status == StatusCode::TOO_MANY_REQUESTS {
                    return Ok((
                        headers,
                        t1_utc,
                        t1_mono,
                        Err(Error::RateLimited(retry_after(response.headers(), t1_utc))),
                    ));
                }
                let bytes = bounded_discord(response, TOKEN_BYTES).await?;
                if !status.is_success() {
                    #[derive(Deserialize)]
                    struct Refusal {
                        code: Option<u64>,
                    }
                    let code = serde_json::from_slice::<Refusal>(&bytes)
                        .ok()
                        .and_then(|body| body.code);
                    discord.note_status(status, &serde_json::json!({"code": code}));
                    return Ok((
                        headers,
                        t1_utc,
                        t1_mono,
                        Err(if code == Some(40012) {
                            Error::Revoked
                        } else {
                            Error::Status(status.as_u16())
                        }),
                    ));
                }
                #[derive(Deserialize)]
                struct Token<'a> {
                    #[serde(borrow)]
                    access_token: &'a str,
                }
                let body: Token<'_> =
                    serde_json::from_slice(&bytes).map_err(|_| Error::Credential)?;
                if body.access_token.is_empty()
                    || body.access_token.len() > 8192
                    || !body
                        .access_token
                        .bytes()
                        .all(|byte| byte.is_ascii_graphic())
                {
                    return Ok((headers, t1_utc, t1_mono, Err(Error::Credential)));
                }
                Ok((
                    headers,
                    t1_utc,
                    t1_mono,
                    Ok(Zeroizing::new(body.access_token.to_owned())),
                ))
            })
            .await
            .map_err(|_| Error::Transport)??;
            let (headers, t1_utc, t1_mono, outcome) = fetched;
            self.observe_discord_clock(&headers, t0_utc, t0_mono, t1_utc, t1_mono);
            let token = outcome?;
            auth.generation = auth.generation.wrapping_add(1);
            auth.credential = Some(token.clone());
            auth.fetched_at = Some(Instant::now());
            (token, auth.generation)
        };
        if let Some(callback) = &self.on_credential {
            callback();
        }
        Ok((token, generation))
    }

    async fn clear_credential_if_generation(&self, used_gen: u64) {
        let mut auth = self.auth.lock().await;
        if auth.generation == used_gen {
            auth.credential = None;
            auth.fetched_at = None;
        }
    }

    /// The credential-bearing handshake stays inside the network layer and never appears in an error.
    pub async fn open_dealer(&self) -> Result<Dealer, Error> {
        if let Some(remaining) = self.rate_limit_remaining() {
            return Err(Error::RateLimited(remaining));
        }
        let (mut token, mut used_gen) = self.token_for_request().await?;
        for attempt in 0..=1 {
            let encoded = Zeroizing::new(account_component(token.as_str()));
            let address = Zeroizing::new(format!(
                "{}?access_token={}",
                self.dealer,
                encoded.as_str()
            ));
            let mut request = address
                .as_str()
                .into_client_request()
                .map_err(|_| Error::Transport)?;
            request.headers_mut().insert(
                "Origin",
                HeaderValue::from_static(dc_proto::pin::WEBAPP_ORIGIN),
            );
            // The dealer is Spotify's host: the plain user agent, not the Discord one. The origin is kept as the
            // official page's WebSocket sends it.
            request.headers_mut().insert(
                "User-Agent",
                HeaderValue::from_static(crate::plain::user_agent()),
            );
            let config = WebSocketConfig::default()
                .max_message_size(Some(PLAYER_BYTES))
                .max_frame_size(Some(PLAYER_BYTES));
            // The plain stack's TLS (rustls): the build carries more than one of its backends, so one is chosen.
            // Harmless when already set.
            let _ = rustls::crypto::ring::default_provider().install_default();
            let t0_utc = wall_utc_ms();
            let t0_mono = Instant::now();
            let connected = tokio::time::timeout(
                TIMEOUT,
                connect_async_with_config(request, Some(config), false),
            )
            .await
            .map_err(|_| Error::Transport)?;
            let t1_utc = wall_utc_ms();
            let t1_mono = Instant::now();
            match connected {
                Ok((socket, response)) => {
                    self.observe_spotify_clock(
                        response.headers(),
                        t0_utc,
                        t0_mono,
                        t1_utc,
                        t1_mono,
                    );
                    return Ok(Dealer { socket });
                }
                Err(tungstenite::Error::Http(resp)) => {
                    self.observe_spotify_clock(resp.headers(), t0_utc, t0_mono, t1_utc, t1_mono);
                    let code = resp.status().as_u16();
                    if matches!(code, 401 | 403) && attempt == 0 {
                        drop(resp);
                        let refreshed = self.refresh_if_generation(used_gen).await?;
                        token = refreshed.0;
                        used_gen = refreshed.1;
                        continue;
                    }
                    if code == StatusCode::TOO_MANY_REQUESTS.as_u16() {
                        let wait = retry_after(resp.headers(), t1_utc);
                        self.record_rate_limit(wait);
                        return Err(Error::RateLimited(wait));
                    }
                    if matches!(code, 401 | 403) {
                        self.clear_credential_if_generation(used_gen).await;
                    }
                    return Err(Error::Status(code));
                }
                Err(_) => return Err(Error::Transport),
            }
        }
        unreachable!("both dealer attempts return or retry the first attempt")
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        accept_202: bool,
    ) -> Result<(CommandOutcome, Value), Error> {
        if let Some(remaining) = self.rate_limit_remaining() {
            return Err(Error::RateLimited(remaining));
        }
        let (mut token, mut used_gen) = self.token_for_request().await?;
        for attempt in 0..=1 {
            let bearer = Zeroizing::new(format!("Bearer {}", token.as_str()));
            let mut authorization =
                HeaderValue::from_str(&bearer).map_err(|_| Error::Credential)?;
            authorization.set_sensitive(true);
            let mut request = self
                .http
                .request(method.clone(), format!("{}{path}", self.api))
                .header(reqwest::header::AUTHORIZATION, authorization)
                .query(query);
            if let Some(body) = body {
                request = request.json(body);
            }
            let t0_utc = wall_utc_ms();
            let t0_mono = Instant::now();
            let response = request.send().await.map_err(|_| Error::Transport)?;
            let t1_utc = wall_utc_ms();
            let t1_mono = Instant::now();
            self.observe_spotify_clock(response.headers(), t0_utc, t0_mono, t1_utc, t1_mono);
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && attempt == 0 {
                drop(response);
                let refreshed = self.refresh_if_generation(used_gen).await?;
                token = refreshed.0;
                used_gen = refreshed.1;
                continue;
            }
            if status == StatusCode::UNAUTHORIZED {
                self.clear_credential_if_generation(used_gen).await;
                return Err(Error::Status(status.as_u16()));
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = retry_after(response.headers(), t1_utc);
                self.record_rate_limit(wait);
                return Err(Error::RateLimited(wait));
            }
            if status == StatusCode::ACCEPTED {
                drop(response);
                return if accept_202 {
                    Ok((CommandOutcome::Accepted, Value::Null))
                } else {
                    Err(Error::Status(status.as_u16()))
                };
            }
            if !status.is_success() {
                let code = status.as_u16();
                if status.is_client_error() {
                    let bytes = bounded_prefix(response, ERROR_BYTES).await;
                    if let Some(reason) = parse_spotify_reason(&bytes) {
                        return Err(Error::Api {
                            status: code,
                            reason,
                        });
                    }
                }
                return Err(Error::Status(code));
            }
            let bytes = bounded(response, PLAYER_BYTES).await?;
            let value = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?
            };
            return Ok((CommandOutcome::Completed, value));
        }
        unreachable!("both attempts return or retry the first attempt")
    }

    pub async fn profile(&self) -> Result<Value, Error> {
        self.request(Method::GET, "/me", &[], None, false)
            .await
            .map(|(_, value)| value)
    }

    /// The playlist a player state plays from (`ec` of module 655116 `GET`s the context's `href`). Only the three
    /// fields the player state keeps are asked for: a whole playlist with its tracks outgrows the body bound.
    pub async fn playlist(&self, id: &str) -> Result<Value, Error> {
        if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Protocol);
        }
        let path = format!("/playlists/{id}");
        self.request(
            Method::GET,
            &path,
            &[("fields", "type,uri,public".into())],
            None,
            false,
        )
        .await
        .map(|(_, value)| value)
    }

    pub async fn devices(&self) -> Result<Value, Error> {
        self.request(Method::GET, "/me/player/devices", &[], None, false)
            .await
            .map(|(_, value)| value)
    }

    pub async fn player(&self) -> Result<Value, Error> {
        self.request(
            Method::GET,
            "/me/player",
            &[("additional_types", "track,episode".into())],
            None,
            false,
        )
        .await
        .map(|(_, value)| value)
    }

    /// Starts playback on `device`. `202 Accepted` returns immediately without sleeping or replaying.
    /// The optional follow-up `PUT /me/player/repeat` is best-effort and never fails an already-succeeded play.
    pub async fn play(
        &self,
        device: &str,
        body: &Value,
        repeat: Option<bool>,
    ) -> Result<CommandOutcome, Error> {
        let (outcome, _) = self
            .request(
                Method::PUT,
                "/me/player/play",
                &[("device_id", device.into())],
                Some(body),
                true,
            )
            .await?;
        if let Some(repeat) = repeat
            && let Err(error) = self
                .request(
                    Method::PUT,
                    "/me/player/repeat",
                    &[
                        ("device_id", device.into()),
                        ("state", if repeat { "context" } else { "off" }.into()),
                    ],
                    None,
                    true,
                )
                .await
        {
            tracing::warn!("Spotify repeat update after play failed: {error}");
        }
        Ok(outcome)
    }

    /// `PUT /me/player`: playback moves to `device` and plays there (Spotify Connect's transfer).
    pub async fn transfer(&self, device: &str) -> Result<CommandOutcome, Error> {
        self.transfer_with_play(device, true).await
    }

    /// `PUT /me/player`: activates `device` on Spotify Connect with explicit `play` flag.
    /// Passing `play = false` wakes an inactive desktop client silently without resuming stale audio
    /// so a subsequent `PUT /me/player/play` with `position_ms` starts directly at the requested timestamp.
    pub async fn transfer_with_play(
        &self,
        device: &str,
        play: bool,
    ) -> Result<CommandOutcome, Error> {
        self.request(
            Method::PUT,
            "/me/player",
            &[],
            Some(&serde_json::json!({ "device_ids": [device], "play": play })),
            true,
        )
        .await
        .map(|(outcome, _)| outcome)
    }

    /// `PUT /me/player/seek`: the playing track jumps to `position_ms`.
    pub async fn seek(
        &self,
        position_ms: i64,
        device: Option<&str>,
    ) -> Result<CommandOutcome, Error> {
        let mut query = vec![("position_ms", position_ms.max(0).to_string())];
        if let Some(device) = device {
            query.push(("device_id", device.to_owned()));
        }
        self.request(Method::PUT, "/me/player/seek", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn pause(&self, device: Option<&str>) -> Result<CommandOutcome, Error> {
        let query: Vec<(&str, String)> = device
            .map(|d| vec![("device_id", d.to_owned())])
            .unwrap_or_default();
        self.request(Method::PUT, "/me/player/pause", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn resume(&self, device: Option<&str>) -> Result<CommandOutcome, Error> {
        let query: Vec<(&str, String)> = device
            .map(|d| vec![("device_id", d.to_owned())])
            .unwrap_or_default();
        self.request(Method::PUT, "/me/player/play", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn next(&self, device: Option<&str>) -> Result<CommandOutcome, Error> {
        let query: Vec<(&str, String)> = device
            .map(|d| vec![("device_id", d.to_owned())])
            .unwrap_or_default();
        self.request(Method::POST, "/me/player/next", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn previous(&self, device: Option<&str>) -> Result<CommandOutcome, Error> {
        let query: Vec<(&str, String)> = device
            .map(|d| vec![("device_id", d.to_owned())])
            .unwrap_or_default();
        self.request(Method::POST, "/me/player/previous", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn shuffle(
        &self,
        state: bool,
        device: Option<&str>,
    ) -> Result<CommandOutcome, Error> {
        let mut query = vec![("state", if state { "true" } else { "false" }.to_owned())];
        if let Some(d) = device {
            query.push(("device_id", d.to_owned()));
        }
        self.request(Method::PUT, "/me/player/shuffle", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn repeat(
        &self,
        state: &str,
        device: Option<&str>,
    ) -> Result<CommandOutcome, Error> {
        let mut query = vec![("state", state.to_owned())];
        if let Some(d) = device {
            query.push(("device_id", d.to_owned()));
        }
        self.request(Method::PUT, "/me/player/repeat", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn volume(
        &self,
        volume_percent: u8,
        device: Option<&str>,
    ) -> Result<CommandOutcome, Error> {
        let mut query = vec![("volume_percent", volume_percent.min(100).to_string())];
        if let Some(d) = device {
            query.push(("device_id", d.to_owned()));
        }
        self.request(Method::PUT, "/me/player/volume", &query, None, true)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub async fn register_notifications(&self, connection: &str) -> Result<(), Error> {
        let mut result = Ok((CommandOutcome::Completed, Value::Null));
        for attempt in 0..=2 {
            result = self
                .request(
                    Method::PUT,
                    "/me/notifications/player",
                    &[("connection_id", connection.into())],
                    None,
                    true,
                )
                .await;
            if result.is_ok() {
                break;
            }
            if matches!(result, Err(Error::Revoked)) {
                return Err(Error::Revoked);
            }
            if attempt < 2 {
                let wait = match &result {
                    Err(Error::RateLimited(wait)) => (*wait).max(self.retry_delay),
                    _ => self.retry_delay,
                };
                tokio::time::sleep(wait).await;
            }
        }
        result.map(|_| ())
    }
}

/// Bounded JSON messages from Spotify's dealer connection (655116 `et`).
/// No credential accessor or `Debug` implementation is exposed to callers.
pub struct Dealer {
    socket: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
}

impl Dealer {
    pub async fn receive(&mut self) -> Result<Option<Value>, Error> {
        while let Some(message) = self.socket.next().await {
            let message = message.map_err(|error| match error {
                tungstenite::Error::Capacity(_) => Error::Capacity,
                _ => Error::Transport,
            })?;
            match message {
                Message::Text(text) => {
                    return serde_json::from_str(&text)
                        .map(Some)
                        .map_err(|_| Error::Protocol);
                }
                Message::Close(_) => return Ok(None),
                _ => {}
            }
        }
        Ok(None)
    }

    /// The source sends this application ping every 30 seconds, in addition to WebSocket control frames.
    pub async fn ping(&mut self) -> Result<(), Error> {
        self.socket
            .send(Message::text(r#"{"type":"ping"}"#))
            .await
            .map_err(|_| Error::Transport)
    }

    pub async fn close(&mut self) -> Result<(), Error> {
        self.socket.close(None).await.map_err(|_| Error::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_proto::{identity::Identity, secrets::Token};
    use std::sync::atomic::AtomicUsize;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        task::JoinHandle,
    };

    struct Reply {
        status: u16,
        body: String,
        headers: String,
    }

    fn reply(status: u16, body: &str) -> Reply {
        Reply {
            status,
            body: body.into(),
            headers: String::new(),
        }
    }

    async fn server(replies: Vec<Reply>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            for reply in replies {
                let (mut stream, _) = tokio::time::timeout(TIMEOUT, listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let mut bytes = Vec::new();
                let mut block = [0; 4096];
                loop {
                    let read = tokio::time::timeout(TIMEOUT, stream.read(&mut block))
                        .await
                        .unwrap()
                        .unwrap();
                    if read == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&block[..read]);
                    if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|length| length.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8(bytes).unwrap());
                let head = format!(
                    "HTTP/1.1 {} Fixture\r\ncontent-length: {}\r\nconnection: close\r\n{}\r\n",
                    reply.status,
                    reply.body.len(),
                    reply.headers
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(reply.body.as_bytes()).await;
            }
            requests
        });
        (format!("http://{address}"), task)
    }

    async fn fixture(
        tokens: Vec<Reply>,
        answers: Vec<Reply>,
    ) -> (Spotify, JoinHandle<Vec<String>>, JoinHandle<Vec<String>>) {
        let (discord, broker) = server(tokens).await;
        let (api, provider) = server(answers).await;
        let discord = Arc::new(
            Client::new(Token::new("fixture-discord"), Identity::new())
                .unwrap()
                .with_api_base(discord),
        );
        let mut spotify = Spotify::new(discord, "fixture/account".into()).unwrap();
        spotify.http = Spotify::http_client(false).unwrap();
        spotify.api = api;
        spotify.retry_delay = Duration::ZERO;
        spotify.publish_global_clock = false;
        (spotify, broker, provider)
    }

    fn credential() -> Reply {
        reply(200, r#"{"access_token":"fixture-provider"}"#)
    }

    #[test]
    fn http_date_parser_handles_rfc2822_and_rejects_invalid() {
        assert_eq!(
            parse_http_date_ms("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777_000)
        );
        assert_eq!(
            parse_http_date_ms("Sun, 06 Nov 1994 03:49:37 -0500"),
            Some(784_111_777_000)
        );
        assert_eq!(
            parse_http_date_ms("Thu, 01 Jan 1970 00:00:00 UTC"),
            Some(0)
        );
        assert!(parse_http_date_ms("Tue, 29 Feb 2000 12:00:00 GMT").is_some());
        assert!(parse_http_date_ms("Mon, 29 Feb 2001 12:00:00 GMT").is_none());
        assert!(parse_http_date_ms("not a date").is_none());
    }

    #[test]
    fn clock_skew_intersects_intervals_falls_back_to_median_and_resets_on_step() {
        let mut skew = ClockSkew::new();
        let base_mono = Instant::now();
        // True server offset = +2000ms.
        // Request 1: local [10_000, 10_100], server sec = 12_000 -> interval [1900, 3000].
        skew.record_discord(
            Some(12_000),
            10_000,
            base_mono,
            10_100,
            base_mono + Duration::from_millis(100),
        );
        // Request 2: local [10_900, 10_950], server sec = 12_000 -> interval [1050, 2100].
        // Intersection = [1900, 2100], midpoint = 2000!
        skew.record_discord(
            Some(12_000),
            10_900,
            base_mono + Duration::from_millis(900),
            10_950,
            base_mono + Duration::from_millis(950),
        );
        assert_eq!(skew.discord_offset_ms(), 2000);
        // RTT EWMA: seeded 100, then 0.7*100 + 0.3*50 = 85.
        assert_eq!(skew.rtt_ms(), 85);

        // Non-overlapping interval forces median-of-midpoints fallback (midpoints: 2450, 1575, 5450 -> median 2450).
        skew.record_discord(
            Some(16_000),
            11_000,
            base_mono + Duration::from_millis(1000),
            11_100,
            base_mono + Duration::from_millis(1100),
        );
        assert_eq!(skew.discord_offset_ms(), 2450);

        // Wall-clock step of +10_000ms while monotonic advanced only 200ms resets the sliding window.
        skew.record_discord(
            Some(22_000),
            21_200,
            base_mono + Duration::from_millis(1200),
            21_300,
            base_mono + Duration::from_millis(1300),
        );
        // Single fresh interval [700, 1800] -> midpoint 1250.
        assert_eq!(skew.discord_offset_ms(), 1250);

        // Separate Spotify window tracks independently and drives RTT preference.
        skew.record_spotify(
            Some(50_000),
            55_000,
            base_mono,
            55_200,
            base_mono + Duration::from_millis(200),
        );
        assert_eq!(skew.spotify_offset_ms(), -4600);
        assert_eq!(skew.discord_offset_ms(), 1250);
        assert_eq!(skew.rtt_ms(), 200);
    }

    #[test]
    fn retry_after_clamps_numeric_and_parses_http_date() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("0.01"));
        assert_eq!(retry_after(&headers, 0), MIN_RETRY_AFTER);

        headers.insert("retry-after", HeaderValue::from_static("0"));
        assert_eq!(retry_after(&headers, 0), MIN_RETRY_AFTER);

        headers.insert("retry-after", HeaderValue::from_static("9999"));
        assert_eq!(retry_after(&headers, 0), MAX_RETRY_AFTER);

        headers.insert("retry-after", HeaderValue::from_static("2.5"));
        assert_eq!(retry_after(&headers, 0), Duration::from_millis(2500));

        // RFC 2822 HTTP-date 12 seconds after `now_utc_ms`.
        headers.insert(
            "retry-after",
            HeaderValue::from_static("Sun, 06 Nov 1994 08:49:37 GMT"),
        );
        assert_eq!(
            retry_after(&headers, 784_111_765_000),
            Duration::from_secs(12)
        );
        // Past HTTP-date clamps up to 250ms.
        assert_eq!(retry_after(&headers, 784_111_900_000), MIN_RETRY_AFTER);
        // Far-future HTTP-date clamps down to 300s.
        assert_eq!(retry_after(&headers, 784_110_000_000), MAX_RETRY_AFTER);
    }

    #[test]
    fn spotify_reason_parses_structured_variants_without_leaking_body() {
        let body = br#"{"error":{"status":404,"message":"secret-device-name","reason":"NO_ACTIVE_DEVICE"}}"#;
        let reason = parse_spotify_reason(body).unwrap();
        assert_eq!(reason, SpotifyReason::NoActiveDevice);
        let err = Error::Api {
            status: 404,
            reason,
        };
        let rendered = format!("{err:?} {err}");
        assert!(!rendered.contains("secret-device-name"));

        assert_eq!(
            parse_spotify_reason(br#"{"error":{"reason":"PREMIUM_REQUIRED"}}"#),
            Some(SpotifyReason::PremiumRequired)
        );
        assert_eq!(
            parse_spotify_reason(br#"{"error":{"reason":"PLAYER_COMMAND_RESTRICTED"}}"#),
            Some(SpotifyReason::Restricted)
        );
        assert_eq!(
            parse_spotify_reason(br#"{"error":{"reason":"SOME_NEW_REASON"}}"#),
            Some(SpotifyReason::CommandFailed)
        );
        assert_eq!(parse_spotify_reason(b"plain text refusal"), None);
    }

    #[tokio::test]
    async fn linked_account_reads_only_retain_spotify_metadata() {
        let (base, broker) = server(vec![reply(
            200,
            r#"[{"id":"a","type":"spotify","show_activity":true,"access_token":"fixture-discard"},{"type":"contacts"},{"id":"b","type":"twitch"},{"type":"spotify"}]"#,
        )])
        .await;
        let discord = Client::new(Token::new("fixture"), Identity::new())
            .unwrap()
            .with_api_base(base);
        let accounts = connected_accounts(&discord).await.unwrap();
        assert_eq!(
            accounts,
            [LinkedAccount {
                id: "a".into(),
                show_activity: true
            }]
        );
        assert!(!format!("{accounts:?}").contains("fixture-discard"));
        assert!(broker.await.unwrap()[0].starts_with("GET /users/@me/connections "));
    }

    #[tokio::test]
    async fn provider_has_only_its_own_credential_and_refreshes_once_on_401() {
        let (mut spotify, broker, provider) = fixture(
            vec![
                credential(),
                reply(200, r#"{"access_token":"fixture-refreshed"}"#),
            ],
            vec![
                reply(401, "private refusal"),
                reply(200, r#"{"product":"premium"}"#),
            ],
        )
        .await;
        let notices = Arc::new(AtomicUsize::new(0));
        let observed = notices.clone();
        spotify = spotify.on_credential(move || {
            observed.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(spotify.profile().await.unwrap()["product"], "premium");
        assert_eq!(notices.load(Ordering::SeqCst), 2);
        let broker = broker.await.unwrap();
        assert_eq!(broker.len(), 2);
        assert!(
            broker[0]
                .starts_with("GET /users/@me/connections/spotify/fixture%2Faccount/access-token ")
        );
        let requests = provider.await.unwrap();
        assert!(requests[0].contains("authorization: Bearer fixture-provider"));
        assert!(requests[1].contains("authorization: Bearer fixture-refreshed"));
        for request in requests {
            assert!(!request.contains("fixture-discord"));
            assert!(!request.contains("x-super-properties"));
        }
    }

    #[tokio::test]
    async fn concurrent_401s_perform_single_flight_token_refresh() {
        let (discord_base, broker) = server(vec![
            credential(),
            reply(200, r#"{"access_token":"fixture-single-flight"}"#),
        ])
        .await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let provider = tokio::spawn(async move {
            let barrier = Arc::new(tokio::sync::Barrier::new(2));
            let mut initial = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let gate = barrier.clone();
                initial.push(tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap();
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    // Hold both initial requests until both have arrived with the stale token.
                    gate.wait().await;
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        )
                        .await;
                    req
                }));
            }
            let mut requests = Vec::new();
            for task in initial {
                requests.push(task.await.unwrap());
            }
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let body = r#"{"devices":[]}"#;
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
            }
            requests
        });
        let discord = Arc::new(
            Client::new(Token::new("fixture-discord"), Identity::new())
                .unwrap()
                .with_api_base(discord_base),
        );
        let spotify = Arc::new(
            Spotify::new(discord, "fixture/account".into())
                .unwrap()
                .with_loopback_endpoints(
                    format!("http://{addr}"),
                    "ws://127.0.0.1:1/".into(),
                    Duration::ZERO,
                )
                .unwrap(),
        );
        // Prime initial token directly so both subsequent requests share generation 1.
        let _ = spotify.token_for_request().await.unwrap();
        let (r1, r2) = tokio::join!(spotify.devices(), spotify.devices());
        assert!(r1.is_ok());
        assert!(r2.is_ok());
        assert_eq!(broker.await.unwrap().len(), 2);
        let requests = provider.await.unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests[0].contains("authorization: Bearer fixture-provider"));
        assert!(requests[1].contains("authorization: Bearer fixture-provider"));
        assert!(requests[2].contains("authorization: Bearer fixture-single-flight"));
        assert!(requests[3].contains("authorization: Bearer fixture-single-flight"));
    }

    #[tokio::test]
    async fn play_returns_accepted_immediately_without_sleep_or_refresh() {
        let (mut spotify, broker, provider) = fixture(
            vec![credential()],
            vec![reply(202, ""), reply(204, "")],
        )
        .await;
        // A large retry_delay would stall this test if 202 slept.
        spotify.retry_delay = Duration::from_secs(30);
        let body = serde_json::json!({"uris":["spotify:track:fixture"],"position_ms":4000});
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            spotify.play("device /1", &body, Some(false)),
        )
        .await
        .expect("202 must return immediately without sleeping")
        .unwrap();
        assert_eq!(outcome, CommandOutcome::Accepted);
        assert_eq!(broker.await.unwrap().len(), 1);
        let requests = provider.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].starts_with("PUT /me/player/play?device_id=device+%2F1 "));
        assert!(requests[1].starts_with("PUT /me/player/repeat?device_id=device+%2F1&state=off "));
    }

    #[tokio::test]
    async fn play_succeeds_when_best_effort_repeat_fails() {
        let (spotify, broker, provider) = fixture(
            vec![credential()],
            vec![
                reply(204, ""),
                reply(
                    403,
                    r#"{"error":{"status":403,"reason":"PLAYER_COMMAND_RESTRICTED","message":"private"}}"#,
                ),
            ],
        )
        .await;
        let body = serde_json::json!({"uris":["spotify:track:fixture"],"position_ms":0});
        assert_eq!(
            spotify.play("dev1", &body, Some(false)).await,
            Ok(CommandOutcome::Completed)
        );
        assert_eq!(broker.await.unwrap().len(), 1);
        assert_eq!(provider.await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn pause_passes_optional_device_id() {
        let (spotify, broker, provider) =
            fixture(vec![credential()], vec![reply(204, ""), reply(202, "")]).await;
        assert_eq!(spotify.pause(None).await, Ok(CommandOutcome::Completed));
        assert_eq!(
            spotify.pause(Some("dev-9")).await,
            Ok(CommandOutcome::Accepted)
        );
        assert_eq!(broker.await.unwrap().len(), 1);
        let requests = provider.await.unwrap();
        assert!(requests[0].starts_with("PUT /me/player/pause "));
        assert!(requests[1].starts_with("PUT /me/player/pause?device_id=dev-9 "));
    }

    #[tokio::test]
    async fn podcast_episode_payload_over_64kib_succeeds_under_256kib_limit() {
        let description = "a".repeat(96 * 1024);
        let payload = serde_json::json!({
            "is_playing": true,
            "progress_ms": 12000,
            "item": {
                "type": "episode",
                "id": "ep123",
                "name": "Long Podcast",
                "description": description,
                "duration_ms": 3_600_000
            }
        })
        .to_string();
        assert!(payload.len() > 64 * 1024 && payload.len() < PLAYER_BYTES);
        let (spotify, broker, provider) =
            fixture(vec![credential()], vec![reply(200, &payload)]).await;
        let state = spotify.player().await.unwrap();
        assert_eq!(state["item"]["id"], "ep123");
        assert_eq!(broker.await.unwrap().len(), 1);
        assert_eq!(provider.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn player_snapshot_does_not_retry_202_and_empty_player_is_null() {
        let (spotify, broker, provider) =
            fixture(vec![credential()], vec![reply(202, ""), reply(204, "")]).await;
        assert_eq!(spotify.player().await, Err(Error::Status(202)));
        assert_eq!(spotify.player().await.unwrap(), Value::Null);
        assert_eq!(broker.await.unwrap().len(), 1);
        let requests = provider.await.unwrap();
        assert!(requests[0].starts_with("GET /me/player?additional_types=track%2Cepisode "));
    }

    #[tokio::test]
    async fn structured_api_reason_returned_without_body_leak() {
        let (spotify, broker, provider) = fixture(
            vec![credential()],
            vec![reply(
                404,
                r#"{"error":{"status":404,"message":"sensitive-token-hint","reason":"NO_ACTIVE_DEVICE"}}"#,
            )],
        )
        .await;
        let err = spotify
            .play("dev", &serde_json::json!({}), None)
            .await
            .unwrap_err();
        assert_eq!(
            err,
            Error::Api {
                status: 404,
                reason: SpotifyReason::NoActiveDevice,
            }
        );
        assert!(!format!("{err:?} {err}").contains("sensitive-token-hint"));
        assert_eq!(broker.await.unwrap().len(), 1);
        assert_eq!(provider.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_second_401_drops_the_credential_without_exposing_the_refusal() {
        let (spotify, broker, provider) = fixture(
            vec![credential(), credential()],
            vec![
                reply(401, "fixture-private-response"),
                reply(401, "fixture-private-response"),
            ],
        )
        .await;
        let error = spotify.devices().await.unwrap_err();
        assert_eq!(error, Error::Status(401));
        assert!(!format!("{error:?} {error}").contains("fixture-private"));
        assert!(spotify.auth.lock().await.credential.is_none());
        assert_eq!(broker.await.unwrap().len(), 2);
        assert_eq!(provider.await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn redirect_is_not_followed_and_large_player_body_is_refused() {
        let mut redirect = reply(302, "");
        redirect.headers = "location: http://127.0.0.1:1/must-not-follow\r\n".into();
        let (spotify, broker, provider) = fixture(
            vec![credential()],
            vec![redirect, reply(200, &"x".repeat(PLAYER_BYTES + 1))],
        )
        .await;
        assert_eq!(spotify.profile().await, Err(Error::Status(302)));
        assert_eq!(spotify.player().await, Err(Error::Capacity));
        assert_eq!(broker.await.unwrap().len(), 1);
        assert_eq!(provider.await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn token_revocation_and_rate_limits_remain_structured_errors() {
        let mut limited = reply(429, "");
        limited.headers = "retry-after: 1.25\r\n".into();
        let (spotify, broker, provider) =
            fixture(vec![reply(403, r#"{"code":40012}"#), limited], vec![]).await;
        assert_eq!(spotify.profile().await, Err(Error::Revoked));
        assert_eq!(
            spotify.profile().await,
            Err(Error::RateLimited(Duration::from_millis(1250)))
        );
        assert_eq!(broker.await.unwrap().len(), 2);
        assert!(provider.await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn credential_body_and_value_are_bounded() {
        let oversized = serde_json::json!({"access_token":"x".repeat(8193)}).to_string();
        let (spotify, broker, provider) = fixture(
            vec![
                reply(200, &oversized),
                reply(200, &"x".repeat(TOKEN_BYTES + 1)),
            ],
            vec![],
        )
        .await;
        assert_eq!(spotify.devices().await, Err(Error::Credential));
        assert_eq!(spotify.devices().await, Err(Error::Capacity));
        assert!(spotify.auth.lock().await.credential.is_none());
        assert_eq!(broker.await.unwrap().len(), 2);
        assert!(provider.await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_length_player_stream_cannot_exceed_the_budget() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let chunked = tokio::spawn(async move {
            let (mut stream, _) = tokio::time::timeout(TIMEOUT, listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = tokio::time::timeout(TIMEOUT, stream.read(&mut buffer))
                    .await
                    .unwrap()
                    .unwrap();
                if count == 0 {
                    return;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            let block = format!("4000\r\n{}\r\n", "x".repeat(16 * 1024));
            for _ in 0..17 {
                if stream.write_all(block.as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = stream.write_all(b"0\r\n\r\n").await;
        });
        let (mut spotify, broker, unused) = fixture(vec![credential()], vec![]).await;
        spotify.api = format!("http://{address}");
        assert_eq!(spotify.player().await, Err(Error::Capacity));
        assert_eq!(broker.await.unwrap().len(), 1);
        unused.await.unwrap();
        chunked.await.unwrap();
    }

    #[tokio::test]
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite's handshake callback requires an HTTP response as its error"
    )]
    async fn dealer_handshake_stays_private_and_carries_bounded_json_and_ping() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            let (stream, _) = tokio::time::timeout(TIMEOUT, listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut socket = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &tungstenite::handshake::server::Request,
                 response: tungstenite::handshake::server::Response| {
                    assert_eq!(request.uri().query(), Some("access_token=fixture-provider"));
                    assert_eq!(request.headers()["origin"], dc_proto::pin::WEBAPP_ORIGIN);
                    assert_eq!(request.headers()["user-agent"], crate::plain::user_agent());
                    assert!(!request.headers().contains_key("authorization"));
                    Ok(response)
                },
            )
            .await
            .unwrap();
            socket
                .send(Message::text(
                    r#"{"type":"message","uri":"hm://pusher/v1/connections/fixture"}"#,
                ))
                .await
                .unwrap();
            let ping = tokio::time::timeout(TIMEOUT, socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(ping.into_text().unwrap(), r#"{"type":"ping"}"#);
            socket.close(None).await.unwrap();
        });
        let (mut spotify, broker, unused) = fixture(vec![credential()], vec![]).await;
        spotify.dealer = format!("ws://{address}/");
        let mut dealer = spotify.open_dealer().await.unwrap();
        assert_eq!(
            dealer.receive().await.unwrap().unwrap()["uri"],
            "hm://pusher/v1/connections/fixture"
        );
        dealer.ping().await.unwrap();
        assert_eq!(dealer.receive().await.unwrap(), None);
        peer.await.unwrap();
        broker.await.unwrap();
        unused.await.unwrap();
    }

    #[tokio::test]
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite's handshake callback requires an HTTP response as its error"
    )]
    async fn dealer_refreshes_once_on_401_and_surfaces_429() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            // Attempt 1: 401 Unauthorized.
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = s1.read(&mut buf).await;
            let _ = s1
                .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .await;
            drop(s1);
            // Attempt 2: accept upgrade with refreshed token.
            let (s2, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                s2,
                |req: &tungstenite::handshake::server::Request,
                 resp: tungstenite::handshake::server::Response| {
                    assert_eq!(req.uri().query(), Some("access_token=fixture-ws-new"));
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let _ = ws.close(None).await;
            // Attempt 3: 429 Too Many Requests.
            let (mut s3, _) = listener.accept().await.unwrap();
            let _ = s3.read(&mut buf).await;
            let _ = s3
                .write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nretry-after: 3\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
        });
        let (mut spotify, broker, unused) = fixture(
            vec![
                credential(),
                reply(200, r#"{"access_token":"fixture-ws-new"}"#),
            ],
            vec![],
        )
        .await;
        spotify.dealer = format!("ws://{address}/");
        let mut dealer = spotify.open_dealer().await.unwrap();
        let _ = dealer.receive().await;
        assert_eq!(
            spotify.open_dealer().await.err(),
            Some(Error::RateLimited(Duration::from_secs(3)))
        );
        peer.await.unwrap();
        assert_eq!(broker.await.unwrap().len(), 2);
        unused.await.unwrap();
    }

    #[tokio::test]
    async fn dealer_rejects_oversized_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            let (stream, _) = tokio::time::timeout(TIMEOUT, listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = socket
                .send(Message::text("x".repeat(PLAYER_BYTES + 1)))
                .await;
        });
        let (mut spotify, broker, unused) = fixture(vec![credential()], vec![]).await;
        spotify.dealer = format!("ws://{address}/");
        let mut dealer = spotify.open_dealer().await.unwrap();
        assert_eq!(dealer.receive().await, Err(Error::Capacity));
        peer.await.unwrap();
        broker.await.unwrap();
        unused.await.unwrap();
    }
}
