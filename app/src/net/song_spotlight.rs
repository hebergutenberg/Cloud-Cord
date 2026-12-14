//! Async link resolution, track metadata rendering, and batch validation for SongSpotlight.

use crate::plugins::song_spotlight::{
    AudioPreview, RenderEntry, RenderForm, RenderSongInfo, Song, clean_url, decode_b64_json,
    extract_soundcloud_expiry, extract_tidal_expiry, parse_next_data_json, spotify_from_uri,
};
use serde_json::Value;

const SOUNDCLOUD_CLIENT_ID: &str = "nIjtjiYnjkOhMyh5xrbqEW12DxeJVnic";
const SOUNDCLOUD_APP_VERSION: &str = "1782997503";
const TIDAL_TOKEN: &str = "vNVdglQOjFJJGG2U";
const USER_AGENT: &str = "SongSpotlight/2.2.0";

async fn get_text(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, &str)],
) -> Option<(u16, String, String)> {
    let mut req = client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "*/*");
    for &(k, v) in headers {
        req = req.header(k, v);
    }
    let res = req.send().await.ok()?;
    let status = res.status().as_u16();
    let final_url = res.url().to_string();
    let text = res.text().await.ok()?;
    Some((status, final_url, text))
}

async fn get_json(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, &str)],
) -> Option<(u16, Value)> {
    let (status, _, text) = get_text(client, url, headers).await?;
    let val = serde_json::from_str(&text).ok()?;
    Some((status, val))
}

fn is_valid_songdotlink_seg(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && !matches!(b[0], b'-' | b'_')
        && !matches!(b[b.len() - 1], b'-' | b'_')
        && b.iter()
            .all(|ch| ch.is_ascii_alphanumeric() || *ch == b'-' || *ch == b'_')
}

async fn fetch_apple_music_token(client: &reqwest::Client, html: Option<&str>) -> Option<String> {
    let owned_html;
    let body = if let Some(h) = html {
        h
    } else {
        let (_, _, t) = get_text(client, "https://music.apple.com/us/new", &[]).await?;
        owned_html = t;
        &owned_html
    };
    let asset = {
        let needle = "src=\"/assets/index~";
        let start = body.find(needle)? + 5;
        let end = body[start..].find('"')? + start;
        &body[start..end]
    };
    let (_, _, js) = get_text(client, &format!("https://music.apple.com{asset}"), &[]).await?;
    let mut search = js.as_str();
    while let Some(pos) = search.find("=\"ey") {
        let rest = &search[pos + 2..];
        if let Some(end) = rest.find('"') {
            let tok = &rest[..end];
            if tok.len() > 20 {
                return Some(tok.to_owned());
            }
        }
        search = &search[pos + 4..];
    }
    None
}

/// Async link parser matching `@song-spotlight/api::parseLink`.
pub fn parse_link_async<'a>(
    client: &'a reqwest::Client,
    link: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<Song>> + Send + 'a>> {
    Box::pin(async move { parse_link_inner(client, link).await })
}

