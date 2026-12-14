//! Token-free player/device state and activity controls from modules 655116, 286617 and 107750.
//! The network worker owns credentials; this store only receives account and playback facts.

use crate::{Id, id, presence::PresenceStore};
use serde_json::{Value, json};

/// Provider player snapshots become the same token-free `SPOTIFY_PLAYER_STATE` payload as 655116 `ec`.
pub fn player_event(account: &str, state: &Value) -> Value {
    let item = &state["item"];
    let episode = item["type"] == "episode";
    let track = if matches!(item["type"].as_str(), Some("track" | "episode")) {
        let album = if episode {
            &item["show"]
        } else {
            &item["album"]
        };
        let artists: Vec<Value> = if episode {
            Vec::new()
        } else {
            item["artists"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|artist| {
                    let id = artist["id"].as_str()?;
                    let name = artist["name"].as_str()?;
                    Some(json!({"id": id, "name": name}))
                })
                .collect()
        };
        let image = album["images"].as_array().and_then(|images| images.first()).map(|image| {
            json!({"url": image["url"], "width": image["width"], "height": image["height"]})
        });
        let linked_from_id = if episode {
            Value::Null
        } else {
            item["linked_from"]["id"].clone()
        };
        json!({
            "id": if episode { item["id"].as_str() } else { item["linked_from"]["id"].as_str().or_else(|| item["id"].as_str()) },
            "rawId": item["id"].as_str(),
            "linkedFromId": linked_from_id,
            "name": item["name"].as_str().unwrap_or_default(),
            "duration": item["duration_ms"].as_i64().unwrap_or_default(),
            "type": if episode { "episode" } else { "track" },
            "album": {"id": album["id"].as_str().unwrap_or_default(),
                "name": album["name"].as_str().unwrap_or_default(), "image": image,
                "type": if episode { "show" } else { album["type"].as_str().unwrap_or("album") }},
            "artists": artists,
            "isLocal": !episode && item["is_local"].as_bool().unwrap_or(false),
        })
    } else {
        Value::Null
    };
    let device = if state["device"].is_object() {
        let d = &state["device"];
        json!({"id": d["id"], "name": d["name"], "type": d["type"], "is_active": true,
            "is_restricted": d["is_restricted"].as_bool().unwrap_or(false),
            "volume_percent": d["volume_percent"]})
    } else {
        Value::Null
    };
    let playing_type = state["currently_playing_type"]
        .as_str()
        .unwrap_or(if episode { "episode" } else { "track" });
    json!({"accountId": account, "track": track, "device": device,
        "volumePercent": state["device"]["volume_percent"].as_i64().unwrap_or_default(),
        "isPlaying": state["is_playing"].as_bool().unwrap_or(false),
        "playingType": playing_type,
        "repeat": !state.is_null() && state["repeat_state"] != "off",
        "actualRepeat": state["repeat_state"].as_str().unwrap_or("off"),
        "shuffle": state["shuffle_state"].as_bool().unwrap_or(false),
        "position": state["progress_ms"].as_i64().unwrap_or_default(),
        "context": null})
}

/// Where the `context` of a player state comes from (`ec` of module 655116).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextSource {
    /// Not an album or a playlist: no context.
    None,
    /// The album itself, or the context the account's player already holds for the same uri.
    Ready(Value),
    /// A playlist not seen yet: fetched by its id (`GET` of the context's `href`), then kept only if public.
    Playlist(String),
}

/// `ec`: an album or playlist context of a provider player snapshot. `previous` is the context the account's current
/// player state holds (`getPlayerState(e).context`).
pub fn context_source(state: &Value, previous: Option<&Value>) -> ContextSource {
    let context = &state["context"];
    let kind = context["type"].as_str();
    if !matches!(kind, Some("playlist" | "album")) {
        return ContextSource::None;
    }
    if let Some(previous) = previous
        && previous["uri"].is_string()
        && previous["uri"] == context["uri"]
    {
        return ContextSource::Ready(previous.clone());
    }
    if kind == Some("album") {
        return ContextSource::Ready(context.clone());
    }
    // The fetch goes to the playback API with the account's credential: only a base-62 playlist id is taken.
    let id = context["href"]
        .as_str()
        .and_then(|href| href.strip_prefix("https://api.spotify.com/v1/playlists/"))
        .or_else(|| context["uri"].as_str()?.strip_prefix("spotify:playlist:"))
        .map(|id| id.split(['?', '/']).next().unwrap_or_default())
        .filter(|id| {
            !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    match id {
        Some(id) => ContextSource::Playlist(id.to_owned()),
        None => ContextSource::None,
    }
}

/// The fetched context as the player state keeps it: a private playlist is none (`t.type === PLAYLIST && !t.public`).
pub fn public_context(context: Value) -> Value {
    if context["type"] == "playlist" && context["public"] != true {
        Value::Null
    } else {
        context
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub show_activity: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub active: bool,
    /// Whether Spotify Connect itself reported this device active (not just locally selected via
    /// `SPOTIFY_SET_ACTIVE_DEVICE`). False means Listen Along should silently pre-activate it before `play`.
    pub server_active: bool,
    pub restricted: bool,
    pub computer: bool,
}

impl Device {
    fn from_value(value: &Value) -> Option<Self> {
        let kind = value["type"].as_str().unwrap_or_default().to_owned();
        let active = value["is_active"].as_bool().unwrap_or(false);
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            name: value["name"].as_str().unwrap_or_default().to_owned(),
            computer: kind == "Computer",
            kind,
            active,
            server_active: active,
            restricted: value["is_restricted"].as_bool().unwrap_or(false),
        })
    }
}

#[derive(Clone, Debug, Default)]
struct Socket {
    account_id: String,
    connected: bool,
    premium: Option<bool>,
    devices: Vec<Device>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Track,
    Artist,
    Album,
    Playlist,
    Episode,
    Show,
}

impl Resource {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "track" => Self::Track,
            "artist" => Self::Artist,
            "album" => Self::Album,
            "playlist" => Self::Playlist,
            "episode" => Self::Episode,
            "show" => Self::Show,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Episode => "episode",
            Self::Show => "show",
        }
    }
}

/// The track of a `SPOTIFY_PLAYER_STATE` (`ec` of module 655116): a track, or an episode with its show as the album.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    pub id: String,
    pub raw_id: Option<String>,
    pub linked_from_id: Option<String>,
    pub name: String,
    pub duration: i64,
    /// `track` or `episode`.
    pub kind: String,
    pub album_id: String,
    pub album_name: String,
    pub album_image_url: Option<String>,
    /// `album`, `single`, `compilation` or `show`.
    pub album_type: String,
    /// `(id, name)`, in the provider's order.
    pub artists: Vec<(String, String)>,
    pub is_local: bool,
}

impl Track {
    fn from_value(value: &Value) -> Option<Self> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let album = &value["album"];
        let linked_from_id = value["linkedFromId"]
            .as_str()
            .or_else(|| value["linked_from"]["id"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let raw_id = value["rawId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            raw_id,
            linked_from_id,
            name: text(&value["name"]),
            duration: value["duration"].as_i64().unwrap_or_default(),
            kind: value["type"].as_str().unwrap_or("track").to_owned(),
            album_id: text(&album["id"]),
            album_name: text(&album["name"]),
            album_image_url: album["image"]["url"].as_str().map(str::to_owned),
            album_type: album["type"].as_str().unwrap_or("album").to_owned(),
            artists: value["artists"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|artist| {
                    Some((
                        artist["id"].as_str()?.to_owned(),
                        artist["name"].as_str()?.to_owned(),
                    ))
                })
                .collect(),
            is_local: value["isLocal"].as_bool().unwrap_or(false),
        })
    }

    /// Matches canonical `id`, regional `raw_id`, or `linked_from_id` for relinked tracks.
    pub fn matches_id(&self, target: &str) -> bool {
        self.id == target
            || self.linked_from_id.as_deref() == Some(target)
            || self.raw_id.as_deref() == Some(target)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub account_id: String,
    pub track_id: String,
    pub start_time: i64,
    pub repeat: bool,
    pub track: Track,
    /// The uri of the album or public playlist the track plays from (`context` of the player state).
    pub context_uri: Option<String>,
}

impl Player {
    pub fn matches_track(&self, target: &str) -> bool {
        self.track_id == target || self.track.matches_id(target)
    }
}

/// Snapshot of the last seen Spotify playback state (including paused state) for player controls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerSnapshot {
    pub account_id: String,
    pub device_id: Option<String>,
    pub track: Option<Track>,
    pub is_playing: bool,
    pub is_ad: bool,
    pub position_ms: i64,
    pub updated_at_ms: i64,
    pub repeat_state: String,
    pub shuffle: bool,
    pub volume_percent: u8,
}

/// `HS` of module 272984: the party id prefix of a Spotify activity.
pub const PARTY_PREFIX: &str = "spotify:";
/// `p` of module 913659: Spotify album art is sent as `spotify:` and the part of its URL after this.
const IMAGE_PREFIX: &str = "https://i.scdn.co/image/";
/// `jUm.PLAY | jUm.SYNC` (module 652215): the activity can be played and listened along to.
pub const ACTIVITY_FLAGS: u64 = 32 | 16;
/// `G` of module 655116: the player state is cleared this long after the track should have ended.
pub const TRACK_END_GRACE_MS: i64 = 5_000;
/// `G` of module 655116: a listen-along whose own playback stopped or moved to another track ends this long after.
pub const LISTEN_ALONG_STOP_MS: i64 = 5_000;
/// `x` of module 655116: a new start within this of the last one keeps the last one (player clock jitter).
const START_JITTER_MS: i64 = 1_500;
/// `w` of module 655116: how long a listen-along waits for the host's activity to come back.
pub const LISTEN_ALONG_GRACE_MS: u64 = 5 * 60 * 1000;
/// `U` of module 655116: speaking this long in a voice channel while Spotify plays pauses it.
pub const AUTO_PAUSE_MS: u64 = 30 * 1000;
/// Delay before pausing local playback after the host's Spotify activity disappears near the host's track end.
pub const HOST_PAUSE_DELAY_MS: i64 = 3_000;
/// Delay before pausing local playback after the host's Spotify activity disappears mid-track.
pub const HOST_PAUSE_MIDTRACK_DELAY_MS: i64 = 1_000;
/// Settle window after a sync command finishes to ignore stale previous-track dealer frames.
pub const STARTING_SETTLE_MS: i64 = 1_500;
/// Upper bound spent in `SyncPhase::Starting` before normal divergence detection resumes.
pub const STARTING_TIMEOUT_MS: i64 = 12_000;
/// Same-track host start shift smaller than this is treated as presence clock jitter.
pub const SAME_TRACK_SEEK_JITTER_MS: i64 = 750;
/// Window before `host_end_ms` where end-of-track stop/autoplay enters `AwaitingNextTrack`.
pub const TRACK_END_LEAD_MS: i64 = 4_000;
/// Window after `host_end_ms` to tolerate autoplay/stop while awaiting the host's next presence update.
pub const TRACK_END_TAIL_MS: i64 = 12_000;
/// Drift within this bound is considered in sync without seeking.
pub const DRIFT_DEADBAND_MS: i64 = 600;
/// Above this drift magnitude we surface `Drifted` + Re-sync button rather than fighting a user scrub.
pub const DRIFT_AUTO_SEEK_MAX_MS: i64 = 8_000;
/// Large drift allowed to auto-seek even after `MAX_AUTO_SEEKS_PER_TRACK`.
pub const DRIFT_LARGE_AUTO_SEEK_MS: i64 = 3_000;
/// Minimum interval between automatic drift correction seeks.
pub const DRIFT_COOLDOWN_MS: i64 = 12_000;
/// Do not auto-seek when fewer than this many ms remain in the track.
pub const DRIFT_MIN_REMAINING_MS: i64 = 12_000;
/// Maximum small automatic drift seeks per track before requiring large drift or manual Re-sync.
pub const MAX_AUTO_SEEKS_PER_TRACK: u8 = 2;
/// Margin kept before the end of a track when clamping target `position_ms`.
pub const POSITION_END_MARGIN_MS: i64 = 500;

/// Clamps a playback position to `[0, duration_ms.saturating_sub(500)]`.
pub fn clamp_position(pos_ms: i64, duration_ms: Option<i64>) -> i64 {
    match duration_ms {
        Some(dur) if dur > 0 => pos_ms.clamp(0, (dur - POSITION_END_MARGIN_MS).max(0)),
        _ => pos_ms.max(0),
    }
}

fn parse_timestamp(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse::<i64>().ok())
}

fn is_local_spotify_activity(activity: &Value) -> bool {
    let missing_sync = activity["sync_id"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty());
    let local_flag = activity["is_local"] == true || activity["metadata"]["is_local"] == true;
    missing_sync || local_flag
}

fn format_artist_text(activity: &Value) -> String {
    activity["state"]
        .as_str()
        .map(|s| s.replace("; ", ", "))
        .unwrap_or_default()
}

/// `I.length > 128 ? I.substring(0, 125) + "..." : I`, counted in UTF-16 units like the JS string.
fn truncate_details(name: &str) -> String {
    if name.encode_utf16().count() <= 128 {
        return name.to_owned();
    }
    let mut units = 0;
    let mut cut = String::new();
    for c in name.chars() {
        units += c.len_utf16();
        if units > 125 {
            break;
        }
        cut.push(c);
    }
    cut.push_str("...");
    cut
}

/// Privacy-safe transient issue surfaced while a Listen Along session reconnects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncIssue {
    SocketDisconnected,
    RateLimited,
    DeviceUnavailable,
    Transport,
}

/// Explicit state machine phase for an active Listen Along session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    /// Waiting for an issued play/switch command to settle without firing `UserDiverged`.
    Starting { generation: u64, deadline_ms: i64 },
    /// Following the host within tolerance.
    Synced,
    /// Large unexplained listener offset (`|drift| > 8s`); offers one-click Re-sync without seek loops.
    Drifted { drift_ms: i64 },
    /// Near `host_end_ms` (`[-4s, +12s]`); tolerates end-of-track stop and Autoplay without ending sync.
    AwaitingNextTrack { until_ms: i64 },
    /// Host is playing a local Spotify file (`is_local` or missing `sync_id`).
    HostLocalFile,
    /// Host's Spotify activity disappeared; pauses locally after 3s and expires after 5 minutes.
    HostPaused {
        since_ms: i64,
        offline: bool,
        paused_locally: bool,
    },
    /// Listener manually paused or changed track mid-song (5s grace before stopping sync).
    UserDiverged { until_ms: i64 },
    /// Transport/device/rate-limit interruption awaiting automatic retry or reconnect.
    Reconnecting {
        reason: SyncIssue,
        retry_at_ms: Option<i64>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncingWith {
    pub user_id: Id,
    pub account_id: String,
    pub party_id: String,
    pub track_id: String,
    pub resource: Resource,
    pub start_time: i64,
    pub host_start_ms: i64,
    pub host_end_ms: Option<i64>,
    pub track_name: String,
    pub artist_text: String,
    pub host_guild_id: Option<Id>,
    pub prior_repeat: Option<String>,
    pub generation: u64,
    pub phase: SyncPhase,
    pub last_drift_ms: Option<i64>,
    pub auto_seeks_on_track: u8,
    pub last_auto_seek_ms: Option<i64>,
    pub host_ahead_bias_ms: i64,
    prev_track_id: Option<String>,
    settle_until_ms: Option<i64>,
    /// Set while `Reconnecting` waits for an active device: the next active device retries once.
    device_lost: bool,
    /// Until when a sync play or seek of this session is in flight: closed-loop drift checks wait for its
    /// verified result instead of issuing a competing seek that would abort it.
    command_until_ms: Option<i64>,
}

impl SyncingWith {
    pub fn duration_ms(&self) -> Option<i64> {
        self.host_end_ms
            .map(|end| end.saturating_sub(self.host_start_ms))
            .filter(|dur| *dur > 0)
    }

    pub fn is_starting(&self, now_ms: i64) -> bool {
        matches!(self.phase, SyncPhase::Starting { deadline_ms, .. } if now_ms < deadline_ms)
    }

    pub fn is_host_paused_locally(&self) -> bool {
        matches!(
            self.phase,
            SyncPhase::HostPaused {
                paused_locally: true,
                ..
            }
        )
    }
}

/// Follow-up work after explicitly stopping or timing out a Listen Along session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopAction {
    pub pause_account: Option<String>,
    pub restore_repeat: Option<(String, String)>,
    pub host_guild_id: Option<Id>,
    pub host_user_id: Id,
}

