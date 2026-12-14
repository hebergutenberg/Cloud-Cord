//! MusicControls (`Equicord/src/equicordplugins/musicControls`):
//! manages synced lyrics fetching/caching (`lyrica.thororen.com`), Tidal WebSocket state snapshots,
//! playback helpers (Spotify URI formatting, repeat cycle, previous-restarts-track, active lyric timing).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SyncedLyric {
    pub time_secs: f64,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CachedLyrics {
    pub lines: Vec<SyncedLyric>,
    #[serde(default)]
    pub translated_lang: Option<String>,
    #[serde(default)]
    pub translated: Option<Vec<SyncedLyric>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TidalSnapshot {
    pub connected: bool,
    pub track_id: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub track_url: Option<String>,
    pub duration_ms: i64,
    pub position_ms: i64,
    pub is_playing: bool,
    /// `0` = off, `1` = context, `2` = track
    pub repeat_mode: u8,
    pub shuffle: bool,
    pub volume: u8,
}

#[derive(Default)]
struct Cache {
    loaded: bool,
    entries: HashMap<String, CachedLyrics>,
}

static LYRICS_CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    LYRICS_CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

fn cache_path() -> Option<PathBuf> {
    crate::storage::data_dir().map(|dir| dir.join("music_controls_lyrics.json"))
}

fn ensure_loaded(guard: &mut Cache) {
    if guard.loaded {
        return;
    }
    guard.loaded = true;
    if let Some(path) = cache_path()
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(entries) = serde_json::from_str::<HashMap<String, CachedLyrics>>(&raw)
    {
        guard.entries = entries;
    }
}

fn persist(entries: &HashMap<String, CachedLyrics>) {
    let Some(path) = cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(entries) {
        let _ = std::fs::write(path, json);
    }
}

pub(crate) fn get_cached_lyrics(track_key: &str) -> Option<CachedLyrics> {
    let Ok(mut guard) = cache().lock() else {
        return None;
    };
    ensure_loaded(&mut guard);
    guard.entries.get(track_key).cloned()
}

pub(crate) fn store_cached_lyrics(track_key: &str, lines: Vec<SyncedLyric>) {
    let Ok(mut guard) = cache().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    guard.entries.insert(
        track_key.to_owned(),
        CachedLyrics {
            lines,
            translated_lang: None,
            translated: None,
        },
    );
    persist(&guard.entries);
}

pub(crate) fn store_translated_lyrics(track_key: &str, lang: &str, translated: Vec<SyncedLyric>) {
    let Ok(mut guard) = cache().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    if let Some(entry) = guard.entries.get_mut(track_key) {
        entry.translated_lang = Some(lang.to_owned());
        entry.translated = Some(translated);
        persist(&guard.entries);
    }
}

pub(crate) fn clear_lyrics_cache() {
    let Ok(mut guard) = cache().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    guard.entries.clear();
    persist(&guard.entries);
}

pub(crate) fn lyrics_cache_count() -> usize {
    let Ok(mut guard) = cache().lock() else {
        return 0;
    };
    ensure_loaded(&mut guard);
    guard.entries.len()
}

/// Parses JSON returned by `https://lyrica.thororen.com/lyrics/?artist=...&song=...&timestamps=true`.
pub(crate) fn parse_lyrica_response(body: &Value) -> Option<Vec<SyncedLyric>> {
    if body["status"].as_str() != Some("success") {
        return None;
    }
    let items = body["data"]["timed_lyrics"].as_array()?;
    if items.is_empty() {
        return None;
    }
    let lines = items
        .iter()
        .filter_map(|line| {
            let start_ms = line["start_time"].as_f64()?;
            let trimmed = line["text"].as_str().unwrap_or_default().trim();
            let text = if trimmed.is_empty() || trimmed == "\u{266A}" {
                None
            } else {
                Some(trimmed.to_owned())
            };
            Some(SyncedLyric {
                time_secs: start_ms / 1000.0,
                text,
            })
        })
        .collect::<Vec<_>>();
    (!lines.is_empty()).then_some(lines)
}

/// Returns the active lyric index given current track position and configured delay in ms.
pub(crate) fn active_lyric_index(
    lines: &[SyncedLyric],
    position_ms: i64,
    delay_ms: f64,
) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let sec = (position_ms as f64 - delay_ms) / 1000.0;
    let mut active = None;
    for (idx, line) in lines.iter().enumerate() {
        if line.time_secs <= sec {
            active = Some(idx);
        } else {
            break;
        }
    }
    active
}

