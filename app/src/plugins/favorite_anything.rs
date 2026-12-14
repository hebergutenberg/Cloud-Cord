//! FavoriteAnything (`Equicord/src/equicordplugins/favoriteAnything/index.tsx`):
//! stores favorite image, video, and file attachments in local plugin storage and
//! supports compact `fa.` encoding/decoding compatible with Equicord's item format.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub(crate) const FA_PREFIX: &str = "fa.";
const DEFAULT_CDN_HOST: &str = "cdn.discordapp.com";
const DEFAULT_MEDIA_PROXY_HOST: &str = "media.discordapp.net";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FavoriteFile {
    pub id: String,
    pub filename: String,
    pub size: u64,
    pub url: String,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default = "default_dim")]
    pub width: u32,
    #[serde(default = "default_dim")]
    pub height: u32,
}

fn default_dim() -> u32 {
    160
}

impl FavoriteFile {
    pub(crate) fn display_label(&self) -> &str {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.filename)
    }

    pub(crate) fn canonical_key(&self) -> String {
        if let Ok(parsed) = url::Url::parse(&self.url) {
            format!(
                "{}://{}{}",
                parsed.scheme(),
                parsed.host_str().unwrap_or_default(),
                parsed.path()
            )
        } else {
            self.url.split('?').next().unwrap_or(&self.url).to_owned()
        }
    }

    pub(crate) fn is_image(&self) -> bool {
        let lower = self.content_type.to_ascii_lowercase();
        let file = self.filename.to_ascii_lowercase();
        lower.starts_with("image/")
            || [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif"]
                .iter()
                .any(|ext| file.ends_with(ext))
    }

    pub(crate) fn is_video(&self) -> bool {
        let lower = self.content_type.to_ascii_lowercase();
        let file = self.filename.to_ascii_lowercase();
        lower.starts_with("video/")
            || [".mp4", ".webm", ".mov", ".m4v", ".mkv"]
                .iter()
                .any(|ext| file.ends_with(ext))
    }

    pub(crate) fn matches_query(&self, query: &str) -> bool {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return true;
        }
        let needle = trimmed.to_ascii_lowercase();
        self.display_label().to_ascii_lowercase().contains(&needle)
            || self.filename.to_ascii_lowercase().contains(&needle)
            || self
                .description
                .as_deref()
                .is_some_and(|d| d.to_ascii_lowercase().contains(&needle))
    }
}

/// Encodes an attachment into Equicord's `fa.<base64url>` format.
pub(crate) fn encode_fa_token(item: &FavoriteFile) -> Option<String> {
    let parsed = url::Url::parse(&item.url).ok()?;
    let host = parsed.host_str()?;
    if !is_allowed_cdn_host(host) {
        return None;
    }
    let path = parsed.path().to_owned();
    let payload = json!([
        0,
        [
            item.id,
            item.filename,
            item.size,
            path,
            item.content_type,
            item.title,
            item.description,
        ]
    ]);
    let json_bytes = serde_json::to_vec(&payload).ok()?;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json_bytes).ok()?;
    let compressed = encoder.finish().ok()?;
    Some(format!("{FA_PREFIX}{}", URL_SAFE_NO_PAD.encode(compressed)))
}

/// Decodes Equicord's `fa.<base64url>` favorite string into a [`FavoriteFile`].
pub(crate) fn decode_fa_token(raw: &str) -> Option<FavoriteFile> {
    let encoded = raw.strip_prefix(FA_PREFIX).unwrap_or(raw).trim();
    if encoded.is_empty() {
        return None;
    }
    let compressed = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    let mut decoder = ZlibDecoder::new(compressed.as_slice());
    let mut json_bytes = Vec::new();
    decoder.read_to_end(&mut json_bytes).ok()?;
    let parsed: Value = serde_json::from_slice(&json_bytes).ok()?;
    let pair = parsed.as_array()?;
    let format = pair.first()?.as_u64()?;
    if format != 0 {
        return None;
    }
    let fields = pair.get(1)?.as_array()?;
    let id = fields.first()?.as_str().unwrap_or("0").to_owned();
    let filename = fields.get(1)?.as_str().unwrap_or("UNKNOWN").to_owned();
    let size = fields.get(2).and_then(Value::as_u64).unwrap_or(0);
    let path = fields.get(3)?.as_str().unwrap_or("/");
    let normalized_path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let content_type = fields
        .get(4)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("application/octet-stream")
        .to_owned();
    let title = fields.get(5).and_then(Value::as_str).map(str::to_owned);
    let description = fields.get(6).and_then(Value::as_str).map(str::to_owned);
    Some(FavoriteFile {
        id,
        filename,
        size,
        url: format!("https://{DEFAULT_CDN_HOST}{normalized_path}"),
        proxy_url: format!("https://{DEFAULT_MEDIA_PROXY_HOST}{normalized_path}"),
        content_type,
        title,
        description,
        width: default_dim(),
        height: default_dim(),
    })
}

