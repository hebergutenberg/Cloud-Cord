//! The Shop's pictures kept on disk between runs. The official client draws them with `<img>` and CSS backgrounds,
//! so Chromium's HTTP cache serves a second visit from disk (`Cache-Control: public, max-age=86400` on
//! `cdn.discordapp.com/media/v1/collectibles-shop/...`, with an `ETag` it revalidates after the day). Without a cache
//! every start fetched every picture again: about fifty files, half a megabyte to 1.7 MB each, which could
//! take up to twenty seconds, and the CDN has no smaller variants of them (`size`, `width` and `format` are
//! ignored on that path).
//!
//! What is kept is the picture as the Shop draws it (already cut down to its box), under a name made of the URL's path
//! and the box. A copy younger than the CDN's `max-age` is used as it is; an older one is drawn at once and fetched
//! again behind it (the official revalidates first; a stale copy shown for that moment is the same picture for every
//! content-addressed URL). Copies not used for `KEEP_DAYS` are removed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// `max-age` of the CDN's answers.
pub(crate) const FRESH: Duration = Duration::from_secs(86_400);
/// Copies untouched for this long are deleted.
const KEEP_DAYS: u64 = 14;
/// Maximum total size per cache bucket before oldest entries are evicted.
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;
/// Run a byte-cap sweep periodically after writing this many bytes.
const PERIODIC_PRUNE_BYTES: u64 = 32 * 1024 * 1024;
/// Stale incomplete temp files older than this are swept on prune.
const PART_KEEP: Duration = Duration::from_secs(3_600);

/// Strips URL fragments and ephemeral Discord signature parameters (`ex`, `is`, `hm`) while
/// preserving sizing and format parameters (`width`, `height`, `size`, `format`, etc.).
pub(crate) fn canonical_url(url: &str) -> String {
    let no_fragment = url.split('#').next().unwrap_or_default();
    let Some((path, query)) = no_fragment.split_once('?') else {
        return no_fragment.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|part| {
            !part.is_empty()
                && !matches!(
                    part.split_once('=').map_or(*part, |(k, _)| k),
                    "ex" | "is" | "hm"
                )
        })
        .collect();
    if kept.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", kept.join("&"))
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// What the disk holds for a picture.
pub(crate) struct Cached {
    pub bytes: Vec<u8>,
    /// Older than `FRESH`: draw it, and fetch it again.
    pub stale: bool,
}

fn dir_for(folder: &str) -> Option<PathBuf> {
    let dir = crate::storage::cache_dir()?.join(folder);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The file name for `url` drawn in a `box_` (logical width, height and the scale, when the Shop gave one).
pub(crate) fn file_name(url: &str, box_: Option<(f32, f32, f32)>) -> String {
    let normalized = canonical_url(url);
    let rest = normalized
        .split_once("://")
        .map_or(normalized.as_str(), |(_, rest)| rest);
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let sanitize = |part: &str| -> String {
        part.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let mut name = if query.is_empty() {
        sanitize(path)
    } else {
        format!("{}_{}", sanitize(path), sanitize(query))
    };
    // Keep the end of long paths with a content hash prefix-suffix split to prevent collisions.
    if name.len() > 150 {
        let hash = fnv1a_64(normalized.as_bytes());
        name = format!("{}_{hash:016x}", &name[name.len() - 133..]);
    }
    match box_ {
        Some((width, height, scale)) => format!(
            "{name}@{}x{}x{}.bin",
            width.round() as u32,
            height.round() as u32,
            (scale * 100.).round() as u32
        ),
        None => format!("{name}.bin"),
    }
}

/// Whether a copy written at `modified` is still fresh at `now`.
pub(crate) fn is_fresh(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified).map_or(true, |age| age < FRESH)
}

pub(crate) fn read_from(
    dir: &std::path::Path,
    url: &str,
    box_: Option<(f32, f32, f32)>,
) -> Option<Cached> {
    let path = dir.join(file_name(url, box_));
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    let bytes = std::fs::read(&path)
        .ok()
        .filter(|bytes| !bytes.is_empty())?;
    // A copy cut short (written from a body that dropped mid-transfer by a build without the completeness check) would
    // be drawn as the top of the picture on every start: it goes, and the picture is fetched again. A copy whose
    // ending the check misjudges was whole when written, and its length beside it says so.
    if !crate::ui::image_retry::complete(&bytes) && recorded_length(&path) != Some(bytes.len()) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(length_path_for(&path));
        return None;
    }
    // Self-heal pre-fix `shop-art` entries where `/animated` APNG/WebP bytes were flattened into a static PNG.
    if canonical_url(url).ends_with("/animated") && !crate::ui::gif_tiles::animated(&bytes) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    Some(Cached {
        bytes,
        stale: !is_fresh(modified, SystemTime::now()),
    })
}

fn read_in(folder: &str, url: &str, box_: Option<(f32, f32, f32)>) -> Option<Cached> {
    let dir = dir_for(folder)?;
    read_from(&dir, url, box_)
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);
static IMG_CACHE_PRUNED: std::sync::Once = std::sync::Once::new();

fn finish_write(dir: &std::path::Path, prune: &'static std::sync::Once, written: u64) {
    if WRITTEN_BYTES.fetch_add(written, Ordering::Relaxed) >= PERIODIC_PRUNE_BYTES {
        WRITTEN_BYTES.store(0, Ordering::Relaxed);
        prune_dir(dir, SystemTime::now(), MAX_CACHE_BYTES);
    }
    prune_once(dir, prune);
}

fn temp_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{name}.{}.{seq}.part", std::process::id()))
}

