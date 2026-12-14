//! gg sans and gg mono, fetched at runtime from the official asset host with the pinned hashes, as
//! the official client loads them. Decoded fonts are cached on disk; nothing is bundled.

use anyhow::{Context, Result};
use dc_proto::pin;
use std::path::{Path, PathBuf};

/// `design/tokens/font-faces.json`, the essential upright UI weights required before the first paint (`gg sans`).
const CORE_FACES: [&str; 4] = [
    "66d715454104d24e", // gg sans 400
    "b272b33815319bae", // gg sans 500
    "2df2c3ff74408972", // gg sans 600
    "189422196a4f8b53", // gg sans 700
];

/// Italic, extra-bold, monospace, and display faces registered right after the first frame (and refreshed onto the
/// window once loaded) so initial cold/warm paint is unblocked.
const DEFERRED_FACES: [&str; 10] = [
    "dd24010f3cf7def7", // gg sans 400 italic
    "6a1346ad3821ff3c", // gg sans 500 italic
    "d5d789aeb6282532", // gg sans 600 italic
    "ce3b8055f5114434", // gg sans 700 italic
    "b2fdbe507d6ce9ef", // gg sans 800
    "03dcf979852e8b8e", // gg sans 800 italic
    "249d0a057895c668", // gg mono 400
    "45efa6936fdfb918", // gg mono 700
    "404896f5b47121de", // ABC Ginto Discord Nord 700 italic (the Nitro page headings)
    "f83f3e7b5185847e", // ABC Ginto Discord Nord 700 upright (the Discover hero)
];

/// Faces registered so far and their on-disk bytes (mapped by DirectWrite on Windows).
static LOADED_FACES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LOADED_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn note_loaded(count: usize, bytes: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    LOADED_FACES.fetch_add(count, Relaxed);
    LOADED_BYTES.fetch_add(bytes, Relaxed);
}

/// The faces registered so far, for the memory report.
pub(crate) fn loaded_size() -> crate::mem_size::Size {
    use std::sync::atomic::Ordering::Relaxed;
    crate::mem_size::Size {
        items: LOADED_FACES.load(Relaxed),
        bytes: LOADED_BYTES.load(Relaxed),
    }
}

pub(crate) fn cache_dir() -> Result<PathBuf> {
    let dir = crate::storage::data_dir()
        .context("LOCALAPPDATA is not set")?
        .join("fonts");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn cached_file_len(path: &Path) -> Option<usize> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    usize::try_from(meta.len()).ok()
}

fn part_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".part");
    path.with_file_name(name)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    anyhow::ensure!(
        !bytes.is_empty(),
        "refusing to write empty font file: {}",
        path.display()
    );
    let part = part_path(path);
    if let Err(error) = std::fs::write(&part, bytes) {
        let _ = std::fs::remove_file(&part);
        return Err(error.into());
    }
    if let Err(error) = std::fs::rename(&part, path) {
        let _ = std::fs::remove_file(&part);
        if cached_file_len(path).is_some() {
            return Ok(());
        }
        return Err(error.into());
    }
    Ok(())
}

async fn face_path(client: &dc_http::Client, hash: &str) -> Result<(PathBuf, usize)> {
    let cached = cache_dir()?.join(format!("{hash}.ttf"));
    if let Some(len) = cached_file_len(&cached) {
        return Ok((cached, len));
    }
    let url = format!("{}/assets/{hash}.woff2", pin::WEBAPP_ORIGIN);
    let compressed = client.fetch_public(&url).await?;
    let bytes = wuff::decompress_woff2(&compressed)
        .map_err(|error| anyhow::anyhow!("{hash}: {error:?}"))?;
    write_atomic(&cached, &bytes)?;
    Ok((cached, bytes.len()))
}

fn cached_paths_in_dir(dir: &Path, hashes: &[&str]) -> Option<(Vec<PathBuf>, usize)> {
    let mut paths = Vec::with_capacity(hashes.len());
    let mut total_bytes = 0usize;
    for hash in hashes {
        let path = dir.join(format!("{hash}.ttf"));
        let len = cached_file_len(&path)?;
        total_bytes = total_bytes.checked_add(len)?;
        paths.push(path);
    }
    Some((paths, total_bytes))
}

