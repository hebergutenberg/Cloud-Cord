//! Automatic updates. The states and timing follow the official client: the desktop updater reports checking,
//! downloading (`UPDATE_AVAILABLE`), ready (`UPDATE_DOWNLOADED`) and "no update" (`UPDATE_NOT_AVAILABLE`) to the
//! `AutoUpdateStore` (module 596339); the renderer's update manager (module 578152) checks when the connection opens and
//! then every hour (`setInterval(checkForUpdates, HOUR)`); an error (`UPDATE_ERROR`) shows nothing. The title bar's
//! button is in `ui.rs`; its click is `AUTO_UPDATER_QUIT_AND_INSTALL`.
//!
//! cloudcord has no Squirrel and puts no file of its own in a release. As P.T.'s updater does, it asks GitHub's REST API
//! for the release (`/repos/{owner}/{repo}/releases/latest`; the Nightly channel that tester builds follow reads the
//! rolling `nightly` pre-release at `/releases/tags/nightly`) and takes its `cloudcord-setup.exe` asset with GitHub's
//! upload digest. The repository is the workspace's unless the build names another (`CLOUDCORD_UPDATE_REPOSITORY`;
//! testers cannot read a private one). The setup is downloaded into the app's data folder, checked against the digest
//! and then against the Ed25519-signed update manifest `cargo xtask package` appends to it (`verify_signed`,
//! `dc_release`, key in `release_key.rs`), and run silently with the installer's own arguments (`docs/installer.md`).
//! Settings > Updates shows the state, progress, failures and the channel (`ui/settings/tester.rs`). While a setup is
//! staged the hourly check goes on: a version newer than the staged one is downloaded and verified beside it, replaces
//! it, and the old file is deleted. The staged setup stays installable throughout.
//!
//! The start updates too, before the main window opens (`launch`): a staged setup is installed at once, and the feed
//! is asked with a short deadline; an update it offers downloads behind the update splash, is installed, and the new
//! version starts in place of this one.
//!
//! On Linux the AppImage updates itself the same way (`cargo xtask package-linux --appimage`): the release carries
//! `cloudcord-<version>-x86_64.AppImage`, its zsync control file (`.zsync`) and its update manifest (`.manifest`),
//! signed with the same release key. The manifest is checked first; then only the blocks the running AppImage lacks
//! are downloaded (zsync-rs, seeded with the running file) into the data folder, and the result is checked against the
//! manifest's SHA-256. The button replaces the AppImage file in place and starts it once this process has quit. Other
//! Linux copies (the tarball, the Arch package, a source build) are updated by what installed them.
//!
//! Safety rules, each with a test: HTTPS only; the setup URL and every redirect stay on the feed's host (a GitHub feed
//! may also use GitHub's download host); the hash is mandatory; a version that is not newer is ignored (after a
//! channel switch, any other version is taken, since a nightly sorts below its stable release); a missing feed
//! (404) means "no update" with no error; a file that fails verification is deleted; nothing is run from a capture run.

use crate::net::Update;
use anyhow::{Context, Result, bail};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The stable channel's feed for the workspace's repository, as [`Channel::feed`] builds it: `update.json` of the
/// latest release. `CLOUDCORD_UPDATE_FEED` or the `update.feed` storage key replace the channel's feed.
#[cfg(test)]
pub const DEFAULT_FEED: &str =
    "https://api.github.com/repos/hebergutenberg/Cloud-Cord/releases/latest";
/// The renderer checks again every hour on the stable channel (`HOUR` in module 578152).
pub const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Nightly builds publish more frequently, so check every 10 minutes while idle.
pub const NIGHTLY_CHECK_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Once an update is already staged on disk, re-check every 3 minutes (ETag `If-None-Match` makes
/// unchanged 304 responses free against GitHub's rate limit) so a newer nightly or hotfix silently
/// replaces the staged installer before the user restarts.
pub const STAGED_CHECK_INTERVAL: Duration = Duration::from_secs(3 * 60);

/// How long the background updater sleeps before checking again.
pub(crate) fn next_check_interval(channel: Channel, has_staged: bool) -> Duration {
    if has_staged {
        STAGED_CHECK_INTERVAL
    } else if channel == Channel::Nightly {
        NIGHTLY_CHECK_INTERVAL
    } else {
        CHECK_INTERVAL
    }
}
/// A release answer larger than this is not read (release notes and assets make it some kilobytes).
const MAX_FEED_BYTES: usize = 1024 * 1024;
/// The last release answer with its ETag, for a conditional request next time.
static LAST_FEED: Mutex<Option<(Url, String, Vec<u8>)>> = Mutex::new(None);
/// A setup file larger than this is refused whatever the feed says.
pub const MAX_SETUP_BYTES: u64 = 1 << 30;
const MAX_REDIRECTS: usize = 5;

/// This build's version: the package's, or the stamped one `cargo xtask package --channel nightly` gave a tester
/// build (`0.0.0-nightly.202611171830`).
pub fn current_version() -> Version {
    let text = option_env!("CLOUDCORD_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    Version::parse(text).expect("the build version is a valid version")
}

/// Whether this is a tester build (`cargo xtask package --channel nightly`): it follows the nightly feed by default and
/// always keeps a log file (`crate::logging::start_tester_file`).
pub fn tester_build() -> bool {
    option_env!("CLOUDCORD_CHANNEL") == Some("nightly")
}

/// The repository whose releases carry the feeds: `CLOUDCORD_UPDATE_REPOSITORY` at build time (testers cannot read a
/// private repository's releases, so a tester build may name a public one), else the workspace's.
pub fn repository() -> &'static str {
    option_env!("CLOUDCORD_UPDATE_REPOSITORY").unwrap_or(env!("CARGO_PKG_REPOSITORY"))
}

/// Which builds an install follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// The latest release.
    Stable,
    /// Every tester build: the rolling `nightly` release, replaced on each publish.
    Nightly,
}

impl Channel {
    fn key(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }

    /// The release of this channel in `repository` (`https://github.com/<owner>/<repo>`), asked of GitHub's REST API as
    /// P.T.'s updater does: no file of our own sits in the release. `latest` never resolves to a pre-release, so the
    /// nightly channel names its fixed tag.
    pub fn feed(self, repository: &str) -> String {
        let repository = repository.trim_end_matches('/');
        let api = repository.strip_prefix("https://github.com/").map_or_else(
            || repository.to_owned(),
            |path| format!("https://api.github.com/repos/{path}"),
        );
        match self {
            Self::Stable => format!("{api}/releases/latest"),
            Self::Nightly => format!("{api}/releases/tags/nightly"),
        }
    }
}

/// The channel in force: the `update.channel` storage key, else nightly for a tester build and stable otherwise.
pub fn channel() -> Channel {
    match crate::storage::get("update.channel")
        .and_then(|value| value.as_str().map(str::to_owned))
        .as_deref()
    {
        Some("nightly") => Channel::Nightly,
        Some("stable") => Channel::Stable,
        _ if tester_build() => Channel::Nightly,
        _ => Channel::Stable,
    }
}