pub(crate) fn is_allowed_cdn_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "cdn.discordapp.com" | "media.discordapp.net" | "cdn.discord.com" | "media.discord.net"
    )
}

#[derive(Default)]
struct Store {
    loaded: bool,
    items: Vec<FavoriteFile>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn storage_path() -> Option<PathBuf> {
    crate::storage::data_dir().map(|dir| dir.join("favorite_anything.json"))
}

fn ensure_loaded(guard: &mut Store) {
    if guard.loaded {
        return;
    }
    guard.loaded = true;
    if let Some(path) = storage_path()
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(items) = serde_json::from_str::<Vec<FavoriteFile>>(&raw)
    {
        guard.items = items;
    }
}

fn persist(items: &[FavoriteFile]) {
    let Some(path) = storage_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = std::fs::write(path, json);
    }
}

pub(crate) fn list_favorites() -> Vec<FavoriteFile> {
    let Ok(mut guard) = store().lock() else {
        return Vec::new();
    };
    ensure_loaded(&mut guard);
    guard.items.clone()
}

pub(crate) fn is_favorited(url: &str) -> bool {
    let target = url.split('?').next().unwrap_or(url);
    list_favorites()
        .iter()
        .any(|item| item.canonical_key() == target || item.url == url)
}

/// Toggles an attachment in the local favorites store. Returns `true` if now favorited.
pub(crate) fn toggle_favorite(item: FavoriteFile) -> bool {
    let Ok(mut guard) = store().lock() else {
        return false;
    };
    ensure_loaded(&mut guard);
    let key = item.canonical_key();
    if let Some(pos) = guard
        .items
        .iter()
        .position(|existing| existing.canonical_key() == key || existing.url == item.url)
    {
        guard.items.remove(pos);
        persist(&guard.items);
        false
    } else {
        guard.items.insert(0, item);
        persist(&guard.items);
        true
    }
}

pub(crate) fn upsert_favorite(item: FavoriteFile) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    let key = item.canonical_key();
    if !guard
        .items
        .iter()
        .any(|existing| existing.canonical_key() == key || existing.url == item.url)
    {
        guard.items.push(item);
        persist(&guard.items);
    }
}

pub(crate) fn remove_favorite(url: &str) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    let target = url.split('?').next().unwrap_or(url);
    let before = guard.items.len();
    guard
        .items
        .retain(|item| item.canonical_key() != target && item.url != url);
    if guard.items.len() != before {
        persist(&guard.items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_decode_fa_token_round_trips_fields() {
        let item = FavoriteFile {
            id: "1234567890".into(),
            filename: "preview.png".into(),
            size: 4096,
            url: "https://cdn.discordapp.com/attachments/1/2/preview.png?ex=abc".into(),
            proxy_url: "https://media.discordapp.net/attachments/1/2/preview.png".into(),
            content_type: "image/png".into(),
            title: Some("Nice preview".into()),
            description: Some("alt text".into()),
            width: 320,
            height: 240,
        };
        let token = encode_fa_token(&item).expect("encode should succeed");
        assert!(token.starts_with(FA_PREFIX));
        let decoded = decode_fa_token(&token).expect("decode should succeed");
        assert_eq!(decoded.id, "1234567890");
        assert_eq!(decoded.filename, "preview.png");
        assert_eq!(decoded.size, 4096);
        assert_eq!(decoded.content_type, "image/png");
        assert_eq!(decoded.title.as_deref(), Some("Nice preview"));
        assert_eq!(decoded.description.as_deref(), Some("alt text"));
        assert_eq!(
            decoded.url,
            "https://cdn.discordapp.com/attachments/1/2/preview.png"
        );
    }

    #[test]
    fn canonical_key_strips_signed_query_params_and_query_filter_matches() {
        let item = FavoriteFile {
            id: "1".into(),
            filename: "notes.txt".into(),
            size: 120,
            url: "https://cdn.discordapp.com/attachments/10/20/notes.txt?ex=aaa&hm=bbb".into(),
            proxy_url: String::new(),
            content_type: "text/plain".into(),
            title: Some("Meeting Notes".into()),
            description: None,
            width: 160,
            height: 160,
        };
        assert_eq!(
            item.canonical_key(),
            "https://cdn.discordapp.com/attachments/10/20/notes.txt"
        );
        assert!(item.matches_query("meeting"));
        assert!(item.matches_query("notes.txt"));
        assert!(!item.matches_query("video"));
    }
}
