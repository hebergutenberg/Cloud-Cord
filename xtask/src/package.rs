//! `cargo xtask package`: builds the release app and the setup stub, appends the payload and writes
//! `cloudcord-dist/CloudCord-Setup.exe`, then refreshes the portable folder next to it.
//!
//! Two environment variables serve tests of the packaging itself: `GRAVECORD_DIST_DIR` writes into another folder
//! instead of `cloudcord-dist`, and `GRAVECORD_PACKAGE_SKIP_BUILD=1` reuses the release build already in
//! `target/dist`.
//!
//! The setup is signed as P.T.'s are: an update manifest (version, size and SHA-256 of the setup before it) and its
//! Ed25519 signature are appended after the payload (`dc_release`). The app updater reads the release from GitHub's
//! REST API and checks that signature against the public key built into it (`app/src/release_key.rs`); the release
//! carries no file but the setup. The private key is a seed in `%USERPROFILE%\gravecord-release-keys` (or
//! `GRAVECORD_RELEASE_KEYS`), outside every repository; it is made once, never printed and never replaced.
//!
//! Provenance: a package is made only from a clean working tree whose HEAD is on `integration` or `main`; the build is
//! stamped with that commit and a dirty flag (`app/build.rs`), which the app shows next to its version and writes into
//! `panic.log`, and the output prints `commit: <hash>` for the release notes. `--allow-dirty` makes a local test
//! package anyway and stamps it dirty, as does `GRAVECORD_PACKAGE_SKIP_BUILD` (which needs `--allow-dirty`). `--check`
//! runs the source checks alone. The signed update manifest is unchanged: the stamp is inside the app, not in it.
//!
//! The release build uses the static C runtime, so neither exe imports VCRUNTIME140. It goes to its own target folder
//! so the flag change never invalidates the normal release cache.

use anyhow::{Context, Result, bail};
use dc_setup::payload::{self, Archive};
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET_DIR: &str = "target/dist";

pub(crate) fn dist_dir(repo: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("GRAVECORD_DIST_DIR") {
        return PathBuf::from(dir);
    }
    repo.parent()
        .expect("repo has a parent")
        .join("cloudcord-dist")
}

