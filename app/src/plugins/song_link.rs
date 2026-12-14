//! Pure logic for SongLink (`src/equicordplugins/songLink.desktop`, GPL-3.0-or-later):
//! supported streaming URL extraction, API query formatting, and `api.song.link` parsing.

use serde_json::Value;
use std::collections::HashMap;

pub(crate) const PROVIDERS: &[(&str, &str)] = &[
    ("spotify", "Spotify"),
    ("appleMusic", "Apple Music"),
    ("itunes", "iTunes"),
    ("youtube", "YouTube"),
    ("youtubeMusic", "YouTube Music"),
    ("tidal", "Tidal"),
    ("deezer", "Deezer"),
    ("amazonMusic", "Amazon Music"),
    ("amazonStore", "Amazon Store"),
    ("soundcloud", "SoundCloud"),
    ("bandcamp", "Bandcamp"),
    ("pandora", "Pandora"),
    ("yandex", "Yandex"),
    ("audiomack", "Audiomack"),
    ("audius", "Audius"),
    ("napster", "Napster"),
    ("spinrilla", "Spinrilla"),
    ("anghami", "Anghami"),
    ("boomplay", "Boomplay"),
    ("google", "Google"),
    ("googleMusic", "Google Music"),
];

const SUPPORTED_PREFIXES: &[&str] = &[
    "https://open.spotify.com/",
    "https://music.apple.com/",
    "https://itunes.apple.com/",
    "https://music.youtube.com/",
    "https://tidal.com/",
    "https://listen.tidal.com/",
    "https://www.deezer.com/",
    "https://deezer.page.link/",
    "https://soundcloud.com/",
    "https://music.amazon.",
    "https://song.link/",
    "https://album.link/",
    "https://odesli.co/",
    "https://www.pandora.com/",
    "https://music.yandex.",
    "https://audiomack.com/",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlatformLink {
    pub key: String,
    pub name: &'static str,
    pub url: String,
    pub native_uri: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SongLinkResult {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub links: Vec<PlatformLink>,
}

/// Extract supported music URLs from message text.
pub(crate) fn extract_music_urls(content: &str) -> Vec<String> {
    let mut found = Vec::new();
    for raw in content.split_whitespace() {
        let trimmed =
            raw.trim_matches(|c| matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\''));
        if SUPPORTED_PREFIXES.iter().any(|p| trimmed.starts_with(p))
            && !found.iter().any(|x| x == trimmed)
        {
            found.push(trimmed.to_owned());
        }
    }
    found
}

/// Build an encoded `api.song.link` lookup URL.
pub(crate) fn lookup_url(track_url: &str, country: &str) -> String {
    let country = country.trim();
    let country = if country.len() == 2 && country.bytes().all(|b| b.is_ascii_alphabetic()) {
        country.to_ascii_uppercase()
    } else {
        "US".to_owned()
    };
    format!(
        "https://api.song.link/v1-alpha.1/links?url={}&userCountry={country}",
        crate::plugins::encode_query_component(track_url)
    )
}

pub(crate) fn provider_display_name(key: &str) -> &'static str {
    PROVIDERS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or("Other", |(_, name)| *name)
}

/// Parse an `api.song.link/v1-alpha.1/links` JSON body into title/artist metadata and platform links.
pub(crate) fn parse_songlink_response(body: &Value) -> Option<SongLinkResult> {
    let links_obj = body["linksByPlatform"].as_object()?;
    if links_obj.is_empty() {
        return None;
    }

    let mut title = None;
    let mut artist = None;
    if let Some(entities) = body["entitiesByUniqueId"].as_object() {
        if let Some((_, entry)) = entities.iter().find(|(k, _)| !k.contains("YOUTUBE")) {
            title = entry["title"].as_str().map(str::to_owned);
            artist = entry["artistName"].as_str().map(str::to_owned);
        }
        if title.is_none()
            && let Some((_, entry)) = entities.iter().next()
        {
            title = entry["title"].as_str().map(str::to_owned);
            artist = entry["artistName"].as_str().map(str::to_owned);
        }
    }

    let mut by_key: HashMap<&str, PlatformLink> = HashMap::new();
    for (platform, data) in links_obj {
        let Some(url) = data["url"].as_str().filter(|u| !u.is_empty()) else {
            continue;
        };
        let native_uri = data["nativeAppUriDesktop"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        by_key.insert(
            platform.as_str(),
            PlatformLink {
                key: platform.clone(),
                name: provider_display_name(platform),
                url: url.to_owned(),
                native_uri,
            },
        );
    }

    let mut ordered = Vec::new();
    for (key, _) in PROVIDERS {
        if let Some(link) = by_key.remove(*key) {
            ordered.push(link);
        }
    }
    if ordered.is_empty() {
        return None;
    }
    Some(SongLinkResult {
        title,
        artist,
        links: ordered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_and_queries_music_links() {
        let urls = extract_music_urls(
            "listen to <https://open.spotify.com/track/123> and https://tidal.com/track/456",
        );
        assert_eq!(urls.len(), 2);
        let q = lookup_url(&urls[0], "gb");
        assert!(q.contains("https://api.song.link/v1-alpha.1/links"));
        assert!(q.contains("userCountry=GB"));
    }

    #[test]
    fn parses_entities_and_platform_links() {
        let body = json!({
            "entitiesByUniqueId": {
                "YOUTUBE_VIDEO::abc": {"title": "YT Title", "artistName": "YT Artist"},
                "SPOTIFY_SONG::xyz": {"title": "Track Name", "artistName": "Artist Name"}
            },
            "linksByPlatform": {
                "spotify": {"url": "https://open.spotify.com/track/xyz", "nativeAppUriDesktop": "spotify:track:xyz"},
                "appleMusic": {"url": "https://music.apple.com/us/album/1"}
            }
        });
        let res = parse_songlink_response(&body).unwrap();
        assert_eq!(res.title.as_deref(), Some("Track Name"));
        assert_eq!(res.artist.as_deref(), Some("Artist Name"));
        assert_eq!(res.links.len(), 2);
        assert_eq!(res.links[0].key, "spotify");
        assert_eq!(
            res.links[0].native_uri.as_deref(),
            Some("spotify:track:xyz")
        );
    }
}