fn write_in(
    folder: &str,
    prune: &'static std::sync::Once,
    url: &str,
    box_: Option<(f32, f32, f32)>,
    bytes: &[u8],
    known_whole: bool,
) {
    let Some(dir) = dir_for(folder) else { return };
    if write_to(&dir, url, box_, bytes, known_whole) {
        finish_write(&dir, prune, bytes.len() as u64);
    } else {
        prune_once(&dir, prune);
    }
}

/// Writes the copy of `url` into `dir` through a temporary file, so a failed write never leaves half a picture. Only a
/// whole picture is kept: one cut short would be drawn from disk on every start. `known_whole` says the download
/// knows the body is whole (its length was announced and met): one whose ending `image_retry::complete` misjudges is
/// then kept too, with its length recorded beside it for `read_from`.
pub(crate) fn write_to(
    dir: &std::path::Path,
    url: &str,
    box_: Option<(f32, f32, f32)>,
    bytes: &[u8],
    known_whole: bool,
) -> bool {
    let complete = crate::ui::image_retry::complete(bytes);
    if !complete && !known_whole {
        return false;
    }
    let path = dir.join(file_name(url, box_));
    let length_path = length_path_for(&path);
    let temporary = temp_path(dir, &file_name(url, box_));
    if std::fs::write(&temporary, bytes).is_err() || std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return false;
    }
    if complete {
        let _ = std::fs::remove_file(&length_path);
    } else {
        let _ = std::fs::write(&length_path, bytes.len().to_string());
    }
    true
}

/// Where the whole length of a copy that `image_retry::complete` misjudges is kept.
fn length_path_for(path: &std::path::Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".len");
    path.with_file_name(name)
}

/// The whole length recorded for the copy at `path`, if any.
fn recorded_length(path: &std::path::Path) -> Option<usize> {
    std::fs::read_to_string(length_path_for(path))
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub(crate) fn read(url: &str, box_: Option<(f32, f32, f32)>) -> Option<Cached> {
    read_in("shop-art", url, box_)
}

/// Reads an unresized CDN asset (avatars, guild/group icons, profile-effect APNGs, badges) from disk.
pub(crate) fn read_raw(url: &str) -> Option<Cached> {
    read_in("img-cache", url, None)
}

/// Path of an unresized entry in `img-cache` without creating directories.
pub(crate) fn raw_path(url: &str) -> Option<PathBuf> {
    Some(
        crate::storage::cache_dir()?
            .join("img-cache")
            .join(file_name(url, None)),
    )
}

/// Removes an entry from `img-cache` when present, along with any rendered Lottie still sidecar.
pub(crate) fn remove_raw(url: &str) {
    if let Some(path) = raw_path(url) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(length_path_for(&path));
        let _ = std::fs::remove_file(lottie_still_path_for(&path));
    }
}

/// Sidecar path for a pre-rendered 192px Lottie first-frame PNG stored beside its raw JSON entry.
fn lottie_still_file_name(url: &str) -> String {
    let raw = file_name(url, None);
    let stem = raw.strip_suffix(".bin").unwrap_or(&raw);
    format!("{stem}.still192.png")
}