async fn parse_link_inner(client: &reqwest::Client, link: &str) -> Option<Song> {
    let cleaned = clean_url(link)?;
    let parsed = url::Url::parse(&cleaned).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path: Vec<String> = parsed
        .path()
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_owned())
        .collect();

    if matches!(
        host.as_str(),
        "song.link"
            | "album.link"
            | "artist.link"
            | "pods.link"
            | "playlist.link"
            | "mylink.page"
            | "odesli.co"
    ) {
        if path.is_empty() || path.len() > 2 {
            return None;
        }
        let target_seg = path.get(1).unwrap_or(&path[0]);
        if !is_valid_songdotlink_seg(target_seg) {
            return None;
        }
        let (_, _, html) = get_text(client, &cleaned, &[]).await?;
        let next = parse_next_data_json(&html)?;
        let sections = next["props"]["pageProps"]["pageData"]["sections"].as_array()?;
        let mut links: Vec<(String, String)> = Vec::new();
        for sec in sections {
            for item in sec["links"].as_array().into_iter().flatten() {
                if let (Some(u), Some(p)) = (item["url"].as_str(), item["platform"].as_str()) {
                    links.push((p.to_owned(), u.to_owned()));
                }
            }
        }
        for platform in ["spotify", "soundcloud", "appleMusic", "tidal"] {
            if let Some((_, url)) = links.iter().find(|(p, _)| p == platform)
                && let Some(song) = parse_link_async(client, url).await
            {
                return Some(song);
            }
        }
        return None;
    }

    if matches!(host.as_str(), "music.apple.com" | "geo.music.apple.com") {
        if path.len() != 4 {
            return None;
        }
        let kind = path[1].as_str();
        let id = path[3].as_str();
        if !matches!(kind, "artist" | "album" | "playlist" | "song") {
            return None;
        }
        let check_url = format!("https://music.apple.com/us/{kind}/songspotlight/{id}");
        let (status, _, _) = get_text(client, &check_url, &[]).await?;
        return (status == 200).then(|| Song {
            service: "applemusic".to_owned(),
            kind: kind.to_owned(),
            id: id.to_owned(),
        });
    }

    if matches!(
        host.as_str(),
        "soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com"
    ) {
        if host == "on.soundcloud.com" {
            if path.len() != 1 {
                return None;
            }
            let (status, final_url, _) = get_text(client, &cleaned, &[]).await?;
            return if status == 200 && final_url != cleaned {
                parse_link_async(client, &final_url).await
            } else {
                None
            };
        }
        let valid = match path.as_slice() {
            [_user] => true,
            [_user, second] if second != "sets" => true,
            [_user, second, _track] if second == "sets" => true,
            _ => false,
        };
        if !valid {
            return None;
        }
        let encoded_link: String =
            percent_encoding::utf8_percent_encode(&cleaned, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let oembed_url = format!("https://soundcloud.com/oembed?format=json&url={encoded_link}");
        let (_, json) = get_json(client, &oembed_url, &[]).await?;
        let html = json["html"].as_str()?;
        let pos = html.find("w.soundcloud.com")?;
        let after = &html[pos..];
        let u_start = after.find("url=")? + 4;
        let u_end = after[u_start..].find(&['&', '"'][..])? + u_start;
        let raw_url = percent_encoding::percent_decode_str(&after[u_start..u_end])
            .decode_utf8_lossy()
            .into_owned();
        let splits: Vec<&str> = raw_url.split('/').filter(|s| !s.is_empty()).collect();
        let kind_plural = *splits.get(2)?;
        let id = *splits.get(3)?;
        let kind = kind_plural.strip_suffix('s').unwrap_or(kind_plural);
        if kind.is_empty() || id.is_empty() {
            return None;
        }
        return Some(Song {
            service: "soundcloud".to_owned(),
            kind: kind.to_owned(),
            id: id.to_owned(),
        });
    }

    if host == "open.spotify.com" {
        if path.len() != 2 {
            return None;
        }
        let kind = path[0].as_str();
        let id = path[1].as_str();
        if !matches!(kind, "track" | "album" | "playlist" | "artist") {
            return None;
        }
        let song = Song {
            service: "spotify".to_owned(),
            kind: kind.to_owned(),
            id: id.to_owned(),
        };
        return if validate_song_async(client, &song).await {
            Some(song)
        } else {
            None
        };
    }

    if matches!(
        host.as_str(),
        "tidal.com" | "www.tidal.com" | "listen.tidal.com"
    ) {
        let (kind, id) = if path.len() >= 4 {
            (path[2].as_str(), path[3].as_str())
        } else if path.len() >= 2 {
            (path[0].as_str(), path[1].as_str())
        } else {
            return None;
        };
        if !matches!(kind, "artist" | "album" | "playlist" | "track") {
            return None;
        }
        if kind == "playlist" {
            if !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
                return None;
            }
        } else if id.parse::<u64>().is_err() {
            return None;
        }
        let song = Song {
            service: "tidal".to_owned(),
            kind: kind.to_owned(),
            id: id.to_owned(),
        };
        return if validate_song_async(client, &song).await {
            Some(song)
        } else {
            None
        };
    }

    None
}