fn load_cached_path_set(hashes: &[&str]) -> Option<Vec<PathBuf>> {
    let dir = crate::storage::data_dir()?.join("fonts");
    let (paths, total_bytes) = cached_paths_in_dir(&dir, hashes)?;
    note_loaded(paths.len(), total_bytes);
    Some(paths)
}

async fn load_path_set(client: &dc_http::Client, hashes: &[&str]) -> Result<Vec<PathBuf>> {
    let entries =
        futures_util::future::try_join_all(hashes.iter().map(|hash| face_path(client, hash)))
            .await?;
    let total_bytes: usize = entries.iter().map(|(_, len)| *len).sum();
    let paths: Vec<PathBuf> = entries.into_iter().map(|(path, _)| path).collect();
    note_loaded(paths.len(), total_bytes);
    Ok(paths)
}

fn all_hashes() -> Vec<&'static str> {
    CORE_FACES
        .iter()
        .chain(DEFERRED_FACES.iter())
        .copied()
        .collect()
}

/// Reads cached font bytes for transient off-thread rasterizers (`gif_maker`, `quoter`).
pub fn load_cached() -> Option<Vec<Vec<u8>>> {
    let dir = crate::storage::data_dir()?.join("fonts");
    let hashes = all_hashes();
    let mut faces = Vec::with_capacity(hashes.len());
    for hash in hashes {
        let bytes = std::fs::read(dir.join(format!("{hash}.ttf"))).ok()?;
        if bytes.is_empty() {
            return None;
        }
        faces.push(bytes);
    }
    Some(faces)
}

pub fn load_cached_paths() -> Option<Vec<PathBuf>> {
    load_cached_path_set(&all_hashes())
}

pub async fn load_all_paths(client: &dc_http::Client) -> Result<Vec<PathBuf>> {
    load_path_set(client, &all_hashes()).await
}

pub fn load_cached_core_paths() -> Option<Vec<PathBuf>> {
    load_cached_path_set(&CORE_FACES)
}

pub async fn load_core_paths(client: &dc_http::Client) -> Result<Vec<PathBuf>> {
    load_path_set(client, &CORE_FACES).await
}

#[cfg_attr(feature = "capture", allow(dead_code))]
pub fn load_cached_deferred_paths() -> Option<Vec<PathBuf>> {
    load_cached_path_set(&DEFERRED_FACES)
}

