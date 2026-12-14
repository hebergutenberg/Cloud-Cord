//! `cargo xtask package-linux [--channel nightly] [--allow-dirty] [--arch] [--appimage] [--release]`, run on Linux: builds the
//! release app and writes `gravecord-dist/linux/gravecord-<version>-x86_64-linux.tar.gz`, a folder holding the
//! `gravecord` binary, `app/assets` beside it (where the app looks for them), the icon, the desktop entry, the licence
//! and an install script for the user's own menu.
//!
//! - `--arch` also makes the Arch package of that build with `packaging/arch/PKGBUILD` (its prebuilt mode) and
//!   makepkg: `gravecord-<version>-1-x86_64.pkg.tar.zst` beside the tarball.
//! - `--appimage` also makes the self-updating AppImage with `packaging/appimage` (Anylinux: sharun and the uruntime),
//!   in Anylinux's Arch container through podman or docker: `gravecord-<version>-x86_64.AppImage` and its `.zsync`,
//!   which the app's updater reads from the repository's GitHub release (`latest`, or `nightly` for `--channel
//!   nightly`), and `.manifest`, its update manifest signed with the release key as the Windows setup's is: the app
//!   replaces itself only with an AppImage that manifest names. AppImage managers read the `.zsync` too.
//!   `GRAVECORD_APPIMAGE_CONTAINER=none` runs the scripts here instead, for a CI job already in that container.
//!
//! - `--release` is `--arch --appimage`: every Linux release file in one run.
//!
//! Every run ends by writing `SHA256SUMS` beside the files it made (`sha256sum -c` reads it).
//!
//! The source checks are the Windows package's: a clean tree on `integration` or `main`, or `--allow-dirty` for a
//! local test package, stamped dirty. `--channel nightly` stamps the version and channel as there and writes to
//! `gravecord-dist/nightly/linux`. With `--appimage` the release key (`GRAVECORD_RELEASE_KEYS`, else
//! `~/gravecord-release-keys`) must be the one `app/src/release_key.rs` holds, as for `cargo xtask package`.
//! `GRAVECORD_DIST_DIR`, `GRAVECORD_PACKAGE_SKIP_BUILD` and `GRAVECORD_UPDATE_REPOSITORY` work as they do there.

use crate::package;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET_DIR: &str = "target/dist-linux";
const NAME: &str = "gravecord";

/// The desktop entry every Linux package carries (the PKGBUILD's source build reads the same file). `Exec` and `Icon`
/// name the installed program and icon, which the archive's install script rewrites to its folder.
const DESKTOP_ENTRY: &str = include_str!("../../packaging/linux/cloudcord.desktop");

/// Desktop entry with LF line endings even when checked out with CRLF on Windows.
fn desktop_entry() -> String {
    DESKTOP_ENTRY.replace("\r\n", "\n")
}

/// Installs the unpacked folder for the current user: a menu entry that also takes `discord://` links.
const INSTALL_SCRIPT: &str = r#"#!/bin/sh
# Adds gravecord to this user's application menu and makes it the handler of discord:// links.
set -e
here=$(cd "$(dirname "$0")" && pwd)
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$apps"
sed -e "s|^Exec=gravecord|Exec=\"$here/gravecord\"|" -e "s|^Icon=gravecord|Icon=$here/gravecord.png|" \
  "$here/gravecord.desktop" > "$apps/gravecord.desktop"
command -v xdg-mime >/dev/null && xdg-mime default gravecord.desktop x-scheme-handler/discord || true
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" || true
echo "installed $apps/gravecord.desktop"
"#;