/// Switches channel and checks again at once. A download already finished for the other channel is forgotten.
pub fn set_channel(channel: Channel) {
    crate::storage::set("update.channel", serde_json::json!(channel.key()));
    if let Ok(mut ready) = READY.lock() {
        *ready = None;
    }
    if let Some(dir) = crate::storage::data_dir() {
        launch::forget_staged(&dir.join("update"));
    }
    set_state(State::NotAvailable);
    let capture = crate::storage::is_capture_run();
    CHECK_REQUESTS.request_or_recheck(capture, state().allows_check());
}

// ---- versions ----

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

// ---- policy ----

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

// ---- the feed ----

/// The release asset that is the setup file.
pub const SETUP_ASSET: &str = "cloudcord-setup.exe";

/// What a release must carry for this copy to update: the Windows setup, or the Linux AppImage with its zsync control
/// file and signed update manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asset {
    Setup,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    AppImage,
}

/// The AppImage's companions in the release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppImageAssets {
    /// The zsync control file: the AppImage's blocks and their checksums.
    pub zsync: Url,
    /// The update manifest signed with the release key (`verify_appimage_manifest`).
    pub manifest: Url,
}

/// Whether `name` is a release's AppImage for this machine (`cloudcord-<version>-x86_64.AppImage`).
fn is_appimage_asset(name: &str) -> bool {
    name.starts_with("cloudcord-")
        && name.ends_with(&format!("-{}.AppImage", std::env::consts::ARCH))
}

/// An update the feed offers: a GitHub release as the REST API describes it (`GET /repos/{owner}/{repo}/releases/latest`
/// or `/releases/tags/nightly`), reduced to its version and its setup asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    /// The asset's file name.
    pub name: String,
    pub url: Url,
    pub size: u64,
    /// The asset's `digest` as GitHub computed it on upload: the whole signed setup file.
    pub sha256: [u8; 32],
    pub prerelease: bool,
    /// For an AppImage, its control file and signed manifest.
    pub appimage: Option<AppImageAssets>,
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn parse(bytes: &[u8], feed: &Url, policy: Policy) -> Result<Self> {
        Self::parse_for(bytes, feed, policy, Asset::Setup)
    }

    /// [`Self::parse`] for the asset this copy updates from. An AppImage release must also carry the AppImage's
    /// `.zsync` and `.manifest`, under the same rules as the file.
    pub fn parse_for(bytes: &[u8], feed: &Url, policy: Policy, kind: Asset) -> Result<Self> {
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
        let assets = || raw["assets"].as_array().into_iter().flatten();
        let named = |name: &str| assets().find(|asset| asset["name"].as_str() == Some(name));
        let asset = match kind {
            Asset::Setup => named(SETUP_ASSET).context("the release has no setup file")?,
            Asset::AppImage => assets()
                .find(|asset| asset["name"].as_str().is_some_and(is_appimage_asset))
                .context("the release has no AppImage")?,
        };
        let name = asset["name"].as_str().unwrap_or_default().to_owned();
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
        let address = |asset: &serde_json::Value| -> Result<Url> {
            let url = feed
                .join(
                    asset
                        .get("browser_download_url")
                        .and_then(serde_json::Value::as_str)
                        .context("the setup file has no browser_download_url")?
                        .trim(),
                )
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
            Ok(url)
        };
        let url = address(asset)?;
        let appimage = match kind {
            Asset::Setup => None,
            Asset::AppImage => {
                let companion = |suffix: &str| -> Result<Url> {
                    address(
                        named(&format!("{name}{suffix}"))
                            .with_context(|| format!("the release has no {name}{suffix}"))?,
                    )
                };
                Some(AppImageAssets {
                    zsync: companion(".zsync")?,
                    manifest: companion(".manifest")?,
                })
            }
        };
        Ok(Self {
            version,
            name,
            url,
            size,
            sha256,
            prerelease,
            appimage,
        })
    }
}

/// The outcome of one feed check.
#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    /// No feed (404), or nothing newer than this build: a normal outcome, never an error.
    NoUpdate,
    Available(Box<Manifest>),
}

/// Whether the feed's version is an update for `current`. An equal or older one (a downgrade) is refused.
pub fn is_update(current: &Version, offered: &Version) -> bool {
    offered > current
}

/// What a channel accepts: a newer version, or after a channel switch any other version, since a nightly
/// (`0.0.0-nightly.N`) sorts below the stable release it leads to and the stable feed's build must still replace it.
pub fn is_offer(current: &Version, offered: &Version, channel: Channel) -> bool {
    let running_nightly = current.is_nightly();
    let switching = running_nightly != (channel == Channel::Nightly);
    if switching {
        offered != current
    } else {
        is_update(current, offered)
    }
}

fn build_client(feed: &Url, policy: Policy) -> Result<reqwest::Client> {
    let feed = feed.clone();
    // The plain client (`dc_http::plain`): a browser user agent and nothing of the Discord identity, no referer.
    // Tune HTTP/2 flow-control windows and pool size for large release downloads over high-RTT / lossy routes.
    dc_http::plain::builder()
        .https_only(!policy.allow_loopback_http)
        .http2_adaptive_window(true)
        .http2_initial_stream_window_size(Some(2 * 1024 * 1024))
        .http2_initial_connection_window_size(Some(4 * 1024 * 1024))
        .pool_max_idle_per_host(6)
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if redirect_allowed(&feed, attempt.url(), policy) {
                attempt.follow()
            } else {
                attempt.error("redirect to another host refused")
            }
        }))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
        .context("could not build the update client")
}

async fn read_limited(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            bail!("the update feed is too large");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Fetches the feed. 404 and 410 are "no update"; any other failure is an error the caller only logs.
#[cfg(test)]
pub async fn check(
    client: &reqwest::Client,
    feed: &Url,
    policy: Policy,
    current: &Version,
) -> Result<Check> {
    check_offer(client, feed, policy, Asset::Setup, &|offered| {
        is_update(current, offered)
    })
    .await
}

/// [`check`] with the channel's own rule for what counts as an offer ([`is_offer`]).
pub async fn check_offer(
    client: &reqwest::Client,
    feed: &Url,
    policy: Policy,
    kind: Asset,
    accept: &(dyn Fn(&Version) -> bool + Sync),
) -> Result<Check> {
    // GitHub answers an unchanged release with 304, which does not count against the 60 requests an hour an address
    // may make without signing in.
    let cached = LAST_FEED
        .lock()
        .ok()
        .and_then(|last| last.clone())
        .filter(|(url, _, _)| url == feed);
    let mut request = client
        .get(feed.clone())
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some((_, etag, _)) = &cached {
        request = request.header("If-None-Match", etag.as_str());
    }
    let response = request.send().await?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
        return Ok(Check::NoUpdate);
    }
    let body = if status == reqwest::StatusCode::NOT_MODIFIED
        && let Some((_, _, body)) = cached
    {
        body
    } else {
        if !status.is_success() {
            bail!("the update feed answered {status}");
        }
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = read_limited(response, MAX_FEED_BYTES).await?;
        if let (Some(etag), Ok(mut last)) = (etag, LAST_FEED.lock()) {
            *last = Some((feed.clone(), etag, body.clone()));
        }
        body
    };
    let manifest = Manifest::parse_for(&body, feed, policy, kind)?;
    Ok(if accept(&manifest.version) {
        Check::Available(Box::new(manifest))
    } else {
        Check::NoUpdate
    })
}

