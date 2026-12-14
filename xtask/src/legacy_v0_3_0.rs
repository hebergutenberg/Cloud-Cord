//! The update check of gravecord 0.3.0, frozen: installs of 0.3.0 update by downloading the next setup and running
//! this code over it, so every new setup has to pass it unchanged. Each block between `// v0.3.0 <path> begin` and
//! `// v0.3.0 end` is the text of that file at tag `v0.3.0`, byte for byte (`the_frozen_blocks_are_the_tagged_text`
//! compares them with git when the tag is there). Only the `use` lines and the module wrapper are new.
//!
//! [`check`] runs it over a packaged setup: the feed answer GitHub would give for the release, then the signed update
//! manifest. `cargo xtask package` calls it on every setup it writes.

#![allow(dead_code)]

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::io::Read;
use std::path::Path;
use url::Url;

// v0.3.0 app/src/updater.rs begin
/// A setup file larger than this is refused whatever the feed says.
pub const MAX_SETUP_BYTES: u64 = 1 << 30;
// v0.3.0 end

// v0.3.0 app/src/updater.rs begin
/// `major.minor.patch` with an optional `-pre.release` part, compared as semantic versions are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    /// A tester build's version: `x.y.z-nightly.N`.
    pub fn is_nightly(&self) -> bool {
        self.pre.first().is_some_and(|part| part == "nightly")
    }

    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        let [major, minor, patch] = parts.as_slice() else {
            bail!("version {text:?} is not major.minor.patch");
        };
        let number = |part: &str| -> Result<u64> {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                bail!("version {text:?} has a part that is not a number");
            }
            part.parse().context("version number out of range")
        };
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => {
                let identifiers: Vec<String> = pre.split('.').map(str::to_owned).collect();
                if identifiers.iter().any(|part| {
                    part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_alphanumeric())
                }) {
                    bail!("version {text:?} has a bad pre-release part");
                }
                identifiers
            }
        };
        Ok(Self {
            core: [number(major)?, number(minor)?, number(patch)?],
            pre,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.core[0], self.core[1], self.core[2])?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                // A release is newer than any pre-release of the same numbers.
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => compare_pre(&self.pre, &other.pre),
            })
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_pre(left: &[String], right: &[String]) -> Ordering {
    for (a, b) in left.iter().zip(right) {
        let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => a.cmp(b),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}
// v0.3.0 end

// v0.3.0 app/src/updater.rs begin
/// What a feed and its files may be. The app always uses `STRICT`; the loopback form exists for the tests that serve
/// a feed from `127.0.0.1`.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    allow_loopback_http: bool,
}

impl Policy {
    pub const STRICT: Self = Self {
        allow_loopback_http: false,
    };

    #[cfg(test)]
    pub fn loopback_for_tests() -> Self {
        Self {
            allow_loopback_http: true,
        }
    }

    fn scheme_allowed(self, url: &Url) -> bool {
        match url.scheme() {
            "https" => true,
            "http" => {
                self.allow_loopback_http
                    && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
            }
            _ => false,
        }
    }

    /// Reads the feed address: absolute, allowed scheme, a host, no credentials.
    pub fn feed_url(self, text: &str) -> Result<Url> {
        let url = Url::parse(text.trim()).context("the update feed address is not a URL")?;
        if !self.scheme_allowed(&url) {
            bail!("the update feed must use https");
        }
        if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
            bail!("the update feed address is not allowed");
        }
        Ok(url)
    }
}

/// Whether `candidate` is the feed's own host, or for a feed on GitHub (the REST API at api.github.com, or github.com)
/// one of GitHub's: release files are served from github.com and redirected to its download hosts.
fn host_allowed(feed_host: &str, candidate: &str) -> bool {
    let (feed_host, candidate) = (
        feed_host.to_ascii_lowercase(),
        candidate.to_ascii_lowercase(),
    );
    let github = feed_host == "github.com" || feed_host == "api.github.com";
    candidate == feed_host
        || (github && (candidate == "github.com" || candidate.ends_with(".githubusercontent.com")))
}

fn redirect_allowed(feed: &Url, target: &Url, policy: Policy) -> bool {
    policy.scheme_allowed(target)
        && target.username().is_empty()
        && match (feed.host_str(), target.host_str()) {
            (Some(feed), Some(target)) => host_allowed(feed, target),
            _ => false,
        }
}
// v0.3.0 end

// v0.3.0 app/src/updater.rs begin
/// The release asset that is the setup file.
pub const SETUP_ASSET: &str = "gravecord-setup.exe";

