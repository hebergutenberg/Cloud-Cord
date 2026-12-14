//! RichPresence unified multi-service activity builders & response parsers
//! (Equicord `src/equicordplugins/richPresence`, GPL-3.0-or-later).

use md5::{Digest, Md5};
use serde_json::{Value, json};
use std::sync::{LazyLock, Mutex};

pub const ID: &str = "RichPresence";

const ABS_APP_ID: &str = "1465608700626669630";
const GR_APP_ID: &str = "1465608476839317558";
const JF_APP_ID: &str = "1386327439344926820";
const ND_APP_ID: &str = "1470554657506984069";
const PX_APP_ID: &str = "1465608892058632305";
const SFM_APP_ID: &str = "1053240423712698388";
const TOSU_APP_ID: &str = "1420739570549784627";

#[derive(Clone, Debug, Default)]
pub struct RuntimeStatus {
    pub active_service: Option<String>,
    pub summary: String,
    pub last_error: Option<String>,
}

static STATUS: LazyLock<Mutex<RuntimeStatus>> =
    LazyLock::new(|| Mutex::new(RuntimeStatus::default()));

pub fn status_snapshot() -> RuntimeStatus {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

pub fn set_status(active_service: Option<&str>, summary: impl Into<String>, error: Option<String>) {
    if let Ok(mut s) = STATUS.lock() {
        s.active_service = active_service.map(str::to_owned);
        s.summary = summary.into();
        s.last_error = error;
    }
}

pub fn md5_hex(input: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn normalized_base_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub fn subsonic_now_playing_url(
    server_url: &str,
    username: &str,
    password: &str,
    salt: &str,
) -> Option<String> {
    let base = normalized_base_url(server_url)?;
    let token = md5_hex(&format!("{password}{salt}"));
    Some(format!(
        "{base}/rest/getNowPlaying.view?u={}&t={token}&s={}&v=1.12.0&c=cloudcord-rpc&f=json",
        percent_encode(username),
        percent_encode(salt)
    ))
}

pub fn subsonic_cover_url(
    server_url: &str,
    cover_art: &str,
    username: &str,
    password: &str,
    salt: &str,
) -> Option<String> {
    let base = normalized_base_url(server_url)?;
    let token = md5_hex(&format!("{password}{salt}"));
    Some(format!(
        "{base}/rest/getCoverArt?id={}&u={}&t={token}&s={}&v=1.12.0&c=cloudcord-rpc",
        percent_encode(cover_art),
        percent_encode(username),
        percent_encode(salt)
    ))
}

pub fn navidrome_format_template(
    template: &str,
    song: &str,
    artist: &str,
    album: &str,
    year: Option<i64>,
    duration_secs: Option<i64>,
) -> String {
    let dur = duration_secs
        .filter(|&d| d > 0)
        .map(|d| format!("{}:{:02}", d / 60, d % 60))
        .unwrap_or_default();
    let yr = year
        .filter(|&y| y > 0)
        .map(|y| y.to_string())
        .unwrap_or_default();
    template
        .replace("{song}", song)
        .replace("{artist}", artist)
        .replace("{album}", album)
        .replace("{year}", &yr)
        .replace("{duration}", &dur)
        .trim()
        .to_owned()
}

pub fn parse_navidrome_activity(
    body: &Value,
    username: &str,
    password: &str,
    server_url: &str,
    salt: &str,
    opts: &Value,
    now_ms: i64,
) -> Option<Value> {
    let entries = body["subsonic-response"]["nowPlaying"]["entry"].as_array()?;
    let target_user = username.trim();
    let entry = entries
        .iter()
        .find(|e| {
            target_user.is_empty()
                || e["username"]
                    .as_str()
                    .is_some_and(|u| u.eq_ignore_ascii_case(target_user))
        })
        .or_else(|| entries.first())?;
    let title = entry["title"].as_str().unwrap_or("Unknown Track");
    let artist = entry["artist"].as_str().unwrap_or("Unknown Artist");
    let album = entry["album"].as_str().unwrap_or("");
    let year = entry["year"].as_i64();
    let duration_secs = entry["duration"].as_i64().unwrap_or(0);
    let minutes_ago = entry["minutesAgo"].as_i64().unwrap_or(0);
    let state_str = entry["state"].as_str().unwrap_or("playing");
    let paused = state_str.eq_ignore_ascii_case("paused");
    if paused && opts["nd_hideOnPause"].as_bool().unwrap_or(true) {
        return None;
    }

    let act_type = opts["nd_activityType"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| opts["nd_activityType"].as_u64())
        .unwrap_or(2);
    let name_tpl = opts["nd_nameString"].as_str().unwrap_or("Navidrome");
    let name = if act_type == 0 {
        "Navidrome".to_owned()
    } else {
        let formatted =
            navidrome_format_template(name_tpl, title, artist, album, year, Some(duration_secs));
        if formatted.is_empty() {
            "Navidrome".to_owned()
        } else {
            formatted
        }
    };
    let details = navidrome_format_template(
        opts["nd_detailsString"].as_str().unwrap_or("{song}"),
        title,
        artist,
        album,
        year,
        Some(duration_secs),
    );
    let mut state_line = navidrome_format_template(
        opts["nd_stateString"].as_str().unwrap_or("{artist}"),
        title,
        artist,
        album,
        year,
        Some(duration_secs),
    );
    if paused {
        state_line = if state_line.is_empty() {
            "Paused".to_owned()
        } else {
            format!("{state_line} (Paused)")
        };
    }

    let client_id = opts["nd_clientId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(ND_APP_ID);
    let elapsed_ms = minutes_ago.max(0) * 60_000;
    let start_ms = now_ms - elapsed_ms;
    let end_ms = (duration_secs > 0 && !paused).then_some(start_ms + duration_secs * 1000);

    let mut assets = serde_json::Map::new();
    if opts["nd_albumArtMode"].as_str() == Some("instance")
        && let Some(cover_id) = entry["coverArt"].as_str()
        && let Some(cover_url) = subsonic_cover_url(server_url, cover_id, username, password, salt)
    {
        assets.insert("large_image".to_owned(), json!(cover_url));
    }
    if opts["nd_showAlbum"].as_bool().unwrap_or(true) {
        let large_text = navidrome_format_template(
            opts["nd_largeTextString"].as_str().unwrap_or("{album}"),
            title,
            artist,
            album,
            year,
            Some(duration_secs),
        );
        if !large_text.is_empty() {
            assets.insert("large_text".to_owned(), json!(large_text));
        }
    }
    if opts["nd_showSmallImage"].as_bool().unwrap_or(false) {
        assets.insert("small_text".to_owned(), json!("Navidrome"));
    }

    let status_display_type = match opts["nd_statusDisplayType"].as_str().unwrap_or("artist") {
        "off" => Some(0),
        "track" => Some(2),
        _ => Some(1),
    };

    Some(build_activity(
        client_id,
        &name,
        if paused { 0 } else { act_type },
        non_empty(&details),
        non_empty(&state_line),
        status_display_type,
        Some(start_ms),
        end_ms,
        Value::Object(assets),
        Vec::new(),
    ))
}

pub fn parse_abs_activity(body: &Value, server_url: &str, now_ms: i64) -> Option<Value> {
    let sessions = body["sessions"].as_array().or_else(|| body.as_array())?;
    let session = sessions.first()?;
    let meta = &session["mediaMetadata"];
    let title = session["displayTitle"]
        .as_str()
        .or_else(|| meta["title"].as_str())?;
    let author = session["displayAuthor"]
        .as_str()
        .or_else(|| meta["authorName"].as_str())
        .unwrap_or("Audiobookshelf");
    let duration_ms = session["duration"].as_f64().map(|d| (d * 1000.0) as i64);
    let current_ms = session["currentTime"]
        .as_f64()
        .map(|t| (t * 1000.0) as i64)
        .unwrap_or(0);
    let start_ms = now_ms - current_ms;
    let end_ms = duration_ms.filter(|&d| d > 0).map(|d| start_ms + d);
    let library_item_id = session["libraryItemId"].as_str().unwrap_or("");
    let mut assets = serde_json::Map::new();
    if !library_item_id.is_empty()
        && let Some(base) = normalized_base_url(server_url)
    {
        assets.insert(
            "large_image".to_owned(),
            json!(format!("{base}/api/items/{library_item_id}/cover")),
        );
    }
    assets.insert("large_text".to_owned(), json!(title));
    Some(build_activity(
        ABS_APP_ID,
        "Audiobookshelf",
        2,
        Some(title),
        Some(author),
        Some(2),
        Some(start_ms),
        end_ms,
        Value::Object(assets),
        Vec::new(),
    ))
}

pub fn parse_gensokyo_activity(body: &Value, now_ms: i64) -> Option<Value> {
    let song = &body["SONGINFO"];
    let title = song["TITLE"].as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let artist = song["ARTIST"].as_str().unwrap_or("Gensokyo Radio").trim();
    let album = song["ALBUM"].as_str().unwrap_or("").trim();
    let played = body["TIMES"]["PLAYED"].as_i64().unwrap_or(0);
    let duration = body["TIMES"]["DURATION"].as_i64().unwrap_or(0);
    let start_ms = now_ms - played.max(0) * 1000;
    let end_ms = (duration > 0).then_some(start_ms + duration * 1000);
    let mut assets = serde_json::Map::new();
    if let Some(art) = body["MISC"]["ALBUMART"].as_str().filter(|s| !s.is_empty()) {
        let art_url = if art.starts_with("http") {
            art.to_owned()
        } else {
            format!("https://gensokyoradio.net/images/albums/200/{art}")
        };
        assets.insert("large_image".to_owned(), json!(art_url));
    }
    if !album.is_empty() {
        assets.insert("large_text".to_owned(), json!(album));
    }
    Some(build_activity(
        GR_APP_ID,
        "Gensokyo Radio",
        2,
        Some(title),
        non_empty(artist),
        Some(1),
        Some(start_ms),
        end_ms,
        Value::Object(assets),
        Vec::new(),
    ))
}

pub fn parse_statsfm_activity(
    body: &Value,
    username: &str,
    opts: &Value,
    now_ms: i64,
) -> Option<Value> {
    if opts["sfm_shareSong"].as_bool() == Some(false) {
        return None;
    }
    let item = &body["item"];
    let track = &item["track"];
    let song = track["name"].as_str()?.trim();
    if song.is_empty() {
        return None;
    }
    let artists: Vec<&str> = track["artists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str())
        .collect();
    let artist = if artists.is_empty() {
        "Unknown Artist".to_owned()
    } else {
        artists.join(", ")
    };
    let album = track["albums"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|a| a["name"].as_str())
        .unwrap_or("");
    let album_art = track["albums"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|a| a["image"].as_str());
    let progress_ms = item["progressMs"].as_i64().unwrap_or(0);
    let duration_ms = track["durationMs"].as_i64().unwrap_or(0);
    let start_ms = now_ms - progress_ms.max(0);
    let end_ms = (duration_ms > 0).then_some(start_ms + duration_ms);

    let custom_status_name = opts["sfm_statusName"].as_str().unwrap_or("Stats.fm");
    let name = match opts["sfm_nameFormat"].as_str().unwrap_or("status-name") {
        "artist-first" => format!("{artist} - {song}"),
        "song-first" => format!("{song} - {artist}"),
        "artist" => artist.clone(),
        "song" => song.to_owned(),
        "album" if !album.is_empty() => album.to_owned(),
        "service-name" => "Stats.fm".to_owned(),
        _ => custom_status_name.to_owned(),
    };
    let mut assets = serde_json::Map::new();
    if opts["sfm_alwaysHideArt"].as_bool() != Some(true)
        && let Some(img) = album_art
    {
        assets.insert("large_image".to_owned(), json!(img));
    }
    if !album.is_empty() {
        assets.insert("large_text".to_owned(), json!(album));
    }
    let mut buttons = Vec::new();
    if opts["sfm_shareUsername"].as_bool().unwrap_or(false) && !username.trim().is_empty() {
        buttons.push((
            format!("Stats.fm (@{})", username.trim()),
            format!("https://stats.fm/user/{}", percent_encode(username.trim())),
        ));
    }
    let act_type = if opts["sfm_useListeningStatus"].as_bool().unwrap_or(true) {
        2
    } else {
        0
    };
    Some(build_activity(
        SFM_APP_ID,
        &name,
        act_type,
        Some(song),
        Some(&artist),
        Some(1),
        Some(start_ms),
        end_ms,
        Value::Object(assets),
        buttons,
    ))
}

pub fn parse_jellyfin_activity(
    body: &Value,
    server_url: &str,
    opts: &Value,
    now_ms: i64,
) -> Option<Value> {
    let sessions = body.as_array()?;
    let want_user = opts["jf_userId"].as_str().map(str::trim).unwrap_or("");
    let session = sessions.iter().find(|s| {
        let has_item = s["NowPlayingItem"].is_object();
        let user_ok = want_user.is_empty()
            || s["UserId"].as_str() == Some(want_user)
            || s["UserName"]
                .as_str()
                .is_some_and(|u| u.eq_ignore_ascii_case(want_user));
        has_item && user_ok
    })?;
    let item = &session["NowPlayingItem"];
    let title = item["Name"].as_str()?;
    let paused = session["PlayState"]["IsPaused"].as_bool().unwrap_or(false);
    if paused && !opts["jf_showPausedState"].as_bool().unwrap_or(true) {
        return None;
    }
    let kind = item["Type"].as_str().unwrap_or("Movie");
    let series = item["SeriesName"].as_str();
    let season = item["ParentIndexNumber"].as_u64();
    let episode = item["IndexNumber"].as_u64();
    let details = if kind == "Episode"
        && let Some(series_name) = series
    {
        if opts["jf_showEpisodeName"].as_bool().unwrap_or(false) {
            format!("{series_name} - {title}")
        } else {
            series_name.to_owned()
        }
    } else {
        title.to_owned()
    };
    let ep_short = opts["jf_episodeFormat"].as_str() == Some("short");
    let mut state = match (kind, season, episode) {
        ("Episode", Some(s), Some(e)) => {
            if ep_short {
                format!("S{s:02}E{e:02}")
            } else {
                format!("Season {s}, Episode {e}")
            }
        }
        ("Audio", _, _) => item["Artists"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .unwrap_or("Jellyfin")
            .to_owned(),
        _ => item["ProductionYear"]
            .as_u64()
            .map(|y| y.to_string())
            .unwrap_or_default(),
    };
    if paused {
        state = if state.is_empty() {
            "Paused".to_owned()
        } else {
            format!("{state} (Paused)")
        };
    }

    let pos_ticks = session["PlayState"]["PositionTicks"].as_i64().unwrap_or(0);
    let len_ticks = item["RunTimeTicks"].as_i64().unwrap_or(0);
    let start_ms = now_ms - pos_ticks / 10_000;
    let end_ms = (!paused && len_ticks > 0).then_some(start_ms + len_ticks / 10_000);

    let act_type = match opts["jf_overrideType"].as_str().unwrap_or("off") {
        "listening" => 2,
        "watching" => 3,
        "playing" => 0,
        _ => {
            if kind == "Audio" {
                2
            } else {
                3
            }
        }
    };
    let name = match opts["jf_nameDisplay"].as_str().unwrap_or("default") {
        "custom" => opts["jf_customName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Jellyfin")
            .to_owned(),
        "title" => title.to_owned(),
        _ => "Jellyfin".to_owned(),
    };

    let mut assets = serde_json::Map::new();
    if !opts["jf_privacyMode"].as_bool().unwrap_or(false)
        && let Some(base) = normalized_base_url(server_url)
    {
        let cover_id = if opts["jf_coverType"].as_str() == Some("series") {
            item["SeriesId"].as_str().or_else(|| item["Id"].as_str())
        } else {
            item["Id"].as_str()
        };
        if let Some(id) = cover_id {
            assets.insert(
                "large_image".to_owned(),
                json!(format!("{base}/Items/{id}/Images/Primary")),
            );
        }
    }

    Some(build_activity(
        JF_APP_ID,
        &name,
        act_type,
        non_empty(&details),
        non_empty(&state),
        Some(2),
        Some(start_ms),
        end_ms,
        Value::Object(assets),
        Vec::new(),
    ))
}

pub fn parse_plex_activity(
    body: &Value,
    server_url: &str,
    opts: &Value,
    now_ms: i64,
) -> Option<Value> {
    let items = body["MediaContainer"]["Metadata"].as_array()?;
    let want_user = opts["px_username"].as_str().map(str::trim).unwrap_or("");
    let item = items.iter().find(|m| {
        want_user.is_empty()
            || m["User"]["title"]
                .as_str()
                .is_some_and(|u| u.eq_ignore_ascii_case(want_user))
    })?;
    let title = item["title"].as_str()?;
    let player_state = item["Player"]["state"].as_str().unwrap_or("playing");
    let paused = player_state.eq_ignore_ascii_case("paused");
    if paused && !opts["px_showPausedState"].as_bool().unwrap_or(true) {
        return None;
    }
    let kind = item["type"].as_str().unwrap_or("movie");
    let details = match kind {
        "episode" => {
            let show = item["grandparentTitle"].as_str().unwrap_or("Plex");
            if opts["px_showEpisodeName"].as_bool().unwrap_or(true) {
                format!("{show} - {title}")
            } else {
                show.to_owned()
            }
        }
        "track" => title.to_owned(),
        _ => title.to_owned(),
    };
    let mut state = match kind {
        "episode" => {
            let s = item["parentIndex"].as_u64().unwrap_or(1);
            let e = item["index"].as_u64().unwrap_or(1);
            format!("S{s:02}E{e:02}")
        }
        "track" => item["grandparentTitle"]
            .as_str()
            .unwrap_or("Unknown Artist")
            .to_owned(),
        _ => item["year"]
            .as_u64()
            .map(|y| y.to_string())
            .unwrap_or_default(),
    };
    if paused {
        state = if state.is_empty() {
            "Paused".to_owned()
        } else {
            format!("{state} (Paused)")
        };
    }

    let offset_ms = item["viewOffset"].as_i64().unwrap_or(0);
    let duration_ms = item["duration"].as_i64().unwrap_or(0);
    let start_ms = now_ms - offset_ms;
    let end_ms = (!paused && duration_ms > 0).then_some(start_ms + duration_ms);

    let mut assets = serde_json::Map::new();
    if opts["px_showCover"].as_bool().unwrap_or(false)
        && !opts["px_privacyMode"].as_bool().unwrap_or(false)
        && let Some(thumb) = item["thumb"].as_str()
        && let Some(base) = normalized_base_url(server_url)
    {
        assets.insert("large_image".to_owned(), json!(format!("{base}{thumb}")));
    }

    let act_type = if kind == "track" { 2 } else { 3 };
    Some(build_activity(
        PX_APP_ID,
        "Plex",
        act_type,
        non_empty(&details),
        non_empty(&state),
        Some(2),
        Some(start_ms),
        end_ms,
        Value::Object(assets),
        Vec::new(),
    ))
}

pub fn parse_tosu_activity(body: &Value, privacy: bool) -> Option<Value> {
    let state_num = body["state"]["number"].as_u64()?;
    let meta = &body["beatmap"];
    let title = meta["title"]
        .as_str()
        .or_else(|| body["menu"]["bm"]["metadata"]["title"].as_str())
        .unwrap_or("osu!");
    let artist = meta["artist"]
        .as_str()
        .or_else(|| body["menu"]["bm"]["metadata"]["artist"].as_str())
        .unwrap_or("");
    let diff = meta["version"]
        .as_str()
        .or_else(|| body["menu"]["bm"]["metadata"]["difficulty"].as_str())
        .unwrap_or("");
    let status_word = match state_num {
        2 => "Playing",
        1 => "Editing",
        7 => "Results",
        11 => "Multiplayer",
        _ => "Menu",
    };
    let details = if privacy {
        format!("{status_word} in osu!")
    } else if !artist.is_empty() {
        format!("{artist} - {title}")
    } else {
        title.to_owned()
    };
    let state = if privacy || diff.is_empty() {
        status_word.to_owned()
    } else {
        format!("[{diff}] ({status_word})")
    };
    Some(build_activity(
        TOSU_APP_ID,
        "osu!",
        0,
        non_empty(&details),
        non_empty(&state),
        None,
        None,
        None,
        json!({}),
        Vec::new(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn build_activity(
    application_id: &str,
    name: &str,
    activity_type: u64,
    details: Option<&str>,
    state: Option<&str>,
    status_display_type: Option<u64>,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    assets: Value,
    buttons: Vec<(String, String)>,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("application_id".to_owned(), json!(application_id));
    obj.insert("name".to_owned(), json!(name));
    obj.insert("type".to_owned(), json!(activity_type));
    obj.insert("flags".to_owned(), json!(1));
    if let Some(d) = details {
        obj.insert("details".to_owned(), json!(d));
    }
    if let Some(s) = state {
        obj.insert("state".to_owned(), json!(s));
    }
    if let Some(dt) = status_display_type {
        obj.insert("status_display_type".to_owned(), json!(dt));
    }
    if start_ms.is_some() || end_ms.is_some() {
        let mut ts = serde_json::Map::new();
        if let Some(s) = start_ms {
            ts.insert("start".to_owned(), json!(s));
        }
        if let Some(e) = end_ms {
            ts.insert("end".to_owned(), json!(e));
        }
        obj.insert("timestamps".to_owned(), Value::Object(ts));
    }
    if let Some(map) = assets.as_object()
        && !map.is_empty()
    {
        obj.insert("assets".to_owned(), assets);
    }
    if !buttons.is_empty() {
        let labels: Vec<String> = buttons.iter().map(|(l, _)| l.clone()).collect();
        let urls: Vec<String> = buttons.iter().map(|(_, u)| u.clone()).collect();
        obj.insert("buttons".to_owned(), json!(labels));
        obj.insert("metadata".to_owned(), json!({ "button_urls": urls }));
    }
    Value::Object(obj)
}

fn non_empty(s: &str) -> Option<&str> {
    let t = s.trim();
    (!t.is_empty()).then_some(t)
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_subsonic_auth_token_using_md5() {
        assert_eq!(md5_hex("sesamec19b2d"), "26719a1196d2a940705a59634eb18eab");
        let url =
            subsonic_now_playing_url("https://music.example.com/", "alice", "sesame", "c19b2d")
                .unwrap();
        assert!(url.contains("t=26719a1196d2a940705a59634eb18eab&s=c19b2d"));
    }

    #[test]
    fn parses_navidrome_statsfm_and_gensokyo_payloads() {
        let nd = json!({
            "subsonic-response": {
                "nowPlaying": {
                    "entry": [{
                        "username": "alice",
                        "title": "Bad Apple!!",
                        "artist": "Alstroemeria Records",
                        "album": "Lovelight",
                        "duration": 318,
                        "minutesAgo": 1
                    }]
                }
            }
        });
        let opts = json!({
            "nd_activityType": "2",
            "nd_detailsString": "{song}",
            "nd_stateString": "{artist}",
            "nd_largeTextString": "{album}",
            "nd_showAlbum": true,
            "nd_hideOnPause": true
        });
        let act = parse_navidrome_activity(
            &nd,
            "alice",
            "pw",
            "https://nd.local",
            "salt",
            &opts,
            1_000_000,
        )
        .unwrap();
        assert_eq!(act["details"], json!("Bad Apple!!"));
        assert_eq!(act["state"], json!("Alstroemeria Records"));
        assert_eq!(act["assets"]["large_text"], json!("Lovelight"));

        let sfm = json!({
            "item": {
                "progressMs": 12_000,
                "track": {
                    "name": "Night of Nights",
                    "durationMs": 180_000,
                    "artists": [{"name": "COOL&CREATE"}],
                    "albums": [{"name": "Flowering ERIN", "image": "https://i.scdn.co/abc"}]
                }
            }
        });
        let sfm_act =
            parse_statsfm_activity(&sfm, "alice", &json!({"sfm_shareSong": true}), 500_000)
                .unwrap();
        assert_eq!(sfm_act["details"], json!("Night of Nights"));

        let gr = json!({
            "SONGINFO": {"TITLE": "U.N. Owen Was Her?", "ARTIST": "ZUN", "ALBUM": "EoSD"},
            "TIMES": {"PLAYED": 10, "DURATION": 200},
            "MISC": {"ALBUMART": "eosd.jpg"}
        });
        let gr_act = parse_gensokyo_activity(&gr, 200_000).unwrap();
        assert_eq!(gr_act["name"], json!("Gensokyo Radio"));
        assert_eq!(gr_act["details"], json!("U.N. Owen Was Her?"));
    }
}