// ---- the file ----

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

fn final_name(version: &Version) -> String {
    format!("cloudcord-setup-{version}.exe")
}

/// Downloads the setup file into `dir`, verified. A file left by an earlier run is reused when it verifies. An
/// interrupted download is kept as `<name>.part` and resumed with a range request; when the server does not honour it,
/// or the finished file fails verification, the partial file is deleted and (for the first) started again.
pub async fn download(
    client: &reqwest::Client,
    manifest: &Manifest,
    dir: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let done = dir.join(final_name(&manifest.version));
    if done.exists() {
        if verify_file(&done, manifest.size, &manifest.sha256).is_ok() {
            return Ok(done);
        }
        let _ = std::fs::remove_file(&done);
    }
    let part = done.with_extension("exe.part");
    for attempt in 0..2 {
        match fetch_into(client, manifest, &part, progress).await {
            Ok(()) => break,
            Err(Fetch::Restart) if attempt == 0 => {
                let _ = std::fs::remove_file(&part);
            }
            Err(Fetch::Restart) => {
                let _ = std::fs::remove_file(&part);
                bail!("the server would not serve the setup file");
            }
            Err(Fetch::Failed(error)) => return Err(error),
        }
    }
    if let Err(error) = verify_file(&part, manifest.size, &manifest.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    std::fs::rename(&part, &done).context("could not finish the downloaded file")?;
    Ok(done)
}

enum Fetch {
    /// The partial file cannot be continued: delete it and ask again from the start.
    Restart,
    /// A network or file failure. A partial file stays for the next try.
    Failed(anyhow::Error),
}
impl From<anyhow::Error> for Fetch {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}
impl From<reqwest::Error> for Fetch {
    fn from(error: reqwest::Error) -> Self {
        Self::Failed(error.into())
    }
}
impl From<std::io::Error> for Fetch {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.into())
    }
}

/// Buffered disk write size for setup downloads (reduces raw Windows `WriteFile` syscalls and AV scan stalls).
const WRITE_BUFFER_BYTES: usize = 512 * 1024;
/// Parallel HTTP `Range` download tuning: 4 concurrent 2 MiB chunks in a bounded sliding window (<= 8 MiB RAM)
/// appended linearly to `.exe.part` so interrupted downloads remain cleanly resumable.
const PARALLEL_STREAMS: usize = 4;
const PARALLEL_CHUNK_BYTES: u64 = 2 * 1024 * 1024;
const PARALLEL_MIN_BYTES: u64 = 4 * 1024 * 1024;
const CHUNK_RETRIES: usize = 3;

async fn fetch_into(
    client: &reqwest::Client,
    manifest: &Manifest,
    part: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<(), Fetch> {
    let have = std::fs::metadata(part).map_or(0, |meta| meta.len());
    if have > manifest.size {
        return Err(Fetch::Restart);
    }
    if have == manifest.size {
        // A complete partial file: nothing to fetch, the caller verifies it.
        return Ok(());
    }
    if manifest.size - have >= PARALLEL_MIN_BYTES {
        return fetch_parallel(client, manifest, part, have, progress).await;
    }
    fetch_single(client, manifest, part, have, progress).await
}

async fn fetch_single(
    client: &reqwest::Client,
    manifest: &Manifest,
    part: &Path,
    have: u64,
    progress: &dyn Fn(u64, u64),
) -> Result<(), Fetch> {
    let mut request = client.get(manifest.url.clone());
    if have > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let response = request.send().await?;
    let status = response.status();
    if have > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT {
        let starts_here = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with(&format!("bytes {have}-")));
        if !starts_here {
            return Err(Fetch::Restart);
        }
        let file = std::fs::OpenOptions::new().append(true).open(part)?;
        return stream(response, file, manifest, have, part, progress).await;
    }
    if status == reqwest::StatusCode::OK {
        // Everything is coming (no range asked, or the server ignored it): take it from the start.
        let file = std::fs::File::create(part)?;
        return stream(response, file, manifest, 0, part, progress).await;
    }
    if have > 0 {
        // 416 or anything else to a range request: the partial file cannot be continued.
        return Err(Fetch::Restart);
    }
    Err(Fetch::Failed(anyhow::anyhow!(
        "the setup file answered {status}"
    )))
}

fn content_range_matches(response: &reqwest::Response, start: u64, end: u64, total: u64) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == format!("bytes {start}-{end}/{total}"))
}

async fn read_range_body(
    mut response: reqwest::Response,
    expected_len: usize,
    total_size: u64,
    live_bytes: &std::sync::atomic::AtomicU64,
    progress: &dyn Fn(u64, u64),
) -> Result<Vec<u8>, anyhow::Error> {
    let mut buf = Vec::with_capacity(expected_len);
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len() + chunk.len() > expected_len {
                    live_bytes.fetch_sub(buf.len() as u64, AtomicOrdering::Relaxed);
                    anyhow::bail!("range chunk exceeded requested size");
                }
                buf.extend_from_slice(&chunk);
                let done = live_bytes
                    .fetch_add(chunk.len() as u64, AtomicOrdering::Relaxed)
                    + chunk.len() as u64;
                progress(done.min(total_size), total_size);
            }
            Ok(None) => break,
            Err(error) => {
                live_bytes.fetch_sub(buf.len() as u64, AtomicOrdering::Relaxed);
                return Err(error.into());
            }
        }
    }
    if buf.len() != expected_len {
        live_bytes.fetch_sub(buf.len() as u64, AtomicOrdering::Relaxed);
        anyhow::bail!(
            "range chunk truncated: got {} of {expected_len} bytes",
            buf.len()
        );
    }
    Ok(buf)
}

struct RangeFetch<'a> {
    client: &'a reqwest::Client,
    url: &'a Url,
    total_size: u64,
    live_bytes: &'a std::sync::atomic::AtomicU64,
    progress: &'a dyn Fn(u64, u64),
}