pub(crate) fn app_version(repo: &Path) -> Result<String> {
    let manifest = std::fs::read_to_string(repo.join("app/Cargo.toml"))?;
    manifest
        .lines()
        .find_map(|line| {
            line.strip_prefix("version = \"")
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .map(str::to_owned)
        .context("no version in app/Cargo.toml")
}

/// The branches a release may be packaged from: HEAD must be one of their commits.
const RELEASE_BRANCHES: &[&str] = &["integration", "main"];

/// The source a package is made from, as git reports it.
#[derive(Debug)]
pub(crate) struct Source {
    pub(crate) commit: String,
    /// `git status --porcelain` lines: changed, staged and untracked (not ignored) paths.
    changes: Vec<String>,
    /// The release branches HEAD is on.
    branches: Vec<String>,
}

fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output> {
    Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .with_context(|| format!("could not run git {}", args.join(" ")))
}

pub(crate) fn read_source(repo: &Path) -> Result<Source> {
    let head = git(repo, &["rev-parse", "HEAD"])?;
    let commit = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    if !head.status.success() || commit.len() != 40 {
        bail!("not a git checkout: the package needs the commit it is built from");
    }
    let status = git(repo, &["--no-optional-locks", "status", "--porcelain"])?;
    if !status.status.success() {
        bail!("git status failed");
    }
    let changes = String::from_utf8_lossy(&status.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let mut branches = Vec::new();
    for branch in RELEASE_BRANCHES {
        let on = git(
            repo,
            &[
                "merge-base",
                "--is-ancestor",
                "HEAD",
                &format!("refs/heads/{branch}"),
            ],
        )?;
        if on.status.success() {
            branches.push((*branch).to_owned());
        }
    }
    Ok(Source {
        commit,
        changes,
        branches,
    })
}

/// Why `source` cannot be released, empty when it can: a working tree with changes, or a commit on neither release
/// branch.
fn problems(source: &Source) -> Vec<String> {
    let mut problems = Vec::new();
    if !source.changes.is_empty() {
        let shown: Vec<&str> = source.changes.iter().take(10).map(String::as_str).collect();
        problems.push(format!(
            "the working tree has {} changed or untracked path(s):\n  {}",
            source.changes.len(),
            shown.join("\n  ")
        ));
    }
    if source.branches.is_empty() {
        problems.push(format!(
            "HEAD {} is on neither {}",
            source.commit,
            RELEASE_BRANCHES.join(" nor ")
        ));
    }
    problems
}

/// Whether the build is dirty, or the refusal: a source with problems is packaged only with `--allow-dirty`, and every
/// `--allow-dirty` package, even one from a clean tree, is stamped dirty.
pub(crate) fn verdict(source: &Source, allow_dirty: bool) -> Result<bool> {
    let problems = problems(source);
    if allow_dirty {
        // A test package is stamped dirty even from a clean tree: the flag says it is not a release.
        println!("LOCAL TEST PACKAGE (--allow-dirty), stamped dirty, not for release");
        for problem in &problems {
            println!("- {problem}");
        }
        return Ok(true);
    }
    if problems.is_empty() {
        return Ok(false);
    }
    bail!(
        "refusing to package:\n- {}\nCommit the changes on integration or main, or pass --allow-dirty for a local test \
         package (it is stamped dirty).",
        problems.join("\n- ")
    )
}

/// The commit line of the package output, for the release notes.
pub(crate) fn commit_line(commit: &str, dirty: bool) -> String {
    if dirty {
        format!("commit: {commit} (dirty)")
    } else {
        format!("commit: {commit}")
    }
}

/// `cargo xtask package --check`: the source checks alone, nothing built or signed.
pub fn check(repo: &Path) -> Result<()> {
    let source = read_source(repo)?;
    let problems = problems(&source);
    println!("{}", commit_line(&source.commit, !problems.is_empty()));
    if problems.is_empty() {
        println!(
            "clean, on {}: a package may be made from it",
            source.branches.join(" and ")
        );
        Ok(())
    } else {
        bail!("a package would be refused:\n- {}", problems.join("\n- "))
    }
}

/// `cargo xtask package [--channel nightly] [--allow-dirty] [--portable-zip]`, or `cargo xtask package
/// --check-update <setup>`.
pub fn run_args(repo: &Path, args: &[&str]) -> Result<()> {
    let mut nightly = false;
    let mut allow_dirty = false;
    let mut zip = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--channel" => match rest.next() {
                Some(&"nightly") => nightly = true,
                other => bail!("unknown channel {other:?}: only nightly"),
            },
            "--allow-dirty" => allow_dirty = true,
            "--portable-zip" => zip = true,
            "--check-update" => match (rest.next(), rest.next()) {
                (Some(setup), None) => return check_update(repo, Path::new(setup)),
                _ => bail!("cargo xtask package --check-update <setup>"),
            },
            other => bail!(
                "unknown argument {other}: cargo xtask package [--check | --channel nightly | --allow-dirty | \
                 --portable-zip | --check-update <setup>]"
            ),
        }
    }
    run(repo, nightly, allow_dirty, zip)
}

/// The public key the app is built with, read from `app/src/release_key.rs`.
fn committed_public_key(repo: &Path) -> Result<[u8; 32]> {
    let text = std::fs::read_to_string(repo.join(KEY_SOURCE))?;
    let bytes: Vec<u8> = text
        .split("PUBLIC_KEY")
        .nth(1)
        .context("no PUBLIC_KEY in the key source")?
        .split("0x")
        .skip(1)
        .map(|hex| u8::from_str_radix(hex.get(..2).unwrap_or_default(), 16))
        .collect::<Result<_, _>>()
        .context("the key source is not hex")?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("the key source does not hold 32 bytes"))
}

/// Whether the security directory of `setup` names a certificate table that ends the file.
fn authenticode_signed(setup: &[u8]) -> bool {
    let head = &setup[..setup.len().min(dc_release::authenticode::HEAD_LEN)];
    dc_release::authenticode::data_len(head, setup.len() as u64) < setup.len() as u64
}

/// The check `app/src/updater.rs` (`verify_signed`) makes, for a setup signed with Authenticode after packaging: the
/// Ed25519 signature, the version, and size and digest of the bytes before the manifest.
fn verify_through_signature(setup: &[u8], version: &str, public_key: &[u8; 32]) -> Result<()> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let (body, manifest, signature) =
        dc_release::split_signed(setup).context("no update manifest before the signature")?;
    VerifyingKey::from_bytes(public_key)?
        .verify(manifest, &Signature::from_bytes(signature))
        .context("the update manifest is not signed with the release key")?;
    let manifest: serde_json::Value = serde_json::from_slice(manifest)?;
    if manifest["version"].as_str() != Some(version) {
        bail!("the update manifest names another version");
    }
    if manifest["package"]["size"].as_u64() != Some(body.len() as u64)
        || manifest["package"]["sha256"].as_str()
            != Some(hex(&dc_release::authenticode::digest(body)).as_str())
    {
        bail!("the setup does not match its update manifest");
    }
    Ok(())
}

