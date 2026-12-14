//! FontLoader core logic: Google Fonts metadata parsing, CSS/font URL extraction, and disk cache
//! (Equicord `src/equicordplugins/fontLoader`, GPL-3.0-or-later).

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

pub const ID: &str = "FontLoader";

pub const METADATA_URL: &str = "https://fonts.google.com/metadata/fonts";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GoogleFontEntry {
    pub family: String,
    pub category: String,
}

const FEATURED_FONTS: &[(&str, &str)] = &[
    ("Inter", "Sans Serif"),
    ("Roboto", "Sans Serif"),
    ("Open Sans", "Sans Serif"),
    ("Montserrat", "Sans Serif"),
    ("Poppins", "Sans Serif"),
    ("Lato", "Sans Serif"),
    ("Nunito", "Sans Serif"),
    ("Plus Jakarta Sans", "Sans Serif"),
    ("Space Grotesk", "Display"),
    ("Rubik", "Sans Serif"),
    ("Ubuntu", "Sans Serif"),
    ("Noto Sans", "Sans Serif"),
    ("Oswald", "Sans Serif"),
    ("Raleway", "Sans Serif"),
    ("Merriweather", "Serif"),
    ("Playfair Display", "Serif"),
    ("Bitter", "Serif"),
    ("Fira Code", "Monospace"),
    ("JetBrains Mono", "Monospace"),
    ("Source Code Pro", "Monospace"),
    ("IBM Plex Mono", "Monospace"),
    ("Comic Neue", "Handwriting"),
    ("Caveat", "Handwriting"),
    ("Press Start 2P", "Display"),
];

#[derive(Default)]
struct FontCatalogState {
    entries: Vec<GoogleFontEntry>,
    loaded_families: HashSet<String>,
    loading_family: Option<String>,
    last_error: Option<String>,
}

static STATE: LazyLock<Mutex<FontCatalogState>> = LazyLock::new(|| {
    let mut initial = FontCatalogState::default();
    if let Some(cached) = load_cached_metadata() {
        initial.entries = cached;
    } else {
        initial.entries = featured_fonts();
    }
    Mutex::new(initial)
});

pub fn featured_fonts() -> Vec<GoogleFontEntry> {
    FEATURED_FONTS
        .iter()
        .map(|(family, category)| GoogleFontEntry {
            family: (*family).to_owned(),
            category: (*category).to_owned(),
        })
        .collect()
}

pub fn external_cache_dir() -> PathBuf {
    crate::fonts::cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("cloudcord-fonts"))
        .join("external")
}

pub fn sanitized_family_key(family: &str) -> String {
    family
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}

pub fn css2_url(family: &str) -> String {
    let encoded: String = family
        .trim()
        .chars()
        .map(|ch| if ch == ' ' { '+' } else { ch })
        .collect();
    format!("https://fonts.googleapis.com/css2?family={encoded}:wght@400;500;600;700&display=swap")
}

pub fn css2_fallback_url(family: &str) -> String {
    let encoded: String = family
        .trim()
        .chars()
        .map(|ch| if ch == ' ' { '+' } else { ch })
        .collect();
    format!("https://fonts.googleapis.com/css2?family={encoded}&display=swap")
}

pub fn parse_google_metadata(bytes: &[u8]) -> Result<Vec<GoogleFontEntry>, String> {
    let raw = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let trimmed = raw
        .trim_start()
        .strip_prefix(")]}'")
        .map(str::trim_start)
        .unwrap_or(raw);
    let root: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
    let list = root["familyMetadataList"]
        .as_array()
        .ok_or_else(|| "Missing familyMetadataList".to_owned())?;
    let mut out: Vec<GoogleFontEntry> = list
        .iter()
        .filter_map(|item| {
            let family = item["family"].as_str()?.trim();
            if family.is_empty() {
                return None;
            }
            let category = item["category"].as_str().unwrap_or("Sans Serif").to_owned();
            Some(GoogleFontEntry {
                family: family.to_owned(),
                category,
            })
        })
        .collect();
    if out.is_empty() {
        return Err("Empty Google Fonts catalog".to_owned());
    }
    out.sort_by(|a, b| {
        a.family
            .to_ascii_lowercase()
            .cmp(&b.family.to_ascii_lowercase())
    });
    Ok(out)
}

pub fn extract_font_urls(css: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = css;
    while let Some((_, after)) = rest.split_once("url(") {
        let Some((inside, tail)) = after.split_once(')') else {
            break;
        };
        let clean = inside.trim().trim_matches(|c| c == '"' || c == '\'');
        if (clean.starts_with("https://") || clean.starts_with("http://"))
            && (clean.ends_with(".woff2")
                || clean.ends_with(".ttf")
                || clean.ends_with(".otf")
                || clean.ends_with(".woff"))
            && !urls.iter().any(|u| u == clean)
        {
            urls.push(clean.to_owned());
        }
        rest = tail;
    }
    urls
}

