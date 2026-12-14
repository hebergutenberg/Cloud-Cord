//! Timeline strips kept on disk, so reopening a clip shows its strip in the first frame: one file per clip file
//! (keyed by its path, size and modification time) holding the thumbnails cut so far, each tagged with the video
//! sample it shows, as BGRA at the device pixel height they were cut for. The folder is bounded by bytes and the
//! least recently opened files go first.
use sha2::{Digest as _, Sha256};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Bytes the whole folder may hold.
pub(super) const BUDGET: u64 = 64 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"GVSTRIP1";
/// One thumbnail at most this many pixels: a 56 px cell at 4x scale and a 4:1 picture.
const MAX_PIXELS: u64 = 1024 * 256;
const MAX_ENTRIES: u32 = 4096;

/// One cached thumbnail: the video sample it shows and its BGRA pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Cached {
    pub sample: u32,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// The folder, when this run keeps caches (the start cache's rule: on for desktop runs, off in tests and capture runs
/// unless `CLOUDCORD_CACHE=1`).
pub(super) fn folder() -> Option<PathBuf> {
    if !crate::ui::start_cache::enabled() {
        return None;
    }
    Some(crate::storage::cache_dir()?.join("clip-strips"))
}

/// The file name for a clip file as it is now: a different size or modification time is a different strip.
pub(super) fn key(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let mut hash = Sha256::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(meta.len().to_le_bytes());
    hash.update(modified.to_le_bytes());
    let digest = hash.finalize();
    Some(
        digest[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

fn file(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{key}.strip"))
}

/// The thumbnails stored for `key`, marking the file as just used.
pub(super) fn load(folder: &Path, key: &str) -> Vec<Cached> {
    let path = file(folder, key);
    let Ok(mut handle) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
    else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if handle.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let _ = handle.set_modified(SystemTime::now());
    decode(&bytes).unwrap_or_default()
}

/// Writes `thumbs` as the strip of `key` (through a temporary file, so a failed write leaves no torn file), then
/// trims the folder to `budget` bytes.
pub(super) fn store(folder: &Path, key: &str, thumbs: &[Cached], budget: u64) {
    if thumbs.is_empty() || std::fs::create_dir_all(folder).is_err() {
        return;
    }
    let path = file(folder, key);
    let temp = path.with_extension("part");
    let written = std::fs::File::create(&temp).and_then(|mut out| {
        out.write_all(&encode(thumbs))?;
        out.flush()
    });
    if written.is_err() || std::fs::rename(&temp, &path).is_err() {
        let _ = std::fs::remove_file(&temp);
        return;
    }
    evict(folder, budget, &path);
}

/// Moves a strip to a new key: the clip file's document was rewritten, its pictures were not.
pub(super) fn rekey(folder: &Path, old: &str, new: &str) {
    if old != new {
        let _ = std::fs::rename(file(folder, old), file(folder, new));
    }
}

/// Deletes the least recently used strips until the folder holds at most `budget` bytes; `keep` stays.
fn evict(folder: &Path, budget: u64, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "strip"))
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    files.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in files {
        if total <= budget {
            break;
        }
        if path == keep {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

fn encode(thumbs: &[Cached]) -> Vec<u8> {
    let pixels: usize = thumbs.iter().map(|thumb| thumb.bgra.len()).sum();
    let mut out = Vec::with_capacity(16 + thumbs.len() * 12 + pixels);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(thumbs.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for thumb in thumbs {
        for value in [thumb.sample, thumb.width, thumb.height] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&thumb.bgra);
    }
    out
}

fn decode(bytes: &[u8]) -> Option<Vec<Cached>> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if bytes.get(..8)? != MAGIC {
        return None;
    }
    let count = word(8)?;
    if count > MAX_ENTRIES {
        return None;
    }
    let mut at = 16;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (sample, width, height) = (word(at)?, word(at + 4)?, word(at + 8)?);
        at += 12;
        let pixels = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 || pixels > MAX_PIXELS {
            return None;
        }
        let len = (pixels * 4) as usize;
        let bgra = bytes.get(at..at + len)?.to_vec();
        at += len;
        out.push(Cached {
            sample,
            width,
            height,
            bgra,
        });
    }
    (at == bytes.len()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumb(sample: u32, fill: u8) -> Cached {
        Cached {
            sample,
            width: 4,
            height: 2,
            bgra: vec![fill; 4 * 2 * 4],
        }
    }

    #[test]
    fn strips_round_trip_and_a_torn_file_reads_as_nothing() {
        let thumbs = vec![thumb(0, 1), thumb(120, 2)];
        let bytes = encode(&thumbs);
        assert_eq!(decode(&bytes), Some(thumbs));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(decode(b"GVSTRIP0\0\0\0\0\0\0\0\0"), None);
    }

    #[test]
    fn the_folder_keeps_to_its_budget_dropping_the_least_recently_opened() {
        let folder = std::env::temp_dir().join(format!("gv-strip-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let size = encode(&[thumb(0, 0)]).len() as u64;
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        for (at, key) in ["a", "b", "c"].iter().enumerate() {
            store(&folder, key, &[thumb(at as u32, 0)], u64::MAX);
            let file = std::fs::File::options()
                .write(true)
                .open(file(&folder, key))
                .unwrap();
            file.set_modified(old + std::time::Duration::from_secs(at as u64))
                .unwrap();
        }
        // Opening `a` makes it the most recent, so `b` goes first, then `c`.
        assert_eq!(load(&folder, "a").len(), 1);
        store(&folder, "d", &[thumb(9, 0)], size * 2);
        let left: Vec<bool> = ["a", "b", "c", "d"]
            .iter()
            .map(|key| file(&folder, key).exists())
            .collect();
        assert_eq!(left, vec![true, false, false, true]);
        // A rewritten clip document moves its strip to the new key.
        rekey(&folder, "a", "e");
        assert!(load(&folder, "a").is_empty());
        assert_eq!(load(&folder, "e"), vec![thumb(0, 0)]);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