async fn fetch_range_chunk(
    ctx: &RangeFetch<'_>,
    idx: usize,
    start: u64,
    end: u64,
    initial_response: Option<reqwest::Response>,
) -> Result<(usize, Vec<u8>), Fetch> {
    let expected_len = (end - start + 1) as usize;
    let mut initial = initial_response;
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 0..CHUNK_RETRIES {
        let response = match initial.take() {
            Some(resp) => resp,
            None => match ctx
                .client
                .get(ctx.url.clone())
                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(error) => {
                    last_error = Some(error.into());
                    if attempt + 1 < CHUNK_RETRIES {
                        tokio::time::sleep(Duration::from_secs(attempt as u64 + 1)).await;
                    }
                    continue;
                }
            },
        };
        let status = response.status();
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                return Err(Fetch::Restart);
            }
            if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                last_error = Some(anyhow::anyhow!("range chunk answered {status}"));
                if attempt + 1 < CHUNK_RETRIES {
                    tokio::time::sleep(Duration::from_secs(attempt as u64 + 1)).await;
                }
                continue;
            }
            return Err(Fetch::Failed(anyhow::anyhow!(
                "the setup file answered {status}"
            )));
        }
        if !content_range_matches(&response, start, end, ctx.total_size) {
            return Err(Fetch::Restart);
        }
        match read_range_body(
            response,
            expected_len,
            ctx.total_size,
            ctx.live_bytes,
            ctx.progress,
        )
        .await
        {
            Ok(buf) => return Ok((idx, buf)),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < CHUNK_RETRIES {
                    tokio::time::sleep(Duration::from_secs(attempt as u64 + 1)).await;
                }
            }
        }
    }
    Err(Fetch::Failed(last_error.unwrap_or_else(|| {
        anyhow::anyhow!("failed to download setup chunk")
    })))
}

async fn fetch_parallel(
    client: &reqwest::Client,
    manifest: &Manifest,
    part: &Path,
    have: u64,
    progress: &dyn Fn(u64, u64),
) -> Result<(), Fetch> {
    use futures_util::stream::{FuturesUnordered, StreamExt};
    use std::collections::BTreeMap;
    use std::sync::atomic::AtomicU64;

    let mut ranges: Vec<(u64, u64)> = Vec::new();
    let mut offset = have;
    while offset < manifest.size {
        let end = (offset + PARALLEL_CHUNK_BYTES - 1).min(manifest.size - 1);
        ranges.push((offset, end));
        offset = end + 1;
    }
    let (first_start, first_end) = ranges[0];
    let first_resp = {
        let mut resp = None;
        let mut last_error: Option<anyhow::Error> = None;
        for attempt in 0..CHUNK_RETRIES {
            match client
                .get(manifest.url.clone())
                .header(
                    reqwest::header::RANGE,
                    format!("bytes={first_start}-{first_end}"),
                )
                .send()
                .await
            {
                Ok(r)
                    if r.status().is_server_error()
                        || r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS =>
                {
                    last_error = Some(anyhow::anyhow!("the setup file answered {}", r.status()));
                    if attempt + 1 < CHUNK_RETRIES {
                        tokio::time::sleep(Duration::from_secs(attempt as u64 + 1)).await;
                    }
                }
                Ok(r) => {
                    resp = Some(r);
                    break;
                }
                Err(error) => {
                    last_error = Some(error.into());
                    if attempt + 1 < CHUNK_RETRIES {
                        tokio::time::sleep(Duration::from_secs(attempt as u64 + 1)).await;
                    }
                }
            }
        }
        match resp {
            Some(r) => r,
            None => {
                return Err(Fetch::Failed(last_error.unwrap_or_else(|| {
                    anyhow::anyhow!("could not connect to download the setup file")
                })));
            }
        }
    };
    let status = first_resp.status();
    if status == reqwest::StatusCode::OK {
        // Server ignored Range: stream the already-open 200 response from byte 0 with zero wasted requests.
        let file = std::fs::File::create(part)?;
        return stream(first_resp, file, manifest, 0, part, progress).await;
    }
    if status != reqwest::StatusCode::PARTIAL_CONTENT {
        if have > 0 || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            return Err(Fetch::Restart);
        }
        return Err(Fetch::Failed(anyhow::anyhow!(
            "the setup file answered {status}"
        )));
    }
    if !content_range_matches(&first_resp, first_start, first_end, manifest.size) {
        return Err(Fetch::Restart);
    }

    let file = if have > 0 {
        std::fs::OpenOptions::new().append(true).open(part)?
    } else {
        std::fs::File::create(part)?
    };
    let mut writer = std::io::BufWriter::with_capacity(WRITE_BUFFER_BYTES, file);
    let live_bytes = AtomicU64::new(have);
    progress(have, manifest.size);
    let ctx = RangeFetch {
        client,
        url: &manifest.url,
        total_size: manifest.size,
        live_bytes: &live_bytes,
        progress,
    };

    let total_chunks = ranges.len();
    let mut in_flight = FuturesUnordered::new();
    in_flight.push(fetch_range_chunk(
        &ctx,
        0,
        first_start,
        first_end,
        Some(first_resp),
    ));
    let mut next_spawn = 1usize;
    while next_spawn < total_chunks && next_spawn < PARALLEL_STREAMS {
        let (start, end) = ranges[next_spawn];
        in_flight.push(fetch_range_chunk(&ctx, next_spawn, start, end, None));
        next_spawn += 1;
    }

    let mut next_write = 0usize;
    let mut ready: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    while let Some(outcome) = in_flight.next().await {
        let (idx, buf) = match outcome {
            Ok(pair) => pair,
            Err(err) => {
                // Flush every already-contiguous chunk so the next run resumes cleanly from disk.
                let _ = writer.flush();
                return Err(err);
            }
        };
        ready.insert(idx, buf);
        while let Some(data) = ready.remove(&next_write) {
            if let Err(error) = writer.write_all(&data) {
                let _ = writer.flush();
                return Err(error.into());
            }
            next_write += 1;
        }
        while next_spawn < total_chunks
            && next_spawn < next_write + PARALLEL_STREAMS
            && in_flight.len() < PARALLEL_STREAMS
        {
            let (start, end) = ranges[next_spawn];
            in_flight.push(fetch_range_chunk(&ctx, next_spawn, start, end, None));
            next_spawn += 1;
        }
    }
    writer.flush()?;
    progress(manifest.size, manifest.size);
    Ok(())
}

async fn stream(
    mut response: reqwest::Response,
    file: std::fs::File,
    manifest: &Manifest,
    mut have: u64,
    part: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<(), Fetch> {
    let mut writer = std::io::BufWriter::with_capacity(WRITE_BUFFER_BYTES, file);
    progress(have, manifest.size);
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                let _ = writer.flush();
                return Err(error.into());
            }
        };
        have += chunk.len() as u64;
        if have > manifest.size {
            drop(writer);
            let _ = std::fs::remove_file(part);
            return Err(Fetch::Failed(anyhow::anyhow!(
                "the setup file is larger than the feed says"
            )));
        }
        if let Err(error) = writer.write_all(&chunk) {
            let _ = writer.flush();
            return Err(error.into());
        }
        progress(have, manifest.size);
    }
    writer.flush()?;
    Ok(())
}

