//! AutoZipper (`src/equicordplugins/autoZipper/index.ts`): zips files with listed extensions and
//! dropped folders into temporary `.zip` archives before attaching or sending.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const DEFAULT_EXTENSIONS: &str = ".psd,.blend,.exe,.dmg,.app,.apk,.iso";

/// Bound recursive folder packing so dropping a huge tree cannot exhaust memory.
const MAX_FOLDER_FILES: usize = 5_000;
const MAX_FOLDER_BYTES: u64 = 100 * 1024 * 1024;

pub fn parse_extensions(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in raw.split(',') {
        let trimmed = entry.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        let ext = if trimmed.starts_with('.') {
            trimmed
        } else {
            format!(".{trimmed}")
        };
        if seen.insert(ext.clone()) {
            out.push(ext);
        }
    }
    out
}

pub fn should_zip_filename(name: &str, extensions: &[String]) -> bool {
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    let ext = name[dot..].to_ascii_lowercase();
    extensions.iter().any(|wanted| wanted == &ext)
}

pub fn zip_destination_name(path: &Path) -> String {
    if path.is_dir() {
        let base = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("folder");
        return format!("{base}.zip");
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive");
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    format!("{stem}.zip")
}

fn collect_dir_entries(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, ()> {
    let mut entries = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((current, prefix)) = stack.pop() {
        let read = std::fs::read_dir(&current).map_err(|_| ())?;
        let mut children: Vec<_> = read.filter_map(Result::ok).collect();
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let child_path = child.path();
            let name = child.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let meta = std::fs::symlink_metadata(&child_path).map_err(|_| ())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push((child_path, rel));
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if entries.len() >= MAX_FOLDER_FILES {
                return Err(());
            }
            total_bytes = total_bytes.saturating_add(meta.len());
            if total_bytes > MAX_FOLDER_BYTES {
                return Err(());
            }
            let bytes = std::fs::read(&child_path).map_err(|_| ())?;
            entries.push((rel, bytes));
        }
    }
    Ok(entries)
}

fn unique_temp_zip_path(dir: &Path, archive_name: &str) -> PathBuf {
    let candidate = dir.join(archive_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = archive_name.strip_suffix(".zip").unwrap_or(archive_name);
    for idx in 1..10_000 {
        let next = dir.join(format!("{stem}_{idx}.zip"));
        if !next.exists() {
            return next;
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!("{stem}_{stamp}.zip"))
}

/// Converts matching files or directories to temporary `.zip` archives under `temp_dir`,
/// returning `None` when `path` should remain untouched.
pub fn zip_if_targeted(path: &Path, extensions: &[String], temp_dir: &Path) -> Option<PathBuf> {
    let entries = if path.is_dir() {
        collect_dir_entries(path).ok()?
    } else if path.is_file() {
        let file_name = path.file_name()?.to_str()?;
        if !should_zip_filename(file_name, extensions) {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        vec![(file_name.to_owned(), bytes)]
    } else {
        return None;
    };
    let archive_name = zip_destination_name(path);
    let bytes = crate::plugins::zip::stored(&entries);
    if std::fs::create_dir_all(temp_dir).is_err() {
        return None;
    }
    let out_path = unique_temp_zip_path(temp_dir, &archive_name);
    std::fs::write(&out_path, bytes).ok()?;
    Some(out_path)
}

pub fn prepare_paths(paths: Vec<PathBuf>, extensions: &[String], temp_dir: &Path) -> Vec<PathBuf> {
    paths
        .into_iter()
        .map(|path| zip_if_targeted(&path, extensions, temp_dir).unwrap_or(path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extensions_and_matches_filenames() {
        let exts = parse_extensions(" .PSD, blend , , exe ");
        assert_eq!(exts, [".psd", ".blend", ".exe"]);
        assert!(should_zip_filename("design.PSD", &exts));
        assert!(should_zip_filename("model.blend", &exts));
        assert!(!should_zip_filename("photo.png", &exts));
        assert!(!should_zip_filename("no_ext", &exts));
    }

    #[test]
    fn zips_targeted_files_and_folders_using_store_zip() {
        let root = std::env::temp_dir().join(format!(
            "cloudcord-autozipper-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let out_dir = root.join("out");
        let src_dir = root.join("my_folder");
        std::fs::create_dir_all(src_dir.join("nested")).unwrap();
        let targeted_file = root.join("build.exe");
        let skipped_file = root.join("notes.txt");
        std::fs::write(&targeted_file, b"mz").unwrap();
        std::fs::write(&skipped_file, b"hello").unwrap();
        std::fs::write(src_dir.join("nested/data.txt"), b"inside").unwrap();

        let exts = parse_extensions(DEFAULT_EXTENSIONS);
        let prepared = prepare_paths(
            vec![targeted_file, skipped_file.clone(), src_dir],
            &exts,
            &out_dir,
        );
        assert_eq!(prepared.len(), 3);
        assert_eq!(
            prepared[0].file_name().and_then(|s| s.to_str()),
            Some("build.zip")
        );
        assert!(
            std::fs::read(&prepared[0])
                .unwrap()
                .starts_with(b"PK\x03\x04")
        );
        assert_eq!(prepared[1], skipped_file);
        assert_eq!(
            prepared[2].file_name().and_then(|s| s.to_str()),
            Some("my_folder.zip")
        );
        let folder_zip = std::fs::read(&prepared[2]).unwrap();
        assert!(
            folder_zip
                .windows(b"nested/data.txt".len())
                .any(|w| w == b"nested/data.txt")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
