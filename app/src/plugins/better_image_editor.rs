//! Local picture library, thumbnail generation, crop memory, and v2 JSON import/export
//! for `BetterImageEditor` (`Equicord/src/equicordplugins/betterImageEditor`).

use base64::Engine as _;
use image::ImageEncoder as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const ID: &str = "BetterImageEditor";
pub const THUMB_MAX: u32 = 160;
pub const MAX_HISTORY: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Original,
    Cropped,
}

impl Group {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Cropped => "cropped",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffsetRatio {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropState {
    pub zoom_ratio: f64,
    pub image_rotation: u32,
    pub offset_ratio: OffsetRatio,
}

impl Default for CropState {
    fn default() -> Self {
        Self {
            zoom_ratio: 1.0,
            image_rotation: 0,
            offset_ratio: OffsetRatio::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    pub kind: String,
    pub group: Group,
    pub sig: String,
    pub added: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<CropState>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportEntry {
    pub id: String,
    pub name: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    pub kind: String,
    pub group: Group,
    pub sig: String,
    pub added: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<CropState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub file: String,
    pub thumb: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ExportBundle {
    format: String,
    version: u32,
    pictures: Vec<ExportEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LibraryData {
    pub entries: Vec<Entry>,
    pub history: HashMap<String, Vec<Option<String>>>,
}

pub fn cropped_label(kind: &str) -> String {
    let name = match kind {
        "AVATAR" => "avatars",
        "BANNER" => "banners",
        "GUILD_ICON" => "server icons",
        "GUILD_BANNER" => "server banners",
        "SCHEDULED_EVENT_IMAGE" => "event covers",
        "HOME_HEADER" => "home headers",
        "AVATAR_DECORATION" => "decorations",
        "GROUP_ICON" => "group icons",
        other => {
            return format!("Cropped {}", other.to_ascii_lowercase().replace('_', " "));
        }
    };
    format!("Cropped {name}")
}

pub fn default_root_dir() -> Option<PathBuf> {
    crate::storage::data_dir().map(|d| d.join("plugins").join("better_image_editor"))
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn signature(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}:{hex}", bytes.len())
}

fn is_sig(s: &str) -> bool {
    let Some((len_part, hex_part)) = s.split_once(':') else {
        return false;
    };
    !len_part.is_empty()
        && len_part.bytes().all(|b| b.is_ascii_digit())
        && hex_part.len() == 64
        && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn guess_mime(name: &str, bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"GIF8") {
        return "image/gif";
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return "image/png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else {
        "image/png"
    }
}

pub fn extension_for_mime(mime: Option<&str>) -> &'static str {
    match mime.unwrap_or("") {
        "image/gif" => "gif",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    }
}

pub fn make_thumbnail_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let dyn_img = image::load_from_memory(bytes).map_err(|e| format!("decode thumbnail: {e}"))?;
    let w = dyn_img.width().max(1);
    let h = dyn_img.height().max(1);
    let max_dim = w.max(h);
    let scaled = if max_dim > THUMB_MAX {
        let scale = f64::from(THUMB_MAX) / f64::from(max_dim);
        let nw = (f64::from(w) * scale).round().max(1.0) as u32;
        let nh = (f64::from(h) * scale).round().max(1.0) as u32;
        dyn_img.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
    } else {
        dyn_img
    };
    let rgba = scaled.to_rgba8();
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut out);
    enc.write_image(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("encode thumbnail: {e}"))?;
    Ok(out)
}

pub fn by_recency(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        let ra = a.used.unwrap_or(a.added);
        let rb = b.used.unwrap_or(b.added);
        rb.cmp(&ra)
    });
}

pub fn trim_entries(mut entries: Vec<Entry>, limit: usize) -> (Vec<Entry>, Vec<Entry>) {
    by_recency(&mut entries);
    let mut counts: HashMap<(String, Group), usize> = HashMap::new();
    let mut kept = Vec::with_capacity(entries.len());
    let mut dropped = Vec::new();
    for entry in entries {
        if entry.pinned {
            kept.push(entry);
            continue;
        }
        let slot = counts.entry((entry.kind.clone(), entry.group)).or_insert(0);
        *slot += 1;
        if *slot <= limit.max(1) {
            kept.push(entry);
        } else {
            dropped.push(entry);
        }
    }
    (kept, dropped)
}

fn blobs_dir(root: &Path) -> PathBuf {
    root.join("blobs")
}

fn thumbs_dir(root: &Path) -> PathBuf {
    root.join("thumbs")
}

fn index_path(root: &Path) -> PathBuf {
    root.join("index.json")
}

pub fn blob_path(root: &Path, id: &str) -> PathBuf {
    blobs_dir(root).join(id)
}

pub fn thumb_path(root: &Path, id: &str) -> PathBuf {
    thumbs_dir(root).join(format!("{id}.png"))
}

pub fn load_library(root: &Path) -> LibraryData {
    let Ok(bytes) = std::fs::read(index_path(root)) else {
        return LibraryData::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_library(root: &Path, lib: &LibraryData) {
    let _ = std::fs::create_dir_all(blobs_dir(root));
    let _ = std::fs::create_dir_all(thumbs_dir(root));
    if let Ok(json) = serde_json::to_vec_pretty(lib) {
        let _ = std::fs::write(index_path(root), json);
    }
}

fn forget_blobs(root: &Path, ids: &[String]) {
    for id in ids {
        let _ = std::fs::remove_file(blob_path(root, id));
        let _ = std::fs::remove_file(thumb_path(root, id));
    }
}

pub struct NewPicture<'a> {
    pub bytes: &'a [u8],
    pub name: &'a str,
    pub mime: Option<&'a str>,
    pub kind: &'a str,
    pub group: Group,
    pub limit: usize,
    pub from_id: Option<&'a str>,
}

pub fn add_picture(
    root: &Path,
    lib: &mut LibraryData,
    req: NewPicture<'_>,
) -> Result<Entry, String> {
    let NewPicture {
        bytes,
        name,
        mime,
        kind,
        group,
        limit,
        from_id,
    } = req;
    let sig = signature(bytes);
    if let Some(existing) = lib
        .entries
        .iter()
        .find(|e| e.kind == kind && e.group == group && e.sig == sig)
    {
        return Ok(existing.clone());
    }

    let source_sig = from_id.and_then(|fid| {
        lib.entries
            .iter()
            .find(|e| e.id == fid)
            .map(|e| e.sig.clone())
    });
    let mut replaced_ids = Vec::new();
    if let Some(ref ssig) = source_sig {
        for e in &lib.entries {
            if e.kind == kind
                && e.group == group
                && e.from.as_deref() == Some(ssig.as_str())
                && !e.pinned
            {
                replaced_ids.push(e.id.clone());
            }
        }
    }

    let thumb_png = make_thumbnail_png(bytes)?;
    let id = uuid::Uuid::new_v4().to_string();
    let _ = std::fs::create_dir_all(blobs_dir(root));
    let _ = std::fs::create_dir_all(thumbs_dir(root));
    std::fs::write(blob_path(root, &id), bytes).map_err(|e| format!("write blob: {e}"))?;
    std::fs::write(thumb_path(root, &id), &thumb_png).map_err(|e| format!("write thumb: {e}"))?;

    let mime_str = mime
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| guess_mime(name, bytes))
        .to_owned();
    let entry = Entry {
        id,
        name: name.to_owned(),
        mime: Some(mime_str),
        kind: kind.to_owned(),
        group,
        sig,
        added: now_ms(),
        crop: None,
        pinned: false,
        used: None,
        from: source_sig,
    };

    let mut remaining: Vec<Entry> = lib
        .entries
        .drain(..)
        .filter(|e| !replaced_ids.contains(&e.id))
        .collect();
    remaining.insert(0, entry.clone());
    let (kept, dropped) = trim_entries(remaining, limit);
    lib.entries = kept;
    let mut to_delete = replaced_ids;
    to_delete.extend(dropped.into_iter().map(|e| e.id));
    forget_blobs(root, &to_delete);
    save_library(root, lib);
    Ok(entry)
}

pub fn forget_entry(root: &Path, lib: &mut LibraryData, id: &str) {
    lib.entries.retain(|e| e.id != id);
    forget_blobs(root, &[id.to_owned()]);
    save_library(root, lib);
}

pub fn clear_library(root: &Path, lib: &mut LibraryData) {
    let ids: Vec<String> = lib.entries.iter().map(|e| e.id.clone()).collect();
    lib.entries.clear();
    lib.history.clear();
    forget_blobs(root, &ids);
    save_library(root, lib);
}

pub fn forget_crops(root: &Path, lib: &mut LibraryData) -> usize {
    let mut count = 0;
    for entry in &mut lib.entries {
        if entry.crop.take().is_some() {
            count += 1;
        }
    }
    if count > 0 {
        save_library(root, lib);
    }
    count
}

pub fn touch_entry(root: &Path, lib: &mut LibraryData, id: &str) {
    if let Some(entry) = lib.entries.iter_mut().find(|e| e.id == id) {
        entry.used = Some(now_ms());
        by_recency(&mut lib.entries);
        save_library(root, lib);
    }
}

pub fn toggle_pin(root: &Path, lib: &mut LibraryData, id: &str) {
    if let Some(entry) = lib.entries.iter_mut().find(|e| e.id == id) {
        entry.pinned = !entry.pinned;
        save_library(root, lib);
    }
}

pub fn save_crop(root: &Path, lib: &mut LibraryData, id: &str, crop: CropState) {
    if let Some(entry) = lib.entries.iter_mut().find(|e| e.id == id) {
        entry.crop = Some(crop);
        save_library(root, lib);
    }
}

pub fn record_applied(root: &Path, lib: &mut LibraryData, kind: &str, id: Option<&str>) {
    let list = lib.history.entry(kind.to_owned()).or_default();
    let val = id.map(str::to_owned);
    if list.first() == Some(&val) {
        return;
    }
    list.retain(|seen| seen != &val);
    list.insert(0, val);
    list.truncate(MAX_HISTORY);
    save_library(root, lib);
}

pub fn current_applied(lib: &LibraryData, kind: &str) -> Option<String> {
    lib.history.get(kind)?.first().cloned().flatten()
}

pub fn previous_applied(lib: &LibraryData, kind: &str) -> Option<Entry> {
    let target = lib.history.get(kind)?.get(1).and_then(|v| v.as_deref())?;
    lib.entries.iter().find(|e| e.id == target).cloned()
}

pub fn export_all_json(root: &Path, lib: &LibraryData) -> Result<String, String> {
    let mut pictures = Vec::new();
    let b64 = base64::engine::general_purpose::STANDARD;
    for entry in &lib.entries {
        let Ok(file_bytes) = std::fs::read(blob_path(root, &entry.id)) else {
            continue;
        };
        let Ok(thumb_bytes) = std::fs::read(thumb_path(root, &entry.id)) else {
            continue;
        };
        let mime = entry
            .mime
            .as_deref()
            .unwrap_or_else(|| guess_mime(&entry.name, &file_bytes));
        pictures.push(ExportEntry {
            id: entry.id.clone(),
            name: entry.name.clone(),
            mime: Some(mime.to_owned()),
            kind: entry.kind.clone(),
            group: entry.group,
            sig: entry.sig.clone(),
            added: entry.added,
            crop: entry.crop,
            pinned: entry.pinned.then_some(true),
            used: entry.used,
            from: entry.from.clone(),
            file: format!("data:{mime};base64,{}", b64.encode(&file_bytes)),
            thumb: format!("data:image/png;base64,{}", b64.encode(&thumb_bytes)),
        });
    }
    let bundle = ExportBundle {
        format: "BetterImageEditor".to_owned(),
        version: 2,
        pictures,
    };
    serde_json::to_string_pretty(&bundle).map_err(|e| format!("serialize export: {e}"))
}

fn decode_data_url(raw: &str) -> Option<(Option<String>, Vec<u8>)> {
    let rest = raw.strip_prefix("data:")?;
    let (meta, body) = rest.split_once(',')?;
    let mime = meta
        .split(';')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if meta.ends_with(";base64") || meta.contains(";base64;") {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.as_bytes())
            .ok()?;
        Some((mime, bytes))
    } else {
        None
    }
}

pub fn import_all_json(
    root: &Path,
    lib: &mut LibraryData,
    raw_json: &str,
    limit: usize,
) -> Result<usize, String> {
    let bundle: ExportBundle = serde_json::from_str(raw_json)
        .map_err(|_| "that file is not a picture library".to_owned())?;
    if bundle.format != "BetterImageEditor" {
        return Err("that file is not a picture library".to_owned());
    }

    let sig_by_id: HashMap<String, String> = bundle
        .pictures
        .iter()
        .map(|p| (p.id.clone(), p.sig.clone()))
        .collect();
    let mut known: HashSet<String> = lib
        .entries
        .iter()
        .map(|e| format!("{}:{}:{}", e.kind, e.group.as_str(), e.sig))
        .collect();

    let _ = std::fs::create_dir_all(blobs_dir(root));
    let _ = std::fs::create_dir_all(thumbs_dir(root));

    let mut imported = Vec::new();
    for pic in bundle.pictures {
        let shelf_key = format!("{}:{}:{}", pic.kind, pic.group.as_str(), pic.sig);
        if known.contains(&shelf_key) {
            continue;
        }
        let Some((mime, file_bytes)) = decode_data_url(&pic.file) else {
            continue;
        };
        let Some((_, thumb_bytes)) = decode_data_url(&pic.thumb) else {
            continue;
        };
        let id = uuid::Uuid::new_v4().to_string();
        if std::fs::write(blob_path(root, &id), &file_bytes).is_err()
            || std::fs::write(thumb_path(root, &id), &thumb_bytes).is_err()
        {
            continue;
        }
        known.insert(shelf_key);
        let mapped_from = pic.from.as_deref().and_then(|f| {
            if is_sig(f) {
                Some(f.to_owned())
            } else {
                sig_by_id.get(f).cloned()
            }
        });
        imported.push(Entry {
            id,
            name: pic.name,
            mime: pic.mime.or(mime),
            kind: pic.kind,
            group: pic.group,
            sig: pic.sig,
            added: pic.added,
            crop: pic.crop,
            pinned: pic.pinned.unwrap_or(false),
            used: pic.used,
            from: mapped_from,
        });
    }

    let imported_ids: HashSet<String> = imported.iter().map(|e| e.id.clone()).collect();
    let mut all = std::mem::take(&mut lib.entries);
    all.extend(imported);
    let (kept, dropped) = trim_entries(all, limit);
    let added_count = kept.iter().filter(|e| imported_ids.contains(&e.id)).count();
    let dropped_ids: Vec<String> = dropped.into_iter().map(|e| e.id).collect();
    lib.entries = kept;
    forget_blobs(root, &dropped_ids);
    save_library(root, lib);
    Ok(added_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
        let mut out = Vec::new();
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        enc.write_image(img.as_raw(), 4, 4, image::ExtendedColorType::Rgba8)
            .expect("png");
        out
    }

    #[test]
    fn dedup_pin_trim_and_history_work() {
        let dir = std::env::temp_dir().join(format!("bie-test-{}", uuid::Uuid::new_v4()));
        let mut lib = LibraryData::default();
        let p1 = tiny_png(255, 0, 0);
        let p2 = tiny_png(0, 255, 0);
        let p3 = tiny_png(0, 0, 255);

        let e1 = add_picture(
            &dir,
            &mut lib,
            NewPicture {
                bytes: &p1,
                name: "red.png",
                mime: None,
                kind: "AVATAR",
                group: Group::Original,
                limit: 2,
                from_id: None,
            },
        )
        .expect("add 1");
        let dup = add_picture(
            &dir,
            &mut lib,
            NewPicture {
                bytes: &p1,
                name: "red2.png",
                mime: None,
                kind: "AVATAR",
                group: Group::Original,
                limit: 2,
                from_id: None,
            },
        )
        .expect("dup");
        assert_eq!(e1.id, dup.id);

        toggle_pin(&dir, &mut lib, &e1.id);
        let e2 = add_picture(
            &dir,
            &mut lib,
            NewPicture {
                bytes: &p2,
                name: "grn.png",
                mime: None,
                kind: "AVATAR",
                group: Group::Original,
                limit: 2,
                from_id: None,
            },
        )
        .expect("add 2");
        let e3 = add_picture(
            &dir,
            &mut lib,
            NewPicture {
                bytes: &p3,
                name: "blu.png",
                mime: None,
                kind: "AVATAR",
                group: Group::Original,
                limit: 2,
                from_id: None,
            },
        )
        .expect("add 3");

        // Pinned e1 survives trim, so e1 + e2 + e3 => unpinned limit 2 keeps e1 (pinned) and e2,e3!
        assert!(lib.entries.iter().any(|e| e.id == e1.id));
        assert!(lib.entries.iter().any(|e| e.id == e2.id));
        assert!(lib.entries.iter().any(|e| e.id == e3.id));

        save_crop(
            &dir,
            &mut lib,
            &e1.id,
            CropState {
                zoom_ratio: 1.5,
                image_rotation: 90,
                offset_ratio: OffsetRatio { x: 0.25, y: -0.1 },
            },
        );
        record_applied(&dir, &mut lib, "AVATAR", Some(&e1.id));
        record_applied(&dir, &mut lib, "AVATAR", Some(&e3.id));
        assert_eq!(
            current_applied(&lib, "AVATAR").as_deref(),
            Some(e3.id.as_str())
        );
        assert_eq!(
            previous_applied(&lib, "AVATAR").map(|e| e.id),
            Some(e1.id.clone())
        );

        let exported = export_all_json(&dir, &lib).expect("export");
        let dir2 = std::env::temp_dir().join(format!("bie-test2-{}", uuid::Uuid::new_v4()));
        let mut lib2 = LibraryData::default();
        let imported_count = import_all_json(&dir2, &mut lib2, &exported, 12).expect("import");
        assert_eq!(imported_count, 3);
        assert_eq!(forget_crops(&dir2, &mut lib2), 1);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }
}