/// The version a signed setup's update manifest names.
fn signed_version(setup: &[u8]) -> Result<String> {
    let (_, manifest, _) =
        dc_release::split_signed(setup).context("the setup carries no signed update manifest")?;
    let manifest: serde_json::Value = serde_json::from_slice(manifest)?;
    manifest["version"]
        .as_str()
        .map(str::to_owned)
        .context("the signed update manifest names no version")
}

/// `cargo xtask package --check-update <setup>`: runs the update check of installed 0.3.0 copies
/// (`legacy_v0_3_0`) over a packaged setup, against the committed release key, as a release of the version it names.
pub fn check_update(repo: &Path, setup: &Path) -> Result<()> {
    let bytes = std::fs::read(setup)?;
    let version = signed_version(&bytes)?;
    let key = committed_public_key(repo)?;
    if authenticode_signed(&bytes) {
        verify_through_signature(&bytes, &version, &key)?;
        println!(
            "{}: Authenticode-signed; the manifest verifies through the signature as version {version}; 0.3.1 and later accept it, 0.3.0 copies update to an unsigned release first",
            setup.display()
        );
        return Ok(());
    }
    crate::legacy_v0_3_0::check(setup, &version, &key)?;
    println!(
        "{}: 0.3.0's update check accepts it as version {version}",
        setup.display()
    );
    Ok(())
}

/// What the build is told about itself: a tester (nightly) build names its channel and its stamped version, which the
/// app reads at compile time (`app/src/updater.rs`); a stable build has neither, so a nightly setting never leaks
/// into it from the shell. Every package build is told its commit and whether it is dirty (`app/build.rs`).
fn build(repo: &Path, nightly: Option<&str>, commit: &str, dirty: bool) -> Result<()> {
    let mut command = Command::new("cargo");
    command
        .env("GRAVECORD_BUILD_COMMIT", commit)
        .env("GRAVECORD_BUILD_DIRTY", if dirty { "1" } else { "0" });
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
        .env("RUSTFLAGS", "-C target-feature=+crt-static")
        .env("CARGO_BUILD_JOBS", "4")
        .args(["build", "--release", "-j", "4", "--target-dir", TARGET_DIR])
        .args(["-p", "cloudcord", "-p", "dc-setup"])
        .status()
        .context("could not run cargo")?;
    if !status.success() {
        bail!("release build failed");
    }
    Ok(())
}

