//! MusicRichPresence (`src/plugins/musicRichPresence/{index.tsx,lastfm.ts,listenbrainz.ts}`, GPL-3.0-or-later):
//! URL construction, scrobbler response parsing, and Discord rich presence activity formatting for Last.fm and ListenBrainz.

use serde_json::{Value, json};

pub(crate) const APP_ID: &str = "1108588077900898414";
pub(crate) const LASTFM_SHARED_API_KEY: &str = "790c37d90400163a5a5fe00d6ca32ef0";
pub(crate) const LASTFM_LOGO_URL: &str =
    "https://cdn.discordapp.com/app-assets/1108588077900898414/1108594022923730984.png";
pub(crate) const LISTENBRAINZ_LOGO_URL: &str =
    "https://listenbrainz.org/static/img/listenbrainz_logo_icon.svg";
pub(crate) const LASTFM_PLACEHOLDER_URL: &str =
    "https://lastfm.freetls.fastly.net/i/u/300x300/2a96cbd8b46e442fc41c2b86b821562f.png";
const PLACEHOLDER_HASH: &str = "2a96cbd8b46e442fc41c2b86b821562f";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrobblerBackend {
    LastFm,
    ListenBrainz,
    ListenBrainzCompatible,
}

impl ScrobblerBackend {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "listenbrainz" => Self::ListenBrainz,
            "listenbrainz-compatible" => Self::ListenBrainzCompatible,
            _ => Self::LastFm,
        }
    }

    pub(crate) fn service_label(self) -> &'static str {
        match self {
            Self::LastFm => "Last.fm",
            Self::ListenBrainz | Self::ListenBrainzCompatible => "ListenBrainz",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusDisplayType {
    Off,
    Artist,
    Track,
}

impl StatusDisplayType {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "off" => Self::Off,
            "track" => Self::Track,
            _ => Self::Artist,
        }
    }

    pub(crate) fn wire_value(self) -> Option<u64> {
        match self {
            Self::Off => None,
            Self::Artist => Some(1),
            Self::Track => Some(2),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameFormat {
    StatusName,
    ServiceName,
    ArtistFirst,
    SongFirst,
    ArtistOnly,
    SongOnly,
    AlbumOnly,
}

impl NameFormat {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "service-name" => Self::ServiceName,
            "artist-first" => Self::ArtistFirst,
            "song-first" => Self::SongFirst,
            "artist" => Self::ArtistOnly,
            "song" => Self::SongOnly,
            "album" => Self::AlbumOnly,
            _ => Self::StatusName,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MissingArt {
    Logo,
    Placeholder,
}

impl MissingArt {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "placeholder" => Self::Placeholder,
            _ => Self::Logo,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub backend: ScrobblerBackend,
    pub instance_base_url: String,
    pub instance_api_base_url: String,
    pub api_key: String,
    pub username: String,
    pub share_username: bool,
    pub clickable_links: bool,
    pub hide_with_spotify: bool,
    pub hide_with_activity: bool,
    pub status_name: String,
    pub status_display_type: StatusDisplayType,
    pub name_format: NameFormat,
    pub use_listening_status: bool,
    pub missing_art: MissingArt,
    pub show_logo: bool,
    pub show_album_cover: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NowPlaying {
    pub song: String,
    pub artist: String,
    pub album: String,
    pub track_url: Option<String>,
    pub artist_url: Option<String>,
    pub image_url: Option<String>,
    pub release_mbid: Option<String>,
    pub recording_mbid: Option<String>,
}

pub(crate) fn lastfm_recent_tracks_url(api_key: &str, username: &str) -> String {
    let key = if api_key.trim().is_empty() {
        LASTFM_SHARED_API_KEY
    } else {
        api_key.trim()
    };
    format!(
        "https://ws.audioscrobbler.com/2.0/?method=user.getrecenttracks&api_key={}&user={}&format=json&limit=1",
        super::encode_query_component(key),
        super::encode_query_component(username.trim()),
    )
}

pub(crate) fn normalize_base_url(raw: &str, default_base: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return default_base.to_owned();
    }
    s.trim_end_matches('/').to_owned()
}

pub(crate) fn listenbrainz_playing_now_url(cfg: &Settings) -> String {
    let api_base = match cfg.backend {
        ScrobblerBackend::ListenBrainz => "https://api.listenbrainz.org".to_owned(),
        _ => normalize_base_url(&cfg.instance_api_base_url, "https://api.listenbrainz.org"),
    };
    format!(
        "{api_base}/1/user/{}/playing-now",
        super::encode_query_component(cfg.username.trim()),
    )
}

pub(crate) fn cover_art_url(release_mbid: &str) -> String {
    format!(
        "https://coverartarchive.org/release/{}/front-250",
        super::encode_query_component(release_mbid)
    )
}

pub(crate) fn musicbrainz_recording_url(recording_mbid: &str) -> String {
    format!(
        "https://musicbrainz.org/ws/2/recording/{}?inc=releases&fmt=json",
        super::encode_query_component(recording_mbid)
    )
}

pub(crate) fn parse_lastfm_now_playing(body: &Value) -> Option<NowPlaying> {
    if body.get("error").is_some() {
        return None;
    }
    let track = body["recenttracks"]["track"].as_array()?.first()?;
    if track["@attr"]["nowplaying"].as_str() != Some("true") {
        return None;
    }
    let song = track["name"].as_str()?.trim().to_owned();
    if song.is_empty() {
        return None;
    }
    let artist = track["artist"]["#text"]
        .as_str()
        .or_else(|| track["artist"]["name"].as_str())
        .unwrap_or_default()
        .trim()
        .to_owned();
    let album = track["album"]["#text"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let track_url = track["url"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let image_url = track["image"]
        .as_array()
        .and_then(|imgs| imgs.iter().rev().find_map(|img| img["#text"].as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(PLACEHOLDER_HASH))
        .map(str::to_owned);
    Some(NowPlaying {
        song,
        artist,
        album,
        track_url: track_url.clone(),
        artist_url: track_url
            .as_ref()
            .and_then(|u| u.split("/_/").next().map(str::to_owned)),
        image_url,
        release_mbid: None,
        recording_mbid: None,
    })
}

pub(crate) fn parse_listenbrainz_now_playing(body: &Value) -> Option<NowPlaying> {
    let listen = body["payload"]["listens"].as_array()?.first()?;
    let meta = &listen["track_metadata"];
    let song = meta["track_name"].as_str()?.trim().to_owned();
    if song.is_empty() {
        return None;
    }
    let artist = meta["artist_name"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let album = meta["release_name"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let info = &meta["additional_info"];
    let mapping = &meta["mbid_mapping"];
    let release_mbid = info["release_mbid"]
        .as_str()
        .or_else(|| mapping["release_mbid"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let recording_mbid = info["recording_mbid"]
        .as_str()
        .or_else(|| mapping["recording_mbid"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let track_url = recording_mbid
        .as_ref()
        .map(|id| format!("https://musicbrainz.org/recording/{id}"))
        .or_else(|| {
            info["origin_url"]
                .as_str()
                .map(str::trim)
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
                .map(str::to_owned)
        });
    Some(NowPlaying {
        song,
        artist,
        album,
        track_url,
        artist_url: None,
        image_url: release_mbid.as_deref().map(cover_art_url),
        release_mbid,
        recording_mbid,
    })
}

pub(crate) fn extract_release_mbid_from_musicbrainz(body: &Value) -> Option<String> {
    body["releases"]
        .as_array()?
        .iter()
        .find_map(|rel| rel["id"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn format_activity_name(cfg: &Settings, track: &NowPlaying) -> String {
    let fallback_status = if cfg.status_name.trim().is_empty() {
        "some music"
    } else {
        cfg.status_name.trim()
    };
    let name = match cfg.name_format {
        NameFormat::StatusName => fallback_status.to_owned(),
        NameFormat::ServiceName => cfg.backend.service_label().to_owned(),
        NameFormat::ArtistFirst => format!("{} - {}", track.artist, track.song),
        NameFormat::SongFirst => format!("{} - {}", track.song, track.artist),
        NameFormat::ArtistOnly => track.artist.clone(),
        NameFormat::SongOnly => track.song.clone(),
        NameFormat::AlbumOnly => {
            if track.album.is_empty() {
                track.song.clone()
            } else {
                track.album.clone()
            }
        }
    };
    if name.trim().is_empty() {
        fallback_status.to_owned()
    } else {
        name
    }
}

/// Builds a Discord `LOCAL_ACTIVITY_UPDATE`-compatible JSON object for `LocalActivityStore`.
pub(crate) fn build_activity_value(
    cfg: &Settings,
    track: &NowPlaying,
    large_asset: Option<&str>,
    small_asset: Option<&str>,
) -> Value {
    let name = format_activity_name(cfg, track);
    let activity_type: u64 = if cfg.use_listening_status { 2 } else { 0 };
    let mut obj = json!({
        "application_id": APP_ID,
        "name": name,
        "type": activity_type,
        "flags": 1,
    });
    if !track.song.is_empty() {
        obj["details"] = json!(track.song);
    }
    if cfg.clickable_links
        && let Some(url) = track.track_url.as_deref()
    {
        obj["details_url"] = json!(url);
    }
    if !track.artist.is_empty() {
        obj["state"] = json!(track.artist);
    }
    if cfg.clickable_links
        && let Some(url) = track.artist_url.as_deref()
    {
        obj["state_url"] = json!(url);
    }
    if let Some(display_type) = cfg.status_display_type.wire_value() {
        obj["status_display_type"] = json!(display_type);
    }
    let mut assets = serde_json::Map::new();
    if let Some(large) = large_asset.filter(|s| !s.is_empty()) {
        assets.insert("large_image".to_owned(), json!(large));
        if !track.album.is_empty() {
            assets.insert("large_text".to_owned(), json!(track.album));
        }
    }
    if cfg.show_logo
        && let Some(small) = small_asset.filter(|s| !s.is_empty())
    {
        assets.insert("small_image".to_owned(), json!(small));
        assets.insert(
            "small_text".to_owned(),
            json!(format!("Scrobbling with {}", cfg.backend.service_label())),
        );
    }
    if !assets.is_empty() {
        obj["assets"] = Value::Object(assets);
    }
    if cfg.share_username && !cfg.username.trim().is_empty() {
        let user = super::encode_query_component(cfg.username.trim());
        let (label, profile_url) = match cfg.backend {
            ScrobblerBackend::LastFm => (
                "View Last.fm Profile",
                format!("https://www.last.fm/user/{user}"),
            ),
            ScrobblerBackend::ListenBrainz => (
                "View ListenBrainz Profile",
                format!("https://listenbrainz.org/user/{user}"),
            ),
            ScrobblerBackend::ListenBrainzCompatible => {
                let base = normalize_base_url(&cfg.instance_base_url, LISTENBRAINZ_WEB_FALLBACK);
                ("View Music Profile", format!("{base}/user/{user}"))
            }
        };
        obj["buttons"] = json!([label]);
        obj["metadata"] = json!({ "button_urls": [profile_url] });
    }
    obj
}

const LISTENBRAINZ_WEB_FALLBACK: &str = "https://listenbrainz.org";

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cfg() -> Settings {
        Settings {
            backend: ScrobblerBackend::LastFm,
            instance_base_url: String::new(),
            instance_api_base_url: String::new(),
            api_key: String::new(),
            username: "tester".to_owned(),
            share_username: true,
            clickable_links: true,
            hide_with_spotify: true,
            hide_with_activity: false,
            status_name: "some music".to_owned(),
            status_display_type: StatusDisplayType::Artist,
            name_format: NameFormat::SongFirst,
            use_listening_status: true,
            missing_art: MissingArt::Logo,
            show_logo: true,
            show_album_cover: true,
        }
    }

    #[test]
    fn parses_lastfm_now_playing_and_ignores_stopped_track() {
        let playing = json!({
            "recenttracks": {
                "track": [{
                    "name": "Track One",
                    "artist": { "#text": "Artist One" },
                    "album": { "#text": "Album One" },
                    "url": "https://www.last.fm/music/Artist+One/_/Track+One",
                    "image": [
                        { "#text": "https://lastfm.freetls.fastly.net/i/u/300x300/abc.png" }
                    ],
                    "@attr": { "nowplaying": "true" }
                }]
            }
        });
        let np = parse_lastfm_now_playing(&playing).unwrap();
        assert_eq!(np.song, "Track One");
        assert_eq!(np.artist, "Artist One");
        assert_eq!(
            np.artist_url.as_deref(),
            Some("https://www.last.fm/music/Artist+One")
        );

        let stopped = json!({
            "recenttracks": {
                "track": [{
                    "name": "Track Two",
                    "artist": { "#text": "Artist Two" }
                }]
            }
        });
        assert!(parse_lastfm_now_playing(&stopped).is_none());
    }

    #[test]
    fn builds_activity_with_status_display_type_and_profile_button() {
        let cfg = sample_cfg();
        let np = NowPlaying {
            song: "Track".to_owned(),
            artist: "Artist".to_owned(),
            album: "Album".to_owned(),
            track_url: Some("https://example.com/t".to_owned()),
            artist_url: Some("https://example.com/a".to_owned()),
            image_url: None,
            release_mbid: None,
            recording_mbid: None,
        };
        let act = build_activity_value(
            &cfg,
            &np,
            Some("mp:external/cover"),
            Some("mp:external/logo"),
        );
        assert_eq!(act["name"], "Track - Artist");
        assert_eq!(act["type"], 2);
        assert_eq!(act["status_display_type"], 1);
        assert_eq!(act["details"], "Track");
        assert_eq!(act["state"], "Artist");
        assert_eq!(act["assets"]["large_image"], "mp:external/cover");
        assert_eq!(act["buttons"][0], "View Last.fm Profile");
    }
}