async fn validate_song_async(client: &reqwest::Client, song: &Song) -> bool {
    match song.service.as_str() {
        "applemusic" => {
            if !matches!(song.kind.as_str(), "artist" | "album" | "playlist" | "song") {
                return false;
            }
            let url = format!(
                "https://music.apple.com/us/{}/songspotlight/{}",
                song.kind, song.id
            );
            get_text(client, &url, &[])
                .await
                .is_some_and(|(s, _, _)| s == 200)
        }
        "soundcloud" => {
            if !matches!(song.kind.as_str(), "user" | "track" | "playlist") {
                return false;
            }
            let url = format!(
                "https://api-widget.soundcloud.com/{}s/{}?format=json&limit=20&client_id={SOUNDCLOUD_CLIENT_ID}&app_version={SOUNDCLOUD_APP_VERSION}",
                song.kind, song.id
            );
            get_json(client, &url, &[])
                .await
                .is_some_and(|(_, j)| !j["id"].is_null())
        }
        "spotify" => {
            if !matches!(
                song.kind.as_str(),
                "track" | "album" | "playlist" | "artist"
            ) {
                return false;
            }
            let url = format!("https://open.spotify.com/embed/{}/{}", song.kind, song.id);
            let Some((_, _, html)) = get_text(client, &url, &[]).await else {
                return false;
            };
            parse_next_data_json(&html).is_some_and(|j| j["props"]["pageProps"]["title"].is_null())
        }
        "tidal" => {
            if !matches!(
                song.kind.as_str(),
                "artist" | "album" | "playlist" | "track"
            ) {
                return false;
            }
            let url = format!(
                "https://api.tidal.com/v1/{}s/{}?countryCode=US",
                song.kind, song.id
            );
            get_json(client, &url, &[("X-Tidal-Token", TIDAL_TOKEN)])
                .await
                .is_some_and(|(s, _)| (200..300).contains(&s))
        }
        _ => false,
    }
}

pub async fn validate_many_async(client: &reqwest::Client, songs: &[Song]) -> bool {
    for song in songs {
        if !validate_song_async(client, song).await {
            return false;
        }
    }
    true
}

async fn render_applemusic(
    client: &reqwest::Client,
    kind: &str,
    id: &str,
) -> Option<RenderSongInfo> {
    let token = fetch_apple_music_token(client, None).await?;
    let auth = format!("Bearer {token}");
    let url =
        format!("https://amp-api.music.apple.com/v1/catalog/us/{kind}s?include=songs&ids={id}");
    let (status, json) = get_json(
        client,
        &url,
        &[
            ("Authorization", &auth),
            ("Origin", "https://music.apple.com"),
        ],
    )
    .await?;
    if status != 200 {
        return None;
    }
    let item = json["data"].get(0)?;
    let attrs = &item["attributes"];
    let label = attrs["name"].as_str()?.to_owned();
    let sublabel = attrs["artistName"]
        .as_str()
        .unwrap_or("Top songs")
        .to_owned();
    let link = attrs["url"].as_str().map(|s| s.to_owned());
    let explicit = attrs["contentRating"].as_str() == Some("explicit");
    let thumbnail_url = attrs["artwork"]["url"]
        .as_str()
        .map(|s| s.replace("{w}", "128").replace("{h}", "128"));

    if kind == "song" {
        let dur = attrs["durationInMillis"].as_u64();
        let prev = attrs["previews"][0]["url"].as_str();
        let audio = match (prev, dur) {
            (Some(u), Some(d)) => Some(AudioPreview {
                preview_url: u.to_owned(),
                duration: d,
                preview_start: None,
                preview_slice: None,
            }),
            _ => None,
        };
        Some(RenderSongInfo {
            form: RenderForm::Single,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio,
            list: Vec::new(),
            expires_at_ms: None,
        })
    } else {
        let tracks = item["relationships"]["tracks"]["data"]
            .as_array()
            .or_else(|| item["relationships"]["songs"]["data"].as_array())?;
        let mut list = Vec::new();
        for t in tracks.iter().take(15) {
            let ta = &t["attributes"];
            let dur = ta["durationInMillis"].as_u64();
            let prev = ta["previews"][0]["url"].as_str();
            let audio = match (prev, dur) {
                (Some(u), Some(d)) => Some(AudioPreview {
                    preview_url: u.to_owned(),
                    duration: d,
                    preview_start: None,
                    preview_slice: None,
                }),
                _ => None,
            };
            list.push(RenderEntry {
                label: ta["name"].as_str().unwrap_or("Unknown").to_owned(),
                sublabel: ta["artistName"].as_str().unwrap_or("").to_owned(),
                link: ta["url"].as_str().unwrap_or("").to_owned(),
                explicit: ta["contentRating"].as_str() == Some("explicit"),
                audio,
            });
        }
        Some(RenderSongInfo {
            form: RenderForm::List,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio: None,
            list,
            expires_at_ms: None,
        })
    }
}