/// Writes through a temporary file so a half-written setup never replaces a good one.
fn write_replacing(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("exe.tmp");
    std::fs::write(&temp, data)?;
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

const SEED_NAME: &str = "gravecord-release-ed25519.seed";
const PUBLIC_NAME: &str = "gravecord-release-ed25519.pub";
pub(crate) const KEY_SOURCE: &str = "app/src/release_key.rs";

/// `GRAVECORD_RELEASE_KEYS`, else `gravecord-release-keys` in the user's folder (`%USERPROFILE%`, or `$HOME` on Linux).
pub(crate) fn keys_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("GRAVECORD_RELEASE_KEYS") {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .context("no USERPROFILE or HOME for the release keys")?;
    Ok(PathBuf::from(home).join("gravecord-release-keys"))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// The release signing key: read from `dir`, or made there once. An existing seed is never replaced, and the seed is
/// never printed.
pub(crate) fn signing_key(dir: &Path) -> Result<ed25519_dalek::SigningKey> {
    let seed_path = dir.join(SEED_NAME);
    if seed_path.exists() {
        let seed = unhex(&std::fs::read_to_string(&seed_path)?)
            .context("the release seed is not 64 hex digits")?;
        return Ok(ed25519_dalek::SigningKey::from_bytes(&seed));
    }
    std::fs::create_dir_all(dir)?;
    let mut seed = [0u8; 32];
    rand::Fill::fill(&mut seed, &mut rand::rng());
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    std::fs::write(&seed_path, hex(&seed))?;
    std::fs::write(dir.join(PUBLIC_NAME), hex(key.verifying_key().as_bytes()))?;
    println!(
        "release key made in {} (public key in {KEY_SOURCE})",
        dir.display()
    );
    Ok(key)
}

/// The Rust source holding the public key the app checks setups against.
fn key_source(public: &[u8; 32]) -> String {
    let bytes: Vec<String> = public.iter().map(|byte| format!("0x{byte:02x}")).collect();
    let rows: Vec<String> = bytes
        .chunks(16)
        .map(|row| format!("    {},", row.join(", ")))
        .collect();
    format!(
        "//! The release public key: the Ed25519 key `cargo xtask package` signs every setup with (`xtask/src/package.rs`).\n\
         //! Written by that command from the key in `%USERPROFILE%\\gravecord-release-keys`; the updater refuses any setup\n\
         //! whose signed update manifest this key does not verify (`updater::verify_signed`).\n\n\
         pub const PUBLIC_KEY: [u8; 32] = [\n{}\n];\n",
        rows.join("\n")
    )
}

/// Makes sure the app is built with this key's public half: rewrites the key source when it differs (a first key).
/// Whether it was written.
pub(crate) fn ensure_key_source(repo: &Path, key: &ed25519_dalek::SigningKey) -> Result<bool> {
    let path = repo.join(KEY_SOURCE);
    let wanted = key_source(key.verifying_key().as_bytes());
    // Compared without line ending differences: a checkout may turn the file into CRLF.
    let current = std::fs::read_to_string(&path).map(|text| text.replace("\r\n", "\n"));
    if current.ok().as_deref() != Some(wanted.as_str()) {
        std::fs::write(&path, wanted)?;
        println!("{KEY_SOURCE} written: commit it with this build");
        return Ok(true);
    }
    Ok(false)
}

/// The update manifest for a setup body, as the app reads it (`updater::verify_signed`). Its SHA-256 reads the two
/// header fields an Authenticode signature rewrites as zeros (`dc_release::authenticode::digest`); the stub has
/// them zeroed (`run`), so it is also the plain SHA-256 that installed 0.3.0 copies check.
fn update_manifest(version: &str, channel: &str, body: &[u8]) -> Vec<u8> {
    let manifest = serde_json::json!({
        "format": 1,
        "version": version,
        "channel": channel,
        "package": {
            "name": "CloudCord-Setup.exe",
            "size": body.len(),
            "sha256": hex(&dc_release::authenticode::digest(body)),
        },
    });
    serde_json::to_vec(&manifest).expect("a manifest is valid JSON")
}

/// `body` with its update manifest and the manifest's signature after it. The manifest ends in as many spaces as
/// make the whole file a multiple of 8 bytes long: an Authenticode signature added afterwards then starts right after
/// the trailer, with no padding between them (`dc_release::authenticode`).
fn sign(
    body: &[u8],
    version: &str,
    channel: &str,
    key: &ed25519_dalek::SigningKey,
) -> Result<Vec<u8>> {
    use ed25519_dalek::Signer;
    let mut manifest = update_manifest(version, channel, body);
    let fixed = body.len() + dc_release::SIGNATURE_LEN + dc_release::FOOTER_LEN;
    while !((fixed + manifest.len()) as u64).is_multiple_of(dc_release::authenticode::ALIGN) {
        manifest.push(b' ');
    }
    let signature = key.sign(&manifest).to_bytes();
    dc_release::append(body, &manifest, &signature)
}

/// Makes `to` hold exactly the files of `from`.
pub(crate) fn mirror(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let mut wanted = Vec::new();
    for item in std::fs::read_dir(from)? {
        let item = item?;
        let target = to.join(item.file_name());
        wanted.push(item.file_name());
        if item.path().is_dir() {
            mirror(&item.path(), &target)?;
        } else {
            std::fs::copy(item.path(), &target)?;
        }
    }
    for item in std::fs::read_dir(to)? {
        let item = item?;
        if !wanted.contains(&item.file_name()) {
            if item.path().is_dir() {
                std::fs::remove_dir_all(item.path())?;
            } else {
                std::fs::remove_file(item.path())?;
            }
        }
    }
    Ok(())
}

/// What happened to the portable folder.
#[derive(Debug, PartialEq, Eq)]
enum Portable {
    /// `cloudcord.exe` and `app\assets` in the dist folder now match the new build.
    Refreshed,
    /// The exe was locked. The dist folder is untouched; the complete new build is in `gravecord-next\`.
    Beside(PathBuf),
}

/// Refreshes the portable build in `dist`. The exe is replaced first; only when that works are the assets mirrored, so
/// an old exe is never left with new assets. When the exe is locked (it is running), the existing folder is
/// left exactly as it was and the whole new build (exe plus assets) goes to `dist\gravecord-next\`.
fn refresh_portable(dist: &Path, app_exe: &Path, assets: &Path) -> Result<Portable> {
    let exe_data = std::fs::read(app_exe)?;
    let target = dist.join("cloudcord.exe");
    match write_replacing(&target, &exe_data) {
        Ok(()) => {
            mirror(assets, &dist.join("app").join("assets"))?;
            Ok(Portable::Refreshed)
        }
        Err(error) => {
            let next = dist.join("gravecord-next");
            std::fs::create_dir_all(&next)?;
            write_replacing(&next.join("cloudcord.exe"), &exe_data)?;
            mirror(assets, &next.join("app").join("assets"))?;
            println!(
                "portable cloudcord.exe is locked ({error}); {} left untouched",
                dist.display()
            );
            Ok(Portable::Beside(next))
        }
    }
}

/// A nightly's version: the app's, a pre-release of it stamped with this minute.
pub(crate) fn nightly_version(base: &str) -> Result<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .context("the clock is before 1970")?;
    Ok(format!("{base}-nightly.{}", nightly_stamp(now.as_secs())))
}

/// `YYYYMMDDHHMM` in UTC: the nightly build number. Later builds sort higher as numbers, which is how the updater
/// orders `0.0.0-nightly.N` versions.
fn nightly_stamp(since_epoch: u64) -> String {
    let days = (since_epoch / 86_400) as i64;
    let minutes = since_epoch % 86_400 / 60;
    // Civil date from days since 1970-01-01 (Howard Hinnant's days_from_civil, inverted).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}",
        minutes / 60,
        minutes % 60
    )
}

