//! GifCollections persistent store, sorting, and import/export helpers
//! (Equicord `src/equicordplugins/gifCollections`, GPL-3.0-or-later).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const ID: &str = "GifCollections";
pub const DEFAULT_EMPTY_IMAGE: &str = "https://c.tenor.com/YEG33HsLEaIAAAAC/parksandrec-oops.gif";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GifEntry {
    pub id: String,
    pub src: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    #[serde(rename = "addedAt", default)]
    pub added_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    pub gifs: Vec<GifEntry>,
    #[serde(rename = "createdAt", default)]
    pub created_at: u64,
    #[serde(rename = "lastUpdated", default)]
    pub last_updated: u64,
    #[serde(rename = "formatVersion", default = "default_format_version")]
    pub format_version: u32,
}

fn default_format_version() -> u32 {
    1
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CollectionStore {
    pub collections: Vec<Collection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddResult {
    Added,
    Duplicate,
    MissingCollection,
}

static STORE: LazyLock<Mutex<CollectionStore>> =
    LazyLock::new(|| Mutex::new(load_from_disk().unwrap_or_default()));

pub fn store_path() -> PathBuf {
    crate::storage::data_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("cloudcord"))
        .join("plugins")
        .join("gif_collections.json")
}

fn load_from_disk() -> Option<CollectionStore> {
    let bytes = std::fs::read(store_path()).ok()?;
    parse_store_bytes(&bytes).ok()
}

fn save_to_disk(store: &CollectionStore) {
    let path = store_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(json) = serde_json::to_vec_pretty(store)
        && std::fs::write(&tmp, json).is_ok()
    {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn make_item_id(prefix: &str, seed: u64) -> String {
    let t = now_ms();
    format!("{prefix}{t:x}-{seed:x}")
}

pub fn strip_prefix(name: &str, prefix: &str) -> String {
    if !prefix.is_empty()
        && let Some(rest) = name.strip_prefix(prefix)
    {
        rest.to_owned()
    } else {
        name.to_owned()
    }
}

pub fn ensure_prefix(name: &str, prefix: &str) -> String {
    let trimmed = name.trim();
    if prefix.is_empty() || trimmed.starts_with(prefix) {
        trimmed.to_owned()
    } else {
        format!("{prefix}{trimmed}")
    }
}

pub fn collection_cover<'a>(col: &'a Collection, fallback: &'a str) -> &'a str {
    col.gifs
        .first()
        .map(|g| {
            if !g.src.is_empty() {
                g.src.as_str()
            } else {
                g.url.as_str()
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

pub fn sorted_collections(sort_type: i64, sort_order: &str, prefix: &str) -> Vec<Collection> {
    let mut cols = STORE
        .lock()
        .map(|s| s.collections.clone())
        .unwrap_or_default();
    sort_vec(&mut cols, sort_type, sort_order, prefix);
    cols
}

pub fn sort_vec(cols: &mut [Collection], sort_type: i64, sort_order: &str, prefix: &str) {
    let desc = sort_order.eq_ignore_ascii_case("desc");
    cols.sort_by(|a, b| {
        let ord = match sort_type {
            2 => a.created_at.cmp(&b.created_at),
            3 => a.last_updated.cmp(&b.last_updated),
            _ => strip_prefix(&a.name, prefix)
                .to_ascii_lowercase()
                .cmp(&strip_prefix(&b.name, prefix).to_ascii_lowercase()),
        };
        if desc { ord.reverse() } else { ord }
    });
}

pub fn find_collection(name: &str) -> Option<Collection> {
    STORE
        .lock()
        .ok()?
        .collections
        .iter()
        .find(|c| c.name == name)
        .cloned()
}

pub fn find_gif(id: &str) -> Option<(String, GifEntry)> {
    let guard = STORE.lock().ok()?;
    for col in &guard.collections {
        if let Some(gif) = col.gifs.iter().find(|g| g.id == id) {
            return Some((col.name.clone(), gif.clone()));
        }
    }
    None
}

pub fn create_collection(
    name: &str,
    prefix: &str,
    initial: Option<GifEntry>,
) -> Result<Collection, String> {
    let full_name = ensure_prefix(name, prefix);
    if strip_prefix(&full_name, prefix).trim().is_empty() {
        return Err("Collection name cannot be empty.".to_owned());
    }
    let mut guard = STORE.lock().map_err(|_| "Store lock poisoned".to_owned())?;
    if guard
        .collections
        .iter()
        .any(|c| c.name.eq_ignore_ascii_case(&full_name))
    {
        return Err("A collection with that name already exists.".to_owned());
    }
    let ts = now_ms();
    let col = Collection {
        name: full_name,
        gifs: initial.into_iter().collect(),
        created_at: ts,
        last_updated: ts,
        format_version: 1,
    };
    guard.collections.push(col.clone());
    save_to_disk(&guard);
    Ok(col)
}

pub fn rename_collection(old_name: &str, new_name: &str, prefix: &str) -> Result<String, String> {
    let clean = strip_prefix(new_name, prefix).trim().to_owned();
    if clean.is_empty() {
        return Err("Collection name cannot be empty.".to_owned());
    }
    if clean.chars().count() >= 25 {
        return Err("Name can't be longer than 24 characters.".to_owned());
    }
    let full_new = ensure_prefix(&clean, prefix);
    let mut guard = STORE.lock().map_err(|_| "Store lock poisoned".to_owned())?;
    if old_name != full_new
        && guard
            .collections
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(&full_new))
    {
        return Err("A collection with that name already exists.".to_owned());
    }
    let col = guard
        .collections
        .iter_mut()
        .find(|c| c.name == old_name)
        .ok_or_else(|| "Collection not found.".to_owned())?;
    col.name = full_new.clone();
    col.last_updated = now_ms();
    save_to_disk(&guard);
    Ok(full_new)
}

pub fn delete_collection(name: &str) -> bool {
    let Ok(mut guard) = STORE.lock() else {
        return false;
    };
    let before = guard.collections.len();
    guard.collections.retain(|c| c.name != name);
    let removed = guard.collections.len() != before;
    if removed {
        save_to_disk(&guard);
    }
    removed
}

pub fn add_to_collection(
    collection_name: &str,
    mut gif: GifEntry,
    item_prefix: &str,
    prevent_duplicates: bool,
) -> AddResult {
    let Ok(mut guard) = STORE.lock() else {
        return AddResult::MissingCollection;
    };
    let Some(col) = guard
        .collections
        .iter_mut()
        .find(|c| c.name == collection_name)
    else {
        return AddResult::MissingCollection;
    };
    if prevent_duplicates
        && col
            .gifs
            .iter()
            .any(|g| g.url == gif.url || g.src == gif.src)
    {
        return AddResult::Duplicate;
    }
    let ts = now_ms();
    if gif.id.is_empty() {
        gif.id = make_item_id(item_prefix, col.gifs.len() as u64 + 1);
    }
    if gif.added_at == 0 {
        gif.added_at = ts;
    }
    col.gifs.push(gif);
    col.last_updated = ts;
    save_to_disk(&guard);
    AddResult::Added
}

pub fn remove_gif(gif_id: &str) -> Option<String> {
    let mut guard = STORE.lock().ok()?;
    let ts = now_ms();
    for col in &mut guard.collections {
        let before = col.gifs.len();
        col.gifs.retain(|g| g.id != gif_id);
        if col.gifs.len() != before {
            col.last_updated = ts;
            let name = col.name.clone();
            save_to_disk(&guard);
            return Some(name);
        }
    }
    None
}

pub fn move_gif(gif_id: &str, target_collection: &str) -> bool {
    let Ok(mut guard) = STORE.lock() else {
        return false;
    };
    let mut moved: Option<GifEntry> = None;
    let ts = now_ms();
    for col in &mut guard.collections {
        if col.name == target_collection {
            continue;
        }
        if let Some(pos) = col.gifs.iter().position(|g| g.id == gif_id) {
            moved = Some(col.gifs.remove(pos));
            col.last_updated = ts;
            break;
        }
    }
    let Some(gif) = moved else {
        return false;
    };
    let Some(target) = guard
        .collections
        .iter_mut()
        .find(|c| c.name == target_collection)
    else {
        return false;
    };
    target.gifs.push(gif);
    target.last_updated = ts;
    save_to_disk(&guard);
    true
}

pub fn clear_all() {
    if let Ok(mut guard) = STORE.lock() {
        guard.collections.clear();
        save_to_disk(&guard);
    }
}

pub fn export_json() -> String {
    STORE
        .lock()
        .ok()
        .and_then(|s| serde_json::to_string_pretty(&*s).ok())
        .unwrap_or_else(|| "{\"collections\":[]}".to_owned())
}

pub fn parse_store_bytes(bytes: &[u8]) -> Result<CollectionStore, String> {
    if let Ok(store) = serde_json::from_slice::<CollectionStore>(bytes) {
        return Ok(store);
    }
    if let Ok(cols) = serde_json::from_slice::<Vec<Collection>>(bytes) {
        return Ok(CollectionStore { collections: cols });
    }
    Err("Invalid GIF collections JSON.".to_owned())
}

pub fn import_json(raw: &str, collection_prefix: &str, item_prefix: &str) -> Result<usize, String> {
    let mut parsed = parse_store_bytes(raw.as_bytes())?;
    let mut guard = STORE.lock().map_err(|_| "Store lock poisoned".to_owned())?;
    let ts = now_ms();
    let mut imported = 0usize;
    for mut col in parsed.collections.drain(..) {
        col.name = ensure_prefix(&col.name, collection_prefix);
        for (idx, gif) in col.gifs.iter_mut().enumerate() {
            if gif.id.is_empty() {
                gif.id = make_item_id(item_prefix, idx as u64 + 1);
            }
            if gif.added_at == 0 {
                gif.added_at = ts;
            }
        }
        if let Some(existing) = guard.collections.iter_mut().find(|c| c.name == col.name) {
            for gif in col.gifs {
                if !existing.gifs.iter().any(|g| g.url == gif.url) {
                    existing.gifs.push(gif);
                }
            }
            existing.last_updated = ts;
        } else {
            if col.created_at == 0 {
                col.created_at = ts;
            }
            if col.last_updated == 0 {
                col.last_updated = ts;
            }
            guard.collections.push(col);
        }
        imported += 1;
    }
    save_to_disk(&guard);
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_by_name_created_and_updated() {
        let mut cols = vec![
            Collection {
                name: "gc:Zebra".to_owned(),
                gifs: vec![],
                created_at: 20,
                last_updated: 100,
                format_version: 1,
            },
            Collection {
                name: "gc:Alpha".to_owned(),
                gifs: vec![],
                created_at: 30,
                last_updated: 50,
                format_version: 1,
            },
        ];
        sort_vec(&mut cols, 1, "asc", "gc:");
        assert_eq!(cols[0].name, "gc:Alpha");
        sort_vec(&mut cols, 2, "asc", "gc:");
        assert_eq!(cols[0].name, "gc:Zebra");
        sort_vec(&mut cols, 3, "desc", "gc:");
        assert_eq!(cols[0].name, "gc:Zebra");
    }

    #[test]
    fn parses_equicord_object_and_array_formats() {
        let arr = r#"[{"name":"gc:Cats","gifs":[{"id":"gc-item:1","src":"https://a/1.gif","url":"https://a/1.gif","width":100,"height":100}]}]"#;
        let parsed = parse_store_bytes(arr.as_bytes()).unwrap();
        assert_eq!(parsed.collections.len(), 1);
        assert_eq!(strip_prefix(&parsed.collections[0].name, "gc:"), "Cats");
    }
}
