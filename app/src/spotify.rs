//! The login-scoped Spotify dealer reader (655116). Capture runs never start provider sessions.

use crate::net::Update;
use dc_http::{
    Client,
    spotify::{Dealer, Error, LinkedAccount, Spotify, SpotifyReason},
};
use dc_state::spotify::{Play, Resource, SeekPlan};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

pub enum Command {
    Accounts(Vec<LinkedAccount>),
    Refresh,
    /// Interrupts dealer reconnect backoff and re-verifies dealer liveness + drift after sleep or network recovery.
    SystemWake,
    /// Tells the account's dealer session whether Listen Along is active (for gentle 25s adaptive probes).
    SetSyncing {
        account: String,
        syncing: bool,
        host_end_ms: Option<i64>,
    },
    Perform {
        request: u64,
        operation: Operation,
    },
}

pub enum Operation {
    Play(Play),
    /// Preemptive Listen Along play with live position calculation, watch confirmation, and latency EWMA.
    SyncPlay(Play),
    /// Preemptive Listen Along seek with live position calculation and latency EWMA.
    SyncSeek(SeekPlan),
    /// Aborts any in-flight sync task and pauses the active track.
    SyncPause {
        account: String,
        device: Option<String>,
    },
    /// Aborts any in-flight sync task without altering playback.
    SyncStop {
        account: String,
    },
    /// Transfers Spotify Connect playback to `device`.
    Transfer {
        account: String,
        device: String,
    },
    /// Polls `GET /me/player/devices` and dispatches `SPOTIFY_SET_DEVICES`.
    RefreshDevices(String),
    Premium(String),
    Pause {
        account: String,
        device: Option<String>,
    },
    Resume {
        account: String,
        device: Option<String>,
    },
    Next {
        account: String,
        device: Option<String>,
    },
    Previous {
        account: String,
        device: Option<String>,
    },
    Seek {
        account: String,
        position_ms: i64,
        device: Option<String>,
    },
    Shuffle {
        account: String,
        state: bool,
        device: Option<String>,
    },
    Repeat {
        account: String,
        state: String,
        device: Option<String>,
    },
    Volume {
        account: String,
        percent: u8,
        device: Option<String>,
    },
}

impl Operation {
    /// The Listen Along generation a sync play or seek belongs to.
    fn sync_generation(&self) -> Option<u64> {
        match self {
            Self::SyncPlay(plan) => Some(plan.generation),
            Self::SyncSeek(plan) => Some(plan.generation),
            _ => None,
        }
    }

    fn account(&self) -> &str {
        match self {
            Self::Play(plan) | Self::SyncPlay(plan) => &plan.account_id,
            Self::SyncSeek(plan) => &plan.account_id,
            Self::Premium(account)
            | Self::RefreshDevices(account)
            | Self::SyncPause { account, .. }
            | Self::SyncStop { account }
            | Self::Transfer { account, .. }
            | Self::Pause { account, .. }
            | Self::Resume { account, .. }
            | Self::Next { account, .. }
            | Self::Previous { account, .. }
            | Self::Seek { account, .. }
            | Self::Shuffle { account, .. }
            | Self::Repeat { account, .. }
            | Self::Volume { account, .. } => account,
        }
    }
}

/// Privacy-safe reason why a Spotify operation failed. Never carries response bodies or credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    NoActiveDevice,
    PremiumRequired,
    Restricted,
    DeviceIgnored,
    RateLimited(Duration),
    Revoked,
    Transport,
    Status(u16),
}