/// Removes everything in `dir` except `keep` (a finished file and its partial one) and the notes the launch reads
/// (`launch::is_note`).
fn sweep(dir: &Path, keep: &[PathBuf]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !keep.contains(&entry.path())
            && !launch::is_note(&entry.path())
            && entry.path().is_file()
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ---- applying ----

/// A verified setup file waiting to be run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub manifest: Manifest,
    pub path: PathBuf,
}

/// The installer's arguments for a silent update in place that starts the app again (`docs/installer.md`).
pub fn setup_args(install_dir: &Path) -> Vec<OsString> {
    vec![
        "--silent".into(),
        "--launch".into(),
        "--dir".into(),
        install_dir.as_os_str().to_owned(),
    ]
}

/// Runs the setup file, after checking it once more. Refused in a capture run. `run` starts the process; the tests
/// give it a recorder so nothing is ever executed.
pub fn apply_with(
    ready: &Ready,
    install_dir: &Path,
    capture: bool,
    run: impl FnOnce(&Path, &[OsString]) -> std::io::Result<()>,
) -> Result<()> {
    if capture {
        bail!("updates are never applied from a capture run");
    }
    verify_file(&ready.path, ready.manifest.size, &ready.manifest.sha256)?;
    run(&ready.path, &setup_args(install_dir)).context("could not start the setup file")
}

#[cfg(windows)]
fn spawn_detached_launch(
    path: &Path,
    args: &[OsString],
    hidden: bool,
    inactive: bool,
) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(path)
        .args(args)
        .env("CLOUDCORD_SETUP_SPLASH", if hidden { "0" } else { "1" })
        .env("CLOUDCORD_SETUP_INACTIVE", if inactive { "1" } else { "0" })
        .creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

#[cfg(not(windows))]
fn spawn_detached_launch(
    path: &Path,
    args: &[OsString],
    _hidden: bool,
    _inactive: bool,
) -> std::io::Result<()> {
    std::process::Command::new(path)
        .args(args)
        .spawn()
        .map(drop)
}

fn spawn_detached(path: &Path, args: &[OsString]) -> std::io::Result<()> {
    spawn_detached_launch(path, args, false, false)
}

/// Checks whether `cloudcord-setup` is already installing into the current executable's folder.
/// If so, brings its live progress splash to the foreground and returns `true` so this second launch
/// does not fight the installer for file locks or get silently closed mid-update.
pub fn wake_running_setup_for_current_exe() -> bool {
    if crate::storage::is_capture_run() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(install_dir) = installed_dir(&exe) else {
        return false;
    };
    wake_running_setup(&install_dir)
}

#[cfg(windows)]
pub fn wake_running_setup(install_dir: &Path) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        EVENT_MODIFY_STATE, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent,
    };
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    use windows::core::HSTRING;

    let canonical = install_dir
        .canonicalize()
        .unwrap_or_else(|_| install_dir.to_path_buf());
    let (active_name, show_name) = dc_release::setup_event_names(&canonical);
    let active_h = unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            &HSTRING::from(active_name.as_str()),
        )
    };
    let Ok(handle) = active_h else {
        return false;
    };
    unsafe {
        let _ = CloseHandle(handle);
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if let Ok(show) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(show_name.as_str()))
        {
            let _ = SetEvent(show);
            let _ = CloseHandle(show);
        }
    }
    // Re-check briefly in case the installer exited right as we probed; never exit into nothing.
    std::thread::sleep(Duration::from_millis(120));
    match unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            &HSTRING::from(active_name.as_str()),
        )
    } {
        Ok(still) => {
            unsafe {
                let _ = CloseHandle(still);
            }
            true
        }
        Err(_) => false,
    }
}

#[cfg(not(windows))]
pub fn wake_running_setup(_install_dir: &Path) -> bool {
    false
}

/// The folder of the running exe when it is a cloudcord install (the installer's record is beside it). Updates apply
/// to installs only: a portable folder or a development build is never replaced.
pub fn installed_dir(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    dir.join("install.manifest")
        .is_file()
        .then(|| dir.to_owned())
}

// ---- state shared with the window ----

/// What the title bar button shows. `NotAvailable` also covers checking and errors: the official client shows
/// nothing for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    NotAvailable,
    /// `UPDATE_AVAILABLE`: the download runs; the button is shown and disabled, "Downloading Update".
    Downloading {
        version: String,
    },
    /// `UPDATE_DOWNLOADED`: "Update Ready!", the button is live.
    Ready {
        version: String,
    },
}

impl State {
    /// Whether a check may start: not while a download runs. A ready update still allows one, which can only replace
    /// it with something newer.
    pub fn allows_check(&self) -> bool {
        !matches!(self, Self::Downloading { .. })
    }
}

/// What the Updates settings page shows beyond the title bar's states, which the official client keeps silent about:
/// a check running, its failure, the download's progress, the last check's time and what the feed offered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub checking: bool,
    /// Seconds since 1970 of the last check that finished.
    pub last_checked: Option<u64>,
    /// The last check's failure, in words, until the next check succeeds.
    pub error: Option<String>,
    /// Bytes downloaded of the total.
    pub progress: Option<(u64, u64)>,
    /// This copy was not started from an install, so nothing here could apply an update.
    pub not_installed: bool,
}

static STATUS: Mutex<Status> = Mutex::new(Status {
    checking: false,
    last_checked: None,
    error: None,
    progress: None,
    not_installed: false,
});

pub fn status() -> Status {
    STATUS
        .lock()
        .map_or_else(|_| Status::default(), |status| status.clone())
}

fn set_status(change: impl FnOnce(&mut Status)) {
    let changed = STATUS.lock().is_ok_and(|mut status| {
        let before = status.clone();
        change(&mut status);
        *status != before
    });
    if changed {
        notify_window();
    }
}

fn notify_window() {
    if let Ok(sender) = SENDER.lock()
        && let Some(sender) = sender.as_ref()
    {
        let _ = sender.send(Update::Updater);
    }
}

static STATE: Mutex<State> = Mutex::new(State::NotAvailable);
static READY: Mutex<Option<Ready>> = Mutex::new(None);
static SENDER: Mutex<Option<UnboundedSender<Update>>> = Mutex::new(None);

#[derive(Default)]
struct CheckRequests {
    busy: AtomicBool,
    recheck: AtomicBool,
    wake: tokio::sync::Notify,
}

impl CheckRequests {
    fn begin(&self) -> bool {
        let acquired = self
            .busy
            .compare_exchange(false, true, AtomicOrdering::AcqRel, AtomicOrdering::Acquire)
            .is_ok();
        if acquired {
            self.recheck.store(false, AtomicOrdering::Release);
        }
        acquired
    }

    fn finish(&self) {
        self.busy.store(false, AtomicOrdering::Release);
    }

    fn take_recheck(&self) -> bool {
        self.recheck.swap(false, AtomicOrdering::AcqRel)
    }