async fn sc_parse_preview(
    client: &reqwest::Client,
    transcodings: &[Value],
) -> Option<AudioPreview> {
    let best = transcodings.iter().max_by_key(|t| {
        let progressive = t["format"]["protocol"].as_str() == Some("progressive");
        let mp3 = t["format"]["mime_type"].as_str() == Some("audio/mpeg");
        let ok = t["url"].as_str().is_some() && t["duration"].as_u64().is_some();
        u8::from(progressive && mp3 && ok)
    })?;
    let t_url = best["url"].as_str()?;
    let dur = best["duration"].as_u64()?;
    let sep = if t_url.contains('?') { '&' } else { '?' };
    let (_, resolved) = get_json(
        client,
        &format!("{t_url}{sep}client_id={SOUNDCLOUD_CLIENT_ID}"),
        &[],
    )
    .await?;
    let stream_url = resolved["url"].as_str()?.to_owned();
    if dur >= 1000 {
        let chunk = dur.min(30_000);
        let start = ((dur as f64) * 0.4).ceil() as u64;
        let slice = chunk.min(dur.saturating_sub(start));
        Some(AudioPreview {
            preview_url: stream_url,
            duration: dur,
            preview_start: Some(start),
            preview_slice: Some(slice),
        })
    } else {
        Some(AudioPreview {
            preview_url: stream_url,
            duration: dur,
            preview_start: None,
            preview_slice: None,
        })
    }
}