/// `cargo xtask package` (stable) or `cargo xtask package --channel nightly` (a tester build: version
/// `<app version>-nightly.<UTC stamp>`, written to `cloudcord-dist/nightly`). Publishing the nightly is copying its
/// `CloudCord-Setup.exe` and `update.json` to the `nightly` release of the update repository.
pub fn run(repo: &Path, nightly: bool, allow_dirty: bool, zip: bool) -> Result<()> {
    // Before anything writes into the tree (the key source below): the tree must be the commit it says it is.
    let source = read_source(repo)?;
    let skip_build = std::env::var_os("GRAVECORD_PACKAGE_SKIP_BUILD").is_some();
    if skip_build && !allow_dirty {
        bail!(
            "GRAVECORD_PACKAGE_SKIP_BUILD reuses a build whose source cannot be checked: pass --allow-dirty for a local \
             test package"
        );
    }
    let mut dirty = verdict(&source, allow_dirty)? || skip_build;
    let base = app_version(repo)?;
    let version = if nightly {
        nightly_version(&base)?
    } else {
        base
    };
    let key = signing_key(&keys_dir()?)?;
    if ensure_key_source(repo, &key)? {
        // The tree now differs from the commit: a release waits for that commit.
        if !allow_dirty {
            bail!("{KEY_SOURCE} was written: commit it, then package again");
        }
        dirty = true;
    }
    if !skip_build {
        build(
            repo,
            nightly.then_some(version.as_str()),
            &source.commit,
            dirty,
        )?;
    }
    let release = repo.join(TARGET_DIR).join("release");
    let app_exe = release.join("cloudcord.exe");
    let stub_path = release.join("CloudCord-Setup.exe");
    let assets = repo.join("app/assets");
    let dist = if nightly {
        dist_dir(repo).join("nightly")
    } else {
        dist_dir(repo)
    };
    std::fs::create_dir_all(&dist)?;
    println!("version: {version}");
    println!("{}", commit_line(&source.commit, dirty));

    let archive = Archive {
        version: version.clone(),
        entries: payload::collect(&app_exe, &assets)?,
    };
    // The stub names no signature (checksum and security directory zero), so the manifest's hash is the plain one.
    let mut stub = std::fs::read(&stub_path)?;
    dc_release::authenticode::clear(&mut stub);
    let image = payload::append(&stub, &archive)?;
    let image = sign(
        &image,
        &version,
        if nightly { "nightly" } else { "stable" },
        &key,
    )?;
    let setup = dist.join("CloudCord-Setup.exe");
    // Installed 0.3.0 copies must accept it as an update before it replaces anything.
    let candidate = setup.with_extension("exe.check");
    std::fs::write(&candidate, &image)
        .with_context(|| format!("could not write {}", candidate.display()))?;
    let accepted =
        crate::legacy_v0_3_0::check(&candidate, &version, key.verifying_key().as_bytes());
    let _ = std::fs::remove_file(&candidate);
    accepted.context("the setup would not pass the update check of installed 0.3.0 copies")?;
    write_replacing(&setup, &image)
        .with_context(|| format!("could not write {}", setup.display()))?;
    println!(
        "setup: {} ({:.1} MiB; app {:.1} MiB, stub {:.1} MiB)",
        setup.display(),
        image.len() as f64 / 1048576.0,
        std::fs::metadata(&app_exe)?.len() as f64 / 1048576.0,
        std::fs::metadata(&stub_path)?.len() as f64 / 1048576.0,
    );

    if nightly {
        println!(
            "publish: the `nightly` pre-release of the update repository, its name `{version}`, CloudCord-Setup.exe as \
             its only file"
        );
    } else {
        println!("publish: a release tagged v{version} with CloudCord-Setup.exe as its only file");
    }

    // The portable folder. The exe may be locked because it is running; the setup is written either way.
    match refresh_portable(&dist, &app_exe, &assets)? {
        Portable::Refreshed => println!("portable: {}", dist.join("cloudcord.exe").display()),
        Portable::Beside(next) => println!(
            "portable NOT refreshed: complete new build (exe and app\\assets) written to {}",
            next.display()
        ),
    }
    if zip {
        let path = dist.join(PORTABLE_ZIP);
        let data = portable_zip(&app_exe, &assets, &version)?;
        write_replacing(&path, &data)
            .with_context(|| format!("could not write {}", path.display()))?;
        println!(
            "portable zip: {} ({:.1} MiB)",
            path.display(),
            data.len() as f64 / 1048576.0
        );
    }
    Ok(())
}