    fn request(&self, capture: bool, idle: bool) -> bool {
        // Desktop checkForUpdatesWithUpdater ignores another request while checking or downloading; with an update
        // ready it takes one only with `allowMultipleUpdates`, which a staged update here always has.
        if capture || !idle || !self.begin() {
            return false;
        }
        self.wake.notify_one();
        true
    }

    /// Like [`Self::request`], but queues one immediate follow-up check if a check is already running (used when the
    /// channel changes mid-check so the worker does not sleep an hour before checking the new channel).
    fn request_or_recheck(&self, capture: bool, idle: bool) -> bool {
        if capture || !idle {
            return false;
        }
        if self.begin() {
            self.wake.notify_one();
            true
        } else {
            self.recheck.store(true, AtomicOrdering::Release);
            false
        }
    }
}

static CHECK_REQUESTS: LazyLock<CheckRequests> = LazyLock::new(CheckRequests::default);

/// The tray's manual check wakes the existing worker; it never starts a second download.
pub fn request_check() -> bool {
    let capture = crate::storage::is_capture_run();
    if capture {
        tracing::info!("update check (capture no-op)");
    }
    CHECK_REQUESTS.request(capture, state().allows_check())
}

pub fn state() -> State {
    STATE
        .lock()
        .map_or(State::NotAvailable, |state| state.clone())
}

fn set_state(state: State) {
    if let Ok(mut current) = STATE.lock() {
        if *current == state {
            return;
        }
        *current = state;
    }
    notify_window();
}

/// The feed address in force: the environment, then the `update.feed` storage key, then the channel's feed.
pub fn configured_feed() -> Result<Url> {
    let text = std::env::var("CLOUDCORD_UPDATE_FEED")
        .ok()
        .or_else(|| {
            crate::storage::get("update.feed").and_then(|value| value.as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| channel().feed(repository()));
    Policy::STRICT.feed_url(&text)
}

/// The title bar button was clicked while "Update Ready!" showed: starts the verified setup file. The caller quits
/// the app afterwards; the setup waits for it to close and starts the new one (`--launch`).
pub fn quit_and_install() -> Result<()> {
    let ready = READY
        .lock()
        .ok()
        .and_then(|ready| ready.clone())
        .context("no update is ready")?;
    #[cfg(target_os = "linux")]
    if let Some(target) = appimage_path() {
        return replace_appimage(
            &ready,
            &target,
            crate::storage::is_capture_run(),
            relaunch_when_closed,
        );
    }
    let exe = std::env::current_exe()?;
    let dir = installed_dir(&exe).context("this copy of cloudcord is not installed")?;
    apply_with(
        &ready,
        &dir,
        crate::storage::is_capture_run(),
        spawn_detached,
    )
}

/// Starts the background updater, once, and lets it reach the window of the current session. Does nothing in a
/// capture run.
pub fn attach(sender: UnboundedSender<Update>) {
    if crate::storage::is_capture_run() {
        return;
    }
    // The releases carry a Windows setup and a Linux AppImage: elsewhere the app is updated by replacing its archive or
    // package, and nothing is checked or downloaded.
    if !cfg!(any(windows, target_os = "linux")) {
        let _ = sender;
        set_status(|status| status.not_installed = true);
        return;
    }
    if let Ok(mut slot) = SENDER.lock() {
        *slot = Some(sender);
    }
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("updater".into())
            .spawn(|| {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async {
                    let mut requested = false;
                    loop {
                        if requested || CHECK_REQUESTS.begin() {
                            set_status(|status| status.checking = true);
                            let outcome = cycle().await;
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |elapsed| elapsed.as_secs());
                            let error = outcome.as_ref().err().map(|error| format!("{error:#}"));
                            if let Some(error) = &error {
                                // The official client shows nothing for an update error; the Updates page does. A
                                // staged setup stays ready: only a failed download falls back.
                                tracing::debug!(%error, "update check failed");
                                if matches!(state(), State::Downloading { .. }) {
                                    set_state(State::NotAvailable);
                                }
                            }
                            set_status(|status| {
                                status.checking = false;
                                status.last_checked = Some(now);
                                status.error = error;
                                status.progress = None;
                            });
                            CHECK_REQUESTS.finish();
                            if CHECK_REQUESTS.take_recheck() {
                                requested = false;
                                continue;
                            }
                        }
                        let has_staged = READY.lock().ok().is_some_and(|ready| ready.is_some());
                        let sleep_for = next_check_interval(channel(), has_staged);
                        requested = tokio::select! {
                            _ = tokio::time::sleep(sleep_for) => false,
                            _ = CHECK_REQUESTS.wake.notified() => true,
                        };
                    }
                });
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "the updater thread did not start");
        }
    });
}

/// One check, and the download when something newer is offered. With a setup staged, only a version newer than it is
/// offered; it replaces the staged one once verified.
async fn cycle() -> Result<()> {
    let target = updatable();
    set_status(|status| status.not_installed = target.is_none());
    let Some((kind, running)) = target else {
        // Not an install or an AppImage: nothing here could apply an update.
        return Ok(());
    };
    let dir = crate::storage::data_dir()
        .context("no data folder")?
        .join("update");
    let feed = configured_feed()?;
    let client = build_client(&feed, Policy::STRICT)?;
    let current = current_version();
    let channel = channel();
    let staged = READY.lock().ok().and_then(|ready| ready.clone());
    let source = Source {
        client: &client,
        feed: &feed,
        policy: Policy::STRICT,
        public_key: &crate::release_key::PUBLIC_KEY,
        dir: &dir,
        kind,
        running: running.as_deref(),
    };
    let found = refresh(
        &source,
        &current,
        channel,
        staged.as_ref(),
        &|_| false,
        &|manifest| {
            // A staged setup keeps the "ready" state, and with it the button, while its successor downloads.
            if staged.is_none() {
                set_state(State::Downloading {
                    version: manifest.version.to_string(),
                });
            }
        },
        &report_progress,
    )
    .await?;
    let Some(ready) = found else {
        return Ok(());
    };
    if self::channel() != channel {
        // The channel changed during the download: this setup belongs to the one left.
        let _ = std::fs::remove_file(&ready.path);
        return Ok(());
    }
    if kind == Asset::Setup {
        launch::record_staged(&dir, &ready, channel);
    }
    let version = install_staged(&READY, &dir, ready);
    set_state(State::Ready { version });
    Ok(())
}

/// Shows a download's progress on the Updates page. A step per percent is enough for the page; every chunk would wake
/// the window thousands of times.
fn report_progress(done: u64, total: u64) {
    let percent = |bytes: u64| bytes.saturating_mul(100) / total.max(1);
    let step = status().progress.map(|(before, _)| percent(before));
    if step != Some(percent(done)) || done == total {
        set_status(|status| status.progress = Some((done, total)));
    }
}

