//! MoreStickers (`Equicord/src/equicordplugins/moreStickers.desktop`):
//! manages custom & LINE Store sticker packs persisted locally, parses LINE Store pages,
//! and provides filtering for the Stickers+ picker tab.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MoreSticker {
    pub id: String,
    pub image: String,
    pub title: String,
    #[serde(default)]
    pub sticker_pack_id: String,
    #[serde(default)]
    pub is_animated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MoreStickerPack {
    pub id: String,
    pub title: String,
    pub author: String,
    pub logo_url: String,
    pub stickers: Vec<MoreSticker>,
}

/// Extracts a LINE Sticker Store product ID from a full URL or bare numeric ID.
pub(crate) fn parse_line_pack_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(trimmed.to_owned());
    }
    let rest = trimmed
        .strip_prefix("https://store.line.me/stickershop/product/")
        .or_else(|| trimmed.strip_prefix("http://store.line.me/stickershop/product/"))?;
    let id = rest.split(['/', '?', '#']).next()?;
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(id.to_owned())
    } else {
        None
    }
}

pub(crate) fn line_store_url(pack_id: &str) -> String {
    format!("https://store.line.me/stickershop/product/{pack_id}/en")
}

/// Unescapes HTML entities inside a single-quoted or double-quoted attribute value.
fn html_unescape(raw: &str) -> String {
    raw.replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn extract_tag_text(html: &str, marker: &str) -> Option<String> {
    let idx = html.find(marker)?;
    let after = &html[idx..];
    let gt = after.find('>')?;
    let rest = &after[gt + 1..];
    let end = rest.find('<')?;
    let text = html_unescape(rest[..end].trim());
    (!text.is_empty()).then_some(text)
}

fn extract_data_preview_json(tag_slice: &str) -> Option<Value> {
    let attr = "data-preview=";
    let pos = tag_slice.find(attr)?;
    let after = &tag_slice[pos + attr.len()..];
    let quote = after.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let body = &after[1..];
    let end = body.find(quote as char)?;
    let decoded = html_unescape(&body[..end]);
    serde_json::from_str(&decoded).ok()
}

/// Parses a LINE Store sticker pack HTML page into a [`MoreStickerPack`].
pub(crate) fn parse_line_pack_html(fallback_id: &str, html: &str) -> Option<MoreStickerPack> {
    let title = extract_tag_text(html, "data-test=\"sticker-name-title\"")
        .unwrap_or_else(|| format!("LINE Pack {fallback_id}"));
    let author = extract_tag_text(html, "data-test=\"sticker-author\"")
        .unwrap_or_else(|| "LINE Creator".to_owned());

    let mut pack_id = fallback_id.to_owned();
    let mut logo_url = String::new();
    if let Some(pos) = html
        .find("ref=\"mainImage\"")
        .or_else(|| html.find("ref=mainImage"))
    {
        let start = pos.saturating_sub(120);
        let end = (pos + 1200).min(html.len());
        if let Some(preview) = extract_data_preview_json(&html[start..end]) {
            if let Some(id) = preview["id"].as_str().filter(|s| !s.is_empty()) {
                pack_id = id.to_owned();
            }
            logo_url = preview["animationUrl"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| preview["staticUrl"].as_str())
                .unwrap_or_default()
                .to_owned();
        }
    }

    let full_pack_id = format!("MoreStickers:Line:Pack:{pack_id}");
    let mut stickers = Vec::new();
    let mut cursor = 0usize;
    let needle = "data-test=\"sticker-item\"";
    while let Some(rel) = html[cursor..].find(needle) {
        let abs = cursor + rel;
        let window_start = abs.saturating_sub(120);
        let window_end = (abs + 1600).min(html.len());
        if let Some(preview) = extract_data_preview_json(&html[window_start..window_end]) {
            let sid = preview["id"].as_str().unwrap_or_default();
            let anim = preview["animationUrl"].as_str().filter(|s| !s.is_empty());
            let stat = preview["staticUrl"].as_str().filter(|s| !s.is_empty());
            if let Some(image) = anim.or(stat)
                && !sid.is_empty()
            {
                let full_id = format!("MoreStickers:Line:Sticker:{pack_id}:{sid}");
                if !stickers.iter().any(|s: &MoreSticker| s.id == full_id) {
                    stickers.push(MoreSticker {
                        id: full_id,
                        image: image.to_owned(),
                        title: sid.to_owned(),
                        sticker_pack_id: full_pack_id.clone(),
                        is_animated: anim.is_some(),
                    });
                }
            }
        }
        cursor = abs + needle.len();
    }

    if stickers.is_empty() {
        return None;
    }
    if logo_url.is_empty() {
        logo_url = stickers[0].image.clone();
    }
    Some(MoreStickerPack {
        id: full_pack_id,
        title,
        author,
        logo_url,
        stickers,
    })
}

/// Builds a custom sticker pack from a title and newline/comma-separated image URLs.
pub(crate) fn build_custom_pack(title: &str, urls_text: &str) -> Option<MoreStickerPack> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let urls: Vec<String> = urls_text
        .split(['\n', '\r', ','])
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .map(str::to_owned)
        .collect();
    if urls.is_empty() {
        return None;
    }
    let ts = chrono::Utc::now().timestamp_millis();
    let pack_id = format!("MoreStickers:Custom:{ts}");
    let stickers = urls
        .iter()
        .enumerate()
        .map(|(i, url)| {
            let name = url
                .rsplit('/')
                .next()
                .and_then(|s| s.split('?').next())
                .filter(|s| !s.is_empty())
                .unwrap_or("sticker")
                .to_owned();
            let animated = url.to_ascii_lowercase().contains(".gif")
                || url.to_ascii_lowercase().contains(".webp");
            MoreSticker {
                id: format!("{pack_id}:{i}"),
                image: url.clone(),
                title: name,
                sticker_pack_id: pack_id.clone(),
                is_animated: animated,
            }
        })
        .collect::<Vec<_>>();
    Some(MoreStickerPack {
        id: pack_id,
        title: title.to_owned(),
        author: "Custom".to_owned(),
        logo_url: stickers[0].image.clone(),
        stickers,
    })
}