fn lottie_still_path_for(raw_path: &std::path::Path) -> PathBuf {
    let name = raw_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let stem = name.strip_suffix(".bin").unwrap_or(name);
    raw_path.with_file_name(format!("{stem}.still192.png"))
}

fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n") && crate::ui::image_retry::complete(bytes)
}

fn read_lottie_still_from(dir: &std::path::Path, url: &str) -> Option<Cached> {
    let path = dir.join(lottie_still_file_name(url));
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    let bytes = std::fs::read(&path).ok()?;
    if !is_valid_png(&bytes) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    Some(Cached {
        bytes,
        stale: !is_fresh(modified, SystemTime::now()),
    })
}

fn write_lottie_still_to(dir: &std::path::Path, url: &str, bytes: &[u8]) -> bool {
    if !is_valid_png(bytes) {
        return false;
    }
    let name = lottie_still_file_name(url);
    let temporary = temp_path(dir, &name);
    if std::fs::write(&temporary, bytes).is_ok()
        && std::fs::rename(&temporary, dir.join(&name)).is_ok()
    {
        return true;
    }
    let _ = std::fs::remove_file(&temporary);
    false
}

/// Reads a validated pre-rendered 192px Lottie first-frame PNG sidecar from `img-cache`.
/// Corrupt or truncated sidecars are deleted and return `None` so callers fall back to re-rendering.
pub(crate) fn read_lottie_still(url: &str) -> Option<Cached> {
    let dir = dir_for("img-cache")?;
    read_lottie_still_from(&dir, url)
}

/// Atomically writes a validated pre-rendered 192px Lottie first-frame PNG sidecar into `img-cache`.
pub(crate) fn write_lottie_still(url: &str, bytes: &[u8]) {
    let Some(dir) = dir_for("img-cache") else {
        return;
    };
    if write_lottie_still_to(&dir, url, bytes) {
        finish_write(&dir, &IMG_CACHE_PRUNED, bytes.len() as u64);
    } else {
        prune_once(&dir, &IMG_CACHE_PRUNED);
    }
}

/// Whether `img-cache` holds a non-empty copy of `url` (fresh or not).
pub(crate) fn has_raw(url: &str) -> bool {
    raw_path(url).is_some_and(|path| {
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    })
}

/// Writes the copy of a picture its download took as whole through a temporary file, so a failed write never leaves
/// half a picture.
pub(crate) fn write(url: &str, box_: Option<(f32, f32, f32)>, bytes: &[u8]) {
    static PRUNED: std::sync::Once = std::sync::Once::new();
    write_in("shop-art", &PRUNED, url, box_, bytes, true);
}

/// Writes an unresized CDN asset its download took as whole through a temporary file under `img-cache`.
pub(crate) fn write_raw(url: &str, bytes: &[u8]) {
    if canonical_url(url)
        .split('?')
        .next()
        .is_some_and(|path| path.ends_with(".json"))
        && let Some(dir) = dir_for("img-cache")
    {
        let _ = std::fs::remove_file(dir.join(lottie_still_file_name(url)));
    }
    write_in("img-cache", &IMG_CACHE_PRUNED, url, None, bytes, true);
}

/// Like `write_raw`, for a body nothing vouches for (its download did not say whether it arrived whole): it is kept only
/// if its format's ending is there.
pub(crate) fn write_raw_if_whole(url: &str, bytes: &[u8]) {
    write_in("img-cache", &IMG_CACHE_PRUNED, url, None, bytes, false);
}

/// Streams a raw entry into `img-cache` through a `.part` file and renames it into place atomically.
pub(crate) fn write_raw_stream<T, E>(
    url: &str,
    write: impl FnOnce(&mut std::fs::File) -> Result<(u64, T), E>,
) -> std::io::Result<Result<(PathBuf, T), E>> {
    let dir = dir_for("img-cache")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no cache directory"))?;
    let name = file_name(url, None);
    let temporary = temp_path(&dir, &name);
    let final_path = dir.join(name);
    let outcome = {
        let mut file = std::fs::File::create(&temporary)?;
        write(&mut file)
    };
    match outcome {
        Ok((written, value)) => {
            if let Err(err) = std::fs::rename(&temporary, &final_path) {
                let _ = std::fs::remove_file(&temporary);
                return Err(err);
            }
            finish_write(&dir, &IMG_CACHE_PRUNED, written);
            Ok(Ok((final_path, value)))
        }
        Err(err) => {
            let _ = std::fs::remove_file(&temporary);
            Ok(Err(err))
        }
    }
}