/// An update the feed offers: a GitHub release as the REST API describes it (`GET /repos/{owner}/{repo}/releases/latest`
/// or `/releases/tags/nightly`), reduced to its version and its setup asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub url: Url,
    pub size: u64,
    /// The asset's `digest` as GitHub computed it on upload: the whole signed setup file.
    pub sha256: [u8; 32],
    pub prerelease: bool,
}

fn decode_hash(text: &str) -> Result<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        bail!("the feed's sha256 is not 64 hex digits");
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .context("the feed's sha256 is not hex")?;
    }
    Ok(out)
}

impl Manifest {
    /// Parses a release. `feed` is where it came from: a relative address resolves against it, and the setup file must
    /// be on the feed's host (GitHub's file host for the API). The version is the tag (`v0.2.0`), or the release's name
    /// for the rolling `nightly` tag. A draft is refused; nothing here is trusted beyond choosing what to download: the
    /// file is checked against its digest and then against the signature it carries (`verify_signed`).
    pub fn parse(bytes: &[u8], feed: &Url, policy: Policy) -> Result<Self> {
        let raw: serde_json::Value =
            serde_json::from_slice(bytes).context("the release answer is not valid")?;
        if !raw.is_object() {
            bail!("the release answer is not an object");
        }
        if raw["draft"].as_bool() == Some(true) {
            bail!("the release is a draft");
        }
        let prerelease = raw["prerelease"].as_bool().unwrap_or(false);
        let version = raw["tag_name"]
            .as_str()
            .and_then(|tag| Version::parse(tag).ok())
            .or_else(|| {
                raw["name"]
                    .as_str()
                    .and_then(|name| Version::parse(name).ok())
            })
            .context("the release names no version")?;
        let asset = raw["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|asset| asset["name"].as_str() == Some(SETUP_ASSET))
            .context("the release has no setup file")?;
        let text = |key: &str| {
            asset
                .get(key)
                .and_then(serde_json::Value::as_str)
                .with_context(|| format!("the setup file has no {key}"))
        };
        let size = asset
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .context("the setup file has no size")?;
        if size == 0 || size > MAX_SETUP_BYTES {
            bail!("the setup file's size is out of range");
        }
        let sha256 = decode_hash(
            text("digest")?
                .strip_prefix("sha256:")
                .context("the setup file's digest is not SHA-256")?,
        )?;
        let url = feed
            .join(text("browser_download_url")?.trim())
            .context("the setup address is not a URL")?;
        if !policy.scheme_allowed(&url) {
            bail!("the setup file must be fetched over https");
        }
        if !url.username().is_empty() || url.password().is_some() {
            bail!("the setup address is not allowed");
        }
        let feed_host = feed.host_str().unwrap_or_default().to_ascii_lowercase();
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let on_feed =
            host == feed_host && url.port_or_known_default() == feed.port_or_known_default();
        let on_github = feed_host == "api.github.com" && host == "github.com";
        if !(on_feed || on_github) {
            bail!("the setup file is not on the feed's host");
        }
        Ok(Self {
            version,
            url,
            size,
            sha256,
            prerelease,
        })
    }
}
// v0.3.0 end

// v0.3.0 app/src/updater.rs begin
/// Checks the update manifest a setup carries after its payload (`dc_release`), written and signed by
/// `cargo xtask package` with the release key: the Ed25519 signature against `public_key`, then that the manifest
/// names `version` and the SHA-256 and size of the bytes before it. As P.T.'s updater does, the release itself carries
/// no file of ours; a release swapped for another build, or one an outsider uploads, fails here.
pub fn verify_signed(path: &Path, version: &Version, public_key: &[u8; 32]) -> Result<()> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let file = std::fs::read(path).context("could not read the downloaded file")?;
    let (body, manifest, signature) =
        dc_release::split(&file).context("the setup carries no signed update manifest")?;
    let key = VerifyingKey::from_bytes(public_key).context("the release key is not valid")?;
    key.verify(manifest, &Signature::from_bytes(signature))
        .map_err(|_| {
            anyhow::anyhow!("the setup's update manifest is not signed with the release key")
        })?;
    let manifest: serde_json::Value =
        serde_json::from_slice(manifest).context("the signed update manifest is not valid")?;
    if manifest["format"].as_u64() != Some(1) {
        bail!("the signed update manifest has an unknown format");
    }
    let named = manifest["version"]
        .as_str()
        .and_then(|text| Version::parse(text).ok())
        .context("the signed update manifest names no version")?;
    if &named != version {
        bail!("the setup is version {named}, not the {version} the release names");
    }
    let package = &manifest["package"];
    if package["size"].as_u64() != Some(body.len() as u64) {
        bail!("the setup is not the size its signed manifest names");
    }
    let sha256 = decode_hash(package["sha256"].as_str().unwrap_or_default())?;
    if Sha256::digest(body).as_slice() != sha256 {
        bail!("the setup does not match its signed manifest");
    }
    Ok(())
}
// v0.3.0 end