impl From<&Error> for FailureReason {
    fn from(error: &Error) -> Self {
        match error {
            Error::Api {
                reason: SpotifyReason::NoActiveDevice,
                ..
            } => Self::NoActiveDevice,
            Error::Api {
                reason: SpotifyReason::PremiumRequired,
                ..
            } => Self::PremiumRequired,
            Error::Api {
                reason: SpotifyReason::Restricted,
                ..
            } => Self::Restricted,
            Error::Api { status, .. } | Error::Status(status) => Self::Status(*status),
            Error::RateLimited(wait) => Self::RateLimited(*wait),
            Error::Revoked => Self::Revoked,
            Error::Transport | Error::Credential | Error::Capacity | Error::Protocol => {
                Self::Transport
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Played,
    Premium(bool),
    PremiumRequired,
    RateLimited(Duration),
    Paused,
    Controlled,
    Failed(FailureReason),
    Refused,
}

fn reply_from_error(error: &Error) -> Reply {
    match error {
        Error::Api {
            reason: SpotifyReason::PremiumRequired,
            ..
        } => Reply::PremiumRequired,
        Error::RateLimited(wait) => Reply::RateLimited(*wait),
        other => Reply::Failed(FailureReason::from(other)),
    }
}

fn reply_from_failure(reason: FailureReason) -> Reply {
    match reason {
        FailureReason::PremiumRequired => Reply::PremiumRequired,
        FailureReason::RateLimited(wait) => Reply::RateLimited(wait),
        other => Reply::Failed(other),
    }
}

fn reply(updates: &mpsc::UnboundedSender<Update>, request: u64, reply: Reply) {
    let _ = updates.send(Update::SpotifyReply { request, reply });
}

/// A background Listen Along command (request 0) failed: only its own generation may change the session.
fn sync_failed(
    updates: &mpsc::UnboundedSender<Update>,
    request: u64,
    generation: u64,
    reason: FailureReason,
) {
    if request == 0 && generation != 0 {
        let _ = updates.send(Update::SpotifySyncFailed { generation, reason });
    }
}

fn sync_confirmed(updates: &mpsc::UnboundedSender<Update>, generation: u64, drift_ms: Option<i64>) {
    if generation != 0 {
        let _ = updates.send(Update::SpotifySyncConfirmed {
            generation,
            drift_ms,
        });
    }
}

struct OwnedTask(JoinHandle<()>);

impl Drop for OwnedTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct OwnedJob(JoinHandle<Job>);

impl Drop for OwnedJob {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Immediately timestamped Spotify player observation published via `tokio::sync::watch`
/// before any async playlist context fetch or UI channel hop.
#[derive(Clone, Debug)]
pub(crate) struct ObservedPlayer {
    pub captured_mono: Instant,
    pub captured_server_ms: i64,
    pub track_id: Option<String>,
    pub raw_id: Option<String>,
    pub linked_from_id: Option<String>,
    pub is_playing: bool,
    pub is_ad: bool,
    pub position_ms: i64,
}

impl ObservedPlayer {
    fn matches_track(&self, target: &str) -> bool {
        self.track_id.as_deref() == Some(target)
            || self.raw_id.as_deref() == Some(target)
            || self.linked_from_id.as_deref() == Some(target)
    }
}

/// Compensates a Spotify snapshot's `progress_ms` using its `timestamp` when sane (`-500..=5000ms`),
/// rejecting bogus or stale Connect timestamps and falling back to `half_rtt_ms` when polled.
pub(crate) fn adjust_snapshot_position(
    progress_ms: i64,
    state_timestamp_ms: Option<i64>,
    captured_spotify_ms: i64,
    half_rtt_ms: i64,
    is_playing: bool,
    duration_ms: Option<i64>,
) -> i64 {
    let base = progress_ms.max(0);
    if !is_playing {
        return base;
    }
    let adjusted = match state_timestamp_ms.filter(|&ts| ts > 0) {
        Some(ts) => {
            let age_ms = captured_spotify_ms.saturating_sub(ts);
            if (0..=5_000).contains(&age_ms) {
                base.saturating_add(age_ms)
            } else if (-500..0).contains(&age_ms) {
                base
            } else {
                base.saturating_add(half_rtt_ms.max(0))
            }
        }
        None => base.saturating_add(half_rtt_ms.max(0)),
    };
    match duration_ms {
        Some(dur) if dur > 0 => adjusted.min(dur),
        _ => adjusted,
    }
}

fn capture_observation(
    api: &Spotify,
    state: &Value,
    polled: bool,
    captured_mono: Instant,
) -> (ObservedPlayer, Value) {
    let captured_server_ms = api.server_now_ms();
    let captured_spotify_ms = api.spotify_now_ms();
    let half_rtt_ms = if polled {
        (api.rtt_ms() / 2).min(i64::MAX as u64) as i64
    } else {
        0
    };
    let is_playing = state["is_playing"] == true;
    let is_ad = state["currently_playing_type"].as_str() == Some("ad");
    let raw_progress = state["progress_ms"].as_i64().unwrap_or(0);
    let duration_ms = state["item"]["duration_ms"].as_i64();
    let adjusted_progress = adjust_snapshot_position(
        raw_progress,
        state["timestamp"].as_i64(),
        captured_spotify_ms,
        half_rtt_ms,
        is_playing && !is_ad,
        duration_ms,
    );
    let item = &state["item"];
    let episode = item["type"] == "episode";
    let raw_id = item["id"].as_str().map(str::to_owned);
    let linked_from_id = if episode {
        None
    } else {
        item["linked_from"]["id"].as_str().map(str::to_owned)
    };
    let track_id = linked_from_id.clone().or_else(|| raw_id.clone());
    let observed = ObservedPlayer {
        captured_mono,
        captured_server_ms,
        track_id,
        raw_id,
        linked_from_id,
        is_playing,
        is_ad,
        position_ms: adjusted_progress,
    };
    let mut normalized = state.clone();
    if normalized.is_object() {
        normalized["progress_ms"] = json!(adjusted_progress);
    }
    (observed, normalized)
}

/// Per-device EWMA playback startup & seek latency estimator (in milliseconds).
#[derive(Clone, Copy, Debug)]
pub(crate) struct DeviceLatency {
    pub play_lead_ms: f64,
    pub seek_lead_ms: f64,
}

impl DeviceLatency {
    pub(crate) fn seeded(rtt_ms: u64) -> Self {
        let rtt = rtt_ms as f64;
        Self {
            play_lead_ms: (rtt + 250.0).clamp(150.0, 1500.0),
            seek_lead_ms: (rtt / 2.0 + 120.0).clamp(80.0, 800.0),
        }
    }

    pub(crate) fn play_lead(&self) -> i64 {
        self.play_lead_ms.round() as i64
    }

    pub(crate) fn seek_lead(&self) -> i64 {
        self.seek_lead_ms.round() as i64
    }

    /// Updates `play_lead_ms` from a confirming frame where `drift_ms = listener_pos - host_pos`.
    /// Negative drift (listener behind host) increases lead (`used_lead - drift`).
    pub(crate) fn update_play(&mut self, used_lead_ms: i64, drift_ms: i64) {
        if drift_ms.abs() > 4_000 {
            return;
        }
        let sample = used_lead_ms.saturating_sub(drift_ms).clamp(50, 2500) as f64;
        self.play_lead_ms = (0.7 * self.play_lead_ms + 0.3 * sample).clamp(50.0, 2500.0);
    }

    /// Updates `seek_lead_ms` from a confirming frame where `drift_ms = listener_pos - host_pos`.
    pub(crate) fn update_seek(&mut self, used_lead_ms: i64, drift_ms: i64) {
        if drift_ms.abs() > 4_000 {
            return;
        }
        let sample = used_lead_ms.saturating_sub(drift_ms).clamp(30, 1500) as f64;
        self.seek_lead_ms = (0.7 * self.seek_lead_ms + 0.3 * sample).clamp(30.0, 1500.0);
    }
}

type LatencyMap = Arc<std::sync::Mutex<HashMap<String, DeviceLatency>>>;
type SyncHint = Arc<std::sync::Mutex<(bool, Option<i64>)>>;

fn device_leads(latencies: &LatencyMap, device_id: &str, rtt_ms: u64) -> (i64, i64) {
    let Ok(mut map) = latencies.lock() else {
        let seeded = DeviceLatency::seeded(rtt_ms);
        return (seeded.play_lead(), seeded.seek_lead());
    };
    let entry = map
        .entry(device_id.to_owned())
        .or_insert_with(|| DeviceLatency::seeded(rtt_ms));
    (entry.play_lead(), entry.seek_lead())
}

fn record_play_latency(
    latencies: &LatencyMap,
    device_id: &str,
    rtt_ms: u64,
    used_lead_ms: i64,
    drift_ms: i64,
) {
    if let Ok(mut map) = latencies.lock() {
        let entry = map
            .entry(device_id.to_owned())
            .or_insert_with(|| DeviceLatency::seeded(rtt_ms));
        entry.update_play(used_lead_ms, drift_ms);
    }
}

fn record_seek_latency(
    latencies: &LatencyMap,
    device_id: &str,
    rtt_ms: u64,
    used_lead_ms: i64,
    drift_ms: i64,
) {
    if let Ok(mut map) = latencies.lock() {
        let entry = map
            .entry(device_id.to_owned())
            .or_insert_with(|| DeviceLatency::seeded(rtt_ms));
        entry.update_seek(used_lead_ms, drift_ms);
    }
}

#[derive(Clone, Copy)]
struct SyncTiming {
    watch_wait: Duration,
    /// How long a correction seek waits for its dealer frame before polling the player.
    seek_watch_wait: Duration,
    poll_interval: Duration,
    poll_attempts: usize,
    desktop_wait: Duration,
    settle_delay: Duration,
    transfer_settle: Duration,
    rate_limit_inline_max: Duration,
}

impl SyncTiming {
    const LIVE: Self = Self {
        watch_wait: Duration::from_millis(1200),
        seek_watch_wait: Duration::from_millis(600),
        poll_interval: Duration::from_millis(1200),
        poll_attempts: 2,
        desktop_wait: Duration::from_millis(3600),
        settle_delay: Duration::from_millis(700),
        transfer_settle: Duration::from_millis(250),
        rate_limit_inline_max: Duration::from_secs(5),
    };
}

#[derive(Clone, Copy)]
struct ConnectionTiming {
    ping_interval: Duration,
    pong_timeout: Duration,
    adaptive_probe: Duration,
    refresh_debounce: Duration,
}

impl ConnectionTiming {
    const LIVE: Self = Self {
        ping_interval: Duration::from_secs(30),
        pong_timeout: Duration::from_secs(10),
        adaptive_probe: Duration::from_secs(25),
        refresh_debounce: Duration::from_secs(3),
    };
}

pub struct Worker {
    commands: mpsc::UnboundedSender<Command>,
    _task: OwnedTask,
}

impl Worker {
    pub fn start(client: Arc<Client>, updates: mpsc::UnboundedSender<Update>) -> Option<Self> {
        if crate::storage::is_capture_run() {
            tracing::info!("Spotify provider sessions disabled in capture runs");
            return None;
        }
        if cfg!(test) {
            return None;
        }
        let (commands, receiver) = mpsc::unbounded_channel();
        Some(Self {
            commands,
            _task: OwnedTask(tokio::spawn(run(client, updates, receiver))),
        })
    }

    pub fn observer(&self) -> Observer {
        Observer(self.commands.clone())
    }

    pub fn request(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

#[derive(Clone)]
pub struct Observer(mpsc::UnboundedSender<Command>);

fn observed(name: &str, data: &Value) -> Option<Command> {
    match name {
        "READY" => Some(Command::Accounts(linked_accounts(
            &data["connected_accounts"],
        ))),
        "USER_CONNECTIONS_UPDATE" => Some(Command::Refresh),
        _ => None,
    }
}

pub fn linked_accounts(accounts: &Value) -> Vec<LinkedAccount> {
    accounts
        .as_array()
        .into_iter()
        .flatten()
        .filter(|account| account["type"] == "spotify")
        .filter_map(|account| {
            Some(LinkedAccount {
                id: account["id"].as_str()?.into(),
                show_activity: account["show_activity"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

impl Observer {
    pub fn event(&self, name: &str, data: &Value) {
        if let Some(command) = observed(name, data) {
            let _ = self.0.send(command);
        }
    }
}

fn dispatch(updates: &mpsc::UnboundedSender<Update>, name: &'static str, data: Value) {
    let _ = updates.send(Update::Dispatch {
        name: name.into(),
        data,
    });
}

fn socket_state(updates: &mpsc::UnboundedSender<Update>, account: &str, connected: bool) {
    let _ = updates.send(Update::SpotifySocket {
        account: account.into(),
        connected,
    });
}

fn dispatch_devices(updates: &mpsc::UnboundedSender<Update>, account: &str, body: &Value) {
    let devices: Vec<Value> = body["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|device| {
            json!({
                "id": device["id"],
                "name": device["name"],
                "type": device["type"],
                "is_active": device["is_active"],
                "is_restricted": device["is_restricted"],
                "volume_percent": device["volume_percent"]
            })
        })
        .collect();
    dispatch(
        updates,
        "SPOTIFY_SET_DEVICES",
        json!({"accountId": account, "devices": devices}),
    );
}

fn pick_best_unrestricted_device(body: &Value, preferred_id: &str) -> Option<String> {
    let unrestricted: Vec<&Value> = body["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["id"].as_str().is_some() && d["is_restricted"] != true)
        .collect();
    unrestricted
        .iter()
        .find(|d| d["is_active"] == true)
        .or_else(|| {
            unrestricted
                .iter()
                .find(|d| d["id"].as_str() == Some(preferred_id))
        })
        .or_else(|| unrestricted.iter().find(|d| d["type"] == "Computer"))
        .or_else(|| (unrestricted.len() == 1).then(|| &unrestricted[0]))
        .and_then(|d| d["id"].as_str().map(str::to_owned))
}

fn is_valid_base62(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Opens a `spotify:{track|episode}:{id}` URI without stealing window focus on Windows.
fn launch_spotify_uri_background(uri: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNOACTIVATE},
            core::{PCWSTR, w},
        };
        let wide: Vec<u16> = std::ffi::OsStr::new(uri)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNOACTIVATE,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(uri).spawn();
    }
}

async fn run(
    client: Arc<Client>,
    updates: mpsc::UnboundedSender<Update>,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    dispatch(
        &updates,
        "SPOTIFY_SET_PROTOCOL_REGISTERED",
        json!({"isRegistered": protocol_registered()}),
    );
    let mut sessions: HashMap<String, Session> = HashMap::new();
    let mut retry_at = None;
    loop {
        let command = tokio::select! {
            command = commands.recv() => match command { Some(command) => command, None => break },
            _ = async { if let Some(at) = retry_at { tokio::time::sleep_until(at).await; } else { std::future::pending::<()>().await; } } => Command::Refresh,
        };
        if !matches!(
            &command,
            Command::Perform { .. } | Command::SetSyncing { .. } | Command::SystemWake
        ) {
            retry_at = None;
        }
        let accounts = match command {
            Command::Accounts(accounts) => accounts,
            Command::Refresh => match dc_http::spotify::connected_accounts(&client).await {
                Ok(accounts) => accounts,
                Err(Error::RateLimited(wait)) => {
                    retry_at = Instant::now().checked_add(wait);
                    continue;
                }
                Err(_) => continue,
            },
            Command::SystemWake => {
                for session in sessions.values() {
                    session.wake.notify_one();
                }
                continue;
            }
            Command::SetSyncing {
                account,
                syncing,
                host_end_ms,
            } => {
                if let Some(session) = sessions.get(&account)
                    && let Ok(mut guard) = session.sync_hint.lock()
                {
                    *guard = (syncing, host_end_ms);
                }
                continue;
            }
            Command::Perform { request, operation } => {
                let generation = operation.sync_generation();
                if let Some(session) = sessions.get(operation.account())
                    && !session.task.0.is_finished()
                    && session.commands.send((request, operation)).is_ok()
                {
                    continue;
                }
                if let Some(generation) = generation {
                    sync_failed(&updates, request, generation, FailureReason::Transport);
                }
                reply(&updates, request, Reply::Failed(FailureReason::Transport));
                continue;
            }
        };
        let metadata: Vec<Value> = accounts
            .iter()
            .map(|account| {
                json!({"id": account.id, "type": "spotify", "show_activity": account.show_activity})
            })
            .collect();
        dispatch(
            &updates,
            "USER_CONNECTIONS_UPDATE",
            json!({"local": true, "accounts": metadata}),
        );
        sessions.retain(|id, task| {
            accounts.iter().any(|account| account.id == *id) && !task.task.0.is_finished()
        });
        for account in accounts {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                sessions.entry(account.id.clone())
                && let Some(session) = Session::start(client.clone(), updates.clone(), account.id)
            {
                entry.insert(session);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn protocol_registered() -> bool {
    use windows::{
        Win32::{
            System::Registry::{HKEY, HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW},
            UI::Shell::{
                ASSOCF_IS_PROTOCOL, ASSOCF_NOFIXUPS, ASSOCSTR, ASSOCSTR_COMMAND,
                ASSOCSTR_EXECUTABLE, AssocQueryStringW,
            },
        },
        core::{PWSTR, w},
    };
    let assoc_ok = |kind: ASSOCSTR| -> bool {
        let mut length = 0;
        unsafe {
            let _ = AssocQueryStringW(
                ASSOCF_IS_PROTOCOL | ASSOCF_NOFIXUPS,
                kind,
                w!("spotify"),
                w!("open"),
                None,
                &mut length,
            );
            if !(2..=32768).contains(&length) {
                return false;
            }
            let mut buffer = vec![0u16; length as usize];
            AssocQueryStringW(
                ASSOCF_IS_PROTOCOL | ASSOCF_NOFIXUPS,
                kind,
                w!("spotify"),
                w!("open"),
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut length,
            )
            .is_ok()
        }
    };
    if assoc_ok(ASSOCSTR_EXECUTABLE) || assoc_ok(ASSOCSTR_COMMAND) {
        return true;
    }
    // Microsoft Store (MSIX) and DelegateExecute handlers can register `HKCR\spotify` without
    // returning a classic executable path from `AssocQueryStringW`.
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            w!("spotify"),
            Some(0),
            KEY_READ,
            &mut key,
        )
        .is_ok()
        {
            let _ = RegCloseKey(key);
            return true;
        }
    }
    false
}

#[cfg(target_os = "linux")]
pub(crate) fn protocol_registered() -> bool {
    std::process::Command::new("xdg-mime")
        .args(["query", "default", "x-scheme-handler/spotify"])
        .output()
        .is_ok_and(|out| {
            out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
        })
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn protocol_registered() -> bool {
    false
}

struct Session {
    commands: mpsc::UnboundedSender<(u64, Operation)>,
    wake: Arc<Notify>,
    sync_hint: SyncHint,
    task: OwnedTask,
}

impl Session {
    fn start(
        client: Arc<Client>,
        updates: mpsc::UnboundedSender<Update>,
        account: String,
    ) -> Option<Self> {
        let notices = updates.clone();
        let linked_account = account.clone();
        let api = Arc::new(
            Spotify::new(client, account.clone())
                .ok()?
                .on_credential(move || {
                    dispatch(
                        &notices,
                        "SPOTIFY_ACCOUNT_ACCESS_TOKEN",
                        json!({"accountId": linked_account}),
                    );
                }),
        );
        let (commands, receiver) = mpsc::unbounded_channel();
        let (obs_tx, obs_rx) = watch::channel(None);
        let last: LastContext = Arc::default();
        let latencies: LatencyMap = Arc::default();
        let wake = Arc::new(Notify::new());
        let sync_hint: SyncHint = Arc::default();
        let session_wake = wake.clone();
        let session_hint = sync_hint.clone();
        let session_last = last.clone();
        let session_obs = obs_tx.clone();
        let task = OwnedTask(tokio::spawn(async move {
            tokio::select! {
                _ = session(
                    api.clone(),
                    updates.clone(),
                    account.clone(),
                    session_last,
                    session_obs,
                    session_wake,
                    session_hint,
                ) => {},
                _ = perform(
                    api,
                    updates,
                    account,
                    receiver,
                    last,
                    obs_tx,
                    obs_rx,
                    latencies,
                ) => {},
            }
        }));
        Some(Self {
            commands,
            wake,
            sync_hint,
            task,
        })
    }
}

fn observation_matches(obs: &ObservedPlayer, target: &str, min_mono: Instant) -> bool {
    obs.captured_mono >= min_mono && obs.is_playing && !obs.is_ad && obs.matches_track(target)
}

async fn wait_watch_for_track(
    watch_rx: &mut watch::Receiver<Option<ObservedPlayer>>,
    target: &str,
    min_mono: Instant,
    timeout: Duration,
) -> Option<ObservedPlayer> {
    if let Some(obs) = watch_rx.borrow().as_ref()
        && observation_matches(obs, target, min_mono)
    {
        return Some(obs.clone());
    }
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, watch_rx.changed()).await {
            Ok(Ok(())) => {
                if let Some(obs) = watch_rx.borrow().as_ref()
                    && observation_matches(obs, target, min_mono)
                {
                    return Some(obs.clone());
                }
            }
            Ok(Err(_)) | Err(_) => return None,
        }
    }
}

/// Confirms playback first via the dealer `watch` channel (zero extra HTTP call!), falling back to
/// bounded `GET /me/player` polls that also publish/dispatch the observed snapshot.
#[allow(clippy::too_many_arguments)]
async fn confirm_playing(
    api: &Spotify,
    updates: &mpsc::UnboundedSender<Update>,
    account: &str,
    last: &LastContext,
    obs_tx: &watch::Sender<Option<ObservedPlayer>>,
    watch_rx: &mut watch::Receiver<Option<ObservedPlayer>>,
    target: &str,
    min_mono: Instant,
    timing: SyncTiming,
) -> Option<ObservedPlayer> {
    if let Some(obs) = wait_watch_for_track(watch_rx, target, min_mono, timing.watch_wait).await {
        return Some(obs);
    }
    for attempt in 0..timing.poll_attempts {
        if attempt > 0
            && let Some(obs) =
                wait_watch_for_track(watch_rx, target, min_mono, timing.poll_interval).await
        {
            return Some(obs);
        }
        let captured_mono = Instant::now();
        if let Ok(state) = api.player().await {
            let (obs, normalized) = capture_observation(api, &state, true, captured_mono);
            let _ = obs_tx.send(Some(obs.clone()));
            if let Ok(Some(event)) =
                player_state_event_at(api, account, &normalized, obs.captured_server_ms, last).await
            {
                dispatch(updates, "SPOTIFY_PLAYER_STATE", event);
            }
            if observation_matches(&obs, target, min_mono) {
                return Some(obs);
            }
        }
    }
    None
}

fn live_plan_position(api: &Spotify, plan: &Play, lead_ms: i64, started: Instant) -> i64 {
    if plan.host_start_ms.is_some() {
        plan.live_position_ms(api.server_now_ms(), lead_ms)
    } else {
        plan.position_ms
            .saturating_add(started.elapsed().as_millis() as i64)
            .max(0)
    }
}

fn compute_drift_ms(host_start_ms: i64, host_ahead_bias_ms: i64, obs: &ObservedPlayer) -> i64 {
    let host_pos = obs
        .captured_server_ms
        .saturating_sub(host_start_ms)
        .saturating_add(host_ahead_bias_ms);
    obs.position_ms.saturating_sub(host_pos)
}

/// Verified playback for both `Track` and `Episode`:
/// 1. Live-computed `PUT /me/player/play` (recomputing `position_ms` before every HTTP write).
/// 2. Recovers from `404 NoActiveDevice` by refreshing devices, picking best unrestricted device, transferring & retrying.
/// 3. Optional episode heuristic fallback when metadata lacked `type` and `state` was empty.
/// 4. Inline single retry for `429 RateLimited(wait)` when `wait <= 5s`.
/// 5. Fast confirmation via dealer `watch` channel, falling back to `GET /me/player` polls.
/// 6. Connect `transfer()` + recomputed `play()` fallback.
/// 7. Background `spotify:{track|episode}:{id}` launch (`SW_SHOWNOACTIVATE` on Windows) + live `seek()`.
/// 8. Returns `Err(FailureReason::DeviceIgnored)` if still unconfirmed (never silently succeeds!).
/// 9. Dispatches `SpotifySyncConfirmed`, updates `DeviceLatency` EWMA, and performs 1 settling micro-seek if `|drift| > 400ms`.
#[allow(clippy::too_many_arguments)]
async fn sync_play_verified_with<F>(
    api: &Spotify,
    updates: &mpsc::UnboundedSender<Update>,
    account: &str,
    plan: &Play,
    last: &LastContext,
    obs_tx: &watch::Sender<Option<ObservedPlayer>>,
    watch_rx: &mut watch::Receiver<Option<ObservedPlayer>>,
    latencies: &LatencyMap,
    timing: SyncTiming,
    launch_uri: F,
) -> Result<(Option<i64>, i64), FailureReason>
where
    F: Fn(&str),
{
    let started = Instant::now();
    let mut device_id = plan.device_id.clone();
    let mut working = plan.clone();
    let mut retried_rate_limit = false;
    let mut retried_no_device = false;
    let mut retried_episode = false;

    // Spotify Desktop frequently ignores `position_ms` (starting at 0:00) or drops `PUT /me/player/play`
    // on an inactive Connect device. Silently pre-activate (`play: false`) and let Connect settle before
    // issuing the live-positioned `play` so the very first audible frame starts at the host's second.
    if working.host_start_ms.is_some() && working.device_needs_activate {
        if api.transfer_with_play(&device_id, false).await.is_ok()
            && !timing.transfer_settle.is_zero()
        {
            tokio::time::sleep(timing.transfer_settle).await;
        }
        working.device_needs_activate = false;
    }

    let (cmd_sent_mono, used_lead_ms, last_sent_pos) = loop {
        let (play_lead, _) = device_leads(latencies, &device_id, api.rtt_ms());
        let lead = if working.host_start_ms.is_some() {
            play_lead
        } else {
            0
        };
        let pos = live_plan_position(api, &working, lead, started);
        working.position_ms = pos;
        let sent_mono = Instant::now();
        match api.play(&device_id, &working.body(), working.repeat).await {
            Ok(_) => break (sent_mono, lead, pos),
            Err(Error::Api {
                status: 403,
                reason: SpotifyReason::PremiumRequired,
            }) => return Err(FailureReason::PremiumRequired),
            Err(Error::Revoked) => return Err(FailureReason::Revoked),
            Err(Error::RateLimited(wait)) => {
                if !retried_rate_limit && wait <= timing.rate_limit_inline_max {
                    retried_rate_limit = true;
                    tokio::time::sleep(wait).await;
                    continue;
                }
                return Err(FailureReason::RateLimited(wait));
            }
            Err(Error::Api {
                status: 404,
                reason: SpotifyReason::NoActiveDevice,
            }) if !retried_no_device => {
                retried_no_device = true;
                let devices_body = api
                    .devices()
                    .await
                    .map_err(|err| FailureReason::from(&err))?;
                dispatch_devices(updates, account, &devices_body);
                let Some(next_device) = pick_best_unrestricted_device(&devices_body, &device_id)
                else {
                    return Err(FailureReason::NoActiveDevice);
                };
                device_id = next_device;
                dispatch(
                    updates,
                    "SPOTIFY_SET_ACTIVE_DEVICE",
                    json!({"accountId": account, "deviceId": device_id}),
                );
                api.transfer_with_play(&device_id, false)
                    .await
                    .map_err(|err| FailureReason::from(&err))?;
                if !timing.transfer_settle.is_zero() {
                    tokio::time::sleep(timing.transfer_settle).await;
                }
                continue;
            }
            Err(err)
                if !retried_episode
                    && working.allow_episode_fallback
                    && working.resource == Resource::Track
                    && matches!(err.status_code(), Some(400 | 404))
                    && err.reason() != Some(SpotifyReason::NoActiveDevice) =>
            {
                retried_episode = true;
                working.resource = Resource::Episode;
                continue;
            }
            Err(err) => return Err(FailureReason::from(&err)),
        }
    };

    if !matches!(working.resource, Resource::Track | Resource::Episode) {
        return Ok((None, last_sent_pos));
    }

    let mut direct_play = true;
    let mut confirmed_lead = used_lead_ms;
    let mut confirmed_pos = last_sent_pos;
    let mut confirmed = confirm_playing(
        api,
        updates,
        account,
        last,
        obs_tx,
        watch_rx,
        &working.track_id,
        cmd_sent_mono,
        timing,
    )
    .await;

    if confirmed.is_none() {
        tracing::info!("Spotify play request did not take; transferring playback");
        if api.transfer_with_play(&device_id, false).await.is_ok() {
            if !timing.transfer_settle.is_zero() {
                tokio::time::sleep(timing.transfer_settle).await;
            }
            let (play_lead, _) = device_leads(latencies, &device_id, api.rtt_ms());
            let lead = if working.host_start_ms.is_some() {
                play_lead
            } else {
                0
            };
            working.position_ms = live_plan_position(api, &working, lead, started);
            confirmed_lead = lead;
            confirmed_pos = working.position_ms;
            let retry_mono = Instant::now();
            if api.play(&device_id, &working.body(), None).await.is_ok() {
                confirmed = confirm_playing(
                    api,
                    updates,
                    account,
                    last,
                    obs_tx,
                    watch_rx,
                    &working.track_id,
                    retry_mono,
                    timing,
                )
                .await;
            }
        }
    }

    if confirmed.is_none() && is_valid_base62(&working.track_id) {
        let desktop = match api.devices().await {
            Ok(devices_body) => {
                dispatch_devices(updates, account, &devices_body);
                devices_body["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|device| {
                        device["id"].as_str() == Some(device_id.as_str())
                            && device["type"] == "Computer"
                    })
            }
            Err(_) => false,
        };
        if desktop {
            direct_play = false;
            tracing::info!("Spotify desktop app ignored the request; opening item in background");
            let uri = format!("spotify:{}:{}", working.resource.as_str(), working.track_id);
            let launch_mono = Instant::now();
            launch_uri(&uri);
            let desktop_timing = SyncTiming {
                watch_wait: timing.desktop_wait.min(timing.watch_wait),
                ..timing
            };
            if let Some(obs) = confirm_playing(
                api,
                updates,
                account,
                last,
                obs_tx,
                watch_rx,
                &working.track_id,
                launch_mono,
                desktop_timing,
            )
            .await
            {
                let (_, seek_lead) = device_leads(latencies, &device_id, api.rtt_ms());
                let target = live_plan_position(
                    api,
                    &working,
                    if working.host_start_ms.is_some() {
                        seek_lead
                    } else {
                        0
                    },
                    started,
                );
                confirmed_pos = target;
                let seek_mono = Instant::now();
                if target > 0 && api.seek(target, Some(&device_id)).await.is_ok() {
                    confirmed = wait_watch_for_track(
                        watch_rx,
                        &working.track_id,
                        seek_mono,
                        timing.watch_wait,
                    )
                    .await
                    .or(Some(obs));
                } else {
                    confirmed = Some(obs);
                }
            }
        }
    }

    let Some(obs) = confirmed else {
        return Err(FailureReason::DeviceIgnored);
    };

    let mut drift_ms = working
        .host_start_ms
        .map(|host_start| compute_drift_ms(host_start, working.host_ahead_bias_ms, &obs));
    if direct_play
        && let Some(drift) = drift_ms
        && drift.abs() <= 2_000
    {
        record_play_latency(latencies, &device_id, api.rtt_ms(), confirmed_lead, drift);
    }

    dispatch(
        updates,
        "SPOTIFY_PLAYER_PLAY",
        json!({"id": working.track_id, "position": confirmed_pos}),
    );

    // Closed-loop startup correction: if Spotify ignored `position_ms` or started off the host, seek to the
    // host's live position and verify each seek until the listener is within tolerance.
    if let (Some(host_start), Some(initial_drift)) = (working.host_start_ms, drift_ms) {
        let target = SettleTarget {
            device_id: &device_id,
            track_id: &working.track_id,
            host_start_ms: host_start,
            host_end_ms: working.host_end_ms,
            host_ahead_bias_ms: working.host_ahead_bias_ms,
        };
        drift_ms = Some(
            settle_to_host(
                api,
                updates,
                account,
                last,
                obs_tx,
                watch_rx,
                latencies,
                &target,
                initial_drift,
                timing,
            )
            .await,
        );
    }
    sync_confirmed(updates, working.generation, drift_ms);

    Ok((drift_ms, confirmed_pos))
}

/// Where a Listen Along correction seeks to: the host's live position on the shared track.
struct SettleTarget<'a> {
    device_id: &'a str,
    track_id: &'a str,
    host_start_ms: i64,
    host_end_ms: Option<i64>,
    host_ahead_bias_ms: i64,
}

impl SettleTarget<'_> {
    fn live_position_ms(&self, server_now_ms: i64, lead_ms: i64) -> i64 {
        let raw = server_now_ms
            .saturating_sub(self.host_start_ms)
            .saturating_add(self.host_ahead_bias_ms)
            .saturating_add(lead_ms);
        let duration = self
            .host_end_ms
            .map(|end| end.saturating_sub(self.host_start_ms))
            .filter(|dur| *dur > 0);
        dc_state::spotify::clamp_position(raw, duration)
    }
}

/// A verified Listen Along position within this of the host's needs no correction seek.
const SETTLE_TOLERANCE_MS: i64 = 400;
/// Startup drift up to this is corrected after `settle_delay` (Spotify's first reports right after a start can
/// still move); anything larger was a dropped `position_ms` and is corrected at once.
const SETTLE_IMMEDIATE_MS: i64 = 2_000;
/// Correction seeks are not issued with less than this left on the host's track.
const SETTLE_MIN_REMAINING_MS: i64 = 8_000;
/// Correction seeks per sync command, each verified before the next.
const SETTLE_MAX_SEEKS: usize = 3;

/// Seeks to the host's live position until a verified observation is within `SETTLE_TOLERANCE_MS`, at most
/// `SETTLE_MAX_SEEKS` times. A seek Spotify drops (no dealer frame) is caught by a player poll and retried.
/// Returns the last verified drift.
#[allow(clippy::too_many_arguments)]
async fn settle_to_host(
    api: &Spotify,
    updates: &mpsc::UnboundedSender<Update>,
    account: &str,
    last: &LastContext,
    obs_tx: &watch::Sender<Option<ObservedPlayer>>,
    watch_rx: &mut watch::Receiver<Option<ObservedPlayer>>,
    latencies: &LatencyMap,
    target: &SettleTarget<'_>,
    initial_drift: i64,
    timing: SyncTiming,
) -> i64 {
    let mut drift = initial_drift;
    for attempt in 0..SETTLE_MAX_SEEKS {
        if drift.abs() <= SETTLE_TOLERANCE_MS
            || target.host_end_ms.is_some_and(|end| {
                end.saturating_sub(api.server_now_ms()) <= SETTLE_MIN_REMAINING_MS
            })
        {
            break;
        }
        if attempt == 0 && drift.abs() <= SETTLE_IMMEDIATE_MS && !timing.settle_delay.is_zero() {
            tokio::time::sleep(timing.settle_delay).await;
        }
        let (_, seek_lead) = device_leads(latencies, target.device_id, api.rtt_ms());
        let position = target.live_position_ms(api.server_now_ms(), seek_lead);
        let seek_mono = Instant::now();
        if api.seek(position, Some(target.device_id)).await.is_err() {
            break;
        }
        let Some(after) = confirm_playing(
            api,
            updates,
            account,
            last,
            obs_tx,
            watch_rx,
            target.track_id,
            seek_mono,
            SyncTiming {
                watch_wait: timing.seek_watch_wait,
                poll_attempts: 1,
                ..timing
            },
        )
        .await
        else {
            break;
        };
        drift = compute_drift_ms(target.host_start_ms, target.host_ahead_bias_ms, &after);
        record_seek_latency(latencies, target.device_id, api.rtt_ms(), seek_lead, drift);
    }
    drift
}

#[allow(clippy::too_many_arguments)]
async fn sync_seek_verified(
    api: &Spotify,
    updates: &mpsc::UnboundedSender<Update>,
    account: &str,
    last: &LastContext,
    obs_tx: &watch::Sender<Option<ObservedPlayer>>,
    plan: &SeekPlan,
    watch_rx: &mut watch::Receiver<Option<ObservedPlayer>>,
    latencies: &LatencyMap,
    timing: SyncTiming,
) -> Result<Option<i64>, FailureReason> {
    let (_, seek_lead) = device_leads(latencies, &plan.device_id, api.rtt_ms());
    let mut retried_rate_limit = false;
    let sent_mono = loop {
        let pos = plan.live_position_ms(api.server_now_ms(), seek_lead);
        let mono = Instant::now();
        match api.seek(pos, Some(&plan.device_id)).await {
            Ok(_) => break mono,
            Err(Error::RateLimited(wait))
                if !retried_rate_limit && wait <= timing.rate_limit_inline_max =>
            {
                retried_rate_limit = true;
                tokio::time::sleep(wait).await;
            }
            Err(err) => return Err(FailureReason::from(&err)),
        }
    };
    // A seek Spotify drops sends no dealer frame: the poll fallback sees the old position and the settle loop
    // seeks again instead of leaving the listener where it was.
    let observed = confirm_playing(
        api,
        updates,
        account,
        last,
        obs_tx,
        watch_rx,
        &plan.track_id,
        sent_mono,
        SyncTiming {
            watch_wait: timing.seek_watch_wait,
            poll_attempts: 1,
            ..timing
        },
    )
    .await;
    let drift = match observed {
        Some(obs) => {
            let d = compute_drift_ms(plan.host_start_ms, plan.host_ahead_bias_ms, &obs);
            record_seek_latency(latencies, &plan.device_id, api.rtt_ms(), seek_lead, d);
            let target = SettleTarget {
                device_id: &plan.device_id,
                track_id: &plan.track_id,
                host_start_ms: plan.host_start_ms,
                host_end_ms: plan.host_end_ms,
                host_ahead_bias_ms: plan.host_ahead_bias_ms,
            };
            let settle_timing = SyncTiming {
                settle_delay: Duration::ZERO,
                ..timing
            };
            Some(
                settle_to_host(
                    api,
                    updates,
                    account,
                    last,
                    obs_tx,
                    watch_rx,
                    latencies,
                    &target,
                    d,
                    settle_timing,
                )
                .await,
            )
        }
        None => None,
    };
    sync_confirmed(updates, plan.generation, drift);
    Ok(drift)
}

#[allow(clippy::too_many_arguments)]
async fn perform(
    api: Arc<Spotify>,
    updates: mpsc::UnboundedSender<Update>,
    account: String,
    mut receiver: mpsc::UnboundedReceiver<(u64, Operation)>,
    last: LastContext,
    obs_tx: watch::Sender<Option<ObservedPlayer>>,
    obs_rx: watch::Receiver<Option<ObservedPlayer>>,
    latencies: LatencyMap,
) {
    let mut active_sync_task: Option<OwnedTask> = None;
    let mut control_tasks: JoinSet<bool> = JoinSet::new();
    loop {
        tokio::select! {
            done = control_tasks.join_next(), if !control_tasks.is_empty() => {
                if matches!(done, Some(Ok(true))) {
                    return;
                }
            }
            item = receiver.recv() => {
                let Some((request, operation)) = item else {
                    return;
                };
                match operation {
                    Operation::SyncPlay(plan) | Operation::Play(plan) => {
                        // Latest-wins preemption: abort any stale in-flight verification immediately.
                        drop(active_sync_task.take());
                        let api = api.clone();
                        let updates = updates.clone();
                        let account = account.clone();
                        let last = last.clone();
                        let obs_tx = obs_tx.clone();
                        let mut watch_rx = obs_rx.clone();
                        let latencies = latencies.clone();
                        let _ = active_sync_task.insert(OwnedTask(tokio::spawn(async move {
                            match sync_play_verified_with(
                                &api,
                                &updates,
                                &account,
                                &plan,
                                &last,
                                &obs_tx,
                                &mut watch_rx,
                                &latencies,
                                SyncTiming::LIVE,
                                launch_spotify_uri_background,
                            )
                            .await
                            {
                                Ok(_) => reply(&updates, request, Reply::Played),
                                Err(FailureReason::Revoked) => {
                                    reply(&updates, request, Reply::Failed(FailureReason::Revoked));
                                    dispatch(
                                        &updates,
                                        "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
                                        json!({"accountId": account}),
                                    );
                                }
                                Err(reason) => {
                                    sync_failed(&updates, request, plan.generation, reason);
                                    reply(&updates, request, reply_from_failure(reason));
                                }
                            }
                        })));
                    }
                    Operation::SyncSeek(plan) => {
                        drop(active_sync_task.take());
                        let api = api.clone();
                        let updates = updates.clone();
                        let account = account.clone();
                        let last = last.clone();
                        let obs_tx = obs_tx.clone();
                        let mut watch_rx = obs_rx.clone();
                        let latencies = latencies.clone();
                        let _ = active_sync_task.insert(OwnedTask(tokio::spawn(async move {
                            match sync_seek_verified(
                                &api,
                                &updates,
                                &account,
                                &last,
                                &obs_tx,
                                &plan,
                                &mut watch_rx,
                                &latencies,
                                SyncTiming::LIVE,
                            )
                            .await
                            {
                                Ok(_) => reply(&updates, request, Reply::Controlled),
                                Err(FailureReason::Revoked) => {
                                    reply(&updates, request, Reply::Failed(FailureReason::Revoked));
                                    dispatch(
                                        &updates,
                                        "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
                                        json!({"accountId": account}),
                                    );
                                }
                                Err(reason) => {
                                    sync_failed(&updates, request, plan.generation, reason);
                                    reply(&updates, request, reply_from_failure(reason));
                                }
                            }
                        })));
                    }
                    Operation::SyncPause { device, .. } => {
                        drop(active_sync_task.take());
                        let api = api.clone();
                        let updates = updates.clone();
                        let account = account.clone();
                        let _ = active_sync_task.insert(OwnedTask(tokio::spawn(async move {
                            match api.pause(device.as_deref()).await {
                                Ok(_) => {
                                    dispatch(&updates, "SPOTIFY_PLAYER_PAUSE", json!({}));
                                    reply(&updates, request, Reply::Paused);
                                }
                                Err(err) => {
                                    let revoked = err == Error::Revoked;
                                    reply(&updates, request, reply_from_error(&err));
                                    if revoked {
                                        dispatch(
                                            &updates,
                                            "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
                                            json!({"accountId": account}),
                                        );
                                    }
                                }
                            }
                        })));
                    }
                    Operation::SyncStop { .. } => {
                        drop(active_sync_task.take());
                        reply(&updates, request, Reply::Controlled);
                    }
                    other => {
                        let api = api.clone();
                        let updates = updates.clone();
                        let account = account.clone();
                        control_tasks.spawn(async move {
                            let result: Result<Reply, Error> = match other {
                                Operation::Transfer { device, .. } => api
                                    .transfer(&device)
                                    .await
                                    .map(|_| {
                                        dispatch(
                                            &updates,
                                            "SPOTIFY_SET_ACTIVE_DEVICE",
                                            json!({"accountId": account, "deviceId": device}),
                                        );
                                        Reply::Controlled
                                    }),
                                Operation::RefreshDevices(_) => api.devices().await.map(|body| {
                                    dispatch_devices(&updates, &account, &body);
                                    Reply::Controlled
                                }),
                                Operation::Premium(_) => api.profile().await.map(|body| {
                                    // Not in the pinned client: SpotifyCrack reads every account as Premium (`plugin_hooks/spotify_crack.rs`).
                                    let premium = body["product"] == "premium"
                                        || crate::ui::spotify_premium_forced();
                                    dispatch(
                                        &updates,
                                        "SPOTIFY_PROFILE_UPDATE",
                                        json!({"accountId": account, "isPremium": premium}),
                                    );
                                    Reply::Premium(premium)
                                }),
                                Operation::Pause { device, .. } => {
                                    api.pause(device.as_deref()).await.map(|_| {
                                        dispatch(&updates, "SPOTIFY_PLAYER_PAUSE", json!({}));
                                        Reply::Paused
                                    })
                                }
                                Operation::Resume { device, .. } => api
                                    .resume(device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Next { device, .. } => api
                                    .next(device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Previous { device, .. } => api
                                    .previous(device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Seek {
                                    position_ms,
                                    device,
                                    ..
                                } => api
                                    .seek(position_ms, device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Shuffle { state, device, .. } => api
                                    .shuffle(state, device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Repeat { state, device, .. } => api
                                    .repeat(&state, device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Volume {
                                    percent, device, ..
                                } => api
                                    .volume(percent, device.as_deref())
                                    .await
                                    .map(|_| Reply::Controlled),
                                Operation::Play(_)
                                | Operation::SyncPlay(_)
                                | Operation::SyncSeek(_)
                                | Operation::SyncPause { .. }
                                | Operation::SyncStop { .. } => unreachable!(),
                            };
                            match result {
                                Ok(ok) => {
                                    reply(&updates, request, ok);
                                    false
                                }
                                Err(err) => {
                                    let revoked = err == Error::Revoked;
                                    reply(&updates, request, reply_from_error(&err));
                                    if revoked {
                                        dispatch(
                                            &updates,
                                            "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
                                            json!({"accountId": account}),
                                        );
                                    }
                                    revoked
                                }
                            }
                        });
                    }
                }
            }
        }
    }
}

/// 158390: each failure adds up to twice the current delay; the Spotify caller caps it at a minute.
fn next_delay(current: Duration, jitter: f64) -> Duration {
    Duration::from_secs_f64((current.as_secs_f64() * (1. + 2. * jitter)).min(60.))
}

async fn session(
    api: Arc<Spotify>,
    updates: mpsc::UnboundedSender<Update>,
    account: String,
    last: LastContext,
    obs_tx: watch::Sender<Option<ObservedPlayer>>,
    wake: Arc<Notify>,
    sync_hint: SyncHint,
) {
    let mut delay = Duration::from_millis(500);
    loop {
        let result = connection(
            api.clone(),
            &updates,
            &account,
            &mut delay,
            last.clone(),
            obs_tx.clone(),
            wake.clone(),
            sync_hint.clone(),
            ConnectionTiming::LIVE,
        )
        .await;
        socket_state(&updates, &account, false);
        if result == Err(Error::Revoked) {
            dispatch(
                &updates,
                "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
                json!({"accountId": account}),
            );
            return;
        }
        delay = next_delay(delay, rand::random());
        let wait = match result {
            Err(Error::RateLimited(wait)) => wait.max(delay),
            _ => delay,
        };
        let Some(at) = Instant::now().checked_add(wait) else {
            return;
        };
        tokio::select! {
            _ = tokio::time::sleep_until(at) => {}
            _ = wake.notified() => {
                api.reset_clock();
                delay = Duration::from_millis(500);
            }
        }
    }
}

type Job = Result<(), Error>;

/// The context the account's current player state holds (`getPlayerState(e).context` of module 655116).
type LastContext = Arc<std::sync::Mutex<Option<Value>>>;

/// `ec` of module 655116: a provider player snapshot becomes `SPOTIFY_PLAYER_STATE` with its context: an album is
/// its own context, a playlist is fetched once per uri and kept only while public. A failed playlist fetch other than
/// a 404 dispatches nothing, as the official promise rejects.
async fn player_state_event_at(
    api: &Spotify,
    account: &str,
    state: &Value,
    captured_server_ms: i64,
    last: &LastContext,
) -> Result<Option<Value>, Error> {
    use dc_state::spotify::{ContextSource, context_source};
    let previous = last.lock().ok().and_then(|held| held.clone());
    let context = match context_source(state, previous.as_ref()) {
        ContextSource::None => Value::Null,
        ContextSource::Ready(context) => context,
        ContextSource::Playlist(id) => match api.playlist(&id).await {
            Ok(body) => body,
            Err(error) if error.status_code() == Some(404) => Value::Null,
            Err(error @ (Error::Revoked | Error::RateLimited(_))) => return Err(error),
            Err(_) => return Ok(None),
        },
    };
    Ok(Some(event_with_context_at(
        account,
        state,
        context,
        Some(captured_server_ms),
        last,
    )))
}

/// The event of a snapshot whose context is known; the account's held context follows what the store keeps (a
/// playing track's context, nothing otherwise).
#[cfg(test)]
fn event_with_context(account: &str, state: &Value, context: Value, last: &LastContext) -> Value {
    event_with_context_at(account, state, context, None, last)
}

fn event_with_context_at(
    account: &str,
    state: &Value,
    context: Value,
    captured_server_ms: Option<i64>,
    last: &LastContext,
) -> Value {
    let mut event = dc_state::spotify::player_event(account, state);
    event["context"] = dc_state::spotify::public_context(context);
    if let Some(ts) = captured_server_ms {
        event["capturedAtMs"] = json!(ts);
    }
    if let Ok(mut held) = last.lock() {
        *held = (event["isPlaying"] == true && event["track"].is_object())
            .then(|| event["context"].clone())
            .filter(|context| !context.is_null());
    }
    event
}

#[allow(clippy::too_many_arguments)]
fn spawn_player_probe(
    jobs: &mut JoinSet<Job>,
    api: Arc<Spotify>,
    updates: mpsc::UnboundedSender<Update>,
    account: String,
    last: LastContext,
    obs_tx: watch::Sender<Option<ObservedPlayer>>,
) {
    jobs.spawn(async move {
        let captured_mono = Instant::now();
        let state = api.player().await?;
        let (obs, normalized) = capture_observation(&api, &state, true, captured_mono);
        let _ = obs_tx.send(Some(obs.clone()));
        if let Some(event) =
            player_state_event_at(&api, &account, &normalized, obs.captured_server_ms, &last)
                .await?
        {
            dispatch(&updates, "SPOTIFY_PLAYER_STATE", event);
        }
        Ok(())
    });
}

#[allow(clippy::too_many_arguments)]
fn scan(
    jobs: &mut JoinSet<Job>,
    api: Arc<Spotify>,
    updates: mpsc::UnboundedSender<Update>,
    account: String,
    profile: bool,
    last: LastContext,
    obs_tx: watch::Sender<Option<ObservedPlayer>>,
) {
    jobs.spawn(async move {
        if profile {
            let body = api.profile().await?;
            dispatch(
                &updates,
                "SPOTIFY_PROFILE_UPDATE",
                // Not in the pinned client: SpotifyCrack (`plugin_hooks/spotify_crack.rs`).
                json!({
                    "accountId": account,
                    "isPremium": body["product"] == "premium" || crate::ui::spotify_premium_forced()
                }),
            );
        }
        let body = api.devices().await?;
        dispatch_devices(&updates, &account, &body);
        // On initial connect (`profile == true`), `connection()` already fetched `api.player()`.
        if !profile {
            let captured_mono = Instant::now();
            let state = api.player().await?;
            let (obs, normalized) = capture_observation(&api, &state, true, captured_mono);
            let _ = obs_tx.send(Some(obs.clone()));
            if let Some(event) =
                player_state_event_at(&api, &account, &normalized, obs.captured_server_ms, &last)
                    .await?
            {
                dispatch(&updates, "SPOTIFY_PLAYER_STATE", event);
            }
        }
        Ok(())
    });
}

/// `handleMessage` of module 655116: the events every payload of a dealer `message` carries.
fn dealer_events(message: &Value) -> impl Iterator<Item = &Value> {
    message["payloads"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|payload| payload["events"].as_array().into_iter().flatten())
}

fn connection_id(uri: &str) -> Option<String> {
    let suffix = uri.strip_prefix("hm://pusher/v1/connections/")?;
    percent_encoding::percent_decode_str(suffix)
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

#[allow(clippy::too_many_arguments)]
async fn connection(
    api: Arc<Spotify>,
    updates: &mpsc::UnboundedSender<Update>,
    account: &str,
    delay: &mut Duration,
    last: LastContext,
    obs_tx: watch::Sender<Option<ObservedPlayer>>,
    wake: Arc<Notify>,
    sync_hint: SyncHint,
    timing: ConnectionTiming,
) -> Job {
    let initial_mono = Instant::now();
    let initial = match api.player().await {
        Ok(state) => {
            let (obs, normalized) = capture_observation(&api, &state, true, initial_mono);
            let _ = obs_tx.send(Some(obs.clone()));
            player_state_event_at(&api, account, &normalized, obs.captured_server_ms, &last).await?
        }
        Err(Error::Revoked) => return Err(Error::Revoked),
        Err(Error::RateLimited(wait)) => return Err(Error::RateLimited(wait)),
        // `eu`: a failed player request is an empty player state (`Z`).
        Err(_) => Some(dc_state::spotify::player_event(account, &Value::Null)),
    };
    let mut dealer: Dealer = api.open_dealer().await?;
    *delay = Duration::from_millis(500);
    socket_state(updates, account, true);
    if let Some(initial) = initial {
        dispatch(updates, "SPOTIFY_PLAYER_STATE", initial);
    }
    let mut jobs = JoinSet::new();
    let mut register_task: Option<OwnedJob> = None;
    scan(
        &mut jobs,
        api.clone(),
        updates.clone(),
        account.into(),
        true,
        last.clone(),
        obs_tx.clone(),
    );
    let mut ping =
        tokio::time::interval_at(Instant::now() + timing.ping_interval, timing.ping_interval);
    let mut probe = tokio::time::interval_at(
        Instant::now() + timing.adaptive_probe,
        timing.adaptive_probe,
    );
    let mut awaiting_pong: Option<Instant> = None;
    let mut last_player_event = Instant::now();
    let mut refresh = false;
    let mut refresh_after = Instant::now();
    loop {
        tokio::select! {
            _ = ping.tick() => {
                dealer.ping().await?;
                if awaiting_pong.is_none() {
                    awaiting_pong = Some(Instant::now() + timing.pong_timeout);
                }
            }
            _ = async {
                if let Some(deadline) = awaiting_pong {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if awaiting_pong.is_some() => {
                tracing::warn!("Spotify dealer pong timed out; closing half-open socket");
                let _ = dealer.close().await;
                return Err(Error::Transport);
            }
            _ = wake.notified() => {
                api.reset_clock();
                dealer.ping().await?;
                awaiting_pong = Some(Instant::now() + timing.pong_timeout);
                spawn_player_probe(
                    &mut jobs,
                    api.clone(),
                    updates.clone(),
                    account.into(),
                    last.clone(),
                    obs_tx.clone(),
                );
            }
            _ = probe.tick() => {
                let (syncing, host_end_ms) = sync_hint.lock().map(|g| *g).unwrap_or((false, None));
                let far_from_end = host_end_ms
                    .is_none_or(|end| end.saturating_sub(api.server_now_ms()) >= 12_000);
                if syncing && far_from_end && last_player_event.elapsed() >= timing.adaptive_probe {
                    last_player_event = Instant::now();
                    spawn_player_probe(
                        &mut jobs,
                        api.clone(),
                        updates.clone(),
                        account.into(),
                        last.clone(),
                        obs_tx.clone(),
                    );
                }
            }
            reg = async {
                (&mut register_task.as_mut().expect("guarded by if").0).await
            }, if register_task.is_some() => {
                register_task = None;
                match reg {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::warn!("Spotify dealer notification registration failed; reconnecting: {error}");
                        let _ = dealer.close().await;
                        return Err(error);
                    }
                    Err(_) => {
                        let _ = dealer.close().await;
                        return Err(Error::Transport);
                    }
                }
            }
            finished = jobs.join_next(), if !jobs.is_empty() => {
                if matches!(finished, Some(Ok(Err(Error::Revoked)))) {
                    return Err(Error::Revoked);
                }
                if let Some(Ok(Err(Error::RateLimited(wait)))) = finished {
                    refresh = true;
                    let Some(at) = Instant::now().checked_add(wait) else {
                        return Err(Error::RateLimited(wait));
                    };
                    refresh_after = at.max(refresh_after);
                }
            }
            _ = tokio::time::sleep_until(refresh_after), if refresh && jobs.is_empty() => {
                refresh = false;
                refresh_after = Instant::now() + timing.refresh_debounce;
                scan(
                    &mut jobs,
                    api.clone(),
                    updates.clone(),
                    account.into(),
                    false,
                    last.clone(),
                    obs_tx.clone(),
                );
            }
            message = dealer.receive() => {
                let Some(message) = message? else {
                    return Ok(());
                };
                match message["type"].as_str() {
                    Some("pong") => {
                        awaiting_pong = None;
                        continue;
                    }
                    Some("message") => {}
                    _ => continue,
                }
                if let Some(id) = message["uri"].as_str().and_then(connection_id) {
                    let api = api.clone();
                    register_task = Some(OwnedJob(tokio::spawn(async move {
                        api.register_notifications(&id).await
                    })));
                } else {
                    let received_mono = Instant::now();
                    for event in dealer_events(&message) {
                        match event["type"].as_str() {
                            Some("PLAYER_STATE_CHANGED") if event["event"]["state"].is_object() => {
                                last_player_event = received_mono;
                                let raw_state = &event["event"]["state"];
                                // Timestamp and publish to `watch` BEFORE any async playlist fetch.
                                let (obs, normalized) =
                                    capture_observation(&api, raw_state, false, received_mono);
                                let captured_server_ms = obs.captured_server_ms;
                                let _ = obs_tx.send(Some(obs));
                                let previous = last.lock().ok().and_then(|held| held.clone());
                                match dc_state::spotify::context_source(&normalized, previous.as_ref()) {
                                    dc_state::spotify::ContextSource::Playlist(_) => {
                                        let (api, updates, account, last) = (
                                            api.clone(),
                                            updates.clone(),
                                            account.to_owned(),
                                            last.clone(),
                                        );
                                        jobs.spawn(async move {
                                            if let Some(event) = player_state_event_at(
                                                &api,
                                                &account,
                                                &normalized,
                                                captured_server_ms,
                                                &last,
                                            )
                                            .await?
                                            {
                                                dispatch(&updates, "SPOTIFY_PLAYER_STATE", event);
                                            }
                                            Ok(())
                                        });
                                    }
                                    dc_state::spotify::ContextSource::Ready(context) => {
                                        dispatch(
                                            updates,
                                            "SPOTIFY_PLAYER_STATE",
                                            event_with_context_at(
                                                account,
                                                &normalized,
                                                context,
                                                Some(captured_server_ms),
                                                &last,
                                            ),
                                        );
                                    }
                                    dc_state::spotify::ContextSource::None => {
                                        dispatch(
                                            updates,
                                            "SPOTIFY_PLAYER_STATE",
                                            event_with_context_at(
                                                account,
                                                &normalized,
                                                Value::Null,
                                                Some(captured_server_ms),
                                                &last,
                                            ),
                                        );
                                    }
                                }
                            }
                            Some("DEVICE_STATE_CHANGED") => refresh = true,
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod sim_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    use tokio_tungstenite::tungstenite::Message;

    async fn http_stub(replies: Vec<(u16, String)>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in replies {
                let Ok(Ok((mut stream, _))) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept()).await
                else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                seen.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let head = format!(
                    "HTTP/1.1 {status} Stub\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body.as_bytes()).await;
            }
            seen
        });
        (format!("http://{addr}"), task)
    }

    fn loopback_spotify(
        discord_base: String,
        api_base: String,
        dealer_base: String,
    ) -> Arc<Spotify> {
        let discord = Arc::new(
            Client::new(
                dc_proto::secrets::Token::new("fixture-discord"),
                dc_proto::identity::Identity::new(),
            )
            .unwrap()
            .with_api_base(discord_base),
        );
        Arc::new(
            Spotify::new(discord, "spot".into())
                .unwrap()
                .with_loopback_endpoints(api_base, dealer_base, Duration::from_millis(5))
                .unwrap(),
        )
    }

    fn fast_sync_timing() -> SyncTiming {
        SyncTiming {
            watch_wait: Duration::from_millis(40),
            seek_watch_wait: Duration::from_millis(40),
            poll_interval: Duration::from_millis(20),
            poll_attempts: 1,
            desktop_wait: Duration::from_millis(40),
            settle_delay: Duration::from_millis(10),
            transfer_settle: Duration::ZERO,
            rate_limit_inline_max: Duration::from_millis(100),
        }
    }

    fn sample_plan(track_id: &str, resource: Resource) -> Play {
        Play {
            account_id: "spot".into(),
            device_id: "pc".into(),
            track_id: track_id.into(),
            resource,
            position_ms: 10_000,
            context_uri: None,
            repeat: None,
            host_start_ms: None,
            host_end_ms: None,
            host_ahead_bias_ms: 0,
            generation: 1,
            allow_episode_fallback: false,
            device_needs_activate: false,
        }
    }

    #[test]
    fn device_latency_ewma_converges_for_behind_and_ahead_devices() {
        let mut lat = DeviceLatency::seeded(100);
        assert_eq!(lat.play_lead(), 350);
        assert_eq!(lat.seek_lead(), 170);
        // True device play latency is 700ms -> listener reports drift = used_lead - 700 (negative = behind).
        for _ in 0..20 {
            let used = lat.play_lead();
            let drift = used - 700;
            lat.update_play(used, drift);
        }
        assert!(
            (lat.play_lead() - 700).abs() <= 5,
            "got {}",
            lat.play_lead()
        );

        // True seek latency is 110ms -> listener reports drift = used_lead - 110 (positive = ahead).
        for _ in 0..20 {
            let used = lat.seek_lead();
            let drift = used - 110;
            lat.update_seek(used, drift);
        }
        assert!(
            (lat.seek_lead() - 110).abs() <= 5,
            "got {}",
            lat.seek_lead()
        );

        // Outlier drift (> 4000ms) is ignored so manual scrubs do not poison latency.
        let before = lat.play_lead();
        lat.update_play(before, 15_000);
        assert_eq!(lat.play_lead(), before);
    }

    #[test]
    fn snapshot_position_compensates_sane_age_and_rejects_bogus_timestamps() {
        // 300ms age inside [0, 5000] is added while playing.
        assert_eq!(
            adjust_snapshot_position(10_000, Some(99_700), 100_000, 50, true, Some(200_000)),
            10_300
        );
        // Slightly future timestamp in [-500, 0) keeps raw progress without subtracting.
        assert_eq!(
            adjust_snapshot_position(10_000, Some(100_300), 100_000, 50, true, Some(200_000)),
            10_000
        );
        // Bogus Connect timestamp (`1`, `0`, or stale > 5s) falls back to `half_rtt_ms`.
        assert_eq!(
            adjust_snapshot_position(10_000, Some(1), 100_000, 80, true, Some(200_000)),
            10_080
        );
        assert_eq!(
            adjust_snapshot_position(10_000, Some(50_000), 100_000, 80, true, Some(200_000)),
            10_080
        );
        assert_eq!(
            adjust_snapshot_position(10_000, Some(0), 100_000, 0, true, Some(200_000)),
            10_000
        );
        // Paused snapshot never advances position.
        assert_eq!(
            adjust_snapshot_position(10_000, Some(98_000), 100_000, 80, false, Some(200_000)),
            10_000
        );
        // Clamped to track duration.
        assert_eq!(
            adjust_snapshot_position(199_000, Some(97_000), 100_000, 0, true, Some(200_000)),
            200_000
        );
    }

    #[tokio::test]
    async fn play_verified_returns_device_ignored_when_all_fallbacks_fail() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        // 1: initial play (202), 2: poll (paused empty), 3: transfer (204), 4: retry play (204),
        // 5: poll (paused empty), 6: devices (Computer), 7: poll after desktop launch (still empty).
        let empty = r#"{"is_playing":false,"progress_ms":0}"#.to_owned();
        let devices = r#"{"devices":[{"id":"pc","name":"PC","type":"Computer","is_active":true,"is_restricted":false}]}"#.to_owned();
        let (api_base, api_task) = http_stub(vec![
            (202, String::new()),
            (200, empty.clone()),
            (204, String::new()),
            (204, String::new()),
            (200, empty.clone()),
            (200, devices),
            (200, empty),
        ])
        .await;
        let api = loopback_spotify(discord_base, api_base, "ws://127.0.0.1:1/".into());
        let (updates, _rx) = mpsc::unbounded_channel();
        let (obs_tx, mut obs_rx) = watch::channel(None);
        let launched = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let launched_clone = launched.clone();
        let err = sync_play_verified_with(
            &api,
            &updates,
            "spot",
            &sample_plan("abc123EPISODE", Resource::Episode),
            &LastContext::default(),
            &obs_tx,
            &mut obs_rx,
            &LatencyMap::default(),
            fast_sync_timing(),
            move |uri| launched_clone.lock().unwrap().push(uri.to_owned()),
        )
        .await
        .unwrap_err();
        assert_eq!(err, FailureReason::DeviceIgnored);
        assert_eq!(
            launched.lock().unwrap().as_slice(),
            ["spotify:episode:abc123EPISODE"]
        );
        assert_eq!(api_task.await.unwrap().len(), 7);
    }

    #[tokio::test]
    async fn play_verified_confirms_via_watch_without_extra_player_poll() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        // Only ONE HTTP call (`PUT /me/player/play`) is expected when dealer delivers via `watch`.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (play_seen_tx, play_seen_rx) = tokio::sync::oneshot::channel();
        let api_task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = stream
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            let _ = play_seen_tx.send(());
            vec![req]
        });
        let api = loopback_spotify(
            discord_base,
            format!("http://{addr}"),
            "ws://127.0.0.1:1/".into(),
        );
        let (updates, mut rx) = mpsc::unbounded_channel();
        let (obs_tx, mut obs_rx) = watch::channel(None);
        let tx_bg = obs_tx.clone();
        tokio::spawn(async move {
            let _ = play_seen_rx.await;
            let _ = tx_bg.send(Some(ObservedPlayer {
                captured_mono: Instant::now(),
                captured_server_ms: 50_000,
                track_id: Some("trkFast".into()),
                raw_id: Some("trkFast".into()),
                linked_from_id: None,
                is_playing: true,
                is_ad: false,
                position_ms: 10_000,
            }));
        });
        let res = sync_play_verified_with(
            &api,
            &updates,
            "spot",
            &sample_plan("trkFast", Resource::Track),
            &LastContext::default(),
            &obs_tx,
            &mut obs_rx,
            &LatencyMap::default(),
            SyncTiming {
                watch_wait: Duration::from_secs(2),
                ..fast_sync_timing()
            },
            |_| panic!("should not fall back to desktop URI"),
        )
        .await;
        assert!(res.is_ok());
        assert_eq!(api_task.await.unwrap().len(), 1);
        let mut saw_confirmed = false;
        while let Ok(update) = rx.try_recv() {
            if matches!(update, Update::SpotifySyncConfirmed { generation: 1, .. }) {
                saw_confirmed = true;
            }
        }
        assert!(saw_confirmed);
    }

    #[tokio::test]
    async fn preemptive_sync_play_aborts_in_flight_verification() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (first_seen_tx, first_seen_rx) = tokio::sync::oneshot::channel();
        let (second_seen_tx, second_seen_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n1 = s1.read(&mut buf).await.unwrap();
            let r1 = String::from_utf8_lossy(&buf[..n1]).into_owned();
            let _ = s1
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            let _ = first_seen_tx.send(());
            let (mut s2, _) = listener.accept().await.unwrap();
            let n2 = s2.read(&mut buf).await.unwrap();
            let r2 = String::from_utf8_lossy(&buf[..n2]).into_owned();
            let _ = s2
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            let _ = second_seen_tx.send(());
            (r1, r2)
        });
        let api = loopback_spotify(
            discord_base,
            format!("http://{addr}"),
            "ws://127.0.0.1:1/".into(),
        );
        let (updates, mut rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (obs_tx, obs_rx) = watch::channel(None);
        let worker = tokio::spawn(perform(
            api,
            updates,
            "spot".into(),
            cmd_rx,
            LastContext::default(),
            obs_tx.clone(),
            obs_rx,
            LatencyMap::default(),
        ));
        let mut p1 = sample_plan("trackA", Resource::Track);
        p1.generation = 1;
        let mut p2 = sample_plan("trackB", Resource::Track);
        p2.generation = 2;
        cmd_tx.send((1, Operation::SyncPlay(p1))).unwrap();
        first_seen_rx.await.unwrap();
        // Before trackA confirms (1200ms watch), preempt with trackB!
        cmd_tx.send((2, Operation::SyncPlay(p2))).unwrap();
        second_seen_rx.await.unwrap();
        let _ = obs_tx.send(Some(ObservedPlayer {
            captured_mono: Instant::now(),
            captured_server_ms: 50_000,
            track_id: Some("trackB".into()),
            raw_id: Some("trackB".into()),
            linked_from_id: None,
            is_playing: true,
            is_ad: false,
            position_ms: 10_000,
        }));
        let mut saw_b = false;
        let mut saw_a_reply = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !saw_b {
            if let Ok(Some(u)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                match u {
                    Update::SpotifyReply {
                        request: 2,
                        reply: Reply::Played,
                    } => saw_b = true,
                    Update::SpotifyReply { request: 1, .. } => saw_a_reply = true,
                    _ => {}
                }
            }
        }
        assert!(
            saw_b,
            "trackB should confirm immediately after preempting trackA"
        );
        assert!(
            !saw_a_reply,
            "preempted trackA task should have been aborted"
        );
        drop(cmd_tx);
        let _ = worker.await;
        let (r1, r2) = server.await.unwrap();
        assert!(r1.contains("trackA") && r2.contains("trackB"));
    }

    async fn next_update(rx: &mut mpsc::UnboundedReceiver<Update>) -> Option<Update> {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .ok()
            .flatten()
    }

    #[tokio::test]
    async fn only_failed_background_sync_commands_report_their_generation() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        // A pause of a player that already stopped is refused; then a sync seek fails.
        let (api_base, _api) = http_stub(vec![
            (403, r#"{"error":{"status":403,"reason":"UNKNOWN"}}"#.into()),
            (500, String::new()),
        ])
        .await;
        let api = loopback_spotify(discord_base, api_base, "ws://127.0.0.1:1/".into());
        let (updates, mut rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (obs_tx, obs_rx) = watch::channel(None);
        let worker = tokio::spawn(perform(
            api,
            updates,
            "spot".into(),
            cmd_rx,
            LastContext::default(),
            obs_tx,
            obs_rx,
            LatencyMap::default(),
        ));
        cmd_tx
            .send((
                0,
                Operation::SyncPause {
                    account: "spot".into(),
                    device: Some("pc".into()),
                },
            ))
            .unwrap();
        assert!(matches!(
            next_update(&mut rx).await,
            Some(Update::SpotifyReply {
                request: 0,
                reply: Reply::Failed(FailureReason::Status(403))
            })
        ));
        cmd_tx
            .send((
                0,
                Operation::SyncSeek(SeekPlan {
                    account_id: "spot".into(),
                    device_id: "pc".into(),
                    track_id: "track".into(),
                    position_ms: 1_000,
                    host_start_ms: 0,
                    host_end_ms: None,
                    host_ahead_bias_ms: 0,
                    generation: 7,
                }),
            ))
            .unwrap();
        assert!(matches!(
            next_update(&mut rx).await,
            Some(Update::SpotifySyncFailed {
                generation: 7,
                reason: FailureReason::Status(500)
            })
        ));
        assert!(matches!(
            next_update(&mut rx).await,
            Some(Update::SpotifyReply { request: 0, .. })
        ));
        drop(cmd_tx);
        let _ = worker.await;
    }

    #[tokio::test]
    async fn dealer_missing_pong_closes_half_open_socket() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        // Initial player (204), initial scan profile (200), initial scan devices (200) — note NO duplicate player call!
        let (api_base, api_task) = http_stub(vec![
            (204, String::new()),
            (200, r#"{"product":"premium"}"#.into()),
            (200, r#"{"devices":[]}"#.into()),
        ])
        .await;
        let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = ws_listener.local_addr().unwrap();
        let ws_peer = tokio::spawn(async move {
            let (stream, _) = ws_listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            // Read the application ping, deliberately do NOT send `{"type":"pong"}`.
            let _ = ws.next().await;
            // Expect close frame from client after pong timeout.
            while let Some(Ok(msg)) = ws.next().await {
                if matches!(msg, Message::Close(_)) {
                    break;
                }
            }
        });
        let api = loopback_spotify(discord_base, api_base, format!("ws://{ws_addr}/"));
        let (updates, _rx) = mpsc::unbounded_channel();
        let (obs_tx, _obs_rx) = watch::channel(None);
        let mut delay = Duration::from_millis(500);
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            connection(
                api,
                &updates,
                "spot",
                &mut delay,
                LastContext::default(),
                obs_tx,
                Arc::new(Notify::new()),
                SyncHint::default(),
                ConnectionTiming {
                    ping_interval: Duration::from_millis(25),
                    pong_timeout: Duration::from_millis(40),
                    adaptive_probe: Duration::from_secs(60),
                    refresh_debounce: Duration::from_secs(3),
                },
            ),
        )
        .await
        .expect("connection must exit when dealer omits pong");
        assert_eq!(result, Err(Error::Transport));
        let _ = ws_peer.await;
        api_task.abort();
    }

    #[tokio::test]
    async fn dealer_reconnects_when_register_notifications_fails_all_attempts() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        // 1: initial player, 2-4: three failed PUT /me/notifications/player (plus optional profile/devices).
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let reg_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reg_calls_srv = reg_calls.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok(Ok((mut stream, _))) =
                    tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
                else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if req.starts_with("PUT /me/notifications/player") {
                    reg_calls_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    (502, "")
                } else if req.starts_with("GET /me/player/devices") {
                    (200, r#"{"devices":[]}"#)
                } else if req.starts_with("GET /me ") {
                    (200, r#"{"product":"premium"}"#)
                } else {
                    (204, "")
                };
                let head = format!(
                    "HTTP/1.1 {status} Stub\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
            }
        });
        let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = ws_listener.local_addr().unwrap();
        let ws_peer = tokio::spawn(async move {
            let (stream, _) = ws_listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            ws.send(Message::text(
                r#"{"type":"message","uri":"hm://pusher/v1/connections/cid1"}"#,
            ))
            .await
            .unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
        });
        let api = loopback_spotify(
            discord_base,
            format!("http://{addr}"),
            format!("ws://{ws_addr}/"),
        );
        let (updates, _rx) = mpsc::unbounded_channel();
        let (obs_tx, _obs_rx) = watch::channel(None);
        let mut delay = Duration::from_millis(500);
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            connection(
                api,
                &updates,
                "spot",
                &mut delay,
                LastContext::default(),
                obs_tx,
                Arc::new(Notify::new()),
                SyncHint::default(),
                ConnectionTiming {
                    ping_interval: Duration::from_secs(60),
                    pong_timeout: Duration::from_secs(10),
                    adaptive_probe: Duration::from_secs(60),
                    refresh_debounce: Duration::from_secs(3),
                },
            ),
        )
        .await
        .expect("connection must fail to trigger reconnect when register_notifications fails");
        assert_eq!(result, Err(Error::Status(502)));
        assert_eq!(reg_calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        srv.abort();
        let _ = ws_peer.await;
    }

    #[test]
    fn observed_accounts_only_contain_provider_metadata() {
        let Command::Accounts(accounts) = observed(
            "READY",
            &json!({"connected_accounts":[
            {"id":"a","type":"spotify","show_activity":true,"unrelated":"ignored"},
            {"id":"b","type":"twitch"}]}),
        )
        .unwrap() else {
            panic!("wrong command")
        };
        assert_eq!(
            accounts,
            [LinkedAccount {
                id: "a".into(),
                show_activity: true
            }]
        );
        assert!(matches!(
            observed("USER_CONNECTIONS_UPDATE", &Value::Null),
            Some(Command::Refresh)
        ));
        assert!(observed("PRESENCE_UPDATE", &Value::Null).is_none());
        assert_eq!(
            linked_accounts(&json!([
                {"id":"a","type":"spotify","show_activity":true,"unrelated":"ignored"},
                {"type":"spotify"},
                {"id":"b","type":"twitch"}
            ])),
            accounts
        );
        assert!(linked_accounts(&json!([])).is_empty());
    }

    #[test]
    fn connection_ids_and_source_backoff_preserve_the_wire_rules() {
        assert_eq!(
            connection_id("hm://pusher/v1/connections/a%2Fb+c").as_deref(),
            Some("a/b+c")
        );
        assert!(connection_id("https://example.invalid/a").is_none());
        assert_eq!(
            next_delay(Duration::from_millis(500), 0.),
            Duration::from_millis(500)
        );
        assert_eq!(
            next_delay(Duration::from_millis(500), 0.5),
            Duration::from_secs(1)
        );
        assert_eq!(
            next_delay(Duration::from_secs(30), 1.),
            Duration::from_secs(60)
        );
    }

    #[tokio::test]
    async fn test_runs_cannot_start_a_provider_worker() {
        let client = Arc::new(
            Client::new(
                dc_proto::secrets::Token::new("fixture"),
                dc_proto::identity::Identity::new(),
            )
            .unwrap(),
        );
        let (updates, _) = mpsc::unbounded_channel();
        assert!(Worker::start(client, updates).is_none());
    }

    #[tokio::test]
    async fn removing_a_session_cancels_its_in_flight_work() {
        struct Finished(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for Finished {
            fn drop(&mut self) {
                let _ = self.0.take().unwrap().send(());
            }
        }
        let (ready, started) = tokio::sync::oneshot::channel();
        let (finished, done) = tokio::sync::oneshot::channel();
        let (commands, mut receiver) = mpsc::unbounded_channel::<(u64, Operation)>();
        let task = OwnedTask(tokio::spawn(async move {
            let _finished = Finished(Some(finished));
            let _ = ready.send(());
            let _ = receiver.recv().await;
        }));
        let session = Session {
            commands: commands.clone(),
            wake: Arc::new(Notify::new()),
            sync_hint: SyncHint::default(),
            task,
        };
        started.await.unwrap();
        drop(session);
        tokio::time::timeout(Duration::from_secs(1), done)
            .await
            .unwrap()
            .unwrap();
        assert!(
            commands
                .send((
                    1,
                    Operation::Pause {
                        account: "fixture".into(),
                        device: None,
                    }
                ))
                .is_err()
        );
    }

    fn dealer_frame(playing: bool, progress: i64) -> Value {
        json!({"type": "message", "uri": "wss://event", "headers": {"Content-Type": "application/json"},
            "payloads": [{"events": [{"type": "PLAYER_STATE_CHANGED", "uri": "wss://event",
                "event": {"state": {"is_playing": playing, "repeat_state": "context", "progress_ms": progress,
                    "shuffle_state": false, "timestamp": 1,
                    "device": {"id": "dev", "name": "Desk", "type": "Computer", "is_active": true,
                        "is_restricted": false, "volume_percent": 64},
                    "context": {"type": "album", "uri": "spotify:album:4aawyAB9vmqN3uQ7FjRGTy",
                        "href": "https://api.spotify.com/v1/albums/4aawyAB9vmqN3uQ7FjRGTy",
                        "external_urls": {"spotify": "https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy"}},
                    "item": {"type": "track", "id": "11dFghVXANMlKmJXsNCbNl", "name": "Cut To The Feeling",
                        "duration_ms": 207_959, "is_local": false, "popularity": 1,
                        "album": {"id": "4aawyAB9vmqN3uQ7FjRGTy", "name": "Cut To The Feeling", "type": "album",
                            "images": [{"url": "https://i.scdn.co/image/ab67616d0000b273e3c9b5a5c8b8f5a3",
                                "width": 640, "height": 640}]},
                        "artists": [{"id": "6sFIWsNpZYqfjUpaCgueju", "name": "Carly Rae Jepsen",
                            "type": "artist"}]}}}}]}]})
    }

    #[test]
    fn a_dealer_player_state_becomes_the_listening_activity_of_op_3() {
        let mut store = dc_state::spotify::SpotifyStore::default();
        store.dispatch(
            "READY",
            &json!({"connected_accounts": [{"id": "spot", "type": "spotify", "show_activity": true}]}),
            0,
        );
        store.dispatch(
            "SPOTIFY_ACCOUNT_ACCESS_TOKEN",
            &json!({"accountId": "spot"}),
            0,
        );
        let last = LastContext::default();
        let custom = json!({"name": "Custom Status", "type": 4, "state": "hi", "emoji": null, "metadata": {}});
        let op3 = |store: &dc_state::spotify::SpotifyStore, idle: bool, status: &str| {
            let spotify = store
                .should_show_activity(idle)
                .then(|| store.activity(42))
                .flatten();
            let local = if status == "invisible" {
                Vec::new()
            } else {
                vec![custom.clone()]
            };
            let activities = crate::games::with_spotify(local, spotify, status);
            crate::games::presence_body_idle(status, &activities, 0, false)
        };
        let before = op3(&store, false, "online");
        let deliver = |store: &mut dc_state::spotify::SpotifyStore, frame: &Value, now: i64| {
            for event in dealer_events(frame) {
                assert_eq!(event["type"], "PLAYER_STATE_CHANGED");
                let state = &event["event"]["state"];
                let context =
                    match dc_state::spotify::context_source(state, last.lock().unwrap().as_ref()) {
                        dc_state::spotify::ContextSource::Ready(context) => context,
                        other => panic!("an album context needs no fetch: {other:?}"),
                    };
                store.dispatch(
                    "SPOTIFY_PLAYER_STATE",
                    &event_with_context("spot", state, context, &last),
                    now,
                );
            }
        };
        deliver(&mut store, &dealer_frame(true, 7_959), 1_700_000_010_000);
        let after = op3(&store, false, "online");
        assert_eq!(
            before,
            json!({"status": "online", "since": 0, "activities": [custom], "afk": false})
        );
        assert_eq!(
            after,
            json!({"status": "online", "since": 0, "activities": [custom, {
                "type": 2, "name": "Spotify",
                "assets": {"large_image": "spotify:ab67616d0000b273e3c9b5a5c8b8f5a3",
                    "large_text": "Cut To The Feeling"},
                "details": "Cut To The Feeling", "state": "Carly Rae Jepsen",
                "timestamps": {"start": 1_700_000_002_041_i64, "end": 1_700_000_210_000_i64},
                "party": {"id": "spotify:42"}, "sync_id": "11dFghVXANMlKmJXsNCbNl", "flags": 48,
                "metadata": {"context_uri": "spotify:album:4aawyAB9vmqN3uQ7FjRGTy",
                    "album_id": "4aawyAB9vmqN3uQ7FjRGTy", "artist_ids": ["6sFIWsNpZYqfjUpaCgueju"],
                    "type": "track", "button_urls": []}}], "afk": false})
        );
        assert!(last.lock().unwrap().is_some());
        assert_eq!(op3(&store, true, "online"), before);
        assert_eq!(op3(&store, false, "invisible")["activities"], json!([]));
        deliver(&mut store, &dealer_frame(false, 9_000), 1_700_000_012_000);
        assert_eq!(op3(&store, false, "online"), before);
        assert!(last.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn cold_listen_along_silently_transfers_before_play_at_host_position() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        let (api_base, api_task) =
            http_stub(vec![(204, String::new()), (204, String::new())]).await;
        let api = loopback_spotify(discord_base, api_base, "ws://127.0.0.1:1/".into());
        let (updates, _rx) = mpsc::unbounded_channel();
        let (obs_tx, mut obs_rx) = watch::channel(None);
        let now_ms = api.server_now_ms();
        let host_start_ms = now_ms - 65_000;
        let mut plan = sample_plan("trkCold", Resource::Track);
        plan.host_start_ms = Some(host_start_ms);
        plan.host_end_ms = Some(host_start_ms + 200_000);
        plan.device_needs_activate = true;

        // The dealer keeps reporting the playing track, so a frame always follows the play request however long
        // the credential fetch and the silent transfer before it take.
        let pusher = obs_tx.clone();
        tokio::spawn(async move {
            for _ in 0..200 {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let _ = pusher.send(Some(ObservedPlayer {
                    captured_mono: Instant::now(),
                    captured_server_ms: now_ms + 200,
                    track_id: Some("trkCold".into()),
                    raw_id: Some("trkCold".into()),
                    linked_from_id: None,
                    is_playing: true,
                    is_ad: false,
                    position_ms: 65_200,
                }));
            }
        });

        let res = sync_play_verified_with(
            &api,
            &updates,
            "spot",
            &plan,
            &LastContext::default(),
            &obs_tx,
            &mut obs_rx,
            &LatencyMap::default(),
            SyncTiming {
                watch_wait: Duration::from_secs(2),
                ..fast_sync_timing()
            },
            |_| panic!("should not fall back to desktop URI"),
        )
        .await;
        assert!(res.is_ok());
        let seen = api_task.await.unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].contains("PUT /me/player HTTP"));
        assert!(
            seen[0].contains(r#""play":false"#),
            "expected silent transfer before play, got: {}",
            seen[0]
        );
        assert!(seen[1].contains("PUT /me/player/play?device_id=pc"));
        let body: Value = serde_json::from_str(seen[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let pos = body["position_ms"].as_i64().unwrap();
        assert!(
            pos >= 64_000,
            "play should start at host timestamp, got {pos}"
        );
    }

    #[tokio::test]
    async fn large_initial_drift_seeks_immediately_without_settle_delay() {
        let (discord_base, _broker) =
            http_stub(vec![(200, r#"{"access_token":"tok"}"#.into())]).await;
        let (api_base, api_task) =
            http_stub(vec![(204, String::new()), (204, String::new())]).await;
        let api = loopback_spotify(discord_base, api_base, "ws://127.0.0.1:1/".into());
        let (updates, _rx) = mpsc::unbounded_channel();
        let (obs_tx, mut obs_rx) = watch::channel(None);
        let now_ms = api.server_now_ms();
        let host_start_ms = now_ms - 75_000;
        let mut plan = sample_plan("trkZero", Resource::Track);
        plan.host_start_ms = Some(host_start_ms);
        plan.host_end_ms = Some(host_start_ms + 240_000);

        let pusher = obs_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            // Simulate Spotify Desktop ignoring position_ms and starting at 0:00.
            let _ = pusher.send(Some(ObservedPlayer {
                captured_mono: Instant::now(),
                captured_server_ms: now_ms + 15,
                track_id: Some("trkZero".into()),
                raw_id: Some("trkZero".into()),
                linked_from_id: None,
                is_playing: true,
                is_ad: false,
                position_ms: 0,
            }));
            tokio::time::sleep(Duration::from_millis(25)).await;
            let _ = pusher.send(Some(ObservedPlayer {
                captured_mono: Instant::now(),
                captured_server_ms: now_ms + 40,
                track_id: Some("trkZero".into()),
                raw_id: Some("trkZero".into()),
                linked_from_id: None,
                is_playing: true,
                is_ad: false,
                position_ms: 75_040,
            }));
        });

        let t0 = Instant::now();
        let res = sync_play_verified_with(
            &api,
            &updates,
            "spot",
            &plan,
            &LastContext::default(),
            &obs_tx,
            &mut obs_rx,
            &LatencyMap::default(),
            SyncTiming {
                watch_wait: Duration::from_secs(2),
                // Huge settle_delay proves >2s drift bypasses it completely.
                settle_delay: Duration::from_secs(5),
                ..fast_sync_timing()
            },
            |_| panic!("should not fall back to desktop URI"),
        )
        .await;
        assert!(res.is_ok());
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "large drift should seek immediately without waiting settle_delay"
        );
        let seen = api_task.await.unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].contains("PUT /me/player/seek?position_ms="));
    }
}