/// Removes stale temp files, entries untouched for `KEEP_DAYS`, and oldest entries over `max_bytes`.
fn prune_dir(dir: &std::path::Path, now: SystemTime, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let keep = Duration::from_secs(KEEP_DAYS * 86_400);
    let mut live: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(now);
        let age = now.duration_since(modified).unwrap_or_default();
        if path.extension().and_then(|ext| ext.to_str()) == Some("part") {
            if age > PART_KEEP {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        if age > keep {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let len = meta.len();
        total = total.saturating_add(len);
        live.push((path, len, modified));
    }

    if total > max_bytes {
        live.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in live {
            if total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

/// Removes copies from `dir` that are stale or exceed the bucket byte limit, once per bucket per run.
fn prune_once(dir: &std::path::Path, gate: &'static std::sync::Once) {
    gate.call_once(|| {
        prune_dir(dir, SystemTime::now(), MAX_CACHE_BYTES);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_path_and_the_box() {
        let url = "https://cdn.discordapp.com/media/v1/collectibles-shop/bundle-fg-static/1476293164347424808";
        assert_eq!(
            file_name(url, Some((242., 242., 1.5))),
            "cdn_discordapp_com_media_v1_collectibles-shop_bundle-fg-static_1476293164347424808@242x242x150.bin"
        );
        assert_eq!(
            file_name("https://a.b/c.png?size=4", None),
            "a_b_c_png_size_4.bin"
        );
        assert_ne!(
            file_name("https://a.b/c.png?size=4", None),
            file_name("https://a.b/c.png?size=512", None)
        );
        let long = format!("https://x/{}", "a".repeat(400));
        assert!(file_name(&long, None).len() <= 155);
    }

    #[test]
    fn copies_are_fresh_for_the_cdn_max_age() {
        let now = SystemTime::now();
        assert!(is_fresh(now - Duration::from_secs(3_600), now));
        assert!(!is_fresh(now - Duration::from_secs(90_000), now));
    }

    #[test]
    fn canonical_url_strips_ephemeral_signature_params_and_keeps_sizing() {
        let a = "https://cdn.discordapp.com/attachments/1/2/photo.png?ex=6740abcd&is=673f5a4d&hm=deadbeef&width=800&format=webp#frag";
        let b = "https://cdn.discordapp.com/attachments/1/2/photo.png?width=800&format=webp&ex=99999999&is=11111111&hm=cafebabe";
        assert_eq!(
            canonical_url(a),
            "https://cdn.discordapp.com/attachments/1/2/photo.png?width=800&format=webp"
        );
        assert_eq!(canonical_url(a), canonical_url(b));
        assert_eq!(file_name(a, None), file_name(b, None));
        assert_eq!(
            canonical_url("https://cdn.discordapp.com/attachments/1/2/raw.png?ex=1&is=2&hm=3"),
            "https://cdn.discordapp.com/attachments/1/2/raw.png"
        );
    }

    #[test]
    fn prune_dir_enforces_byte_cap_oldest_first() {
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-art-cache-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.bin");
        let mid = dir.join("mid.bin");
        let new = dir.join("new.bin");
        std::fs::write(&old, vec![1u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(25));
        std::fs::write(&mid, vec![2u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(25));
        std::fs::write(&new, vec![3u8; 60]).unwrap();

        prune_dir(&dir, SystemTime::now(), 120);
        assert!(!old.exists(), "oldest file should be evicted first");
        assert!(mid.exists(), "middle file should remain under cap");
        assert!(new.exists(), "newest file should remain under cap");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_heals_flattened_animated_cache_entries_and_keeps_real_apng() {
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-art-cache-animated-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = "https://cdn.discordapp.com/media/v1/collectibles-shop/abc/animated";
        let path = dir.join(file_name(url, None));

        // Write a static 1x1 PNG (not animated): read_from must reject & delete it.
        let mut static_png = Vec::new();
        let img = image::RgbaImage::new(1, 1);
        img.write_to(
            &mut std::io::Cursor::new(&mut static_png),
            image::ImageFormat::Png,
        )
        .unwrap();
        std::fs::write(&path, &static_png).unwrap();
        assert!(path.exists());
        assert!(read_from(&dir, url, None).is_none());
        assert!(!path.exists(), "flattened static PNG under /animated should be removed");

        // Write minimal APNG bytes (PNG signature + acTL chunk): read_from must keep & return it.
        let mut apng = Vec::new();
        apng.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
        apng.extend_from_slice(&8u32.to_be_bytes());
        apng.extend_from_slice(b"acTL");
        apng.extend_from_slice(&[0u8; 12]);
        apng.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
        std::fs::write(&path, &apng).unwrap();
        let hit = read_from(&dir, url, None).expect("animated APNG should be returned");
        assert_eq!(hit.bytes, apng);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_cut_short_is_never_written_and_one_already_on_disk_is_discarded() {
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-art-cache-cut-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = "https://cdn.discordapp.com/avatars/1/abc.webp?size=80";
        let path = dir.join(file_name(url, None));
        let mut whole = Vec::new();
        image::RgbaImage::from_fn(64, 64, |x, y| {
            image::Rgba([x as u8 * 3, y as u8 * 3, 9, 255])
        })
        .write_to(
            &mut std::io::Cursor::new(&mut whole),
            image::ImageFormat::Png,
        )
        .unwrap();
        let cut = &whole[..whole.len() / 2];

        // A copy cut short by an earlier build is discarded when read, so the picture is fetched again.
        std::fs::write(&path, cut).unwrap();
        assert!(read_from(&dir, url, None).is_none());
        assert!(!path.exists(), "a cut copy must be removed from disk");

        // A body nothing vouches for and cut short is not kept.
        assert!(!write_to(&dir, url, None, cut, false));
        assert!(!path.exists());
        assert!(read_from(&dir, url, None).is_none());

        // A whole one is kept and read back as it was written, with no length beside it.
        assert!(write_to(&dir, url, None, &whole, false));
        assert_eq!(read_from(&dir, url, None).map(|hit| hit.bytes), Some(whole));
        assert!(!length_path_for(&path).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_whole_picture_the_check_misjudges_is_kept_by_its_recorded_length() {
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-art-cache-length-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = "https://i.scdn.co/image/ab67616d00001e02";
        let path = dir.join(file_name(url, None));
        // A JPEG without its end marker, which decoders draw whole.
        let mut jpeg = Vec::new();
        image::RgbImage::from_fn(48, 48, |x, y| image::Rgb([x as u8 * 5, y as u8 * 5, 7]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        jpeg.truncate(jpeg.len() - 2);
        assert!(!crate::ui::image_retry::complete(&jpeg));

        assert!(write_to(&dir, url, None, &jpeg, true));
        assert_eq!(
            read_from(&dir, url, None).map(|hit| hit.bytes),
            Some(jpeg.clone())
        );
        // Cut short later (a disk full, an earlier build): the length no longer matches and the copy goes.
        std::fs::write(&path, &jpeg[..jpeg.len() / 2]).unwrap();
        assert!(read_from(&dir, url, None).is_none());
        assert!(!path.exists() && !length_path_for(&path).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lottie_still192_round_trips_and_discards_corrupt_files() {
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-art-cache-lottie-still-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = "https://discord.com/stickers/1234567890.json?passthrough=false";
        let sidecar = dir.join(lottie_still_file_name(url));
        assert!(lottie_still_file_name(url).ends_with(".still192.png"));
        assert_eq!(
            lottie_still_path_for(&dir.join(file_name(url, None))),
            sidecar
        );

        let mut png = Vec::new();
        image::RgbaImage::new(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        // Rejects non-PNG and truncated PNG payloads on write.
        assert!(!write_lottie_still_to(&dir, url, b"not a png"));
        assert!(!write_lottie_still_to(&dir, url, &png[..16]));
        assert!(!sidecar.exists());

        // Valid PNG writes atomically (no leftover .part) and reads back cleanly.
        assert!(write_lottie_still_to(&dir, url, &png));
        assert!(sidecar.exists());
        let hit = read_lottie_still_from(&dir, url).expect("valid still192.png hits");
        assert_eq!(hit.bytes, png);
        assert!(!hit.stale);
        let leftover_parts = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("part"))
            .count();
        assert_eq!(leftover_parts, 0);

        // Corrupt header is rejected and deleted for transparent re-render fallback.
        std::fs::write(&sidecar, b"corrupt-bytes").unwrap();
        assert!(read_lottie_still_from(&dir, url).is_none());
        assert!(!sidecar.exists());

        // Truncated PNG (valid header, missing IEND) is also rejected and deleted.
        std::fs::write(&sidecar, &png[..png.len() - 8]).unwrap();
        assert!(read_lottie_still_from(&dir, url).is_none());
        assert!(!sidecar.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