#[cfg_attr(feature = "capture", allow(dead_code))]
pub async fn load_deferred_paths(client: &dc_http::Client) -> Result<Vec<PathBuf>> {
    load_path_set(client, &DEFERRED_FACES).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundFontBatch {
    pub paths: Vec<PathBuf>,
    pub includes_core: bool,
    pub includes_deferred: bool,
}

/// Resolves the next background font batch while ensuring `DEFERRED_FACES` (which contain
/// `gg sans` 400-700 italic) are never registered before `CORE_FACES` (`gg sans` 400-700 upright).
///
/// Registering `DEFERRED_FACES` alone populates DirectWrite's custom font collection with
/// `gg sans` italic faces and no upright faces for weights 400-700, causing all normal UI text
/// to match the italic faces.
pub fn resolve_background_font_batch<FC, FD>(
    core_missing: bool,
    deferred_registered: bool,
    load_core: FC,
    load_deferred: FD,
) -> Option<BackgroundFontBatch>
where
    FC: FnOnce() -> Option<Vec<PathBuf>>,
    FD: FnOnce() -> Option<Vec<PathBuf>>,
{
    if core_missing {
        let mut paths = load_core()?;
        let includes_deferred = if deferred_registered {
            false
        } else if let Some(deferred) = load_deferred() {
            paths.extend(deferred);
            true
        } else {
            false
        };
        return Some(BackgroundFontBatch {
            paths,
            includes_core: true,
            includes_deferred,
        });
    }
    if deferred_registered {
        return None;
    }
    let paths = load_deferred()?;
    Some(BackgroundFontBatch {
        paths,
        includes_core: false,
        includes_deferred: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_and_deferred_faces_cover_all_unique_faces() {
        let mut seen = std::collections::HashSet::new();
        for hash in CORE_FACES.iter().chain(DEFERRED_FACES.iter()) {
            assert!(seen.insert(*hash), "duplicate face hash: {hash}");
        }
        assert_eq!(seen.len(), CORE_FACES.len() + DEFERRED_FACES.len());
        assert_eq!(CORE_FACES.len(), 4);
        assert_eq!(DEFERRED_FACES.len(), 10);
        assert_eq!(seen.len(), 14);
    }

    #[test]
    fn write_atomic_publishes_file_without_leaving_part_and_rejects_empty() {
        let dir = std::env::temp_dir().join(format!("cloudcord-fonts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let target = dir.join("face.ttf");
        let part = part_path(&target);
        assert_eq!(part, dir.join("face.ttf.part"));

        assert!(write_atomic(&target, &[]).is_err());
        assert!(!target.exists());
        assert!(!part.exists());

        write_atomic(&target, b"OTTO").expect("atomic write");
        assert_eq!(std::fs::read(&target).expect("read"), b"OTTO");
        assert!(!part.exists());
        assert_eq!(cached_file_len(&target), Some(4));

        // Replacing an existing file overwrites cleanly without leaving `.part`.
        write_atomic(&target, b"true1234").expect("atomic replace");
        assert_eq!(std::fs::read(&target).expect("read"), b"true1234");
        assert!(!part.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_paths_in_dir_requires_all_non_empty_files() {
        let dir =
            std::env::temp_dir().join(format!("cloudcord-fonts-set-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        std::fs::write(dir.join("a.ttf"), [1u8, 2, 3]).expect("write a");
        std::fs::write(dir.join("b.ttf"), []).expect("write empty b");
        assert!(cached_paths_in_dir(&dir, &["a", "b"]).is_none());
        assert!(cached_paths_in_dir(&dir, &["a", "missing"]).is_none());

        std::fs::write(dir.join("b.ttf"), [4u8, 5]).expect("write b");
        let (paths, total) = cached_paths_in_dir(&dir, &["a", "b"]).expect("all present");
        assert_eq!(paths, vec![dir.join("a.ttf"), dir.join("b.ttf")]);
        assert_eq!(total, 5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_batch_never_registers_deferred_when_core_missing_and_fails() {
        let mut deferred_called = false;
        let batch = resolve_background_font_batch(
            true,
            false,
            || None,
            || {
                deferred_called = true;
                Some(vec![PathBuf::from("italic.ttf")])
            },
        );
        assert!(batch.is_none());
        assert!(
            !deferred_called,
            "deferred faces must not be loaded when core upright faces are missing"
        );
    }

    #[test]
    fn background_batch_registers_core_before_deferred_when_core_recovers() {
        let batch = resolve_background_font_batch(
            true,
            false,
            || Some(vec![PathBuf::from("upright-400.ttf")]),
            || Some(vec![PathBuf::from("italic-400.ttf")]),
        )
        .expect("core + deferred batch");
        assert_eq!(
            batch.paths,
            vec![
                PathBuf::from("upright-400.ttf"),
                PathBuf::from("italic-400.ttf"),
            ]
        );
        assert!(batch.includes_core);
        assert!(batch.includes_deferred);

        // If deferred fetch fails after core recovers, still register core upright faces.
        let core_only = resolve_background_font_batch(
            true,
            false,
            || Some(vec![PathBuf::from("upright-400.ttf")]),
            || None,
        )
        .expect("core-only batch");
        assert_eq!(core_only.paths, vec![PathBuf::from("upright-400.ttf")]);
        assert!(core_only.includes_core);
        assert!(!core_only.includes_deferred);
    }

    #[test]
    fn background_batch_loads_only_deferred_when_core_present_and_skips_when_done() {
        let mut core_called = false;
        let batch = resolve_background_font_batch(
            false,
            false,
            || {
                core_called = true;
                Some(vec![PathBuf::from("upright-400.ttf")])
            },
            || Some(vec![PathBuf::from("italic-400.ttf")]),
        )
        .expect("deferred-only batch");
        assert!(!core_called);
        assert_eq!(batch.paths, vec![PathBuf::from("italic-400.ttf")]);
        assert!(!batch.includes_core);
        assert!(batch.includes_deferred);

        assert!(resolve_background_font_batch(false, true, || None, || None).is_none());
    }
}