/// Parses a Tidal WebSocket `"update"` message into [`TidalSnapshot`].
pub(crate) fn parse_tidal_update(msg: &Value, prev: &TidalSnapshot) -> Option<TidalSnapshot> {
    if msg["type"].as_str() != Some("update") {
        return None;
    }
    let fields = msg.get("fields").filter(|v| v.is_object())?;
    let mut next = prev.clone();
    next.connected = true;
    if let Some(playing) = fields["playing"].as_bool() {
        next.is_playing = playing;
    }
    if let Some(repeat) = fields["repeatMode"].as_u64() {
        next.repeat_mode = (repeat as u8).min(2);
    }
    if let Some(shuffle) = fields["shuffle"].as_bool() {
        next.shuffle = shuffle;
    }
    if let Some(volume) = fields["volume"].as_u64() {
        next.volume = (volume as u8).min(100);
    }
    if let Some(secs) = fields["currentTime"].as_f64() {
        next.position_ms = (secs * 1000.0).max(0.0) as i64;
    }
    if let Some(track) = fields.get("track") {
        if track.is_null() {
            next.track_id.clear();
            next.name.clear();
            next.artist.clear();
            next.album.clear();
            next.cover_url = None;
            next.track_url = None;
            next.duration_ms = 0;
        } else if track.is_object() {
            next.track_id = track["id"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| track["id"].as_u64().map(|n| n.to_string()))
                .unwrap_or_else(|| "0".to_owned());
            next.name = track["title"]
                .as_str()
                .unwrap_or("Unknown Title")
                .to_owned();
            next.artist = track["artist"]["name"]
                .as_str()
                .or_else(|| track["artists"][0]["name"].as_str())
                .unwrap_or("Unknown Artist")
                .to_owned();
            next.album = track["album"]["title"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            next.cover_url = fields["coverUrl"].as_str().map(str::to_owned);
            next.track_url = track["url"].as_str().map(str::to_owned);
            let dur_secs = fields["duration"]
                .as_f64()
                .or_else(|| track["duration"].as_f64())
                .unwrap_or(0.0);
            next.duration_ms = (dur_secs * 1000.0).max(0.0) as i64;
        }
    }
    Some(next)
}

pub(crate) fn next_spotify_repeat(current: &str) -> &'static str {
    match current {
        "off" => "context",
        "context" => "track",
        _ => "off",
    }
}

pub(crate) fn spotify_open_url(kind: &str, id: &str, use_uri: bool) -> String {
    if use_uri {
        format!("spotify:{kind}:{id}")
    } else {
        format!("https://open.spotify.com/{kind}/{id}")
    }
}

pub(crate) fn format_duration_ms(ms: i64) -> String {
    let total_secs = (ms.max(0) / 1000) as u64;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

pub(crate) fn should_restart_on_previous(position_ms: i64, previous_restarts: bool) -> bool {
    previous_restarts && position_ms > 3000
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_lyrica_response_and_tracks_active_line_with_delay() {
        let body = json!({
            "status": "success",
            "data": {
                "timed_lyrics": [
                    {"text": "First line", "start_time": 1000, "end_time": 4000},
                    {"text": "\u{266A}", "start_time": 5000, "end_time": 8000},
                    {"text": "Third line", "start_time": 10000, "end_time": 13000}
                ]
            }
        });
        let lines = parse_lyrica_response(&body).expect("lyrica parse should succeed");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text.as_deref(), Some("First line"));
        assert_eq!(lines[1].text, None);
        assert_eq!(active_lyric_index(&lines, 500, 0.0), None);
        assert_eq!(active_lyric_index(&lines, 1500, 0.0), Some(0));
        assert_eq!(active_lyric_index(&lines, 10500, 0.0), Some(2));
        // 1000ms positive delay pushes effective playback back 1s -> still at index 1
        assert_eq!(active_lyric_index(&lines, 10500, 1000.0), Some(1));
    }

    #[test]
    fn parses_tidal_websocket_update_and_cycles_spotify_repeat() {
        let msg = json!({
            "type": "update",
            "all": true,
            "fields": {
                "playing": true,
                "currentTime": 12.5,
                "duration": 180.0,
                "repeatMode": 1,
                "shuffle": true,
                "volume": 85,
                "coverUrl": "https://resources.tidal.com/images/cover.jpg",
                "track": {
                    "id": 9988,
                    "title": "Test Song",
                    "url": "http://www.tidal.com/track/9988",
                    "artist": {"name": "Test Artist"},
                    "album": {"title": "Test Album"}
                }
            }
        });
        let snap = parse_tidal_update(&msg, &TidalSnapshot::default()).expect("update parses");
        assert!(snap.connected);
        assert!(snap.is_playing);
        assert_eq!(snap.name, "Test Song");
        assert_eq!(snap.artist, "Test Artist");
        assert_eq!(snap.duration_ms, 180_000);
        assert_eq!(snap.position_ms, 12_500);
        assert_eq!(snap.volume, 85);

        assert_eq!(next_spotify_repeat("off"), "context");
        assert_eq!(next_spotify_repeat("context"), "track");
        assert_eq!(next_spotify_repeat("track"), "off");
        assert_eq!(format_duration_ms(125_000), "2:05");
        assert!(should_restart_on_previous(3500, true));
        assert!(!should_restart_on_previous(2500, true));
        assert_eq!(spotify_open_url("track", "abc", true), "spotify:track:abc");
        assert_eq!(
            spotify_open_url("track", "abc", false),
            "https://open.spotify.com/track/abc"
        );
    }
}