#[derive(Default)]
struct Store {
    loaded: bool,
    packs: Vec<MoreStickerPack>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn storage_path() -> Option<PathBuf> {
    crate::storage::data_dir().map(|dir| dir.join("more_stickers.json"))
}

fn ensure_loaded(guard: &mut Store) {
    if guard.loaded {
        return;
    }
    guard.loaded = true;
    if let Some(path) = storage_path()
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(packs) = serde_json::from_str::<Vec<MoreStickerPack>>(&raw)
    {
        guard.packs = packs;
    }
}

fn persist(packs: &[MoreStickerPack]) {
    let Some(path) = storage_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(packs) {
        let _ = std::fs::write(path, json);
    }
}

pub(crate) fn list_packs() -> Vec<MoreStickerPack> {
    let Ok(mut guard) = store().lock() else {
        return Vec::new();
    };
    ensure_loaded(&mut guard);
    guard.packs.clone()
}

pub(crate) fn save_pack(pack: MoreStickerPack) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    if let Some(existing) = guard.packs.iter_mut().find(|p| p.id == pack.id) {
        *existing = pack;
    } else {
        guard.packs.push(pack);
    }
    persist(&guard.packs);
}

pub(crate) fn delete_pack(pack_id: &str) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    let before = guard.packs.len();
    guard.packs.retain(|p| p.id != pack_id);
    if guard.packs.len() != before {
        persist(&guard.packs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line_pack_id_accepts_urls_and_ids() {
        assert_eq!(
            parse_line_pack_id("https://store.line.me/stickershop/product/29577/en").as_deref(),
            Some("29577")
        );
        assert_eq!(parse_line_pack_id("29577").as_deref(), Some("29577"));
        assert_eq!(parse_line_pack_id("https://example.com/other/1"), None);
    }

    #[test]
    fn parse_line_pack_html_extracts_title_author_and_stickers() {
        let html = r#"
        <html><body>
          <p data-test="sticker-name-title">Cute Cats</p>
          <a data-test="sticker-author" href="/author/1">MeowStudio</a>
          <div ref="mainImage" data-preview='{"id":"9001","staticUrl":"https://stickershop.line-scdn.net/main.png","animationUrl":""}'></div>
          <li data-test="sticker-item" data-preview='{"id":"101","staticUrl":"https://stickershop.line-scdn.net/101.png","animationUrl":""}'></li>
          <li data-test="sticker-item" data-preview='{"id":"102","staticUrl":"https://stickershop.line-scdn.net/102.png","animationUrl":"https://stickershop.line-scdn.net/102_anim.png"}'></li>
        </body></html>"#;
        let pack = parse_line_pack_html("9001", html).expect("should parse valid LINE HTML");
        assert_eq!(pack.id, "MoreStickers:Line:Pack:9001");
        assert_eq!(pack.title, "Cute Cats");
        assert_eq!(pack.author, "MeowStudio");
        assert_eq!(pack.stickers.len(), 2);
        assert!(!pack.stickers[0].is_animated);
        assert!(pack.stickers[1].is_animated);
    }

    #[test]
    fn build_custom_pack_constructs_pack_from_urls() {
        let pack = build_custom_pack(
            "My Stickers",
            "https://example.com/a.png\nhttps://example.com/b.gif",
        )
        .expect("custom pack should parse URLs");
        assert_eq!(pack.title, "My Stickers");
        assert_eq!(pack.stickers.len(), 2);
        assert!(!pack.stickers[0].is_animated);
        assert!(pack.stickers[1].is_animated);
    }
}
