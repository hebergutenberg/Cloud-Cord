//! Core protocol, link parsers, and service renderers for `SongSpotlight`
//! (`Equicord/src/equicordplugins/songSpotlight.desktop` + `@song-spotlight/api`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ID: &str = "SongSpotlight";
pub const API_BASE: &str = "https://dc.songspotlight.nexpid.xyz/";
pub const OAUTH_CLIENT_ID: &str = "1157745434140344321";
pub const OAUTH_REDIRECT_URL: &str = "https://dc.songspotlight.nexpid.xyz/api/auth/authorize";
pub const SONG_LIMIT: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub service: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPreview {
    #[serde(rename = "previewUrl")]
    pub preview_url: String,
    pub duration: u64,
    #[serde(rename = "previewStart", default)]
    pub preview_start: Option<u64>,
    #[serde(rename = "previewSlice", default)]
    pub preview_slice: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderEntry {
    pub label: String,
    pub sublabel: String,
    pub link: String,
    pub explicit: bool,
    pub audio: Option<AudioPreview>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderForm {
    Single,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderSongInfo {
    pub form: RenderForm,
    pub label: String,
    pub sublabel: String,
    pub link: Option<String>,
    pub explicit: bool,
    #[serde(rename = "thumbnailUrl")]
    pub thumbnail_url: Option<String>,
    pub audio: Option<AudioPreview>,
    #[serde(default)]
    pub list: Vec<RenderEntry>,
    #[serde(rename = "expiresAt", default)]
    pub expires_at_ms: Option<u64>,
}

pub fn song_id(song: &Song) -> String {
    format!("{}:{}:{}", song.service, song.kind, song.id)
}

pub fn service_label(service: &str) -> &'static str {
    match service {
        "spotify" => "Spotify",
        "applemusic" => "Apple Music",
        "soundcloud" => "Soundcloud",
        "tidal" => "Tidal",
        "song.link" => "song.link",
        _ => "Music",
    }
}

pub const SUPPORTED_LABELS: &str = "song.link, Apple Music, Soundcloud, Spotify, Tidal";

pub fn is_list_layout(song: &Song, render: Option<&RenderSongInfo>) -> bool {
    render.is_some_and(|r| r.form == RenderForm::List)
        || !matches!(song.kind.as_str(), "track" | "song")
}

pub fn format_duration_ms(duration_ms: u64) -> String {
    let seconds = duration_ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn format_cover_tooltip(song: &Song, render: &RenderSongInfo) -> String {
    if matches!(song.kind.as_str(), "user" | "artist") {
        format!("{}'s {}", render.label, render.sublabel)
    } else {
        format!("{} by {}", render.label, render.sublabel)
    }
}

pub fn clean_url(raw: &str) -> Option<String> {
    let mut url = url::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let _ = url.set_scheme("https");
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let _ = url.set_port(None);
    url.set_query(None);
    url.set_fragment(None);
    Some(url.as_str().trim_end_matches('/').to_owned())
}

pub fn parse_next_data_json(html: &str) -> Option<Value> {
    let marker = "id=\"__NEXT_DATA__\" type=\"application/json\">";
    let start = html.find(marker)? + marker.len();
    let end = html[start..].find("</script>")?;
    serde_json::from_str(&html[start..start + end]).ok()
}

pub fn decode_b64_json(raw: &str) -> Option<Value> {
    use base64::Engine as _;
    let padded = raw.replace('_', "=");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(padded.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(raw.as_bytes()))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn extract_soundcloud_expiry(url: &str) -> Option<u64> {
    let parsed = url::Url::parse(url).ok()?;
    let policy = parsed
        .query_pairs()
        .find(|(k, _)| k == "Policy")
        .map(|(_, v)| v.into_owned())?;
    let val = decode_b64_json(&policy)?;
    val["Statement"][0]["Condition"]["DateLessThan"]["AWS:EpochTime"]
        .as_u64()
        .map(|sec| sec.saturating_mul(1000))
}

pub fn extract_tidal_expiry(url: &str) -> Option<u64> {
    let parsed = url::Url::parse(url).ok()?;
    let token = parsed
        .query_pairs()
        .find(|(k, _)| k == "token")
        .map(|(_, v)| v.into_owned())?;
    let first = token.split('~').next()?;
    let secs: u64 = first.parse().ok()?;
    Some(secs.saturating_mul(1000))
}

pub fn spotify_from_uri(uri: &str) -> Option<String> {
    let mut parts = uri.split(':');
    if parts.next()? == "spotify"
        && let (Some(kind), Some(id)) = (parts.next(), parts.next())
        && !kind.is_empty()
        && !id.is_empty()
    {
        return Some(format!("https://open.spotify.com/{kind}/{id}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn song_helpers_match_equicord_format() {
        let track = Song {
            service: "spotify".into(),
            kind: "track".into(),
            id: "123".into(),
        };
        assert_eq!(song_id(&track), "spotify:track:123");
        assert!(!is_list_layout(&track, None));
        assert_eq!(format_duration_ms(30_400), "0:30");
        assert_eq!(format_duration_ms(125_000), "2:05");
        let artist = Song {
            service: "soundcloud".into(),
            kind: "user".into(),
            id: "914653456".into(),
        };
        assert!(is_list_layout(&artist, None));
        assert_eq!(
            clean_url("http://open.spotify.com:80/track/abc/?si=xyz#frag"),
            Some("https://open.spotify.com/track/abc".to_owned())
        );
    }

    #[test]
    fn parse_next_data_and_expiry_work() {
        let html = r#"<html><script id="__NEXT_DATA__" type="application/json">{"ok":true}</script></html>"#;
        assert_eq!(
            parse_next_data_json(html),
            Some(serde_json::json!({"ok": true}))
        );
        assert_eq!(
            extract_tidal_expiry("https://audio.tidal.com/x.mp4?token=1700000000~sig"),
            Some(1_700_000_000_000)
        );
    }
}