pub(crate) const PORTABLE_ZIP: &str = "CloudCord-Portable.zip";

/// The text file at the top of the portable zip.
fn portable_readme(version: &str) -> String {
    format!(
        "gravecord {version}, portable build\r\n\
         \r\n\
         Extract the gravecord folder anywhere you can write to and run cloudcord.exe. Nothing is installed: no\r\n\
         Start Menu entry, no Apps & features entry, no uninstaller. Settings are kept in %LOCALAPPDATA%\\gravecord\r\n\
         and the sign-in in Windows Credential Manager, the same places the installed app uses.\r\n\
         \r\n\
         Updates: the portable build does not update itself. To update, download the new CloudCord-Portable.zip\r\n\
         and replace this folder with the new one; your settings stay where they are. CloudCord-Setup.exe installs\r\n\
         a copy that updates itself instead.\r\n\
         \r\n\
         Source and license (GPL-3.0-or-later): https://github.com/LoreanXavier/gravecord\r\n"
    )
}

/// `CloudCord-Portable.zip`: a `gravecord` folder holding `cloudcord.exe`, `app/assets/**` and `README.txt`.
fn portable_zip(app_exe: &Path, assets: &Path, version: &str) -> Result<Vec<u8>> {
    let mut entries = vec![crate::zip::Entry {
        name: "gravecord/README.txt".into(),
        data: portable_readme(version).into_bytes(),
    }];
    for entry in payload::collect(app_exe, assets)? {
        entries.push(crate::zip::Entry {
            name: format!("gravecord/{}", entry.path),
            data: entry.data,
        });
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    crate::zip::write(&entries, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt;

    fn tree(changes: &[&str], branches: &[&str]) -> Source {
        Source {
            commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            changes: changes.iter().map(|line| (*line).to_owned()).collect(),
            branches: branches.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn only_a_clean_tree_on_a_release_branch_is_packaged() {
        assert!(!verdict(&tree(&[], &["integration"]), false).unwrap());
        assert!(!verdict(&tree(&[], &["main", "integration"]), false).unwrap());
        let changed = verdict(&tree(&[" M app/src/net.rs"], &["integration"]), false).unwrap_err();
        assert!(changed.to_string().contains("app/src/net.rs"), "{changed}");
        assert!(changed.to_string().contains("--allow-dirty"), "{changed}");
        let untracked = verdict(&tree(&["?? notes.rs"], &["main"]), false).unwrap_err();
        assert!(untracked.to_string().contains("notes.rs"));
        let elsewhere = verdict(&tree(&[], &[]), false).unwrap_err();
        assert!(
            elsewhere
                .to_string()
                .contains("neither integration nor main"),
            "{elsewhere}"
        );
        // The override packages it, stamped dirty, and stamps a clean release tree dirty too.
        assert!(verdict(&tree(&[" M a.rs"], &[]), true).unwrap());
        assert!(verdict(&tree(&[], &[]), true).unwrap());
        assert!(verdict(&tree(&[], &["integration"]), true).unwrap());
    }

    #[test]
    fn the_commit_line_names_the_full_hash() {
        let hash = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(commit_line(hash, false), format!("commit: {hash}"));
        assert_eq!(commit_line(hash, true), format!("commit: {hash} (dirty)"));
    }

    /// The checks read this checkout as git does.
    #[test]
    fn the_source_of_this_checkout_is_read() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let found = read_source(repo).unwrap();
        assert_eq!(found.commit.len(), 40);
        assert!(found.commit.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(
            found
                .branches
                .iter()
                .all(|name| RELEASE_BRANCHES.contains(&name.as_str()))
        );
    }

    #[test]
    fn package_arguments_are_checked() {
        let repo = Path::new("does-not-matter");
        assert!(run_args(repo, &["--channel", "beta"]).is_err());
        assert!(run_args(repo, &["--release"]).is_err());
        assert!(run_args(repo, &["--check-update"]).is_err());
        assert!(run_args(repo, &["--check-update", "a.exe", "b.exe"]).is_err());
    }

    /// A setup made the way `run` makes it (payload behind the stub, then the signed manifest) passes the update check
    /// of installed 0.3.0 copies, and still reads back as the installer reads it. A damaged one, or one signed with
    /// another key, does not pass.
    #[test]
    fn a_new_setup_passes_the_update_check_of_0_3_0() {
        let base = scratch("legacy");
        let key = signing_key(&base.join("keys")).unwrap();
        let (exe, assets) = source(&base, "0.3.1");
        let archive = Archive {
            version: "0.3.1".into(),
            entries: payload::collect(&exe, &assets).unwrap(),
        };
        let stub = dc_release::authenticode::test_image(4096 + 3);
        let image = payload::append(&stub, &archive).unwrap();
        let signed = sign(&image, "0.3.1", "stable", &key).unwrap();
        let setup = base.join("CloudCord-Setup.exe");
        std::fs::write(&setup, &signed).unwrap();
        let public = key.verifying_key().to_bytes();
        crate::legacy_v0_3_0::check(&setup, "0.3.1", &public).unwrap();
        assert_eq!(signed_version(&signed).unwrap(), "0.3.1");
        let loaded = payload::load(&setup).unwrap();
        assert_eq!(loaded.archive.unwrap(), archive);
        assert_eq!(loaded.stub, stub);
        assert!(signed.len().is_multiple_of(8));

        // Signed with Authenticode afterwards: no padding goes in front of the table, the manifest still verifies,
        // the installer still finds its payload. 0.3.0 copies refuse it (they update to an unsigned release first).
        let mut authenticode = signed.clone();
        dc_release::authenticode::attach(&mut authenticode, &[0x30; 1500]);
        assert_eq!(authenticode.len(), signed.len() + 1500);
        assert!(authenticode_signed(&authenticode) && !authenticode_signed(&signed));
        verify_through_signature(&authenticode, "0.3.1", &public).unwrap();
        std::fs::write(&setup, &authenticode).unwrap();
        assert_eq!(payload::load(&setup).unwrap().archive.unwrap(), archive);
        assert!(crate::legacy_v0_3_0::check(&setup, "0.3.1", &public).is_err());

        let mut damaged = signed.clone();
        damaged[40] ^= 1;
        std::fs::write(&setup, &damaged).unwrap();
        assert!(crate::legacy_v0_3_0::check(&setup, "0.3.1", &public).is_err());
        let other = signing_key(&base.join("other-keys")).unwrap();
        std::fs::write(&setup, sign(&image, "0.3.1", "stable", &other).unwrap()).unwrap();
        assert!(crate::legacy_v0_3_0::check(&setup, "0.3.1", &public).is_err());
        // Unsigned: 0.3.0 refuses it.
        std::fs::write(&setup, &image).unwrap();
        assert!(crate::legacy_v0_3_0::check(&setup, "0.3.1", &public).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_committed_public_key_is_read_from_its_source() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let key = committed_public_key(repo).unwrap();
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&key).is_ok());
    }

    #[test]
    fn the_portable_zip_holds_the_app_its_assets_and_a_readme() {
        let base = scratch("zip");
        let (exe, assets) = source(&base, "zip");
        let data = portable_zip(&exe, &assets, "0.3.1").unwrap();
        let text = String::from_utf8_lossy(&data);
        for name in [
            "gravecord/README.txt",
            "gravecord/cloudcord.exe",
            "gravecord/app/assets/icons/a.svg",
        ] {
            assert!(text.contains(name), "{name}");
        }
        let readme = portable_readme("0.3.1");
        assert!(readme.contains("gravecord 0.3.1"));
        assert!(readme.contains("does not update itself"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn nightly_stamps_are_utc_dates_that_sort_as_numbers() {
        assert_eq!(nightly_stamp(0), "197001010000");
        // 2026-11-17 18:30 UTC.
        assert_eq!(nightly_stamp(1_794_940_200), "202611171830");
        // 2024-02-29 23:59 UTC, a leap day.
        assert_eq!(nightly_stamp(1_709_251_140), "202402292359");
        let a: u64 = nightly_stamp(1_794_940_200).parse().unwrap();
        let b: u64 = nightly_stamp(1_794_940_260).parse().unwrap();
        assert!(b > a);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gc-package-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn source(base: &Path, version: &str) -> (PathBuf, PathBuf) {
        let exe = base.join("new.exe");
        std::fs::write(&exe, format!("exe-{version}")).unwrap();
        let assets = base.join("src-assets");
        std::fs::create_dir_all(assets.join("icons")).unwrap();
        std::fs::write(assets.join("icons/a.svg"), format!("asset-{version}")).unwrap();
        (exe, assets)
    }

    #[test]
    fn a_setup_is_signed_with_a_manifest_of_its_own_bytes_and_the_key_is_kept() {
        use ed25519_dalek::{Signature, Verifier};
        let base = scratch("sign");
        let key = signing_key(&base.join("keys")).unwrap();
        // The same seed comes back; it is never replaced.
        let again = signing_key(&base.join("keys")).unwrap();
        assert_eq!(key.to_bytes(), again.to_bytes());
        let body = b"stub and payload".to_vec();
        let signed = sign(&body, "0.0.0-nightly.202611171830", "nightly", &key).unwrap();
        let (b, manifest, signature) = dc_release::split(&signed).unwrap();
        assert_eq!(b, body.as_slice());
        key.verifying_key()
            .verify(manifest, &Signature::from_bytes(signature))
            .unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(manifest).unwrap();
        assert_eq!(manifest["format"], 1);
        assert_eq!(manifest["version"], "0.0.0-nightly.202611171830");
        assert_eq!(manifest["package"]["size"], body.len());
        assert_eq!(manifest["package"]["sha256"].as_str().unwrap().len(), 64);
        // The key source holds the public half, byte for byte.
        let source = key_source(key.verifying_key().as_bytes());
        let first = format!("0x{:02x}", key.verifying_key().as_bytes()[0]);
        assert!(source.contains("pub const PUBLIC_KEY: [u8; 32] = ["));
        assert!(source.contains(&first));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The committed key source is exactly what `cargo xtask package` writes for its key, so a package run never
    /// rewrites it (and rustfmt leaves it as it is).
    #[test]
    fn the_committed_key_source_is_the_generated_one() {
        let text = include_str!("../../app/src/release_key.rs").replace("\r\n", "\n");
        let bytes: Vec<u8> = text
            .split("PUBLIC_KEY")
            .nth(1)
            .unwrap()
            .split("0x")
            .skip(1)
            .map(|hex| u8::from_str_radix(&hex[..2], 16).unwrap())
            .collect();
        let key: [u8; 32] = bytes.try_into().unwrap();
        assert_eq!(key_source(&key), text);
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&key).is_ok());
    }

    #[test]
    fn an_unlocked_portable_folder_is_refreshed_as_a_whole() {
        let base = scratch("ok");
        let dist = base.join("dist");
        std::fs::create_dir_all(dist.join("app/assets")).unwrap();
        std::fs::write(dist.join("cloudcord.exe"), "exe-old").unwrap();
        std::fs::write(dist.join("app/assets/stale.svg"), "x").unwrap();
        let (exe, assets) = source(&base, "new");
        assert_eq!(
            refresh_portable(&dist, &exe, &assets).unwrap(),
            Portable::Refreshed
        );
        assert_eq!(
            std::fs::read(dist.join("cloudcord.exe")).unwrap(),
            b"exe-new"
        );
        assert_eq!(
            std::fs::read(dist.join("app/assets/icons/a.svg")).unwrap(),
            b"asset-new"
        );
        assert!(!dist.join("app/assets/stale.svg").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_exe_leaves_the_folder_alone_and_writes_a_complete_next_folder() {
        let base = scratch("locked");
        let dist = base.join("dist");
        std::fs::create_dir_all(dist.join("app/assets/icons")).unwrap();
        std::fs::write(dist.join("cloudcord.exe"), "exe-old").unwrap();
        std::fs::write(dist.join("app/assets/icons/a.svg"), "asset-old").unwrap();
        let (exe, assets) = source(&base, "new");
        // Held open without sharing: replacing it fails, the way a running exe does.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dist.join("cloudcord.exe"))
            .unwrap();
        let outcome = refresh_portable(&dist, &exe, &assets).unwrap();
        drop(held);
        let next = dist.join("gravecord-next");
        assert_eq!(outcome, Portable::Beside(next.clone()));
        // The old folder is exactly as it was: old exe, old assets.
        assert_eq!(
            std::fs::read(dist.join("cloudcord.exe")).unwrap(),
            b"exe-old"
        );
        assert_eq!(
            std::fs::read(dist.join("app/assets/icons/a.svg")).unwrap(),
            b"asset-old"
        );
        // The new folder is complete and consistent.
        assert_eq!(
            std::fs::read(next.join("cloudcord.exe")).unwrap(),
            b"exe-new"
        );
        assert_eq!(
            std::fs::read(next.join("app/assets/icons/a.svg")).unwrap(),
            b"asset-new"
        );
        assert!(!dist.join("cloudcord.exe.tmp").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