/// What this copy updates from, and for an AppImage the running file: a Windows install takes the setup, a Linux
/// AppImage the release's AppImage. Anything else is not updated here.
fn updatable() -> Option<(Asset, Option<PathBuf>)> {
    #[cfg(target_os = "linux")]
    {
        appimage_path().map(|path| (Asset::AppImage, Some(path)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let exe = std::env::current_exe().ok()?;
        installed_dir(&exe).map(|_| (Asset::Setup, None))
    }
}

/// Swaps `ready` into `slot` before sweeping old staged files from `dir`, so `quit_and_install` never reads a
/// deleted setup path while a replacement is being committed.
fn install_staged(slot: &Mutex<Option<Ready>>, dir: &Path, ready: Ready) -> String {
    let keep = ready.path.clone();
    let version = ready.manifest.version.to_string();
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(ready);
    }
    sweep(dir, std::slice::from_ref(&keep));
    version
}

/// Where a check looks and where its download goes.
struct Source<'a> {
    client: &'a reqwest::Client,
    feed: &'a Url,
    policy: Policy,
    public_key: &'a [u8; 32],
    dir: &'a Path,
    kind: Asset,
    /// The running AppImage, whose blocks an AppImage update reuses.
    running: Option<&'a Path>,
}

/// What a check accepts: with a setup staged only a version newer than it, otherwise the channel's rule ([`is_offer`]).
fn offer_rule(
    current: &Version,
    channel: Channel,
    staged: Option<&Version>,
    offered: &Version,
) -> bool {
    match staged {
        Some(staged) => is_update(staged, offered),
        None => is_offer(current, offered, channel),
    }
}

/// Checks the feed and, for an acceptable version that `refuse` does not turn down, downloads and verifies it
/// ([`fetch_verified`]). `begin` runs just before the download. The staged setup is deleted only after its successor is complete and verified; until then
/// it stays, so a failed or interrupted download never costs the update already waiting. Everything else in the
/// folder is removed. `None` means nothing newer was offered.
async fn refresh(
    source: &Source<'_>,
    current: &Version,
    channel: Channel,
    staged: Option<&Ready>,
    refuse: &(dyn Fn(&Version) -> bool + Sync),
    begin: &dyn Fn(&Manifest),
    progress: &dyn Fn(u64, u64),
) -> Result<Option<Ready>> {
    let staged_version = staged.map(|ready| &ready.manifest.version);
    let accept = |offered: &Version| {
        offer_rule(current, channel, staged_version, offered) && !refuse(offered)
    };
    let found = check_offer(source.client, source.feed, source.policy, source.kind, &accept).await?;
    tracing::debug!(
        channel = channel.key(),
        current = %current,
        staged = %staged_version.map_or_else(|| "none".to_owned(), ToString::to_string),
        offered = %match &found {
            Check::Available(manifest) => manifest.version.to_string(),
            Check::NoUpdate => "nothing newer".to_owned(),
        },
        "update check"
    );
    let found = match found {
        // The stable channel takes releases only, whatever the address answers.
        Check::Available(manifest) if channel == Channel::Stable && manifest.prerelease => {
            Check::NoUpdate
        }
        found => found,
    };
    let mut keep: Vec<PathBuf> = staged.map(|ready| ready.path.clone()).into_iter().collect();
    let Check::Available(manifest) = found else {
        sweep(source.dir, &keep);
        return Ok(None);
    };
    let manifest = *manifest;
    let wanted = match source.kind {
        Asset::Setup => source.dir.join(final_name(&manifest.version)),
        Asset::AppImage => source.dir.join(&manifest.name),
    };
    keep.extend([
        wanted.clone(),
        wanted.with_extension("exe.part"),
        PathBuf::from(format!("{}.zsync-tmp", wanted.display())),
    ]);
    sweep(source.dir, &keep);
    begin(&manifest);
    let path = match (source.kind, source.running) {
        #[cfg(target_os = "linux")]
        (Asset::AppImage, Some(running)) => {
            fetch_appimage(
                source.client,
                &manifest,
                source.dir,
                source.public_key,
                running,
                progress,
            )
            .await?
        }
        #[cfg(target_os = "linux")]
        (Asset::AppImage, None) => bail!("no running AppImage to update"),
        #[cfg(not(target_os = "linux"))]
        (Asset::AppImage, _) => bail!("AppImage updates are supported on Linux only"),
        (Asset::Setup, _) => {
            fetch_verified(
                source.client,
                &manifest,
                source.dir,
                source.public_key,
                progress,
            )
            .await?
        }
    };
    // Keep the prior staged setup on disk until the caller swaps READY in `install_staged`.
    Ok(Some(Ready { manifest, path }))
}

/// [`download`], then [`verify_signed`] against `public_key`: the setup the app may run. The digest came from the same
/// answer as the address; the signature did not. A setup whose signed manifest does not name this version and these
/// bytes is deleted and never run.
pub async fn fetch_verified(
    client: &reqwest::Client,
    manifest: &Manifest,
    dir: &Path,
    public_key: &[u8; 32],
    progress: &dyn Fn(u64, u64),
) -> Result<PathBuf> {
    let path = download(client, manifest, dir, progress).await?;
    if let Err(error) = verify_signed(&path, &manifest.version, public_key) {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// Checks the update manifest a setup carries after its payload (`dc_release`), written and signed by
/// `cargo xtask package` with the release key: the Ed25519 signature against `public_key`, then that the manifest
/// names `version` and the SHA-256 and size of the bytes before it. An Authenticode signature after the manifest is
/// left out, and the two header fields it rewrites are read as zeros (`dc_release::authenticode`), so the same
/// manifest verifies before and after the setup is signed. As P.T.'s updater does, the release itself carries
/// no file of ours; a release swapped for another build, or one an outsider uploads, fails here.
pub fn verify_signed(path: &Path, version: &Version, public_key: &[u8; 32]) -> Result<()> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let file = std::fs::read(path).context("could not read the downloaded file")?;
    let (body, manifest, signature) =
        dc_release::split_signed(&file).context("the setup carries no signed update manifest")?;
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
    if dc_release::authenticode::digest(body) != sha256 {
        bail!("the setup does not match its signed manifest");
    }
    Ok(())
}

// ---- the AppImage ----

/// The running AppImage (`$APPIMAGE`, which the AppImage runtime sets), when it is a file.
#[cfg(target_os = "linux")]
pub fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// A zsync control file or an update manifest larger than this is not read (a 150 MB AppImage's is about 250 KB).
#[cfg(target_os = "linux")]
const MAX_SIDECAR_BYTES: usize = 16 << 20;

#[cfg(target_os = "linux")]
async fn fetch_small(client: &reqwest::Client, url: &Url) -> Result<Vec<u8>> {
    let response = client.get(url.clone()).send().await?;
    if !response.status().is_success() {
        bail!("{} answered {}", url.path(), response.status());
    }
    read_limited(response, MAX_SIDECAR_BYTES).await
}

/// Checks an AppImage's update manifest (`cargo xtask package-linux --appimage`): the Ed25519 signature over the
/// manifest against `public_key`, then that it names the release's version, the AppImage's name and size, and the
/// SHA-256 GitHub reports for it. Returns that SHA-256, which the assembled file must have.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn verify_appimage_manifest(
    signed: &[u8],
    release: &Manifest,
    public_key: &[u8; 32],
) -> Result<[u8; 32]> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let outer: serde_json::Value =
        serde_json::from_slice(signed).context("the AppImage's update manifest is not valid")?;
    let manifest = outer["manifest"]
        .as_str()
        .context("the AppImage's update manifest holds no manifest")?;
    let signature = outer["signature"].as_str().unwrap_or_default().trim();
    if signature.len() != 128 || !signature.is_ascii() {
        bail!("the AppImage's update manifest is not signed");
    }
    let mut bytes = [0u8; 64];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&signature[index * 2..index * 2 + 2], 16)
            .context("the AppImage's signature is not hex")?;
    }
    let key = VerifyingKey::from_bytes(public_key).context("the release key is not valid")?;
    key.verify(manifest.as_bytes(), &Signature::from_bytes(&bytes))
        .map_err(|_| anyhow::anyhow!("the AppImage's update manifest is not signed with the release key"))?;
    let manifest: serde_json::Value =
        serde_json::from_str(manifest).context("the signed update manifest is not valid")?;
    if manifest["format"].as_u64() != Some(1) {
        bail!("the signed update manifest has an unknown format");
    }
    let named = manifest["version"]
        .as_str()
        .and_then(|text| Version::parse(text).ok())
        .context("the signed update manifest names no version")?;
    if named != release.version {
        bail!("the AppImage is version {named}, not the {} the release names", release.version);
    }
    let package = &manifest["package"];
    if package["name"].as_str() != Some(release.name.as_str()) {
        bail!("the signed update manifest names another AppImage");
    }
    if package["size"].as_u64() != Some(release.size) {
        bail!("the AppImage is not the size its signed manifest names");
    }
    let sha256 = decode_hash(package["sha256"].as_str().unwrap_or_default())?;
    if sha256 != release.sha256 {
        bail!("the AppImage does not match its signed manifest");
    }
    Ok(sha256)
}