async fn render_soundcloud(
    client: &reqwest::Client,
    kind: &str,
    id: &str,
) -> Option<RenderSongInfo> {
    let base_url = format!(
        "https://api-widget.soundcloud.com/{kind}s/{id}?format=json&limit=20&client_id={SOUNDCLOUD_CLIENT_ID}&app_version={SOUNDCLOUD_APP_VERSION}"
    );
    let (_, data) = get_json(client, &base_url, &[]).await?;
    if data["id"].is_null() {
        return None;
    }
    let label = data["title"]
        .as_str()
        .or_else(|| data["username"].as_str())
        .unwrap_or("Unknown")
        .to_owned();
    let sublabel = data["user"]["username"]
        .as_str()
        .unwrap_or("Top tracks")
        .to_owned();
    let link = data["permalink_url"].as_str().map(|s| s.to_owned());
    let explicit = data["publisher_metadata"]["explicit"].as_bool() == Some(true);
    let thumbnail_url = data["artwork_url"]
        .as_str()
        .or_else(|| data["avatar_url"].as_str())
        .map(|s| s.to_owned());

    if kind == "track" {
        let trans = data["media"]["transcodings"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let audio = sc_parse_preview(client, trans).await;
        let expires_at_ms = audio
            .as_ref()
            .and_then(|a| extract_soundcloud_expiry(&a.preview_url));
        Some(RenderSongInfo {
            form: RenderForm::Single,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio,
            list: Vec::new(),
            expires_at_ms,
        })
    } else {
        let mut tracks: Vec<Value> = if kind == "user" {
            let t_url = format!(
                "https://api-widget.soundcloud.com/users/{id}/tracks?format=json&limit=20&client_id={SOUNDCLOUD_CLIENT_ID}&app_version={SOUNDCLOUD_APP_VERSION}"
            );
            get_json(client, &t_url, &[])
                .await
                .and_then(|(_, j)| j["collection"].as_array().cloned())
                .unwrap_or_default()
        } else {
            data["tracks"].as_array().cloned().unwrap_or_default()
        };
        if kind != "user" {
            let missing_ids: Vec<String> = tracks
                .iter()
                .filter(|x| x["policy"].as_str() == Some("ALLOW") && x["uri"].is_null())
                .filter_map(|x| x["id"].as_u64().map(|n| n.to_string()))
                .take(15)
                .collect();
            if !missing_ids.is_empty() {
                let pt_url = format!(
                    "https://api-widget.soundcloud.com/tracks?ids={}&playlistId={id}&playlistSecretToken=&format=json&client_id={SOUNDCLOUD_CLIENT_ID}&app_version={SOUNDCLOUD_APP_VERSION}",
                    missing_ids.join(",")
                );
                if let Some((_, arr)) = get_json(client, &pt_url, &[]).await
                    && let Some(items) = arr.as_array()
                {
                    for slot in &mut tracks {
                        if let Some(tid) = slot["id"].as_u64()
                            && let Some(repl) = items.iter().find(|x| x["id"].as_u64() == Some(tid))
                        {
                            *slot = repl.clone();
                        }
                    }
                }
            }
        }
        let mut list = Vec::new();
        for t in tracks.iter().filter(|t| !t["uri"].is_null()).take(15) {
            let trans = t["media"]["transcodings"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let audio = sc_parse_preview(client, trans).await;
            list.push(RenderEntry {
                label: t["title"].as_str().unwrap_or("Unknown").to_owned(),
                sublabel: t["user"]["username"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_owned(),
                link: t["permalink_url"].as_str().unwrap_or("").to_owned(),
                explicit: t["publisher_metadata"]["explicit"].as_bool() == Some(true),
                audio,
            });
        }
        let expires_at_ms = list
            .iter()
            .filter_map(|e| {
                e.audio
                    .as_ref()
                    .and_then(|a| extract_soundcloud_expiry(&a.preview_url))
            })
            .min();
        Some(RenderSongInfo {
            form: RenderForm::List,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio: None,
            list,
            expires_at_ms,
        })
    }
}

fn spotify_subtitle(node: &Value) -> String {
    if let Some(s) = node["subtitle"].as_str() {
        return s.to_owned();
    }
    node["artists"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

async fn render_spotify(client: &reqwest::Client, kind: &str, id: &str) -> Option<RenderSongInfo> {
    let url = format!("https://open.spotify.com/embed/{kind}/{id}");
    let (_, _, html) = get_text(client, &url, &[]).await?;
    let next = parse_next_data_json(&html)?;
    let data = &next["props"]["pageProps"]["state"]["data"]["entity"];
    if data.is_null() {
        return None;
    }
    let label = data["title"].as_str().unwrap_or("Unknown").to_owned();
    let sublabel = spotify_subtitle(data);
    let link = data["uri"].as_str().and_then(spotify_from_uri);
    let explicit = data["isExplicit"].as_bool() == Some(true);
    let mut images = data["visualIdentity"]["image"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    images.sort_by_key(|v| v["maxWidth"].as_u64().unwrap_or(u64::MAX));
    let thumbnail_url = images.first().and_then(|v| v["url"].as_str()).map(|s| {
        if let Some(idx) = s.find(".spotifycdn.com/image") {
            let prefix = &s[..s.find("://").map(|i| i + 3).unwrap_or(0)];
            format!(
                "{prefix}i.scdn.co/image{}",
                &s[idx + ".spotifycdn.com/image".len()..]
            )
        } else {
            s.to_owned()
        }
    });

    if kind == "track" {
        let audio = match (
            data["audioPreview"]["url"].as_str(),
            data["duration"].as_u64(),
        ) {
            (Some(u), Some(d)) => Some(AudioPreview {
                preview_url: u.to_owned(),
                duration: d,
                preview_start: None,
                preview_slice: None,
            }),
            _ => None,
        };
        Some(RenderSongInfo {
            form: RenderForm::Single,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio,
            list: Vec::new(),
            expires_at_ms: None,
        })
    } else {
        let mut list = Vec::new();
        for t in data["trackList"].as_array().into_iter().flatten().take(15) {
            let audio = match (t["audioPreview"]["url"].as_str(), t["duration"].as_u64()) {
                (Some(u), Some(d)) => Some(AudioPreview {
                    preview_url: u.to_owned(),
                    duration: d,
                    preview_start: None,
                    preview_slice: None,
                }),
                _ => None,
            };
            list.push(RenderEntry {
                label: t["title"].as_str().unwrap_or("Unknown").to_owned(),
                sublabel: spotify_subtitle(t),
                link: t["uri"]
                    .as_str()
                    .and_then(spotify_from_uri)
                    .unwrap_or_default(),
                explicit: t["isExplicit"].as_bool() == Some(true),
                audio,
            });
        }
        Some(RenderSongInfo {
            form: RenderForm::List,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio: None,
            list,
            expires_at_ms: None,
        })
    }
}

async fn tidal_audio_preview(client: &reqwest::Client, id: &str) -> Option<String> {
    let url = format!(
        "https://api.tidal.com/v1/tracks/{id}/playbackinfo?countryCode=US&audioquality=HIGH&playbackmode=STREAM&assetpresentation=FULL"
    );
    let (status, json) = get_json(client, &url, &[("X-Tidal-Token", TIDAL_TOKEN)]).await?;
    if !(200..300).contains(&status) {
        return None;
    }
    let manifest_b64 = json["manifest"].as_str()?;
    let manifest = decode_b64_json(manifest_b64)?;
    manifest["urls"][0].as_str().map(|s| s.to_owned())
}

async fn render_tidal(client: &reqwest::Client, kind: &str, id: &str) -> Option<RenderSongInfo> {
    let url = format!("https://api.tidal.com/v1/{kind}s/{id}?countryCode=US");
    let (status, data) = get_json(client, &url, &[("X-Tidal-Token", TIDAL_TOKEN)]).await?;
    if !(200..300).contains(&status) {
        return None;
    }
    let default_sub = if data["type"].as_str() == Some("playlist") {
        "TIDAL"
    } else {
        "Top tracks"
    };
    let label = data["title"]
        .as_str()
        .or_else(|| data["name"].as_str())
        .unwrap_or("Unknown")
        .to_owned();
    let artists = data["artists"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let sublabel = if !artists.is_empty() {
        artists
    } else {
        data["creator"]["name"]
            .as_str()
            .unwrap_or(default_sub)
            .to_owned()
    };
    let link = data["url"].as_str().map(|u| {
        if let Some(rest) = u.strip_prefix("http://") {
            format!("https://{rest}")
        } else {
            u.to_owned()
        }
    });
    let explicit = data["explicit"].as_bool() == Some(true);
    let thumb_key = data["picture"]
        .as_str()
        .or_else(|| data["squareImage"].as_str())
        .or_else(|| data["cover"].as_str());
    let thumbnail_url = thumb_key.map(|k| {
        format!(
            "https://resources.tidal.com/images/{}/160x160.jpg",
            k.replace('-', "/")
        )
    });

    if kind == "track" {
        let dur_sec = data["duration"].as_u64();
        let preview_url = if dur_sec.unwrap_or(0) > 0 {
            tidal_audio_preview(client, id).await
        } else {
            None
        };
        let expires_at_ms = preview_url.as_deref().and_then(extract_tidal_expiry);
        let audio = match (preview_url, dur_sec) {
            (Some(u), Some(s)) if s > 0 => Some(AudioPreview {
                preview_url: u,
                duration: s.saturating_mul(1000),
                preview_start: None,
                preview_slice: None,
            }),
            _ => None,
        };
        Some(RenderSongInfo {
            form: RenderForm::Single,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio,
            list: Vec::new(),
            expires_at_ms,
        })
    } else {
        let sub_path = if kind == "artist" {
            "toptracks"
        } else {
            "tracks"
        };
        let t_url =
            format!("https://api.tidal.com/v1/{kind}s/{id}/{sub_path}?countryCode=US&limit=15");
        let items = get_json(client, &t_url, &[("X-Tidal-Token", TIDAL_TOKEN)])
            .await
            .and_then(|(s, j)| {
                (200..300)
                    .contains(&s)
                    .then(|| j["items"].as_array().cloned())
                    .flatten()
            })
            .unwrap_or_default();
        let mut list = Vec::new();
        for t in items.iter().take(15) {
            let tid = t["id"].as_u64().map(|n| n.to_string()).unwrap_or_default();
            let dur = t["duration"].as_u64();
            let purl = if dur.unwrap_or(0) > 0 && !tid.is_empty() {
                tidal_audio_preview(client, &tid).await
            } else {
                None
            };
            let audio = match (purl, dur) {
                (Some(u), Some(s)) if s > 0 => Some(AudioPreview {
                    preview_url: u,
                    duration: s.saturating_mul(1000),
                    preview_start: None,
                    preview_slice: None,
                }),
                _ => None,
            };
            list.push(RenderEntry {
                label: t["title"].as_str().unwrap_or("Unknown").to_owned(),
                sublabel: t["artists"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x["name"].as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default(),
                link: t["url"].as_str().unwrap_or("").to_owned(),
                explicit: t["explicit"].as_bool() == Some(true),
                audio,
            });
        }
        let expires_at_ms = list
            .iter()
            .filter_map(|e| {
                e.audio
                    .as_ref()
                    .and_then(|a| extract_tidal_expiry(&a.preview_url))
            })
            .min();
        Some(RenderSongInfo {
            form: RenderForm::List,
            label,
            sublabel,
            link,
            explicit,
            thumbnail_url,
            audio: None,
            list,
            expires_at_ms,
        })
    }
}

pub async fn render_song_async(client: &reqwest::Client, song: &Song) -> Option<RenderSongInfo> {
    match song.service.as_str() {
        "applemusic" => render_applemusic(client, &song.kind, &song.id).await,
        "soundcloud" => render_soundcloud(client, &song.kind, &song.id).await,
        "spotify" => render_spotify(client, &song.kind, &song.id).await,
        "tidal" => render_tidal(client, &song.kind, &song.id).await,
        _ => None,
    }
}