pub fn decode_font_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"wOF2") {
        wuff::decompress_woff2(bytes).ok()
    } else if bytes.len() >= 12 {
        Some(bytes.to_vec())
    } else {
        None
    }
}

pub fn save_cached_metadata(entries: &[GoogleFontEntry]) {
    let dir = external_cache_dir();
    if std::fs::create_dir_all(&dir).is_ok()
        && let Ok(json) = serde_json::to_vec(entries)
    {
        let _ = std::fs::write(dir.join("metadata.json"), json);
    }
}

pub fn load_cached_metadata() -> Option<Vec<GoogleFontEntry>> {
    let bytes = std::fs::read(external_cache_dir().join("metadata.json")).ok()?;
    let entries: Vec<GoogleFontEntry> = serde_json::from_slice(&bytes).ok()?;
    (!entries.is_empty()).then_some(entries)
}

pub fn save_cached_faces(family: &str, faces: &[Vec<u8>]) {
    let dir = external_cache_dir().join(sanitized_family_key(family));
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (idx, face) in faces.iter().enumerate() {
        let _ = std::fs::write(dir.join(format!("face-{idx}.ttf")), face);
    }
}

pub fn load_cached_faces(family: &str) -> Vec<Vec<u8>> {
    let key = sanitized_family_key(family);
    if key.is_empty() {
        return Vec::new();
    }
    let dir = external_cache_dir().join(key);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "ttf" || e == "otf"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| std::fs::read(p).ok())
        .filter(|b| !b.is_empty())
        .collect()
}

pub fn catalog_snapshot() -> Vec<GoogleFontEntry> {
    STATE
        .lock()
        .map(|s| s.entries.clone())
        .unwrap_or_else(|_| featured_fonts())
}

pub fn set_catalog(entries: Vec<GoogleFontEntry>) {
    save_cached_metadata(&entries);
    if let Ok(mut s) = STATE.lock() {
        s.entries = entries;
        s.last_error = None;
    }
}

pub fn search_catalog(query: &str, limit: usize) -> Vec<GoogleFontEntry> {
    let q = query.trim().to_ascii_lowercase();
    let entries = catalog_snapshot();
    entries
        .into_iter()
        .filter(|e| q.is_empty() || e.family.to_ascii_lowercase().contains(&q))
        .take(limit)
        .collect()
}

pub fn is_family_loaded(family: &str) -> bool {
    let key = sanitized_family_key(family);
    STATE.lock().is_ok_and(|s| s.loaded_families.contains(&key))
}

pub fn mark_family_loaded(family: &str) {
    let key = sanitized_family_key(family);
    if let Ok(mut s) = STATE.lock() {
        s.loaded_families.insert(key);
        if s.loading_family.as_deref() == Some(family) {
            s.loading_family = None;
        }
        s.last_error = None;
    }
}

pub fn set_loading_family(family: Option<String>) {
    if let Ok(mut s) = STATE.lock() {
        s.loading_family = family;
    }
}

pub fn loading_family() -> Option<String> {
    STATE.lock().ok().and_then(|s| s.loading_family.clone())
}

pub fn set_last_error(error: Option<String>) {
    if let Ok(mut s) = STATE.lock() {
        s.loading_family = None;
        s.last_error = error;
    }
}

pub fn last_error() -> Option<String> {
    STATE.lock().ok().and_then(|s| s.last_error.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xssi_prefixed_google_metadata() {
        let payload = br#")]}'
{"familyMetadataList":[{"family":"JetBrains Mono","category":"Monospace"},{"family":"Inter","category":"Sans Serif"}]}"#;
        let parsed = parse_google_metadata(payload).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].family, "Inter");
        assert_eq!(parsed[1].family, "JetBrains Mono");
    }

    #[test]
    fn extracts_woff2_urls_from_css() {
        let css = r#"
@font-face {
  font-family: 'Inter';
  src: url(https://fonts.gstatic.com/s/inter/v18/a.woff2) format('woff2');
}
@font-face {
  font-family: 'Inter';
  src: url('https://fonts.gstatic.com/s/inter/v18/b.woff2') format('woff2');
}
"#;
        assert_eq!(
            extract_font_urls(css),
            vec![
                "https://fonts.gstatic.com/s/inter/v18/a.woff2",
                "https://fonts.gstatic.com/s/inter/v18/b.woff2",
            ]
        );
    }

    #[test]
    fn builds_css2_url() {
        assert_eq!(
            css2_url("JetBrains Mono"),
            "https://fonts.googleapis.com/css2?family=JetBrains+Mono:wght@400;500;600;700&display=swap"
        );
    }
}