/// Downloads the release's AppImage into `dir`: its signed manifest is checked first ([`verify_appimage_manifest`]),
/// then the blocks of `running` are reused and only the others fetched by range (zsync), each checked against the
/// control file, and the whole against the control file's SHA-1 and the manifest's SHA-256. A file that fails is
/// deleted. A finished one left by an earlier run is reused when it verifies.
#[cfg(target_os = "linux")]
pub async fn fetch_appimage(
    client: &reqwest::Client,
    manifest: &Manifest,
    dir: &Path,
    public_key: &[u8; 32],
    running: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<PathBuf> {
    let assets = manifest
        .appimage
        .as_ref()
        .context("the release has no AppImage update files")?;
    std::fs::create_dir_all(dir)?;
    let signed = fetch_small(client, &assets.manifest).await?;
    let sha256 = verify_appimage_manifest(&signed, manifest, public_key)?;
    let done = dir.join(&manifest.name);
    if done.exists() {
        if verify_file(&done, manifest.size, &sha256).is_ok() {
            return Ok(done);
        }
        let _ = std::fs::remove_file(&done);
    }
    let control = zsync_rs::ControlFile::parse(&fetch_small(client, &assets.zsync).await?[..])
        .map_err(|error| anyhow::anyhow!("the AppImage's control file is not valid: {error}"))?;
    if control.length != manifest.size {
        bail!("the AppImage's control file is for another size");
    }
    // Relative block addresses resolve against the control file's folder, the release's downloads.
    let base = assets.zsync.join(".")?.to_string();
    let agent = ureq::Agent::config_builder()
        .https_only(!base.starts_with("http://127.0.0.1"))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build()
        .new_agent();
    let mut assembly = zsync_rs::ZsyncAssembly::with_client(
        control,
        &done,
        Some(&base),
        zsync_rs::HttpClient::with_agent(agent),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    let total = manifest.size;
    // The assembly reports from inside its own calls; the page reads the bytes it has after each.
    let have = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counter = have.clone();
    assembly.set_progress_callback(move |done, _| counter.store(done, AtomicOrdering::Relaxed));
    let assembled = (|| -> Result<()> {
        assembly
            .submit_source_file(running)
            .map_err(|error| anyhow::anyhow!("reading the running AppImage: {error}"))?;
        progress(assembly.progress().0, total);
        while assembly
            .download_missing_blocks()
            .map_err(|error| anyhow::anyhow!("downloading the AppImage: {error}"))?
            > 0
        {
            progress(have.load(AtomicOrdering::Relaxed), total);
        }
        if !assembly.is_complete() {
            bail!("the AppImage's blocks did not all arrive");
        }
        assembly
            .complete()
            .map_err(|error| anyhow::anyhow!("finishing the AppImage: {error}"))
    })();
    if let Err(error) = assembled {
        let _ = std::fs::remove_file(PathBuf::from(format!("{}.zsync-tmp", done.display())));
        return Err(error);
    }
    progress(total, total);
    if let Err(error) = verify_file(&done, manifest.size, &sha256) {
        let _ = std::fs::remove_file(&done);
        return Err(error);
    }
    Ok(done)
}

/// Puts the verified AppImage in place of `target`, after checking it once more: copied beside it, made executable
/// and renamed over it, so `target` is always a whole AppImage. The running copy keeps reading the old file, which
/// stays until it quits. Then `relaunch` starts `target` again once this process is gone. Refused in a capture run.
#[cfg(target_os = "linux")]
pub fn replace_appimage(
    ready: &Ready,
    target: &Path,
    capture: bool,
    relaunch: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if capture {
        bail!("updates are never applied from a capture run");
    }
    verify_file(&ready.path, ready.manifest.size, &ready.manifest.sha256)?;
    let name = target
        .file_name()
        .context("the AppImage has no file name")?
        .to_string_lossy();
    let beside = target.with_file_name(format!(".{name}.update"));
    let placed = (|| -> std::io::Result<()> {
        std::fs::copy(&ready.path, &beside)?;
        std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o755))?;
        std::fs::File::open(&beside)?.sync_all()?;
        std::fs::rename(&beside, target)
    })();
    if let Err(error) = placed {
        let _ = std::fs::remove_file(&beside);
        return Err(error).context("could not replace the AppImage");
    }
    let _ = std::fs::remove_file(&ready.path);
    relaunch(target).context("could not start the updated AppImage")
}

/// Starts `appimage` once this process has quit, as the Windows setup's `--launch` does: cloudcord runs one copy at a
/// time, so the new one must not start while this one still holds the claim.
#[cfg(target_os = "linux")]
fn relaunch_when_closed(appimage: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$2\"",
            "sh",
        ])
        .arg(std::process::id().to_string())
        .arg(appimage)
        .stdin(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

pub mod launch;

#[cfg(test)]
mod tests;