// v0.3.0 app/src/updater.rs begin
/// Checks size and SHA-256 of a file against the feed.
pub fn verify_file(path: &Path, size: u64, sha256: &[u8; 32]) -> Result<()> {
    let mut file = std::fs::File::open(path).context("could not open the downloaded file")?;
    if file.metadata()?.len() != size {
        bail!("the downloaded file has the wrong size");
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    if hasher.finalize().as_slice() != sha256 {
        bail!("the downloaded file does not match the feed's SHA-256");
    }
    Ok(())
}
// v0.3.0 end

/// The signed trailer's format as 0.3.0 reads it.
mod dc_release;

/// The feed answer GitHub's REST API gives for a release tagged `v<version>` carrying `setup` (and, beside it, the
/// portable zip, which the 0.3.0 updater has to pass over).
fn release_answer(version: &str, setup: &[u8]) -> Vec<u8> {
    let digest: String = Sha256::digest(setup)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let base = format!("https://github.com/LoreanXavier/gravecord/releases/download/v{version}");
    serde_json::to_vec(&serde_json::json!({
        "tag_name": format!("v{version}"),
        "name": version,
        "draft": false,
        "prerelease": version.contains('-'),
        "assets": [
            {
                "name": "gravecord-portable.zip",
                "size": 1,
                "digest": format!("sha256:{}", "0".repeat(64)),
                "browser_download_url": format!("{base}/gravecord-portable.zip"),
            },
            {
                "name": SETUP_ASSET,
                "size": setup.len(),
                "digest": format!("sha256:{digest}"),
                "browser_download_url": format!("{base}/{SETUP_ASSET}"),
            },
        ],
    }))
    .expect("a release answer is valid JSON")
}

/// Runs 0.3.0's update check over the setup at `path`, offered as version `version`: the release answer, the file
/// against the answer's size and digest, then the signed update manifest against `public_key`.
pub fn check(path: &Path, version: &str, public_key: &[u8; 32]) -> Result<()> {
    let setup =
        std::fs::read(path).with_context(|| format!("could not read {}", path.display()))?;
    let feed = Url::parse("https://api.github.com/repos/LoreanXavier/gravecord/releases/latest")?;
    let offer = Manifest::parse(&release_answer(version, &setup), &feed, Policy::STRICT)
        .context("0.3.0 does not read the release")?;
    anyhow::ensure!(
        offer.url.path().ends_with(SETUP_ASSET),
        "0.3.0 picked {} instead of the setup",
        offer.url
    );
    verify_file(path, offer.size, &offer.sha256).context("0.3.0 refuses the download")?;
    verify_signed(path, &offer.version, public_key).context("0.3.0 refuses the signature")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every frozen block is the tagged text. Skipped (with a note) where git or the tag is missing, as in a shallow
    /// clone; the blocks were taken from it with `git show v0.3.0:<path>`.
    #[test]
    fn the_frozen_blocks_are_the_tagged_text() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let this = [
            include_str!("legacy_v0_3_0.rs"),
            include_str!("legacy_v0_3_0/dc_release.rs"),
        ]
        .concat()
        .replace("\r\n", "\n");
        let mut blocks = 0;
        for part in this.split("// v0.3.0 ").skip(1) {
            let Some((path, rest)) = part.split_once(" begin\n") else {
                continue;
            };
            let text = rest.trim_end_matches([' ', '\n']);
            let shown = std::process::Command::new("git")
                .current_dir(repo)
                .args(["show", &format!("v0.3.0:{path}")])
                .output();
            let Some(shown) = shown.ok().filter(|output| output.status.success()) else {
                eprintln!("v0.3.0 is not in this checkout: the frozen text is not compared");
                return;
            };
            let tagged = String::from_utf8(shown.stdout)
                .unwrap()
                .replace("\r\n", "\n");
            assert!(
                tagged.contains(text),
                "a block of {path} differs from v0.3.0"
            );
            blocks += 1;
        }
        assert_eq!(blocks, 7);
    }
}