/// Live-recomputable seek plan for same-track host seeks and closed-loop drift corrections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeekPlan {
    pub account_id: String,
    pub device_id: String,
    pub track_id: String,
    pub position_ms: i64,
    pub host_start_ms: i64,
    pub host_end_ms: Option<i64>,
    pub host_ahead_bias_ms: i64,
    pub generation: u64,
}

/// What the host's presence asks of a listen-along (`syncWith(PresenceStore)` of module 655116).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStep {
    /// Not the host, partial update lacking activities, or nothing changed.
    Nothing,
    /// The host's track moved (or local player must resume): play it at the host's position.
    Replay(Play),
    /// Same track seeked by at least `SAME_TRACK_SEEK_JITTER_MS` while listener already plays it.
    Seek(SeekPlan),
    /// Host is playing a local file that cannot be synced over Web API.
    HostLocalFile,
    /// The host has no Spotify activity: pause locally after 3s and end after 5 minutes unless it returns.
    HostGone { offline: bool },
    /// The host's activity is there again on the same track/start: cancel grace timer.
    HostBack,
}

/// Result of closed-loop drift inspection against an observed local playback position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriftAction {
    None,
    Synced { drift_ms: i64 },
    Seek(SeekPlan),
    Drifted { drift_ms: i64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Play {
    pub account_id: String,
    pub device_id: String,
    pub track_id: String,
    pub resource: Resource,
    pub position_ms: i64,
    pub context_uri: Option<String>,
    /// A separate repeat request follows successful playback; `None` leaves it unchanged.
    pub repeat: Option<bool>,
    /// Host's track start timestamp (Discord server ms) for live position recomputation before each HTTP write.
    pub host_start_ms: Option<i64>,
    /// Host's track end timestamp (Discord server ms) for clamping and remaining-time checks.
    pub host_end_ms: Option<i64>,
    /// Optional bias (ms) added to host elapsed position.
    pub host_ahead_bias_ms: i64,
    /// Monotonic sync session generation; `0` for standalone "Play on Spotify".
    pub generation: u64,
    /// When metadata lacked `type` and `state` was empty, retry once as `Resource::Episode` on 400/404.
    pub allow_episode_fallback: bool,
    /// True when the chosen device was only selected locally and not yet reported `is_active` by Spotify.
    pub device_needs_activate: bool,
}

impl Play {
    /// Module 272984 PLAYER_OPEN omits attribution parameters for the playback API.
    pub fn body(&self) -> Value {
        let uri = format!(
            "spotify:{}:{}",
            self.resource.as_str(),
            component(&self.track_id)
        );
        let mut body = json!({"position_ms": self.position_ms.max(0)});
        if let Some(context) = &self.context_uri {
            body["context_uri"] = json!(context);
            body["offset"] = json!({"uri": uri});
        } else {
            body["uris"] = json!([uri]);
        }
        body
    }

    /// Recomputes a fresh clamped target `position_ms` at `server_now_ms` plus `lead_ms`.
    pub fn live_position_ms(&self, server_now_ms: i64, lead_ms: i64) -> i64 {
        let Some(host_start) = self.host_start_ms else {
            return self.position_ms.max(0);
        };
        let raw = server_now_ms
            .saturating_sub(host_start)
            .saturating_add(self.host_ahead_bias_ms)
            .saturating_add(lead_ms);
        let duration = self
            .host_end_ms
            .map(|end| end.saturating_sub(host_start))
            .filter(|dur| *dur > 0);
        clamp_position(raw, duration)
    }
}

impl SeekPlan {
    /// Recomputes a fresh clamped target `position_ms` at `server_now_ms` plus `lead_ms`.
    pub fn live_position_ms(&self, server_now_ms: i64, lead_ms: i64) -> i64 {
        let raw = server_now_ms
            .saturating_sub(self.host_start_ms)
            .saturating_add(self.host_ahead_bias_ms)
            .saturating_add(lead_ms);
        let duration = self
            .host_end_ms
            .map(|end| end.saturating_sub(self.host_start_ms))
            .filter(|dur| *dur > 0);
        clamp_position(raw, duration)
    }
}

fn component(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            result.push(char::from(byte));
        } else {
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    pub has_account: bool,
    pub not_playable: bool,
    pub own: bool,
    pub same_track: bool,
    pub same_party: bool,
    pub same_user: bool,
}

impl Controls {
    pub fn play_disabled(self) -> bool {
        self.own || self.not_playable || self.same_track
    }

    /// 353411 includes `notPlayable` in the sync button, in addition to 286617's sync state.
    pub fn sync_disabled(self) -> bool {
        self.own || self.not_playable || self.same_party || self.same_user
    }
}

#[derive(Default)]
pub struct SpotifyStore {
    accounts: Vec<Account>,
    sockets: Vec<Socket>,
    players: Vec<Player>,
    player_order: Vec<String>,
    last_played_track: Option<String>,
    syncing: Option<SyncingWith>,
    next_generation: u64,
    protocol_registered: bool,
    /// `W` of module 655116: the account whose player state is cleared at this time (the track's end plus `G`).
    track_end: Option<(String, i64)>,
    last_snapshot: Option<PlayerSnapshot>,
    in_ad_break: bool,
    pending_ad_resync: bool,
}

impl SpotifyStore {
    pub fn snapshot(&self) -> Option<&PlayerSnapshot> {
        self.last_snapshot.as_ref()
    }

    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    pub fn connected_account_ids(&self) -> Vec<String> {
        self.sockets
            .iter()
            .filter(|socket| socket.connected)
            .map(|socket| socket.account_id.clone())
            .collect()
    }

    pub fn has_connected_account(&self) -> bool {
        !self.sockets.is_empty()
    }

    pub fn protocol_registered(&self) -> bool {
        self.protocol_registered
    }

    pub fn syncing_with(&self) -> Option<&SyncingWith> {
        self.syncing.as_ref()
    }

    pub fn in_ad_break(&self) -> bool {
        self.in_ad_break
    }

    /// Consumes the pending post-ad resync flag raised when playback exits `currently_playing_type == "ad"`.
    pub fn take_ad_resync(&mut self) -> bool {
        std::mem::take(&mut self.pending_ad_resync)
    }

    pub fn player(&self) -> Option<&Player> {
        self.players.first()
    }

    pub fn current_track_id(&self) -> Option<&str> {
        self.player()
            .map(|player| player.track_id.as_str())
            .or_else(|| self.syncing.as_ref().map(|sync| sync.track_id.as_str()))
            .or(self.last_played_track.as_deref())
    }

    pub fn active_device(&self) -> Option<(&str, &Device)> {
        self.sockets
            .iter()
            .filter(|socket| socket.connected)
            .find_map(|socket| {
                socket
                    .devices
                    .iter()
                    .find(|device| device.active)
                    .map(|device| (socket.account_id.as_str(), device))
            })
    }

    pub fn playable_computers(&self) -> Vec<(&str, &Device)> {
        self.sockets
            .iter()
            .filter(|socket| socket.connected)
            .filter_map(|socket| {
                socket
                    .devices
                    .iter()
                    .find(|device| device.computer && !device.restricted)
                    .map(|device| (socket.account_id.as_str(), device))
            })
            .collect()
    }

    /// Every unrestricted Spotify Connect device on connected sockets, ordered active -> Computer -> others.
    pub fn unrestricted_devices(&self) -> Vec<(&str, &Device)> {
        let mut out: Vec<(&str, &Device)> = self
            .sockets
            .iter()
            .filter(|socket| socket.connected)
            .flat_map(|socket| {
                socket
                    .devices
                    .iter()
                    .filter(|device| !device.restricted)
                    .map(move |device| (socket.account_id.as_str(), device))
            })
            .collect();
        out.sort_by_key(|(_, device)| (!device.active, !device.computer));
        out
    }

    pub fn active_premium(&self) -> Option<bool> {
        let (account, _) = self.active_device()?;
        self.sockets
            .iter()
            .find(|socket| socket.account_id == account)?
            .premium
    }

    /// A socket is playable while connecting or open (655116's `ee`), never once closed.
    pub fn set_socket_connected(&mut self, account: &str, connected: bool) {
        if let Some(socket) = self
            .sockets
            .iter_mut()
            .find(|socket| socket.account_id == account)
        {
            socket.connected = connected;
        }
    }

    pub fn set_sync_host_guild(&mut self, guild: Option<Id>) {
        if let Some(sync) = self.syncing.as_mut() {
            sync.host_guild_id = guild;
        }
    }

    /// Marks the session as reconnecting after `account`'s player connection dropped. Phases that wait on the
    /// host or carry their own deadline (host paused, local file, next track, divergence) are kept.
    pub fn set_sync_reconnecting(
        &mut self,
        account: &str,
        reason: SyncIssue,
        retry_at_ms: Option<i64>,
    ) {
        if let Some(sync) = self.syncing.as_mut()
            && sync.account_id == account
            && Self::interruptible(&sync.phase)
        {
            sync.phase = SyncPhase::Reconnecting {
                reason,
                retry_at_ms,
            };
        }
    }

    fn interruptible(phase: &SyncPhase) -> bool {
        matches!(
            phase,
            SyncPhase::Starting { .. }
                | SyncPhase::Synced
                | SyncPhase::Drifted { .. }
                | SyncPhase::Reconnecting { .. }
        )
    }

    /// A sync play or seek of `generation` failed. Only the session's current command moves it to
    /// `Reconnecting`: a failure of an older, preempted command or of any other player command changes nothing.
    pub fn sync_command_failed(
        &mut self,
        generation: u64,
        reason: SyncIssue,
        retry_at_ms: Option<i64>,
    ) -> bool {
        let Some(sync) = self.syncing.as_mut() else {
            return false;
        };
        if generation == 0 || sync.generation != generation || !Self::interruptible(&sync.phase) {
            return false;
        }
        sync.phase = SyncPhase::Reconnecting {
            reason,
            retry_at_ms,
        };
        sync.command_until_ms = None;
        let no_device = self.active_device().is_none();
        if let Some(sync) = self.syncing.as_mut() {
            sync.device_lost = no_device;
        }
        true
    }

    /// Whether a `Reconnecting` session should try again now, consumed when it says yes: a rate limit once its
    /// wait is over, a missing device once a device is active again after none was. A lost player connection
    /// retries when it reconnects and a failed command when the host's presence next moves.
    pub fn take_reconnect(&mut self, now_ms: i64) -> bool {
        let has_device = self.active_device().is_some();
        let Some(sync) = self.syncing.as_mut() else {
            return false;
        };
        let SyncPhase::Reconnecting {
            reason,
            retry_at_ms,
        } = &mut sync.phase
        else {
            return false;
        };
        match reason {
            SyncIssue::RateLimited => {
                if retry_at_ms.is_some_and(|at| now_ms < at) {
                    return false;
                }
                *retry_at_ms = Some(i64::MAX);
                true
            }
            SyncIssue::DeviceUnavailable => {
                if !has_device {
                    sync.device_lost = true;
                    return false;
                }
                std::mem::take(&mut sync.device_lost)
            }
            SyncIssue::SocketDisconnected | SyncIssue::Transport => false,
        }
    }

    /// Marks the active sync command complete and trims `Starting` down to the 1500ms settle window.
    pub fn confirm_sync(&mut self, generation: u64, drift_ms: Option<i64>, now_ms: i64) {
        let Some(sync) = self.syncing.as_mut() else {
            return;
        };
        if sync.generation != generation {
            return;
        }
        if let Some(drift) = drift_ms {
            sync.last_drift_ms = Some(drift);
        }
        sync.command_until_ms = None;
        sync.settle_until_ms = Some(now_ms.saturating_add(STARTING_SETTLE_MS));
        if matches!(
            sync.phase,
            SyncPhase::Starting { .. }
                | SyncPhase::Reconnecting { .. }
                | SyncPhase::Drifted { .. }
                | SyncPhase::AwaitingNextTrack { .. }
        ) {
            sync.phase = match drift_ms {
                Some(d) if d.abs() > DRIFT_AUTO_SEEK_MAX_MS => SyncPhase::Drifted { drift_ms: d },
                _ => SyncPhase::Synced,
            };
        }
    }

    /// Rolls back an initial Listen Along start when its command fails before playback starts.
    pub fn rollback_sync(&mut self, generation: u64) -> Option<(Id, Option<Id>)> {
        if self
            .syncing
            .as_ref()
            .is_some_and(|sync| sync.generation == generation)
        {
            let sync = self.syncing.take()?;
            self.in_ad_break = false;
            self.pending_ad_resync = false;
            return Some((sync.user_id, sync.host_guild_id));
        }
        None
    }

    pub fn controls(&self, me: Id, user: Id, activity: &Value) -> Controls {
        let target_track = activity["sync_id"].as_str();
        let same_track = target_track.is_some_and(|target| {
            self.player()
                .map(|player| player.matches_track(target))
                .or_else(|| self.syncing.as_ref().map(|sync| sync.track_id == target))
                .or_else(|| self.last_played_track.as_deref().map(|id| id == target))
                .unwrap_or(false)
        });
        let current_party = self
            .syncing
            .as_ref()
            .map(|sync| sync.party_id.clone())
            .or_else(|| self.player().map(|_| format!("spotify:{me}")));
        Controls {
            has_account: self.has_connected_account(),
            not_playable: self.has_connected_account()
                && self.active_device().is_none()
                && !self.protocol_registered,
            own: me == user,
            same_track,
            same_party: current_party.is_some()
                && current_party.as_deref() == activity["party"]["id"].as_str(),
            same_user: self
                .syncing
                .as_ref()
                .is_some_and(|sync| sync.user_id == user),
        }
    }

    fn cleanup_removed_account(&mut self, removed_account: &str) {
        self.sockets
            .retain(|socket| socket.account_id != removed_account);
        self.players
            .retain(|player| player.account_id != removed_account);
        self.player_order.retain(|known| known != removed_account);
        if self
            .track_end
            .as_ref()
            .is_some_and(|(account, _)| account == removed_account)
        {
            self.track_end = None;
        }
        if self
            .last_snapshot
            .as_ref()
            .is_some_and(|snap| snap.account_id == removed_account)
        {
            self.last_snapshot = None;
        }
        if self
            .syncing
            .as_ref()
            .is_some_and(|sync| sync.account_id == removed_account)
        {
            self.syncing = None;
            self.in_ad_break = false;
            self.pending_ad_resync = false;
        }
    }

    fn replace_accounts(&mut self, values: &Value) {
        let next: Vec<Account> = values
            .as_array()
            .into_iter()
            .flatten()
            .filter(|value| value["type"] == "spotify")
            .filter_map(|value| {
                Some(Account {
                    id: value["id"].as_str()?.to_owned(),
                    show_activity: value["show_activity"].as_bool().unwrap_or(false),
                })
            })
            .collect();
        let removed: Vec<String> = self
            .accounts
            .iter()
            .filter(|old| !next.iter().any(|cur| cur.id == old.id))
            .map(|old| old.id.clone())
            .collect();
        self.accounts = next;
        for account in removed {
            self.cleanup_removed_account(&account);
        }
        self.sockets
            .retain(|socket| self.accounts.iter().any(|a| a.id == socket.account_id));
        self.players
            .retain(|player| self.accounts.iter().any(|a| a.id == player.account_id));
        self.player_order
            .retain(|account| self.accounts.iter().any(|a| a.id == *account));
        if self
            .track_end
            .as_ref()
            .is_some_and(|(account, _)| !self.accounts.iter().any(|a| a.id == *account))
        {
            self.track_end = None;
        }
        if self
            .last_snapshot
            .as_ref()
            .is_some_and(|snap| !self.accounts.iter().any(|a| a.id == snap.account_id))
        {
            self.last_snapshot = None;
        }
        if self
            .syncing
            .as_ref()
            .is_some_and(|sync| !self.accounts.iter().any(|a| a.id == sync.account_id))
        {
            self.syncing = None;
            self.in_ad_break = false;
            self.pending_ad_resync = false;
        }
    }

    pub fn dispatch(&mut self, name: &str, data: &Value, now_ms: i64) {
        match name {
            "READY" => self.replace_accounts(&data["connected_accounts"]),
            "CONNECTION_OPEN" => self.replace_accounts(&data["connectedAccounts"]),
            "USER_CONNECTIONS_UPDATE" if data["local"] == true && data["accounts"].is_array() => {
                self.replace_accounts(&data["accounts"]);
            }
            "USER_CONNECTION_UPDATE" if data["platformType"] == "spotify" => {
                if let Some(account) = self.accounts.iter_mut().find(|a| data["id"] == a.id)
                    && let Some(show) = data["showActivity"].as_bool()
                {
                    account.show_activity = show;
                }
            }
            "SPOTIFY_SET_PROTOCOL_REGISTERED" => {
                self.protocol_registered = data["isRegistered"].as_bool().unwrap_or(false);
            }
            "SPOTIFY_ACCOUNT_ACCESS_TOKEN" => {
                // Only the fact of an accepted credential crosses into the UI store.
                if let Some(account) = data["accountId"].as_str()
                    && self.accounts.iter().any(|a| a.id == account)
                    && !self
                        .sockets
                        .iter()
                        .any(|socket| socket.account_id == account)
                {
                    self.sockets.push(Socket {
                        account_id: account.into(),
                        connected: true,
                        ..Socket::default()
                    });
                }
            }
            "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE" => {
                if let Some(account) = data["accountId"].as_str() {
                    self.cleanup_removed_account(account);
                }
            }
            "SPOTIFY_PROFILE_UPDATE" => {
                if let Some(socket) = self
                    .sockets
                    .iter_mut()
                    .find(|s| data["accountId"] == s.account_id)
                {
                    socket.premium = data["isPremium"].as_bool();
                }
            }
            "SPOTIFY_SET_DEVICES" => {
                if let Some(socket) = self
                    .sockets
                    .iter_mut()
                    .find(|s| data["accountId"] == s.account_id)
                {
                    socket.devices = data["devices"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Device::from_value)
                        .collect();
                }
            }
            "SPOTIFY_SET_ACTIVE_DEVICE" => {
                if let Some(socket) = self
                    .sockets
                    .iter_mut()
                    .find(|s| data["accountId"] == s.account_id)
                {
                    for device in &mut socket.devices {
                        device.active = data["deviceId"] == device.id;
                    }
                }
            }
            "SPOTIFY_PLAYER_PLAY" => {
                self.last_played_track = data["id"].as_str().map(str::to_owned)
            }
            "SPOTIFY_PLAYER_STATE" => {
                let effective_now = data["capturedAtMs"].as_i64().unwrap_or(now_ms);
                self.player_state(data, effective_now);
            }
            _ => {}
        }
    }

    /// `shouldShowActivity` of module 655116: a track plays, its account has "Display Spotify as your status" on,
    /// and the account is not idle (`IdleStore.isIdle`, ten minutes without input).
    pub fn should_show_activity(&self, idle: bool) -> bool {
        self.player().is_some_and(|player| {
            self.accounts
                .iter()
                .any(|account| account.id == player.account_id && account.show_activity)
        }) && !idle
    }

    /// `getActivity` of module 655116 as `LocalActivityStore` lists it (`{type: LISTENING, ...}`, module 491009 `B`).
    pub fn activity(&self, me: Id) -> Option<Value> {
        let player = self.player()?;
        let track = &player.track;
        let artists = &track.artists[..track.artists.len().min(5)];
        let mut assets = serde_json::Map::new();
        if let Some(image) = track
            .album_image_url
            .as_deref()
            .and_then(|url| url.split(IMAGE_PREFIX).nth(1))
            .filter(|key| !key.is_empty())
        {
            assets.insert("large_image".into(), json!(format!("spotify:{image}")));
        }
        if track.album_type != "single" {
            assets.insert("large_text".into(), json!(track.album_name));
        }
        let party = self
            .syncing
            .as_ref()
            .map(|sync| sync.party_id.clone())
            .unwrap_or_else(|| format!("{PARTY_PREFIX}{me}"));
        let mut activity = json!({
            "type": 2,
            "name": "Spotify",
            "assets": assets,
            "details": truncate_details(&track.name),
        });
        if !artists.is_empty() {
            let state: Vec<String> = artists
                .iter()
                .map(|(_, name)| name.replace(';', ""))
                .collect();
            activity["state"] = json!(state.join("; "));
        }
        activity["timestamps"] = json!({
            "start": player.start_time,
            "end": player.start_time + track.duration,
        });
        activity["party"] = json!({ "id": party });
        if !track.is_local {
            activity["sync_id"] = json!(track.id);
            activity["flags"] = json!(ACTIVITY_FLAGS);
            let mut metadata = serde_json::Map::new();
            if let Some(context) = &player.context_uri {
                metadata.insert("context_uri".into(), json!(context));
            }
            metadata.insert("album_id".into(), json!(track.album_id));
            metadata.insert(
                "artist_ids".into(),
                json!(artists.iter().map(|(id, _)| id).collect::<Vec<_>>()),
            );
            metadata.insert("type".into(), json!(track.kind));
            metadata.insert("button_urls".into(), json!([]));
            activity["metadata"] = Value::Object(metadata);
        }
        Some(activity)
    }

    /// When the player state is next due to be cleared (`W`, the track's end plus five seconds), if a track plays.
    pub fn track_end_ms(&self) -> Option<i64> {
        self.track_end.as_ref().map(|(_, at)| *at)
    }

    /// When a `UserDiverged` or `AwaitingNextTrack` deadline is next due.
    pub fn listen_along_stop_ms(&self) -> Option<i64> {
        match &self.syncing.as_ref()?.phase {
            SyncPhase::UserDiverged { until_ms } | SyncPhase::AwaitingNextTrack { until_ms } => {
                Some(*until_ms)
            }
            _ => None,
        }
    }

    /// When the delayed local pause for `HostPaused` is due: `HOST_PAUSE_MIDTRACK_DELAY_MS` after the host's
    /// activity went away mid-track, `HOST_PAUSE_DELAY_MS` around the host's track end (or without a known end),
    /// where the activity briefly disappears between tracks.
    pub fn host_pause_ms(&self) -> Option<i64> {
        let sync = self.syncing.as_ref()?;
        match &sync.phase {
            SyncPhase::HostPaused {
                since_ms,
                paused_locally: false,
                ..
            } => {
                let mid_track = sync.host_end_ms.is_some()
                    && Self::near_host_track_end(sync, *since_ms).is_none();
                let delay = if mid_track {
                    HOST_PAUSE_MIDTRACK_DELAY_MS
                } else {
                    HOST_PAUSE_DELAY_MS
                };
                Some(since_ms.saturating_add(delay))
            }
            _ => None,
        }
    }

    /// Fires the 3-second delayed local pause after the host pauses, marking `paused_locally = true`
    /// so the resulting `!is_playing` echo never triggers `UserDiverged`.
    pub fn trigger_host_pause(&mut self, now_ms: i64) -> Option<String> {
        let due = self.host_pause_ms()?;
        if now_ms < due {
            return None;
        }
        let (account_id, track_id) = {
            let sync = self.syncing.as_mut()?;
            if let SyncPhase::HostPaused { paused_locally, .. } = &mut sync.phase {
                *paused_locally = true;
            }
            (sync.account_id.clone(), sync.track_id.clone())
        };
        // A player that stopped at the end of the shared track keeps its `players` entry (the stopped frame is a
        // handoff), so the latest snapshot decides: pausing a stopped player is refused by Spotify.
        let still_playing = self
            .last_snapshot
            .as_ref()
            .filter(|snap| snap.account_id == account_id)
            .is_none_or(|snap| {
                snap.is_playing
                    && !snap.is_ad
                    && snap
                        .track
                        .as_ref()
                        .is_some_and(|track| track.matches_id(&track_id))
            });
        (still_playing
            && self
                .players
                .iter()
                .any(|player| player.account_id == account_id && player.matches_track(&track_id)))
        .then_some(account_id)
    }

    /// `W` fired: the track should have ended and no new state came, so the player is cleared (`Z`). True when it
    /// was due.
    pub fn expire_track(&mut self, now_ms: i64) -> bool {
        let Some((account, at)) = self.track_end.clone() else {
            return false;
        };
        if now_ms < at {
            return false;
        }
        self.track_end = None;
        self.player_state(&player_event(&account, &Value::Null), now_ms);
        true
    }

    /// Expires `UserDiverged` (stopping Listen Along **without** wiping the listener's own playing track)
    /// or `AwaitingNextTrack` (transitioning to `UserDiverged` if listener is on another track, else `HostPaused`).
    pub fn expire_listen_along_action(&mut self, now_ms: i64) -> Option<StopAction> {
        let phase = self.syncing.as_ref()?.phase.clone();
        match phase {
            SyncPhase::UserDiverged { until_ms } => {
                if now_ms < until_ms {
                    return None;
                }
                // Intentionally keep `self.players` and `self.last_snapshot` intact so the listener's
                // own playing or paused track is never erased when Listen Along ends.
                self.stop_sync_with_restore()
            }
            SyncPhase::AwaitingNextTrack { until_ms } => {
                if now_ms < until_ms {
                    return None;
                }
                let sync_account = self.syncing.as_ref()?.account_id.clone();
                let sync_track = self.syncing.as_ref()?.track_id.clone();
                let playing_other = self.players.iter().any(|player| {
                    player.account_id == sync_account && !player.matches_track(&sync_track)
                });
                if let Some(sync) = self.syncing.as_mut() {
                    sync.phase = if playing_other {
                        SyncPhase::UserDiverged {
                            until_ms: now_ms.saturating_add(LISTEN_ALONG_STOP_MS),
                        }
                    } else {
                        SyncPhase::HostPaused {
                            since_ms: now_ms,
                            offline: false,
                            paused_locally: false,
                        }
                    };
                }
                None
            }
            _ => None,
        }
    }

    /// Convenience wrapper around [`Self::expire_listen_along_action`] returning `Some(pause_account)` when due.
    pub fn expire_listen_along(&mut self, now_ms: i64) -> Option<Option<String>> {
        self.expire_listen_along_action(now_ms)
            .map(|action| action.pause_account)
    }

    fn near_host_track_end(sync: &SyncingWith, now_ms: i64) -> Option<i64> {
        let end = sync.host_end_ms?;
        let window_start = end.saturating_sub(TRACK_END_LEAD_MS);
        let window_end = end.saturating_add(TRACK_END_TAIL_MS);
        (now_ms >= window_start && now_ms <= window_end).then_some(window_end)
    }

    fn player_state(&mut self, data: &Value, now_ms: i64) {
        let Some(account) = data["accountId"].as_str() else {
            return;
        };
        if !self.accounts.iter().any(|a| a.id == account) {
            return;
        }
        if let Some(device) = Device::from_value(&data["device"])
            && let Some(socket) = self.sockets.iter_mut().find(|s| s.account_id == account)
        {
            let selected = device.id.clone();
            if let Some(existing) = socket.devices.iter_mut().find(|d| d.id == selected) {
                *existing = device;
            } else {
                socket.devices.push(device);
            }
            for device in &mut socket.devices {
                let is_selected = device.id == selected;
                device.active = is_selected;
                device.server_active = is_selected;
            }
        }
        let is_ad = data["playingType"].as_str() == Some("ad");
        let previous = self
            .players
            .iter()
            .position(|player| player.account_id == account);
        let position = data["position"].as_i64().unwrap_or(0);
        let playing = data["isPlaying"] == true;
        let syncing_this_account = self
            .syncing
            .as_ref()
            .is_some_and(|sync| sync.account_id == account);

        if syncing_this_account {
            if is_ad {
                self.in_ad_break = true;
            } else if self.in_ad_break {
                self.in_ad_break = false;
                self.pending_ad_resync = true;
            }
        }

        let raw_track = Track::from_value(&data["track"]);
        if let Some(ref raw) = raw_track {
            let repeat_state = data["actualRepeat"]
                .as_str()
                .filter(|s| matches!(*s, "off" | "track" | "context"))
                .unwrap_or_else(|| {
                    if data["repeat"] == true {
                        "context"
                    } else {
                        "off"
                    }
                })
                .to_owned();
            self.last_snapshot = Some(PlayerSnapshot {
                account_id: account.to_owned(),
                device_id: data["device"]["id"].as_str().map(str::to_owned),
                track: Some(raw.clone()),
                is_playing: playing,
                is_ad,
                position_ms: position.max(0),
                updated_at_ms: now_ms,
                repeat_state,
                shuffle: data["shuffle"].as_bool().unwrap_or(false),
                volume_percent: data["volumePercent"].as_u64().unwrap_or(100).min(100) as u8,
            });
        } else if is_ad {
            self.last_snapshot = Some(PlayerSnapshot {
                account_id: account.to_owned(),
                device_id: data["device"]["id"].as_str().map(str::to_owned),
                track: None,
                is_playing: playing,
                is_ad: true,
                position_ms: position.max(0),
                updated_at_ms: now_ms,
                repeat_state: data["actualRepeat"].as_str().unwrap_or("off").to_owned(),
                shuffle: data["shuffle"].as_bool().unwrap_or(false),
                volume_percent: data["volumePercent"].as_u64().unwrap_or(100).min(100) as u8,
            });
        } else if self
            .last_snapshot
            .as_ref()
            .is_some_and(|s| s.account_id == account)
        {
            self.last_snapshot = None;
        }

        // A paused player has no track (`o ? … : u = null`): the activity goes at once, there is no pause grace.
        let track = raw_track.filter(|_| playing && !is_ad);
        // A device's zero-position stopped snapshot during handoff does not erase listen-along state (`N`).
        let handoff = !is_ad
            && !data["device"].is_null()
            && self.syncing.is_some()
            && position == 0
            && !playing;
        // `W`: restarted for every playing track, stopped otherwise.
        self.track_end = match &track {
            Some(track) if !handoff => Some((
                account.to_owned(),
                now_ms + track.duration - position + TRACK_END_GRACE_MS,
            )),
            _ => None,
        };

        // Update Listen Along state machine phase from local player observations.
        if let Some(sync) = self.syncing.as_mut()
            && sync.account_id == account
            && !is_ad
        {
            let on_target_playing = track.as_ref().is_some_and(|t| t.matches_id(&sync.track_id));
            let off_track = track
                .as_ref()
                .is_some_and(|t| !t.matches_id(&sync.track_id));
            let stale_prev_track = sync.settle_until_ms.is_some_and(|until| now_ms < until)
                && track.as_ref().is_some_and(|t| {
                    sync.prev_track_id
                        .as_deref()
                        .is_some_and(|prev| prev != sync.track_id && t.matches_id(prev))
                });
            let near_end_until = Self::near_host_track_end(sync, now_ms);
            let stopped_or_lost = (!playing && position > 0) || data["device"].is_null();

            if on_target_playing {
                if matches!(
                    sync.phase,
                    SyncPhase::Starting { .. }
                        | SyncPhase::UserDiverged { .. }
                        | SyncPhase::AwaitingNextTrack { .. }
                        | SyncPhase::Reconnecting { .. }
                ) {
                    sync.phase = SyncPhase::Synced;
                }
            } else if sync.is_starting(now_ms) || stale_prev_track {
                // Ignore previous-track and stopped dealer frames while a play/switch command settles.
            } else if matches!(sync.phase, SyncPhase::HostLocalFile) {
                // Host is playing a local file; do not punish listener while waiting for next cloud track.
            } else if let SyncPhase::HostPaused {
                paused_locally: true,
                ..
            } = sync.phase
            {
                // Our own local pause echo is immune to `UserDiverged`; only starting another track diverges.
                if off_track {
                    sync.phase = SyncPhase::UserDiverged {
                        until_ms: now_ms.saturating_add(LISTEN_ALONG_STOP_MS),
                    };
                }
            } else if let Some(until_ms) = near_end_until
                && (handoff || off_track || !playing)
            {
                // Near `host_end_ms`: tolerate end-of-track stop and Spotify Autoplay instead of killing sync.
                sync.phase = SyncPhase::AwaitingNextTrack { until_ms };
            } else if matches!(sync.phase, SyncPhase::AwaitingNextTrack { until_ms } if now_ms < until_ms)
                && (handoff || off_track || !playing)
            {
                // Remain in `AwaitingNextTrack` until deadline expires or host sends next track.
            } else if stopped_or_lost || off_track {
                if !matches!(sync.phase, SyncPhase::UserDiverged { .. }) {
                    sync.phase = SyncPhase::UserDiverged {
                        until_ms: now_ms.saturating_add(LISTEN_ALONG_STOP_MS),
                    };
                }
            } else if !handoff && matches!(sync.phase, SyncPhase::UserDiverged { .. }) {
                sync.phase = SyncPhase::Synced;
            }
        }

        if handoff {
            return;
        }
        let Some(track) = track else {
            if let Some(index) = previous {
                self.players.remove(index);
            }
            return;
        };
        let proposed = now_ms.saturating_sub(position);
        // Only carry forward `previous.start_time` when the same track continues playing.
        let start_time = previous
            .filter(|&index| self.players[index].track_id == track.id)
            .map(|index| self.players[index].start_time)
            .filter(|old| proposed.abs_diff(*old) as i64 <= START_JITTER_MS)
            .unwrap_or(proposed);
        let player = Player {
            account_id: account.into(),
            track_id: track.id.clone(),
            start_time,
            repeat: data["repeat"].as_bool().unwrap_or(false),
            track,
            context_uri: data["context"]["uri"].as_str().map(str::to_owned),
        };
        if let Some(index) = previous {
            self.players[index] = player;
        } else {
            if !self.player_order.iter().any(|known| known == account) {
                self.player_order.push(account.into());
            }
            self.players.push(player);
            self.players.sort_by_key(|player| {
                self.player_order
                    .iter()
                    .position(|a| a == &player.account_id)
            });
        }
    }

    /// `ACTIVITY_PLAY` needs metadata; opening a track URL is a separate operation.
    pub fn plan_play(&self, activity: &Value, metadata: &Value) -> Option<Play> {
        if !metadata.is_object() {
            return None;
        }
        let mut play = self.plan(activity, metadata, 0)?;
        play.context_uri = metadata["context_uri"].as_str().map(str::to_owned);
        Some(play)
    }

    fn plan(&self, activity: &Value, metadata: &Value, position_ms: i64) -> Option<Play> {
        let (account, device) = self.active_device()?;
        let party = activity["party"]["id"].as_str()?;
        if !party.starts_with(PARTY_PREFIX) {
            return None;
        }
        let track_id = activity["sync_id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())?;
        let resource = match metadata.get("type").filter(|value| !value.is_null()) {
            Some(value) => Resource::parse(value.as_str()?)?,
            None => Resource::Track,
        };
        Some(Play {
            account_id: account.into(),
            device_id: device.id.clone(),
            track_id: track_id.into(),
            resource,
            position_ms: position_ms.max(0),
            context_uri: None,
            repeat: None,
            host_start_ms: None,
            host_end_ms: None,
            host_ahead_bias_ms: 0,
            generation: 0,
            allow_episode_fallback: false,
            device_needs_activate: !device.server_active,
        })
    }

    fn next_gen(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        self.next_generation
    }

    /// Starts (or updates) a Listen Along session against `user`'s Spotify `activity`.
    pub fn start_sync(&mut self, user: Id, activity: &Value, now_ms: i64) -> Option<Play> {
        self.start_sync_with_metadata(user, activity, &activity["metadata"], None, now_ms)
    }

    /// Starts (or updates) a Listen Along session with explicit resolved `metadata` and optional `host_guild_id`.
    pub fn start_sync_with_metadata(
        &mut self,
        user: Id,
        activity: &Value,
        metadata: &Value,
        host_guild_id: Option<Id>,
        now_ms: i64,
    ) -> Option<Play> {
        let party_id = activity["party"]["id"]
            .as_str()
            .filter(|p| p.starts_with(PARTY_PREFIX))?
            .to_owned();
        let host_start_ms = parse_timestamp(&activity["timestamps"]["start"]).unwrap_or(now_ms);
        let host_end_ms =
            parse_timestamp(&activity["timestamps"]["end"]).filter(|&end| end > host_start_ms);
        let duration_ms = host_end_ms.map(|end| end.saturating_sub(host_start_ms));

        let existing = self.syncing.clone();
        let same_session = existing.as_ref().is_some_and(|prev| prev.user_id == user);
        let host_ahead_bias_ms = if same_session {
            existing.as_ref().map_or(0, |prev| prev.host_ahead_bias_ms)
        } else {
            0
        };
        let target_pos = clamp_position(
            now_ms
                .saturating_sub(host_start_ms)
                .saturating_add(host_ahead_bias_ms),
            duration_ms,
        );

        let effective_meta =
            if metadata.is_object() && metadata.get("type").is_some_and(|v| !v.is_null()) {
                metadata
            } else {
                &activity["metadata"]
            };
        let mut play = self.plan(activity, effective_meta, target_pos)?;
        let missing_type = effective_meta
            .get("type")
            .is_none_or(|value| value.is_null());
        play.allow_episode_fallback = missing_type
            && activity["state"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty());

        let same_account_session = existing
            .as_ref()
            .is_some_and(|prev| prev.account_id == play.account_id);
        let prior_repeat = if same_account_session {
            // Preserve the listener's original repeat state across host track changes.
            existing.as_ref().and_then(|prev| prev.prior_repeat.clone())
        } else if let Some(snap) = self
            .last_snapshot
            .as_ref()
            .filter(|snap| snap.account_id == play.account_id)
        {
            if snap.repeat_state != "off" {
                play.repeat = Some(false);
                Some(snap.repeat_state.clone())
            } else {
                None
            }
        } else {
            if !self
                .players
                .iter()
                .any(|player| player.account_id == play.account_id && !player.repeat)
            {
                play.repeat = Some(false);
            }
            None
        };
        if same_account_session
            && !self
                .players
                .iter()
                .any(|player| player.account_id == play.account_id && !player.repeat)
            && self
                .last_snapshot
                .as_ref()
                .is_none_or(|snap| snap.account_id != play.account_id || snap.repeat_state != "off")
        {
            play.repeat = Some(false);
        }

        let generation = self.next_gen();
        play.host_start_ms = Some(host_start_ms);
        play.host_end_ms = host_end_ms;
        play.host_ahead_bias_ms = host_ahead_bias_ms;
        play.generation = generation;

        let prev_track_id = existing
            .as_ref()
            .map(|prev| {
                // A track taken over while no device was active is not the one still on the player.
                if prev.track_id == play.track_id {
                    prev.prev_track_id
                        .clone()
                        .unwrap_or_else(|| prev.track_id.clone())
                } else {
                    prev.track_id.clone()
                }
            })
            .or_else(|| {
                self.players
                    .iter()
                    .find(|p| p.account_id == play.account_id)
                    .map(|p| p.track_id.clone())
            });
        let kept_guild = host_guild_id.or_else(|| {
            same_session
                .then(|| existing.as_ref().and_then(|prev| prev.host_guild_id))
                .flatten()
        });

        self.in_ad_break = false;
        self.pending_ad_resync = false;
        self.syncing = Some(SyncingWith {
            user_id: user,
            account_id: play.account_id.clone(),
            party_id,
            track_id: play.track_id.clone(),
            resource: play.resource,
            start_time: host_start_ms,
            host_start_ms,
            host_end_ms,
            track_name: activity["details"].as_str().unwrap_or_default().to_owned(),
            artist_text: format_artist_text(activity),
            host_guild_id: kept_guild,
            prior_repeat,
            generation,
            phase: SyncPhase::Starting {
                generation,
                deadline_ms: now_ms.saturating_add(STARTING_TIMEOUT_MS),
            },
            last_drift_ms: None,
            auto_seeks_on_track: 0,
            last_auto_seek_ms: None,
            host_ahead_bias_ms,
            prev_track_id,
            settle_until_ms: None,
            device_lost: false,
            command_until_ms: Some(now_ms.saturating_add(STARTING_TIMEOUT_MS)),
        });
        Some(play)
    }

    /// Stops Listen Along, returning the account to pause (only if still playing the shared track)
    /// and the prior repeat mode to restore (only if we changed it and the user stayed on the shared track).
    pub fn stop_sync_with_restore(&mut self) -> Option<StopAction> {
        let sync = self.syncing.take()?;
        self.in_ad_break = false;
        self.pending_ad_resync = false;
        let active_account = self.active_device().map(|(account, _)| account.to_owned());
        let on_shared_player = active_account.as_deref().is_some_and(|account| {
            self.players
                .iter()
                .any(|p| p.account_id == account && p.matches_track(&sync.track_id))
        });
        let on_shared_snapshot = self.last_snapshot.as_ref().is_some_and(|snap| {
            snap.account_id == sync.account_id
                && snap
                    .track
                    .as_ref()
                    .is_some_and(|track| track.matches_id(&sync.track_id))
        });
        let pause_account = on_shared_player.then_some(active_account).flatten();
        let restore_repeat = if on_shared_player || on_shared_snapshot {
            sync.prior_repeat
                .filter(|state| state != "off")
                .map(|state| (sync.account_id, state))
        } else {
            None
        };
        Some(StopAction {
            pause_account,
            restore_repeat,
            host_guild_id: sync.host_guild_id,
            host_user_id: sync.user_id,
        })
    }

    /// Only pause if the active player still has the track we started together (655116 `es`).
    pub fn stop_sync(&mut self) -> Option<String> {
        self.stop_sync_with_restore()
            .and_then(|action| action.pause_account)
    }

    /// Builds an immediate Re-sync action (bypassing drift cooldown and seek budget).
    pub fn prepare_resync(&mut self, now_ms: i64) -> Option<SyncStep> {
        let sync = self.syncing.as_ref()?.clone();
        if matches!(sync.phase, SyncPhase::HostLocalFile) || sync.track_id.is_empty() {
            return None;
        }
        let (account, device) = self.active_device()?;
        let account_id = account.to_owned();
        let device_id = device.id.clone();
        let device_needs_activate = !device.server_active;
        let pos = clamp_position(
            now_ms
                .saturating_sub(sync.host_start_ms)
                .saturating_add(sync.host_ahead_bias_ms),
            sync.duration_ms(),
        );
        let already_playing = self
            .players
            .iter()
            .any(|p| p.account_id == account_id && p.matches_track(&sync.track_id));
        if already_playing {
            let generation = self.next_gen();
            if let Some(cur) = self.syncing.as_mut() {
                cur.generation = generation;
                cur.account_id = account_id.clone();
                cur.auto_seeks_on_track = 0;
                cur.last_auto_seek_ms = Some(now_ms);
                cur.command_until_ms = Some(now_ms.saturating_add(STARTING_TIMEOUT_MS));
                cur.phase = SyncPhase::Starting {
                    generation,
                    deadline_ms: now_ms.saturating_add(STARTING_TIMEOUT_MS),
                };
            }
            return Some(SyncStep::Seek(SeekPlan {
                account_id,
                device_id,
                track_id: sync.track_id,
                position_ms: pos,
                host_start_ms: sync.host_start_ms,
                host_end_ms: sync.host_end_ms,
                host_ahead_bias_ms: sync.host_ahead_bias_ms,
                generation,
            }));
        }
        let generation = self.next_gen();
        if let Some(cur) = self.syncing.as_mut() {
            cur.generation = generation;
            cur.account_id = account_id.clone();
            cur.auto_seeks_on_track = 0;
            cur.last_auto_seek_ms = None;
            cur.command_until_ms = Some(now_ms.saturating_add(STARTING_TIMEOUT_MS));
            cur.phase = SyncPhase::Starting {
                generation,
                deadline_ms: now_ms.saturating_add(STARTING_TIMEOUT_MS),
            };
        }
        Some(SyncStep::Replay(Play {
            account_id,
            device_id,
            track_id: sync.track_id,
            resource: sync.resource,
            position_ms: pos,
            context_uri: None,
            repeat: None,
            host_start_ms: Some(sync.host_start_ms),
            host_end_ms: sync.host_end_ms,
            host_ahead_bias_ms: sync.host_ahead_bias_ms,
            generation,
            allow_episode_fallback: sync.artist_text.is_empty(),
            device_needs_activate,
        }))
    }

    /// Evaluates drift between `listener_pos_ms` and expected host position at `now_ms`.
    pub fn evaluate_drift(&mut self, listener_pos_ms: i64, now_ms: i64) -> DriftAction {
        if self.in_ad_break {
            return DriftAction::None;
        }
        let Some(sync) = self.syncing.as_ref().cloned() else {
            return DriftAction::None;
        };
        if !matches!(sync.phase, SyncPhase::Synced | SyncPhase::Drifted { .. })
            || sync.command_until_ms.is_some_and(|until| now_ms < until)
        {
            return DriftAction::None;
        }
        let playing_target = self
            .players
            .iter()
            .any(|p| p.account_id == sync.account_id && p.matches_track(&sync.track_id));
        if !playing_target {
            return DriftAction::None;
        }
        if let Some(end_ms) = sync.host_end_ms {
            let remaining = end_ms.saturating_sub(now_ms);
            if remaining <= TRACK_END_LEAD_MS {
                if let Some(cur) = self.syncing.as_mut() {
                    cur.phase = SyncPhase::AwaitingNextTrack {
                        until_ms: end_ms.saturating_add(TRACK_END_TAIL_MS),
                    };
                }
                return DriftAction::None;
            }
        }
        let host_pos_ms = now_ms
            .saturating_sub(sync.host_start_ms)
            .saturating_add(sync.host_ahead_bias_ms);
        let drift_ms = listener_pos_ms.saturating_sub(host_pos_ms);
        let abs = drift_ms.abs();
        if let Some(cur) = self.syncing.as_mut() {
            cur.last_drift_ms = Some(drift_ms);
        }
        if abs <= DRIFT_DEADBAND_MS {
            if let Some(cur) = self.syncing.as_mut() {
                cur.phase = SyncPhase::Synced;
            }
            return DriftAction::Synced { drift_ms };
        }
        if abs > DRIFT_AUTO_SEEK_MAX_MS {
            if let Some(cur) = self.syncing.as_mut() {
                cur.phase = SyncPhase::Drifted { drift_ms };
            }
            return DriftAction::Drifted { drift_ms };
        }
        let cooldown_ok = sync
            .last_auto_seek_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= DRIFT_COOLDOWN_MS);
        let budget_ok =
            sync.auto_seeks_on_track < MAX_AUTO_SEEKS_PER_TRACK || abs > DRIFT_LARGE_AUTO_SEEK_MS;
        let remaining_ok = sync
            .host_end_ms
            .is_none_or(|end| end.saturating_sub(now_ms) > DRIFT_MIN_REMAINING_MS);
        if cooldown_ok
            && budget_ok
            && remaining_ok
            && let Some((account, device)) = self.active_device()
        {
            let account_id = account.to_owned();
            let device_id = device.id.clone();
            let position_ms = clamp_position(host_pos_ms, sync.duration_ms());
            if let Some(cur) = self.syncing.as_mut() {
                cur.auto_seeks_on_track = cur.auto_seeks_on_track.saturating_add(1);
                cur.last_auto_seek_ms = Some(now_ms);
                cur.command_until_ms = Some(now_ms.saturating_add(STARTING_TIMEOUT_MS));
                cur.phase = SyncPhase::Synced;
            }
            return DriftAction::Seek(SeekPlan {
                account_id,
                device_id,
                track_id: sync.track_id,
                position_ms,
                host_start_ms: sync.host_start_ms,
                host_end_ms: sync.host_end_ms,
                host_ahead_bias_ms: sync.host_ahead_bias_ms,
                generation: sync.generation,
            });
        }
        DriftAction::None
    }

    /// Plays the host's current track (`ea` of module 655116). Without an active device the session still
    /// takes the host's track and waits in `Reconnecting` until a device is back; a track that cannot be played
    /// at all is held like a local file until the host moves on.
    fn follow_host(
        &mut self,
        user: Id,
        activity: &Value,
        host_guild_id: Option<Id>,
        now_ms: i64,
    ) -> SyncStep {
        if let Some(play) = self.start_sync_with_metadata(
            user,
            activity,
            &activity["metadata"],
            host_guild_id,
            now_ms,
        ) {
            return SyncStep::Replay(play);
        }
        let no_device = self.active_device().is_none();
        let Some(cur) = self.syncing.as_mut() else {
            return SyncStep::Nothing;
        };
        if let Some(track) = activity["sync_id"]
            .as_str()
            .filter(|track| !track.trim().is_empty())
            && track != cur.track_id
        {
            cur.prev_track_id = Some(std::mem::replace(&mut cur.track_id, track.to_owned()));
            cur.auto_seeks_on_track = 0;
            cur.last_auto_seek_ms = None;
            cur.last_drift_ms = None;
        }
        if let Some(start) = parse_timestamp(&activity["timestamps"]["start"]) {
            cur.start_time = start;
            cur.host_start_ms = start;
            cur.host_end_ms =
                parse_timestamp(&activity["timestamps"]["end"]).filter(|&end| end > start);
        }
        if let Some(resource) = activity["metadata"]["type"]
            .as_str()
            .and_then(Resource::parse)
        {
            cur.resource = resource;
        }
        cur.track_name = activity["details"].as_str().unwrap_or_default().to_owned();
        cur.artist_text = format_artist_text(activity);
        if host_guild_id.is_some() {
            cur.host_guild_id = host_guild_id;
        }
        cur.device_lost = no_device;
        cur.phase = if no_device {
            SyncPhase::Reconnecting {
                reason: SyncIssue::DeviceUnavailable,
                retry_at_ms: None,
            }
        } else {
            SyncPhase::HostLocalFile
        };
        SyncStep::HostBack
    }

    fn apply_host_activity(
        &mut self,
        activity: Option<&Value>,
        scope_guild: Option<Id>,
        offline: bool,
        now_ms: i64,
    ) -> SyncStep {
        let Some(sync) = self.syncing.clone() else {
            return SyncStep::Nothing;
        };
        let Some(activity) = activity else {
            if let Some(cur) = self.syncing.as_mut() {
                if let SyncPhase::HostPaused {
                    offline: prev_offline,
                    ..
                } = &mut cur.phase
                {
                    *prev_offline = offline;
                    return SyncStep::Nothing;
                }
                cur.phase = SyncPhase::HostPaused {
                    since_ms: now_ms,
                    offline,
                    paused_locally: false,
                };
            }
            return SyncStep::HostGone { offline };
        };
        if let Some(party) = activity["party"]["id"].as_str()
            && party != sync.party_id
            && let Some(cur) = self.syncing.as_mut()
        {
            cur.party_id = party.to_owned();
        }
        if scope_guild.is_some()
            && let Some(cur) = self.syncing.as_mut()
        {
            cur.host_guild_id = scope_guild;
        }
        if is_local_spotify_activity(activity) {
            if let Some(cur) = self.syncing.as_mut() {
                cur.phase = SyncPhase::HostLocalFile;
                cur.track_name = activity["details"].as_str().unwrap_or_default().to_owned();
                cur.artist_text = format_artist_text(activity);
            }
            return SyncStep::HostLocalFile;
        }
        let new_track = activity["sync_id"].as_str().unwrap_or_default();
        let new_start = parse_timestamp(&activity["timestamps"]["start"]);
        let new_end = parse_timestamp(&activity["timestamps"]["end"]);
        let track_moved = !new_track.is_empty() && new_track != sync.track_id;
        let was_local = matches!(sync.phase, SyncPhase::HostLocalFile);
        let was_paused_locally = sync.is_host_paused_locally();
        let was_reconnecting = matches!(sync.phase, SyncPhase::Reconnecting { .. });
        let listener_playing_same = self
            .players
            .iter()
            .any(|p| p.account_id == sync.account_id && p.matches_track(&sync.track_id));

        if track_moved || was_local {
            return self.follow_host(
                sync.user_id,
                activity,
                scope_guild.or(sync.host_guild_id),
                now_ms,
            );
        }

        if was_paused_locally || (was_reconnecting && !listener_playing_same) {
            return self.follow_host(
                sync.user_id,
                activity,
                scope_guild.or(sync.host_guild_id),
                now_ms,
            );
        }

        // Same track: check for a genuine host seek (>= 750ms) vs minor presence timestamp jitter.
        if let Some(start) = new_start {
            let delta = start.abs_diff(sync.host_start_ms) as i64;
            if delta >= SAME_TRACK_SEEK_JITTER_MS {
                let effective_end = new_end.filter(|&end| end > start).or(sync.host_end_ms);
                if listener_playing_same && let Some((account, device)) = self.active_device() {
                    let account_id = account.to_owned();
                    let device_id = device.id.clone();
                    let duration = effective_end
                        .map(|end| end.saturating_sub(start))
                        .filter(|dur| *dur > 0);
                    let pos = clamp_position(
                        now_ms
                            .saturating_sub(start)
                            .saturating_add(sync.host_ahead_bias_ms),
                        duration,
                    );
                    let generation = self.next_gen();
                    if let Some(cur) = self.syncing.as_mut() {
                        cur.start_time = start;
                        cur.host_start_ms = start;
                        cur.host_end_ms = effective_end;
                        cur.generation = generation;
                        cur.last_auto_seek_ms = Some(now_ms);
                        cur.command_until_ms = Some(now_ms.saturating_add(STARTING_TIMEOUT_MS));
                        cur.phase = SyncPhase::Starting {
                            generation,
                            deadline_ms: now_ms.saturating_add(STARTING_TIMEOUT_MS),
                        };
                    }
                    return SyncStep::Seek(SeekPlan {
                        account_id,
                        device_id,
                        track_id: sync.track_id,
                        position_ms: pos,
                        host_start_ms: start,
                        host_end_ms: effective_end,
                        host_ahead_bias_ms: sync.host_ahead_bias_ms,
                        generation,
                    });
                }
                return self.follow_host(
                    sync.user_id,
                    activity,
                    scope_guild.or(sync.host_guild_id),
                    now_ms,
                );
            }
        }

        if let Some(cur) = self.syncing.as_mut() {
            if let Some(details) = activity["details"].as_str()
                && !details.is_empty()
            {
                cur.track_name = details.to_owned();
            }
            let artists = format_artist_text(activity);
            if !artists.is_empty() {
                cur.artist_text = artists;
            }
            if matches!(
                cur.phase,
                SyncPhase::HostPaused { .. } | SyncPhase::Reconnecting { .. }
            ) {
                cur.phase = SyncPhase::Synced;
            }
        }
        SyncStep::HostBack
    }

    /// Evaluates the listened-to host's merged presence across all `PresenceStore` scopes so
    /// per-guild `activity_restricted_guild_ids` updates never falsely fire `HostPaused`.
    pub fn evaluate_host_presence(&mut self, presence: &PresenceStore, now_ms: i64) -> SyncStep {
        let Some(host_id) = self.syncing.as_ref().map(|sync| sync.user_id) else {
            return SyncStep::Nothing;
        };
        let offline = presence.is_user_offline(host_id);
        let found = presence
            .spotify_activity_merged(host_id)
            .map(|(scope, act)| (scope, act.clone()));
        match found {
            Some((scope, activity)) => {
                self.apply_host_activity(Some(&activity), scope, false, now_ms)
            }
            None => self.apply_host_activity(None, None, offline, now_ms),
        }
    }

    /// A `PRESENCE_UPDATE` while listening along. Ignores partial updates that omit `activities`
    /// unless the host went offline/invisible.
    pub fn presence_step(&mut self, event: &Value, now_ms: i64) -> SyncStep {
        let Some(sync) = self.syncing.as_ref() else {
            return SyncStep::Nothing;
        };
        if id(&event["user"]["id"]) != Some(sync.user_id) {
            return SyncStep::Nothing;
        }
        let offline = matches!(event["status"].as_str(), Some("offline" | "invisible"));
        if event.get("activities").is_none() && !offline {
            return SyncStep::Nothing;
        }
        let scope_guild = id(&event["guild_id"]);
        let activity = if offline {
            None
        } else {
            self.syncing_user_activity(event).map(|(_, a)| a.clone())
        };
        self.apply_host_activity(activity.as_ref(), scope_guild, offline, now_ms)
    }

    pub fn syncing_user_activity<'a>(&self, event: &'a Value) -> Option<(Id, &'a Value)> {
        let sync = self.syncing.as_ref()?;
        let user = id(&event["user"]["id"])?;
        if user != sync.user_id {
            return None;
        }
        event["activities"]
            .as_array()?
            .iter()
            .find(|a| {
                a["party"]["id"]
                    .as_str()
                    .is_some_and(|p| p.starts_with(PARTY_PREFIX))
            })
            .map(|a| (user, a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_snapshots_keep_track_episode_and_empty_player_shapes() {
        let raw = json!({"is_playing":true,"repeat_state":"off","progress_ms":2500,
            "private":"discard", "device":{"id":"pc","is_active":false,"extra":"discard"},
            "item":{"type":"track","id":"regional","linked_from":{"id":"original"},"name":"song","duration_ms":12345,
                "album":{"id":"album","name":"album name","images":[{"url":"https://i.scdn.co/image/test"}]},
                "artists":[{"id":"artist","name":"artist name","extra":"discard"},{"name":"invalid"}]}});
        let event = player_event("a", &raw);
        assert_eq!(event["track"]["id"], "original");
        assert_eq!(event["track"]["rawId"], "regional");
        assert_eq!(event["track"]["linkedFromId"], "original");
        assert_eq!(event["track"]["artists"].as_array().unwrap().len(), 1);
        assert_eq!(event["device"]["is_active"], true);
        assert_eq!(event["repeat"], false);
        assert!(!event.to_string().contains("discard"));
        let episode = player_event(
            "a",
            &json!({"item":{"type":"episode","id":"episode","linked_from":{"id":"wrong"},
            "show":{"id":"show","name":"series","images":[]}}}),
        );
        assert_eq!(episode["track"]["id"], "episode");
        assert_eq!(episode["track"]["album"]["type"], "show");
        assert_eq!(episode["track"]["artists"], json!([]));
        let empty = player_event("a", &Value::Null);
        assert_eq!(empty["repeat"], false);
        assert_eq!(empty["isPlaying"], false);
        assert!(empty["track"].is_null());
    }

    fn linked() -> SpotifyStore {
        let mut store = SpotifyStore::default();
        store.dispatch("READY", &json!({"connected_accounts":[{"id":"a","type":"spotify","show_activity":true},{"id":"other","type":"twitch"}]}), 0);
        store.dispatch("SPOTIFY_ACCOUNT_ACCESS_TOKEN", &json!({"accountId":"a"}), 0);
        store
    }

    fn playable() -> SpotifyStore {
        let mut store = linked();
        store.dispatch(
            "SPOTIFY_SET_DEVICES",
            &json!({"accountId":"a","devices":[{"id":"pc","name":"Desk PC","type":"Computer","is_active":true}]}),
            0,
        );
        store
    }

    fn activity() -> Value {
        json!({"type":2,"name":"Spotify","details":"Track","state":"Artist","sync_id":"track","party":{"id":"spotify:2"},"timestamps":{"start":10000,"end":210000}})
    }

    fn player(store: &mut SpotifyStore, track: &str, position: i64, now: i64) {
        store.dispatch("SPOTIFY_PLAYER_STATE", &json!({"accountId":"a","isPlaying":true,"track":{"id":track,"duration":200000},"position":position,"repeat":false}), now);
    }

    #[test]
    fn start_jitter_does_not_carry_across_different_track_ids() {
        let mut store = playable();
        player(&mut store, "track-a", 1_000, 11_000);
        assert_eq!(store.player().unwrap().start_time, 10_000);
        // Same track within 1500ms jitter keeps 10_000.
        player(&mut store, "track-a", 1_500, 12_000);
        assert_eq!(store.player().unwrap().start_time, 10_000);
        // Different track whose proposed start (10_800) happens to be within 1500ms of 10_000 must NOT reuse 10_000.
        player(&mut store, "track-b", 1_200, 12_000);
        assert_eq!(store.player().unwrap().track_id, "track-b");
        assert_eq!(store.player().unwrap().start_time, 10_800);
    }

    #[test]
    fn starting_phase_ignores_old_track_and_stopped_frames() {
        let mut store = playable();
        player(&mut store, "old-track", 50_000, 100_000);
        let mut host = activity();
        host["sync_id"] = json!("new-track");
        host["timestamps"] = json!({"start": 100_000, "end": 300_000});
        let play = store.start_sync(2, &host, 100_000).unwrap();
        assert!(matches!(
            store.syncing_with().unwrap().phase,
            SyncPhase::Starting { .. }
        ));
        // Old track and stopped frames during Starting must NOT fire UserDiverged.
        player(&mut store, "old-track", 50_500, 100_500);
        assert_eq!(store.listen_along_stop_ms(), None);
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &json!({"accountId":"a","isPlaying":false,"track":{"id":"old-track"},"position":50_500,"device":{"id":"pc","type":"Computer"}}),
            100_800,
        );
        assert_eq!(store.listen_along_stop_ms(), None);
        // Confirming settles into Synced and tolerates a stale old-track frame inside the 1500ms settle window.
        store.confirm_sync(play.generation, Some(50), 101_000);
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);
        player(&mut store, "old-track", 51_000, 101_400);
        assert_eq!(store.listen_along_stop_ms(), None);
        // Once the new track plays, session stays Synced.
        player(&mut store, "new-track", 1_600, 101_600);
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);
    }

    #[test]
    fn same_track_host_seek_emits_seek_and_ignores_small_jitter() {
        let mut store = playable();
        store.start_sync(2, &activity(), 20_000).unwrap();
        player(&mut store, "track", 10_000, 20_000);
        let presence = |start: i64| {
            let mut a = activity();
            a["timestamps"]["start"] = json!(start);
            json!({"user":{"id":"2"},"activities":[a]})
        };
        // Shift of 500ms (< 750ms jitter threshold) is ignored.
        assert_eq!(
            store.presence_step(&presence(10_500), 21_000),
            SyncStep::HostBack
        );
        // Shift of 15_000ms (>= 750ms) while already playing emits Seek (not Replay!).
        match store.presence_step(&presence(25_000), 50_000) {
            SyncStep::Seek(plan) => {
                assert_eq!(plan.track_id, "track");
                assert_eq!(plan.position_ms, 25_000);
                assert_eq!(plan.device_id, "pc");
            }
            other => panic!("expected SyncStep::Seek, got {other:?}"),
        }
    }

    #[test]
    fn position_ms_is_clamped_to_duration_minus_500ms() {
        assert_eq!(clamp_position(-500, Some(10_000)), 0);
        assert_eq!(clamp_position(9_800, Some(10_000)), 9_500);
        assert_eq!(clamp_position(50_000, Some(10_000)), 9_500);
        assert_eq!(clamp_position(500, Some(300)), 0);
        let mut store = playable();
        let play = store.start_sync(2, &activity(), 250_000).unwrap();
        // Track duration is 200_000ms -> clamped to 199_500ms.
        assert_eq!(play.position_ms, 199_500);
    }

    #[test]
    fn track_end_autoplay_enters_awaiting_next_track_instead_of_stopping() {
        let mut store = playable();
        store.start_sync(2, &activity(), 20_000).unwrap();
        player(&mut store, "track", 10_000, 20_000);
        // host_end_ms is 210_000. At 209_000 (within [-4s, +12s]), Spotify Autoplay starts another track.
        player(&mut store, "autoplay-next", 0, 209_000);
        assert!(matches!(
            store.syncing_with().unwrap().phase,
            SyncPhase::AwaitingNextTrack { until_ms: 222_000 }
        ));
        assert!(store.syncing_with().is_some());
        // Host switches to next track before deadline -> resumes seamlessly.
        let mut next = activity();
        next["sync_id"] = json!("host-next");
        next["timestamps"] = json!({"start": 211_000, "end": 411_000});
        assert!(matches!(
            store.presence_step(&json!({"user":{"id":"2"},"activities":[next]}), 211_500),
            SyncStep::Replay(Play { ref track_id, .. }) if track_id == "host-next"
        ));
    }

    #[test]
    fn host_pause_pauses_locally_after_1s_mid_track_without_triggering_user_diverged() {
        let mut store = playable();
        store.start_sync(2, &activity(), 20_000).unwrap();
        player(&mut store, "track", 10_000, 20_000);
        assert_eq!(
            store.presence_step(&json!({"user":{"id":"2"},"activities":[]}), 30_000),
            SyncStep::HostGone { offline: false }
        );
        assert_eq!(store.host_pause_ms(), Some(31_000));
        assert_eq!(store.trigger_host_pause(30_999), None);
        assert_eq!(store.trigger_host_pause(31_000).as_deref(), Some("a"));
        assert_eq!(store.host_pause_ms(), None);
        // Local pause dealer echo must NOT trigger UserDiverged.
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &json!({"accountId":"a","isPlaying":false,"track":{"id":"track"},"position":21_000,"device":{"id":"pc","type":"Computer"}}),
            31_100,
        );
        assert_eq!(store.listen_along_stop_ms(), None);
        assert!(store.syncing_with().unwrap().is_host_paused_locally());
        // Host resumes -> Replay!
        let resumed = json!({"user":{"id":"2"},"activities":[activity()]});
        assert!(matches!(
            store.presence_step(&resumed, 40_000),
            SyncStep::Replay(_)
        ));
    }

    #[test]
    fn host_local_file_relinked_track_and_merged_multi_guild_presence() {
        let mut store = playable();
        let mut presences = PresenceStore::default();
        // Guild 100 has Spotify activity; Guild 200 is activity-restricted (empty activities).
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"guild_id":"100","user":{"id":"2"},"status":"online","activities":[activity()]}),
        );
        store.start_sync(2, &activity(), 20_000).unwrap();
        // Listener plays regional relinked track matching canonical `track`.
        let relinked = player_event(
            "a",
            &json!({"is_playing":true,"progress_ms":10_000,"device":{"id":"pc","type":"Computer"},
                "item":{"type":"track","id":"regional-id","linked_from":{"id":"track"},"name":"Song","duration_ms":200_000}}),
        );
        store.dispatch("SPOTIFY_PLAYER_STATE", &relinked, 20_000);
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);
        assert!(store.player().unwrap().matches_track("track"));
        assert!(store.player().unwrap().matches_track("regional-id"));

        // Restricted guild emits newer update with empty activities -> merged presence keeps Guild 100!
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"guild_id":"200","user":{"id":"2"},"status":"online","activities":[]}),
        );
        assert_eq!(
            store.evaluate_host_presence(&presences, 22_000),
            SyncStep::HostBack
        );
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);

        // Partial presence update without `activities` is ignored.
        assert_eq!(
            store.presence_step(&json!({"user":{"id":"2"},"status":"idle"}), 23_000),
            SyncStep::Nothing
        );

        // Host switches to a local file (no sync_id).
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"guild_id":"100","user":{"id":"2"},"status":"online","activities":[
                {"type":2,"name":"Spotify","details":"Demo.mp3","party":{"id":"spotify:2"},"timestamps":{"start":25_000}}
            ]}),
        );
        assert_eq!(
            store.evaluate_host_presence(&presences, 25_000),
            SyncStep::HostLocalFile
        );
        assert_eq!(
            store.syncing_with().unwrap().phase,
            SyncPhase::HostLocalFile
        );

        // Host actually pauses in Guild 100 too -> now HostGone.
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"guild_id":"100","user":{"id":"2"},"status":"online","activities":[]}),
        );
        assert_eq!(
            store.evaluate_host_presence(&presences, 30_000),
            SyncStep::HostGone { offline: false }
        );
    }

    #[test]
    fn drift_deadband_auto_seek_cooldown_and_large_drifted_phase() {
        let mut store = playable();
        let play = store.start_sync(2, &activity(), 20_000).unwrap();
        player(&mut store, "track", 10_000, 20_000);
        store.confirm_sync(play.generation, None, 20_000);
        // Host at 10_000ms (start=10_000, now=20_000).
        // Within 600ms deadband -> Synced.
        assert_eq!(
            store.evaluate_drift(10_450, 20_000),
            DriftAction::Synced { drift_ms: 450 }
        );
        // 1_500ms drift -> auto Seek #1.
        assert!(matches!(
            store.evaluate_drift(11_500, 20_000),
            DriftAction::Seek(SeekPlan {
                position_ms: 10_000,
                ..
            })
        ));
        // Inside 12s cooldown -> suppressed.
        assert_eq!(store.evaluate_drift(17_500, 25_000), DriftAction::None);
        // After 12s cooldown -> auto Seek #2.
        assert!(matches!(
            store.evaluate_drift(24_000, 32_500),
            DriftAction::Seek(_)
        ));
        // Budget exhausted (2 small seeks) -> small 1.2s drift after cooldown does not auto-seek.
        assert_eq!(store.evaluate_drift(36_200, 45_000), DriftAction::None);
        // Large drift (4s > 3s, <= 8s) still auto-seeks after cooldown.
        assert!(matches!(
            store.evaluate_drift(39_000, 45_000),
            DriftAction::Seek(_)
        ));
        // Huge manual scrub (> 8s) enters Drifted without looping seeks.
        assert_eq!(
            store.evaluate_drift(75_000, 60_000),
            DriftAction::Drifted { drift_ms: 25_000 }
        );
        assert_eq!(
            store.syncing_with().unwrap().phase,
            SyncPhase::Drifted { drift_ms: 25_000 }
        );
    }

    #[test]
    fn ad_break_suspends_divergence_and_triggers_resync_when_over() {
        let mut store = playable();
        store.start_sync(2, &activity(), 20_000).unwrap();
        player(&mut store, "track", 10_000, 20_000);
        let ad = player_event(
            "a",
            &json!({"is_playing":true,"currently_playing_type":"ad","progress_ms":5_000,"device":{"id":"pc","type":"Computer"}}),
        );
        store.dispatch("SPOTIFY_PLAYER_STATE", &ad, 25_000);
        assert!(store.in_ad_break());
        assert_eq!(store.listen_along_stop_ms(), None);
        assert_eq!(store.evaluate_drift(5_000, 25_000), DriftAction::None);
        // Ad ends -> sets pending_ad_resync.
        player(&mut store, "track", 10_000, 55_000);
        assert!(!store.in_ad_break());
        assert!(store.take_ad_resync());
        assert!(!store.take_ad_resync());
    }

    #[test]
    fn account_revoke_and_unlink_clear_sync_session_and_snapshot() {
        let mut store = playable();
        player(&mut store, "track", 5_000, 15_000);
        store.start_sync(2, &activity(), 15_000).unwrap();
        assert!(store.syncing_with().is_some());
        assert!(store.snapshot().is_some());
        assert!(store.track_end_ms().is_some());
        store.dispatch(
            "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
            &json!({"accountId":"a"}),
            16_000,
        );
        assert!(store.syncing_with().is_none());
        assert!(store.snapshot().is_none());
        assert!(store.track_end_ms().is_none());

        // Also test unlinking via USER_CONNECTIONS_UPDATE.
        let mut store = playable();
        player(&mut store, "track", 5_000, 15_000);
        store.start_sync(2, &activity(), 15_000).unwrap();
        store.dispatch(
            "USER_CONNECTIONS_UPDATE",
            &json!({"local":true,"accounts":[]}),
            17_000,
        );
        assert!(store.syncing_with().is_none());
        assert!(store.snapshot().is_none());
    }

    #[test]
    fn prior_repeat_is_restored_on_stop_only_when_still_on_shared_track() {
        let mut store = playable();
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &json!({"accountId":"a","isPlaying":true,"actualRepeat":"context","repeat":true,"track":{"id":"mine","duration":200000},"position":0}),
            10_000,
        );
        let play = store.start_sync(2, &activity(), 15_000).unwrap();
        assert_eq!(play.repeat, Some(false));
        assert_eq!(
            store.syncing_with().unwrap().prior_repeat.as_deref(),
            Some("context")
        );
        player(&mut store, "track", 5_000, 15_000);
        // Host switches track -> prior_repeat stays "context".
        let mut next = activity();
        next["sync_id"] = json!("track-2");
        store.start_sync(2, &next, 20_000).unwrap();
        assert_eq!(
            store.syncing_with().unwrap().prior_repeat.as_deref(),
            Some("context")
        );
        player(&mut store, "track-2", 0, 20_000);
        let stopped = store.stop_sync_with_restore().unwrap();
        assert_eq!(stopped.pause_account.as_deref(), Some("a"));
        assert_eq!(
            stopped.restore_repeat,
            Some(("a".to_owned(), "context".to_owned()))
        );
    }

    #[test]
    fn controls_follow_connection_device_protocol_track_and_party() {
        let a = activity();
        let empty = SpotifyStore::default().controls(1, 2, &a);
        assert!(!empty.has_account && !empty.play_disabled() && !empty.sync_disabled());
        let mut store = linked();
        assert!(store.controls(1, 2, &a).not_playable);
        store.dispatch(
            "SPOTIFY_SET_PROTOCOL_REGISTERED",
            &json!({"isRegistered":true}),
            0,
        );
        assert!(!store.controls(1, 2, &a).play_disabled());
        assert!(store.controls(1, 1, &a).play_disabled());
        let mut store = playable();
        player(&mut store, "track", 0, 10000);
        assert!(store.controls(1, 2, &a).play_disabled());
        assert!(!store.controls(1, 2, &a).sync_disabled());
        store.start_sync(2, &a, 10000).unwrap();
        assert!(store.controls(1, 2, &a).same_user);
        assert!(store.controls(1, 3, &a).same_party);
        assert!(store.controls(1, 3, &a).sync_disabled());
    }

    #[test]
    fn connection_refresh_prunes_devices_players_and_revoked_socket() {
        let mut store = playable();
        assert_eq!(store.accounts().len(), 1);
        player(&mut store, "track", 0, 10000);
        store.dispatch("USER_CONNECTIONS_UPDATE", &json!({}), 0);
        assert!(store.has_connected_account());
        store.dispatch(
            "USER_CONNECTION_UPDATE",
            &json!({"platformType":"spotify","id":"a","showActivity":false}),
            0,
        );
        assert!(!store.accounts()[0].show_activity);
        store.dispatch(
            "SPOTIFY_ACCOUNT_ACCESS_TOKEN_REVOKE",
            &json!({"accountId":"a"}),
            0,
        );
        assert!(!store.has_connected_account());
        assert!(store.player().is_none());
        store.dispatch("SPOTIFY_ACCOUNT_ACCESS_TOKEN", &json!({"accountId":"a"}), 0);
        store.dispatch(
            "USER_CONNECTIONS_UPDATE",
            &json!({"local":true,"accounts":[]}),
            0,
        );
        assert!(store.accounts().is_empty() && !store.has_connected_account());
        assert!(store.active_device().is_none());
    }

    #[test]
    fn active_devices_and_computer_candidates_are_distinct() {
        let mut store = linked();
        store.dispatch(
            "SPOTIFY_SET_DEVICES",
            &json!({"accountId":"a","devices":[
            {"id":"restricted","type":"Computer","is_restricted":true},
            {"id":"phone","type":"Smartphone","is_active":true},
            {"id":"pc","type":"Computer"}]}),
            0,
        );
        assert_eq!(store.active_device().unwrap().1.id, "phone");
        assert_eq!(store.playable_computers()[0].1.id, "pc");
        store.dispatch(
            "SPOTIFY_PROFILE_UPDATE",
            &json!({"accountId":"a","isPremium":true}),
            0,
        );
        assert_eq!(store.active_premium(), Some(true));
        store.set_socket_connected("a", false);
        assert!(store.active_device().is_none() && store.playable_computers().is_empty());
        assert!(store.has_connected_account());
    }

    #[test]
    fn playback_bodies_use_context_offset_or_resource_uri() {
        let store = playable();
        let mut a = activity();
        a["sync_id"] = json!("episode /é");
        let play = store.plan_play(&a, &json!({"type":"episode"})).unwrap();
        assert_eq!(
            play.body(),
            json!({"uris":["spotify:episode:episode%20%2F%C3%A9"],"position_ms":0})
        );
        let context = store
            .plan_play(&a, &json!({"context_uri":"spotify:playlist:list"}))
            .unwrap();
        assert_eq!(
            context.body(),
            json!({"context_uri":"spotify:playlist:list","offset":{"uri":"spotify:track:episode%20%2F%C3%A9"},"position_ms":0})
        );
        assert!(store.plan_play(&a, &Value::Null).is_none());
        assert!(store.plan_play(&a, &json!({"type":"invalid"})).is_none());
        assert!(store.plan_play(&a, &json!({"type":42})).is_none());
        a["party"]["id"] = json!("other");
        assert!(store.plan_play(&a, &json!({})).is_none());
    }

    #[test]
    fn listen_along_seeks_and_does_not_pause_an_unrelated_track() {
        let mut store = playable();
        let a = activity();
        let play = store.start_sync(2, &a, 14000).unwrap();
        assert_eq!(play.position_ms, 4000);
        assert_eq!(play.repeat, Some(false));
        let mut string_clock = a.clone();
        string_clock["timestamps"]["start"] = json!("10000");
        assert_eq!(
            store
                .start_sync(2, &string_clock, 14000)
                .unwrap()
                .position_ms,
            4000
        );
        player(&mut store, "track", 4000, 14000);
        assert_eq!(store.start_sync(2, &a, 9000).unwrap().position_ms, 0);
        assert_eq!(store.start_sync(2, &a, 14000).unwrap().repeat, None);
        assert_eq!(store.stop_sync().as_deref(), Some("a"));
        store.start_sync(2, &a, 14000).unwrap();
        player(&mut store, "different", 0, 16000);
        assert_eq!(store.stop_sync(), None);
        assert!(store.syncing_with().is_none());
    }

    #[test]
    fn the_host_presence_moves_the_listen_along() {
        let mut store = playable();
        store.start_sync(2, &activity(), 14000).unwrap();
        let presence = |activities: Value| json!({"user": {"id": "2"}, "activities": activities});
        assert_eq!(
            store.presence_step(&presence(json!([activity()])), 15000),
            SyncStep::HostBack
        );
        let mut next = activity();
        next["sync_id"] = json!("next");
        next["timestamps"]["start"] = json!(20000);
        match store.presence_step(&presence(json!([next])), 21000) {
            SyncStep::Replay(play) => {
                assert_eq!(play.track_id, "next");
                assert_eq!(play.position_ms, 1000);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            store.presence_step(&presence(json!([])), 22000),
            SyncStep::HostGone { offline: false }
        );
        let other = json!({"user": {"id": "3"}, "activities": []});
        assert_eq!(store.presence_step(&other, 22000), SyncStep::Nothing);
    }

    #[test]
    fn player_clock_absorbs_small_jitter_and_retains_device_handoff() {
        let mut store = playable();
        player(&mut store, "track", 4000, 14000);
        player(&mut store, "track", 4500, 15000);
        assert_eq!(store.player().unwrap().start_time, 10000);
        player(&mut store, "track", 1000, 15000);
        assert_eq!(store.player().unwrap().start_time, 14000);
        store.start_sync(2, &activity(), 15000).unwrap();
        store.dispatch("SPOTIFY_PLAYER_STATE", &json!({"accountId":"a","device":{"id":"new","type":"Computer"},"isPlaying":false,"position":0}), 15000);
        assert_eq!(store.player().unwrap().track_id, "track");
        assert_eq!(store.active_device().unwrap().1.id, "new");
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &json!({"accountId":"a","isPlaying":false,"position":500}),
            15000,
        );
        assert!(store.player().is_none());
    }

    #[test]
    fn paused_accounts_keep_their_player_priority_when_they_resume() {
        let mut store = playable();
        store.dispatch(
            "USER_CONNECTIONS_UPDATE",
            &json!({"local":true,"accounts":[
            {"id":"a","type":"spotify"},{"id":"b","type":"spotify"}]}),
            0,
        );
        player(&mut store, "first", 0, 10000);
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &json!({"accountId":"b","isPlaying":true,"track":{"id":"second"},"position":0}),
            10000,
        );
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &json!({"accountId":"a","isPlaying":false}),
            10000,
        );
        assert_eq!(store.player().unwrap().account_id, "b");
        player(&mut store, "resumed", 0, 11000);
        assert_eq!(store.player().unwrap().account_id, "a");
    }

    #[test]
    fn stores_ready_wires_only_spotify_account_metadata() {
        let mut stores = crate::Stores::default();
        stores.dispatch(
            "READY",
            &json!({"user":{"id":"1","username":"fixture"},
            "connected_accounts":[{"id":"a","type":"spotify","show_activity":true}]}),
        );
        assert_eq!(
            stores.spotify.accounts(),
            &[Account {
                id: "a".into(),
                show_activity: true
            }]
        );
        assert!(!stores.spotify.has_connected_account());
        stores.dispatch("SPOTIFY_ACCOUNT_ACCESS_TOKEN", &json!({"accountId":"a"}));
        assert!(stores.spotify.has_connected_account());
        let mut store = playable();
        store.start_sync(2, &activity(), 10000).unwrap();
        assert!(store.controls(1, 2, &activity()).same_track);
        let event = json!({"user":{"id":"2"},"activities":[activity()]});
        assert_eq!(store.syncing_user_activity(&event).unwrap().0, 2);
        assert!(
            store
                .syncing_user_activity(&json!({"user":{"id":"3"},"activities":[activity()]}))
                .is_none()
        );
    }

    fn snapshot(name: &str, progress: i64, playing: bool) -> Value {
        json!({"is_playing": playing, "repeat_state": "off", "progress_ms": progress,
            "device": {"id": "pc", "name": "PC", "type": "Computer", "is_active": true, "volume_percent": 50},
            "context": {"type": "album", "uri": "spotify:album:alb", "href": "https://api.spotify.com/v1/albums/alb"},
            "item": {"type": "track", "id": "trk", "name": name, "duration_ms": 200_000, "is_local": false,
                "album": {"id": "alb", "name": "The Album", "type": "album",
                    "images": [{"url": "https://i.scdn.co/image/ab67616d0000b273abc", "width": 640, "height": 640}]},
                "artists": [{"id": "r1", "name": "One; Two"}, {"id": "r2", "name": "Three"}]}})
    }

    fn state(store: &mut SpotifyStore, snapshot: &Value, now: i64) {
        let mut event = player_event("a", snapshot);
        event["context"] = public_context(match context_source(snapshot, None) {
            ContextSource::Ready(context) => context,
            _ => Value::Null,
        });
        store.dispatch("SPOTIFY_PLAYER_STATE", &event, now);
    }

    #[test]
    fn a_playing_track_is_the_listening_activity_655116_builds() {
        let mut store = playable();
        assert_eq!(store.activity(7), None);
        state(&mut store, &snapshot("Song", 30_000, true), 100_000);
        assert!(store.should_show_activity(false));
        assert!(!store.should_show_activity(true));
        assert_eq!(
            store.activity(7).unwrap(),
            json!({"type": 2, "name": "Spotify",
                "assets": {"large_image": "spotify:ab67616d0000b273abc", "large_text": "The Album"},
                "details": "Song", "state": "One Two; Three",
                "timestamps": {"start": 70_000, "end": 270_000},
                "party": {"id": "spotify:7"}, "sync_id": "trk", "flags": 48,
                "metadata": {"context_uri": "spotify:album:alb", "album_id": "alb", "artist_ids": ["r1", "r2"],
                    "type": "track", "button_urls": []}})
        );
        state(&mut store, &snapshot("Song", 31_400, true), 101_000);
        assert_eq!(store.activity(7).unwrap()["timestamps"]["start"], 70_000);
        state(&mut store, &snapshot("Song", 90_000, true), 102_000);
        assert_eq!(store.activity(7).unwrap()["timestamps"]["start"], 12_000);
        state(&mut store, &snapshot("Song", 90_000, false), 103_000);
        assert_eq!(store.activity(7), None);
        assert!(!store.should_show_activity(false));
        assert_eq!(store.track_end_ms(), None);
    }

    #[test]
    fn display_spotify_as_your_status_off_hides_the_activity() {
        let mut store = playable();
        state(&mut store, &snapshot("Song", 0, true), 1_000);
        store.dispatch(
            "USER_CONNECTION_UPDATE",
            &json!({"platformType": "spotify", "id": "a", "showActivity": false}),
            2_000,
        );
        assert!(!store.should_show_activity(false));
        store.dispatch(
            "USER_CONNECTION_UPDATE",
            &json!({"platformType": "spotify", "id": "a", "showActivity": true}),
            3_000,
        );
        assert!(store.should_show_activity(false));
        store.dispatch(
            "USER_CONNECTIONS_UPDATE",
            &json!({"local": true, "accounts": []}),
            4_000,
        );
        assert!(!store.should_show_activity(false));
        assert_eq!(store.activity(7), None);
    }

    #[test]
    fn local_files_singles_episodes_and_long_names_follow_get_activity() {
        let mut store = playable();
        let mut local = snapshot("Song", 0, true);
        local["item"]["is_local"] = json!(true);
        local["item"]["album"]["type"] = json!("single");
        local["item"]["album"]["images"] = json!([]);
        local["item"]["artists"] = json!([]);
        local["context"] = Value::Null;
        state(&mut store, &local, 1_000);
        assert_eq!(
            store.activity(7).unwrap(),
            json!({"type": 2, "name": "Spotify", "assets": {}, "details": "Song",
                "timestamps": {"start": 1_000, "end": 201_000}, "party": {"id": "spotify:7"}})
        );
        let mut long = snapshot(&"é".repeat(130), 0, true);
        long["item"]["artists"] = json!(
            (0..7)
                .map(|i| json!({"id": format!("r{i}"), "name": format!("A{i}")}))
                .collect::<Vec<_>>()
        );
        long["item"]["album"]["images"] = json!([{"url": "https://example.com/elsewhere.jpg"}]);
        state(&mut store, &long, 2_000);
        let activity = store.activity(7).unwrap();
        assert_eq!(activity["details"], format!("{}...", "é".repeat(125)));
        assert_eq!(activity["state"], "A0; A1; A2; A3; A4");
        assert_eq!(
            activity["metadata"]["artist_ids"],
            json!(["r0", "r1", "r2", "r3", "r4"])
        );
        assert_eq!(activity["assets"], json!({"large_text": "The Album"}));
        let episode = json!({"is_playing": true, "progress_ms": 0, "device": {"id": "pc"},
            "item": {"type": "episode", "id": "ep", "name": "Episode", "duration_ms": 1000,
                "show": {"id": "show", "name": "Series", "images": []}}});
        state(&mut store, &episode, 3_000);
        let activity = store.activity(7).unwrap();
        assert_eq!(activity["metadata"]["type"], "episode");
        assert_eq!(activity["metadata"]["album_id"], "show");
        assert_eq!(activity["assets"]["large_text"], "Series");
        assert!(activity.get("state").is_none());
    }

    #[test]
    fn the_track_end_timer_clears_a_player_nobody_updated() {
        let mut store = playable();
        state(&mut store, &snapshot("Song", 150_000, true), 1_000_000);
        assert_eq!(store.track_end_ms(), Some(1_055_000));
        assert!(!store.expire_track(1_054_999));
        assert!(store.player().is_some());
        assert!(store.expire_track(1_055_000));
        assert_eq!(store.activity(7), None);
        assert_eq!(store.track_end_ms(), None);
    }

    #[test]
    fn listening_along_carries_the_host_party_and_preserves_own_track_on_divergence() {
        let mut store = playable();
        let host = json!({"type": 2, "name": "Spotify", "sync_id": "trk", "party": {"id": "spotify:2"},
            "timestamps": {"start": 10_000, "end": 210_000}});
        store.start_sync(2, &host, 20_000).unwrap();
        state(&mut store, &snapshot("Song", 10_000, true), 20_000);
        assert_eq!(store.activity(7).unwrap()["party"]["id"], "spotify:2");
        assert_eq!(store.listen_along_stop_ms(), None);
        // A zero-position stopped snapshot of a device handoff changes nothing.
        state(&mut store, &snapshot("Song", 0, false), 21_000);
        assert!(store.player().is_some());
        // Own playback paused mid-track: the listen-along ends in five seconds.
        state(&mut store, &snapshot("Song", 12_000, false), 22_000);
        assert_eq!(store.listen_along_stop_ms(), Some(27_000));
        // Playing the shared track again first cancels it.
        state(&mut store, &snapshot("Song", 12_000, true), 23_000);
        assert_eq!(store.listen_along_stop_ms(), None);
        // Switching to own track enters UserDiverged; expiring keeps listener's own track & snapshot!
        let mut other = snapshot("Other", 0, true);
        other["item"]["id"] = json!("other");
        state(&mut store, &other, 24_000);
        assert_eq!(store.expire_listen_along(28_999), None);
        assert_eq!(store.expire_listen_along(29_000), Some(None));
        assert!(store.syncing_with().is_none());
        assert_eq!(store.player().unwrap().track_id, "other");
        assert_eq!(
            store.snapshot().unwrap().track.as_ref().unwrap().id,
            "other"
        );
        assert_eq!(store.activity(7).unwrap()["party"]["id"], "spotify:7");
    }

    #[test]
    fn contexts_are_albums_known_uris_or_fetched_public_playlists() {
        let album = snapshot("Song", 0, true);
        assert_eq!(
            context_source(&album, None),
            ContextSource::Ready(album["context"].clone())
        );
        let mut playlist = album.clone();
        playlist["context"] = json!({"type": "playlist", "uri": "spotify:playlist:37i9dQ",
            "href": "https://api.spotify.com/v1/playlists/37i9dQ"});
        assert_eq!(
            context_source(&playlist, None),
            ContextSource::Playlist("37i9dQ".into())
        );
        let held = json!({"type": "playlist", "uri": "spotify:playlist:37i9dQ", "public": true});
        assert_eq!(
            context_source(&playlist, Some(&held)),
            ContextSource::Ready(held.clone())
        );
        playlist["context"]["href"] = json!("https://evil.example/v1/playlists/x");
        playlist["context"]["uri"] = json!("spotify:playlist:../../me");
        assert_eq!(context_source(&playlist, None), ContextSource::None);
        let mut artist = album.clone();
        artist["context"] = json!({"type": "artist", "uri": "spotify:artist:r1"});
        assert_eq!(context_source(&artist, None), ContextSource::None);
        assert_eq!(public_context(held.clone()), held);
        assert_eq!(
            public_context(json!({"type": "playlist", "uri": "u", "public": false})),
            Value::Null
        );
        assert_eq!(public_context(album["context"].clone()), album["context"]);
    }

    /// The host's track ends and stops, the host starts the next track a while later, then stops, then the
    /// listener leaves. The listener's own player stopped at the end of the shared track and its device dropped
    /// out of the active list in between.
    #[test]
    fn listen_along_follows_the_host_across_a_track_end_and_resets_on_leave() {
        let host = 2;
        let guilt = json!({"type":2,"name":"Spotify","details":"Guilt Trip","state":"Kanye West",
            "sync_id":"guilt","party":{"id":"spotify:2"},"metadata":{"type":"track"},
            "timestamps":{"start":10_000,"end":253_000}});
        let lift = json!({"type":2,"name":"Spotify","details":"Lift Yourself","state":"Kanye West",
            "sync_id":"lift","party":{"id":"spotify:2"},"metadata":{"type":"track"},
            "timestamps":{"start":259_000,"end":406_000}});
        let friend = |activities: Value| json!({"user":{"id":"2"},"status":"online","activities":activities});
        let mut presences = PresenceStore::default();
        // A guild-scoped entry from earlier, which no later update refreshes.
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"guild_id":"50","user":{"id":"2"},"status":"online","activities":[guilt.clone()]}),
        );
        presences.dispatch("PRESENCE_UPDATE", &friend(json!([guilt.clone()])));

        let mut store = playable();
        let play = store
            .start_sync_with_metadata(host, &guilt, &guilt["metadata"], None, 20_000)
            .unwrap();
        assert_eq!(play.position_ms, 10_000);
        store.confirm_sync(play.generation, Some(20), 20_500);
        let frame = |playing: bool, track: &str, position: i64| {
            json!({"accountId":"a","isPlaying":playing,"track":{"id":track,"duration":243_000},
                "position":position,"repeat":false,"device":{"id":"pc","type":"Computer","is_active":true}})
        };
        store.dispatch(
            "SPOTIFY_PLAYER_STATE",
            &frame(true, "guilt", 230_000),
            240_000,
        );
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);

        // The shared track ends on the listener: Spotify reports it stopped at position 0.
        store.dispatch("SPOTIFY_PLAYER_STATE", &frame(false, "guilt", 0), 253_100);
        // The host's activity goes away (friend scope only).
        presences.dispatch("PRESENCE_UPDATE", &friend(json!([])));
        assert_eq!(
            store.evaluate_host_presence(&presences, 253_200),
            SyncStep::HostGone { offline: false }
        );
        // The delayed host pause must not send a pause to a player that already stopped: Spotify refuses it.
        assert_eq!(store.trigger_host_pause(256_200), None);

        // A device refresh lists the listener's device as inactive.
        store.dispatch(
            "SPOTIFY_SET_DEVICES",
            &json!({"accountId":"a","devices":[{"id":"pc","name":"Desk PC","type":"Computer","is_active":false}]}),
            257_000,
        );
        assert!(store.active_device().is_none());

        // The host starts the next track.
        presences.dispatch("PRESENCE_UPDATE", &friend(json!([lift.clone()])));
        let (_, latest) = presences.spotify_activity_merged(host).unwrap();
        assert_eq!(latest["sync_id"], "lift");
        let _ = store.evaluate_host_presence(&presences, 260_000);
        let sync = store.syncing_with().unwrap();
        assert_eq!(sync.track_id, "lift");
        assert_eq!(sync.track_name, "Lift Yourself");
        assert_eq!(
            sync.phase,
            SyncPhase::Reconnecting {
                reason: SyncIssue::DeviceUnavailable,
                retry_at_ms: None
            }
        );

        // The device becomes active again: the next check plays the host's track at the host's position.
        store.dispatch(
            "SPOTIFY_SET_ACTIVE_DEVICE",
            &json!({"accountId":"a","deviceId":"pc"}),
            261_000,
        );
        let replay = match store.evaluate_host_presence(&presences, 261_000) {
            SyncStep::Replay(play) => play,
            other => panic!("{other:?}"),
        };
        assert_eq!(replay.track_id, "lift");
        assert_eq!(replay.position_ms, 2_000);
        assert_eq!(replay.host_start_ms, Some(259_000));
        assert_eq!(replay.host_end_ms, Some(406_000));
        store.confirm_sync(replay.generation, Some(40), 261_800);
        store.dispatch("SPOTIFY_PLAYER_STATE", &frame(true, "lift", 3_000), 262_000);
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);

        // The host stops: a listener that is still playing the shared track is paused.
        presences.dispatch("PRESENCE_UPDATE", &friend(json!([])));
        assert_eq!(
            store.evaluate_host_presence(&presences, 300_000),
            SyncStep::HostGone { offline: false }
        );
        assert_eq!(store.trigger_host_pause(303_000).as_deref(), Some("a"));

        // Leaving clears the session and every deadline that hangs off it.
        assert!(store.stop_sync_with_restore().is_some());
        assert!(store.syncing_with().is_none());
        assert_eq!(store.listen_along_stop_ms(), None);
        assert_eq!(store.host_pause_ms(), None);
        assert!(!store.in_ad_break());
        presences.dispatch("PRESENCE_UPDATE", &friend(json!([lift])));
        assert_eq!(
            store.evaluate_host_presence(&presences, 310_000),
            SyncStep::Nothing
        );
    }

    #[test]
    fn only_the_current_sync_command_can_interrupt_the_session() {
        let mut store = playable();
        let first = store.start_sync(2, &activity(), 20_000).unwrap();
        let mut next = activity();
        next["sync_id"] = json!("next");
        next["timestamps"] = json!({"start": 30_000, "end": 230_000});
        let second =
            match store.presence_step(&json!({"user":{"id":"2"},"activities":[next]}), 30_500) {
                SyncStep::Replay(play) => play,
                other => panic!("{other:?}"),
            };
        // A failure of the preempted command, or of a command that is not a sync command, changes nothing.
        assert!(!store.sync_command_failed(first.generation, SyncIssue::Transport, None));
        assert!(!store.sync_command_failed(0, SyncIssue::Transport, None));
        assert!(matches!(
            store.syncing_with().unwrap().phase,
            SyncPhase::Starting { .. }
        ));
        assert!(store.sync_command_failed(second.generation, SyncIssue::Transport, None));
        // A failed command waits for an event: nothing retries it on its own.
        assert!(!store.take_reconnect(31_000));
        // The host's next presence plays the track again.
        let again = json!({"user":{"id":"2"},"activities":[store_activity("next", 30_000)]});
        assert!(matches!(
            store.presence_step(&again, 32_000),
            SyncStep::Replay(_)
        ));

        // A rate limit retries once its wait is over, and only once.
        let generation = store.syncing_with().unwrap().generation;
        assert!(store.sync_command_failed(generation, SyncIssue::RateLimited, Some(40_000)));
        assert!(!store.take_reconnect(39_999));
        assert!(store.take_reconnect(40_000));
        assert!(!store.take_reconnect(40_001));

        // A missing device retries once a device is active again after none was.
        let generation = match store.presence_step(&again, 41_000) {
            SyncStep::Replay(play) => play.generation,
            other => panic!("{other:?}"),
        };
        assert!(store.sync_command_failed(generation, SyncIssue::DeviceUnavailable, None));
        assert!(!store.take_reconnect(41_500));
        store.dispatch(
            "SPOTIFY_SET_DEVICES",
            &json!({"accountId":"a","devices":[{"id":"pc","type":"Computer","is_active":false}]}),
            42_000,
        );
        assert!(!store.take_reconnect(42_000));
        store.dispatch(
            "SPOTIFY_SET_ACTIVE_DEVICE",
            &json!({"accountId":"a","deviceId":"pc"}),
            43_000,
        );
        assert!(store.take_reconnect(43_000));
        assert!(!store.take_reconnect(43_100));

        // A dropped player connection does not overwrite a phase that waits on the host.
        assert_eq!(
            store.presence_step(&json!({"user":{"id":"2"},"activities":[]}), 50_000),
            SyncStep::HostGone { offline: false }
        );
        store.set_sync_reconnecting("a", SyncIssue::SocketDisconnected, None);
        assert!(matches!(
            store.syncing_with().unwrap().phase,
            SyncPhase::HostPaused { .. }
        ));
        assert_eq!(store.host_pause_ms(), Some(51_000));
    }

    fn store_activity(track: &str, start: i64) -> Value {
        let mut host = activity();
        host["sync_id"] = json!(track);
        host["timestamps"] = json!({"start": start, "end": start + 200_000});
        host
    }

    /// The listener's own player at the end of the shared track: stopped with the position at the end, or
    /// Spotify autoplay moving on to another track. Neither is paused for the host and neither reconnects.
    #[test]
    fn the_listeners_own_track_end_neither_pauses_nor_reconnects() {
        for autoplay in [false, true] {
            let mut store = playable();
            let play = store.start_sync(2, &activity(), 20_000).unwrap();
            store.confirm_sync(play.generation, Some(0), 20_100);
            player(&mut store, "track", 10_000, 20_000);
            if autoplay {
                player(&mut store, "autoplay", 0, 210_100);
            } else {
                store.dispatch(
                    "SPOTIFY_PLAYER_STATE",
                    &json!({"accountId":"a","isPlaying":false,"track":{"id":"track","duration":200_000},
                        "position":200_000,"device":{"id":"pc","type":"Computer"}}),
                    210_100,
                );
            }
            assert!(matches!(
                store.syncing_with().unwrap().phase,
                SyncPhase::AwaitingNextTrack { .. }
            ));
            assert_eq!(
                store.presence_step(&json!({"user":{"id":"2"},"activities":[]}), 210_500),
                SyncStep::HostGone { offline: false }
            );
            assert_eq!(store.trigger_host_pause(213_500), None);
            assert!(!matches!(
                store.syncing_with().unwrap().phase,
                SyncPhase::Reconnecting { .. }
            ));
            let next = json!({"user":{"id":"2"},"activities":[store_activity("next", 215_000)]});
            match store.presence_step(&next, 216_000) {
                SyncStep::Replay(play) => {
                    assert_eq!(play.track_id, "next");
                    assert_eq!(play.position_ms, 1_000);
                }
                other => panic!("{other:?}"),
            }
        }
    }
    /// Around the host's track end the activity briefly disappears between tracks: the local pause waits the
    /// full `HOST_PAUSE_DELAY_MS` there, and the next track arriving in time cancels it.
    #[test]
    fn host_pause_waits_longer_around_the_hosts_track_end() {
        let mut store = playable();
        let play = store.start_sync(2, &activity(), 20_000).unwrap();
        store.confirm_sync(play.generation, Some(0), 20_100);
        player(&mut store, "track", 198_000, 208_000);
        assert_eq!(
            store.presence_step(&json!({"user":{"id":"2"},"activities":[]}), 209_000),
            SyncStep::HostGone { offline: false }
        );
        assert_eq!(store.host_pause_ms(), Some(212_000));
        let next = json!({"user":{"id":"2"},"activities":[store_activity("next", 210_500)]});
        assert!(matches!(
            store.presence_step(&next, 211_000),
            SyncStep::Replay(Play {
                position_ms: 500,
                ..
            })
        ));
        assert_eq!(store.host_pause_ms(), None);
    }

    /// A drift check never issues a seek while the session's own play or seek is still being verified (it would
    /// abort the verification); once the command is confirmed, drift correction resumes.
    #[test]
    fn drift_checks_wait_for_the_sync_command_in_flight() {
        let mut store = playable();
        let play = store.start_sync(2, &activity(), 20_000).unwrap();
        player(&mut store, "track", 12_000, 20_000);
        assert_eq!(store.syncing_with().unwrap().phase, SyncPhase::Synced);
        assert_eq!(store.evaluate_drift(12_000, 20_000), DriftAction::None);
        store.confirm_sync(play.generation, Some(2_000), 21_000);
        assert!(matches!(
            store.evaluate_drift(13_000, 21_000),
            DriftAction::Seek(SeekPlan {
                position_ms: 11_000,
                ..
            })
        ));
        // The drift seek is in flight until its own confirmation.
        assert_eq!(store.evaluate_drift(40_000, 22_000), DriftAction::None);
        store.confirm_sync(play.generation, Some(100), 22_500);
        assert_eq!(
            store.evaluate_drift(12_600, 22_500),
            DriftAction::Synced { drift_ms: 100 }
        );
        // A failed command releases the guard as well.
        let generation = store.syncing_with().unwrap().generation;
        assert!(matches!(
            store.prepare_resync(23_000),
            Some(SyncStep::Seek(_))
        ));
        let generation_after = store.syncing_with().unwrap().generation;
        assert_ne!(generation, generation_after);
        assert!(store.sync_command_failed(generation_after, SyncIssue::Transport, None));
        assert!(store.syncing_with().unwrap().command_until_ms.is_none());
    }

    /// Joining reads the host's timeline as it is now: the host started the track 52 s ago and scrubbed, and the
    /// listener starts at the live position (52 s plus the time since), not at an older presence.
    #[test]
    fn joining_lands_at_the_hosts_live_position_on_a_fake_host_timeline() {
        let host = 2;
        let mut presences = PresenceStore::default();
        // At 1_000_000 the host was 12 s into the track (friend scope)...
        let early = store_activity("track", 988_000);
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"user":{"id":"2"},"status":"online","activities":[early]}),
        );
        // ...then scrubbed to 52 s at 1_000_000; this update arrives only in a guild scope.
        let scrubbed = store_activity("track", 948_000);
        presences.dispatch(
            "PRESENCE_UPDATE",
            &json!({"guild_id":"50","user":{"id":"2"},"status":"online","activities":[scrubbed]}),
        );
        let (scope, latest) = presences.spotify_activity_merged(host).unwrap();
        assert_eq!(scope, Some(50));
        let mut store = playable();
        // The click is handled 2.5 s later.
        let now = 1_002_500;
        let play = store
            .start_sync_with_metadata(host, latest, &latest["metadata"], scope, now)
            .unwrap();
        assert_eq!(play.position_ms, 54_500);
        // The worker recomputes the position when it sends the request: 400 ms later with a 300 ms lead.
        assert_eq!(play.live_position_ms(now + 400, 300), 55_200);
        // A start given in seconds or an end in place of the start would be far off; both stay as sent.
        assert_eq!(play.host_start_ms, Some(948_000));
        assert_eq!(play.host_end_ms, Some(1_148_000));
        let sync = store.syncing_with().unwrap();
        assert!(sync.is_starting(now));
        // At 1_010_000 the host scrubs back to 12 s while the listener plays the track: a seek to 12 s.
        player(&mut store, "track", 54_600, now + 100);
        store.confirm_sync(play.generation, Some(100), now + 100);
        let back = json!({"user":{"id":"2"},"activities":[store_activity("track", 998_000)]});
        match store.presence_step(&back, 1_010_000) {
            SyncStep::Seek(plan) => assert_eq!(plan.position_ms, 12_000),
            other => panic!("{other:?}"),
        }
    }
}