fn build(repo: &Path, nightly: Option<&str>, commit: &str, dirty: bool) -> Result<()> {
    let mut command = Command::new("cargo");
    match nightly {
        Some(version) => command
            .env("GRAVECORD_CHANNEL", "nightly")
            .env("GRAVECORD_BUILD_VERSION", version),
        None => command
            .env_remove("GRAVECORD_CHANNEL")
            .env_remove("GRAVECORD_BUILD_VERSION"),
    };
    let status = command
        .current_dir(repo)
        .env("GRAVECORD_BUILD_COMMIT", commit)
        .env("GRAVECORD_BUILD_DIRTY", if dirty { "1" } else { "0" })
        .env("CARGO_BUILD_JOBS", "4")
        .args(["build", "--release", "-j", "4", "--target-dir", TARGET_DIR])
        .args(["-p", "gravecord"])
        .status()
        .context("could not run cargo")?;
    if !status.success() {
        bail!("release build failed");
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

/// Lays out the archive's folder: `<dir>/gravecord`, `<dir>/app/assets`, the icon, the desktop entry, the licence and
/// the script.
fn stage(dir: &Path, binary: &Path, assets: &Path, icon: &Path, license: &Path) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    std::fs::copy(binary, dir.join(NAME))?;
    make_executable(&dir.join(NAME))?;
    package::mirror(assets, &dir.join("app").join("assets"))?;
    std::fs::copy(icon, dir.join("gravecord.png"))?;
    std::fs::write(dir.join("gravecord.desktop"), desktop_entry())?;
    std::fs::copy(license, dir.join("LICENSE"))?;
    std::fs::write(dir.join("install.sh"), INSTALL_SCRIPT)?;
    make_executable(&dir.join("install.sh"))?;
    Ok(())
}

/// An Arch package version: pacman takes no `-`, so a nightly's `0.3.2-nightly.N` is `0.3.2.nightly.N`.
fn pkgver(version: &str) -> String {
    version.replace('-', ".")
}

/// The update information the AppImage carries: its GitHub release (the updater's repository and channel) and the
/// `.zsync` beside it.
fn update_information(repository: &str, nightly: bool) -> Result<String> {
    let path = repository
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .context("the update repository is not on GitHub")?;
    let (owner, name) = path
        .split_once('/')
        .context("the update repository is not owner/name")?;
    let tag = if nightly { "nightly" } else { "latest" };
    Ok(format!(
        "gh-releases-zsync|{owner}|{name}|{tag}|gravecord-*-x86_64.AppImage.zsync"
    ))
}

/// The repository whose releases the app checks (`app/src/updater.rs`): `GRAVECORD_UPDATE_REPOSITORY`, else the
/// workspace's.
fn update_repository(repo: &Path) -> Result<String> {
    if let Ok(named) = std::env::var("GRAVECORD_UPDATE_REPOSITORY")
        && !named.is_empty()
    {
        return Ok(named);
    }
    std::fs::read_to_string(repo.join("Cargo.toml"))?
        .lines()
        .find_map(|line| {
            line.strip_prefix("repository = \"")
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .map(str::to_owned)
        .context("no repository in Cargo.toml")
}

/// The Arch package of the staged build, through the PKGBUILD's prebuilt mode, into `dist`.
fn arch_package(repo: &Path, dist: &Path, staged: &Path, version: &str) -> Result<Option<PathBuf>> {
    let work = dist.join("arch");
    std::fs::create_dir_all(&work)?;
    std::fs::copy(repo.join("packaging/arch/PKGBUILD"), work.join("PKGBUILD"))?;
    let staged = std::fs::canonicalize(staged)?;
    let dist = std::fs::canonicalize(dist)?;
    // Only repackaged: the build machine need not have the runtime dependencies (--nodeps).
    match Command::new("makepkg")
        .current_dir(&work)
        .env("GRAVECORD_PREBUILT", &staged)
        .env("GRAVECORD_PKGVER", pkgver(version))
        .env("PKGDEST", &dist)
        .env("BUILDDIR", work.join("build"))
        .env_remove("SRCDEST")
        .args(["--force", "--nodeps", "--noconfirm"])
        .status()
    {
        Ok(status) if status.success() => {
            let package = dist.join(format!(
                "gravecord-{}-1-x86_64.pkg.tar.zst",
                pkgver(version)
            ));
            println!("arch: {}", package.display());
            Ok(Some(package))
        }
        Ok(_) => bail!("makepkg failed"),
        Err(_) => {
            println!(
                "makepkg is not on PATH: run `GRAVECORD_PREBUILT={} GRAVECORD_PKGVER={} makepkg -d` in {}",
                staged.display(),
                pkgver(version),
                work.display()
            );
            Ok(None)
        }
    }
}

/// The AppImage's update manifest, as the updater reads it (`updater::verify_appimage_manifest`): the format, version
/// and channel of the Windows one, and the AppImage's name, size and SHA-256; with its Ed25519 signature, in hex.
fn signed_manifest(
    version: &str,
    channel: &str,
    name: &str,
    image: &[u8],
    key: &ed25519_dalek::SigningKey,
) -> Vec<u8> {
    use ed25519_dalek::Signer;
    use sha2::{Digest, Sha256};
    let manifest = serde_json::json!({
        "format": 1,
        "version": version,
        "channel": channel,
        "package": {
            "name": name,
            "size": image.len(),
            "sha256": package::hex(&Sha256::digest(image)),
        },
    })
    .to_string();
    let signature = key.sign(manifest.as_bytes());
    serde_json::to_vec(&serde_json::json!({
        "manifest": manifest,
        "signature": package::hex(&signature.to_bytes()),
    }))
    .expect("a manifest is valid JSON")
}

/// The container the AppImage is made in: Anylinux's Arch image, whose libraries the AppImage bundles.
const APPIMAGE_IMAGE: &str = "ghcr.io/pkgforge-dev/archlinux:latest";

/// The self-updating AppImage of the staged build, made by `packaging/appimage` in the container, into `dist`.
fn appimage(
    repo: &Path,
    dist: &Path,
    staged: &Path,
    version: &str,
    nightly: bool,
    key: &ed25519_dalek::SigningKey,
) -> Result<Vec<PathBuf>> {
    let name = format!("gravecord-{version}-x86_64.AppImage");
    // quick-sharun takes the output folder's AppImage as the one it made: an older one there would be taken instead.
    for entry in std::fs::read_dir(dist)?.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.starts_with("gravecord-")
            && (file.ends_with("-x86_64.AppImage")
                || file.ends_with("-x86_64.AppImage.zsync")
                || file.ends_with("-x86_64.AppImage.manifest"))
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    let information = update_information(&update_repository(repo)?, nightly)?;
    println!("appimage update information: {information}");
    let scripts = std::fs::canonicalize(repo.join("packaging/appimage"))?;
    let staged = std::fs::canonicalize(staged)?;
    let out = std::fs::canonicalize(dist)?;
    let mut settings = vec![
        ("OUTNAME", name.clone()),
        ("UPINFO", information),
        ("VERSION", version.to_owned()),
    ];
    if nightly {
        settings.push(("DEVEL_RELEASE", "1".to_owned()));
    }
    let engine = std::env::var("GRAVECORD_APPIMAGE_CONTAINER").ok();
    let status = if engine.as_deref() == Some("none") {
        let mut command = Command::new("sh");
        command
            .arg(scripts.join("make-appimage.sh"))
            .current_dir(&out)
            .env("STAGED", &staged)
            .env("OUTPATH", &out)
            .envs(settings.iter().map(|(key, value)| (*key, value)));
        command.status()
    } else {
        let engine = match engine {
            Some(engine) if !engine.is_empty() => engine,
            _ => ["podman", "docker"]
                .into_iter()
                .find(|engine| {
                    Command::new(engine)
                        .arg("--version")
                        .output()
                        .is_ok_and(|output| output.status.success())
                })
                .context(
                    "--appimage needs podman or docker (or GRAVECORD_APPIMAGE_CONTAINER=none)",
                )?
                .to_owned(),
        };
        let mount = |from: &Path, to: &str, mode: &str| format!("{}:{to}:{mode}", from.display());
        let mut command = Command::new(&engine);
        command
            .args(["run", "--rm"])
            .args(["-v", &mount(&scripts, "/scripts", "ro,z")])
            .args(["-v", &mount(&staged, "/staged", "ro,z")])
            .args(["-v", &mount(&out, "/out", "rw,z")])
            .args(["-w", "/out", "-e", "STAGED=/staged", "-e", "OUTPATH=/out"]);
        for (key, value) in &settings {
            command.args(["-e", &format!("{key}={value}")]);
        }
        command.args([
            APPIMAGE_IMAGE,
            "sh",
            "-c",
            "sh /scripts/get-dependencies.sh && sh /scripts/make-appimage.sh",
        ]);
        command.status()
    }
    .context("could not run the AppImage scripts")?;
    if !status.success() {
        bail!("making the AppImage failed");
    }
    let image = std::fs::read(dist.join(&name)).context("the AppImage was not made")?;
    let channel = if nightly { "nightly" } else { "stable" };
    std::fs::write(
        dist.join(format!("{name}.manifest")),
        signed_manifest(version, channel, &name, &image, key),
    )?;
    println!("appimage: {}", dist.join(&name).display());
    let mut made = vec![dist.join(&name), dist.join(format!("{name}.manifest"))];
    let zsync = dist.join(format!("{name}.zsync"));
    if zsync.is_file() {
        made.push(zsync);
    } else {
        bail!("the AppImage has no {name}.zsync: the updater needs it");
    }
    Ok(made)
}

/// Writes `SHA256SUMS` in `dist` for `files` (all inside it), in the format `sha256sum -c` reads.
fn write_checksums(dist: &Path, files: &[PathBuf]) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let mut text = String::new();
    for file in files {
        let name = file
            .strip_prefix(dist)
            .unwrap_or(file)
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        let digest =
            Sha256::digest(std::fs::read(file).with_context(|| format!("reading {name}"))?);
        text.push_str(&format!("{}  {name}\n", package::hex(&digest)));
    }
    let path = dist.join("SHA256SUMS");
    std::fs::write(&path, &text)?;
    print!("{text}");
    println!("checksums: {}", path.display());
    Ok(path)
}

pub fn run_args(repo: &Path, args: &[&str]) -> Result<()> {
    let mut allow_dirty = false;
    let mut nightly = false;
    let mut arch = false;
    let mut make_appimage = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "--allow-dirty" => allow_dirty = true,
            "--arch" => arch = true,
            "--appimage" => make_appimage = true,
            "--release" => {
                arch = true;
                make_appimage = true;
            }
            "--channel" => match args.next() {
                Some(&"nightly") => nightly = true,
                other => bail!("unknown channel {other:?}: only nightly"),
            },
            other => bail!(
                "unknown argument {other}: cargo xtask package-linux [--channel nightly] [--allow-dirty] [--arch] \
                 [--appimage] [--release]"
            ),
        }
    }
    if !cfg!(target_os = "linux") {
        bail!("package-linux builds the Linux release and runs on Linux");
    }
    let source = package::read_source(repo)?;
    let skip_build = std::env::var_os("GRAVECORD_PACKAGE_SKIP_BUILD").is_some();
    if skip_build && !allow_dirty {
        bail!("GRAVECORD_PACKAGE_SKIP_BUILD needs --allow-dirty");
    }
    let mut dirty = package::verdict(&source, allow_dirty)? || skip_build;
    // The AppImage updates itself and checks its manifest against the key the app is built with.
    let key = if make_appimage {
        let key = package::signing_key(&package::keys_dir()?)?;
        if package::ensure_key_source(repo, &key)? {
            if !allow_dirty {
                bail!(
                    "{} was written: commit it, then package again",
                    package::KEY_SOURCE
                );
            }
            dirty = true;
        }
        Some(key)
    } else {
        None
    };
    if skip_build && nightly {
        // A nightly's version is stamped into the binary when it is built: a reused one names another, and the
        // AppImage it went into would offer itself as an update forever.
        bail!(
            "GRAVECORD_PACKAGE_SKIP_BUILD cannot make a nightly: its version is stamped at build time"
        );
    }
    let base = package::app_version(repo)?;
    let version = if nightly {
        package::nightly_version(&base)?
    } else {
        base
    };
    if !skip_build {
        build(
            repo,
            nightly.then_some(version.as_str()),
            &source.commit,
            dirty,
        )?;
    }
    let binary = repo.join(TARGET_DIR).join("release").join(NAME);
    let assets = repo.join("app/assets");
    let icon = repo.join("app/assets/branding/gravecord/app/gravecord_256.png");
    let license = repo.join("LICENSE");
    let dist = if nightly {
        package::dist_dir(repo).join("nightly").join("linux")
    } else {
        package::dist_dir(repo).join("linux")
    };
    std::fs::create_dir_all(&dist)?;
    println!("version: {version}");
    println!("{}", package::commit_line(&source.commit, dirty));

    let folder = format!("gravecord-{version}-x86_64-linux");
    let staged = dist.join(&folder);
    stage(&staged, &binary, &assets, &icon, &license)?;
    let archive: PathBuf = dist.join(format!("{folder}.tar.gz"));
    let status = Command::new("tar")
        .current_dir(&dist)
        .args(["-czf"])
        .arg(&archive)
        .arg(&folder)
        .status()
        .context("could not run tar")?;
    if !status.success() {
        bail!("tar failed");
    }
    println!(
        "archive: {} ({:.1} MiB; app {:.1} MiB)",
        archive.display(),
        std::fs::metadata(&archive)?.len() as f64 / 1048576.0,
        std::fs::metadata(&binary)?.len() as f64 / 1048576.0,
    );
    let mut files = vec![archive];
    if arch {
        files.extend(arch_package(repo, &dist, &staged, &version)?);
    }
    if let Some(key) = &key {
        files.extend(appimage(repo, &dist, &staged, &version, nightly, key)?);
    }
    write_checksums(&dist, &files)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_entry_opens_discord_links() {
        let entry = desktop_entry();
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("\nExec=gravecord --url -- %u\n"));
        assert!(entry.contains("\nMimeType=x-scheme-handler/discord;\n"));
        assert!(entry.contains("\nIcon=gravecord\n"));
        // The install script rewrites exactly these two lines.
        assert!(INSTALL_SCRIPT.contains("s|^Exec=gravecord|"));
        assert!(INSTALL_SCRIPT.contains("s|^Icon=gravecord|"));
    }

    #[test]
    fn the_staged_folder_has_the_binary_its_assets_and_the_menu_files() {
        let root =
            std::env::temp_dir().join(format!("gravecord-stage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let input = root.join("in");
        std::fs::create_dir_all(input.join("assets/icons")).unwrap();
        std::fs::write(input.join("bin"), b"elf").unwrap();
        std::fs::write(input.join("assets/icons/a.svg"), b"<svg/>").unwrap();
        std::fs::write(input.join("icon.png"), b"png").unwrap();
        std::fs::write(input.join("LICENSE"), b"GPL").unwrap();
        let out = root.join("out");
        stage(
            &out,
            &input.join("bin"),
            &input.join("assets"),
            &input.join("icon.png"),
            &input.join("LICENSE"),
        )
        .unwrap();
        assert!(out.join("gravecord").is_file());
        assert!(out.join("app/assets/icons/a.svg").is_file());
        assert!(out.join("gravecord.png").is_file());
        assert!(out.join("gravecord.desktop").is_file());
        assert!(out.join("install.sh").is_file());
        assert!(out.join("LICENSE").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_appimage_manifest_is_signed_over_its_name_size_and_digest() {
        use ed25519_dalek::Verifier;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let signed = signed_manifest(
            "0.3.3",
            "stable",
            "gravecord-0.3.3-x86_64.AppImage",
            b"elf",
            &key,
        );
        let outer: serde_json::Value = serde_json::from_slice(&signed).unwrap();
        let manifest = outer["manifest"].as_str().unwrap();
        let signature: Vec<u8> = (0..64)
            .map(|index| {
                u8::from_str_radix(
                    &outer["signature"].as_str().unwrap()[index * 2..index * 2 + 2],
                    16,
                )
                .unwrap()
            })
            .collect();
        let signature = ed25519_dalek::Signature::from_slice(&signature).unwrap();
        key.verifying_key()
            .verify(manifest.as_bytes(), &signature)
            .unwrap();
        let manifest: serde_json::Value = serde_json::from_str(manifest).unwrap();
        assert_eq!(manifest["version"], "0.3.3");
        assert_eq!(
            manifest["package"]["name"],
            "gravecord-0.3.3-x86_64.AppImage"
        );
        assert_eq!(manifest["package"]["size"], 3);
        assert_eq!(
            manifest["package"]["sha256"],
            package::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"elf"))
        );
    }

    #[test]
    fn the_checksums_file_is_read_by_sha256sum() {
        let root = std::env::temp_dir().join(format!("gravecord-sums-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.bin"), b"abc").unwrap();
        std::fs::write(root.join("b.bin"), b"").unwrap();
        let path = write_checksums(&root, &[root.join("a.bin"), root.join("b.bin")]).unwrap();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  a.bin\n\
             e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  b.bin\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_appimage_updates_from_the_updater_s_release_and_pacman_takes_the_version() {
        assert_eq!(
            update_information("https://github.com/LoreanXavier/gravecord", false).unwrap(),
            "gh-releases-zsync|LoreanXavier|gravecord|latest|gravecord-*-x86_64.AppImage.zsync"
        );
        assert!(
            update_information("https://github.com/a/b/", true)
                .unwrap()
                .contains("|a|b|nightly|")
        );
        assert!(update_information("https://example.com/a/b", false).is_err());
        assert_eq!(pkgver("0.3.2"), "0.3.2");
        assert_eq!(
            pkgver("0.3.2-nightly.202612010930"),
            "0.3.2.nightly.202612010930"
        );
    }
}
