use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

#[test]
fn manual_checks_wake_once_and_do_not_queue_behind_an_active_check() {
    use std::future::Future;
    use std::task::{Context as TaskContext, Poll, Waker};

    let requests = CheckRequests::default();
    let mut cx = TaskContext::from_waker(Waker::noop());
    assert!(requests.request(false, true));
    assert!(!requests.request(false, true));
    let mut notified = Box::pin(requests.wake.notified());
    assert_eq!(notified.as_mut().poll(&mut cx), Poll::Ready(()));
    requests.finish();

    assert!(requests.begin());
    assert!(!requests.request(false, true));
    requests.finish();
    let mut notified = Box::pin(requests.wake.notified());
    assert_eq!(notified.as_mut().poll(&mut cx), Poll::Pending);
    assert!(requests.request(false, true));
    assert_eq!(notified.as_mut().poll(&mut cx), Poll::Ready(()));
    requests.finish();
}

#[test]
fn capture_and_non_idle_states_never_wake_the_update_worker() {
    use std::future::Future;
    use std::task::{Context as TaskContext, Poll, Waker};

    let requests = CheckRequests::default();
    assert!(!requests.request(true, true));
    assert!(!requests.request(false, false));
    let mut notified = Box::pin(requests.wake.notified());
    assert_eq!(
        notified
            .as_mut()
            .poll(&mut TaskContext::from_waker(Waker::noop())),
        Poll::Pending
    );
    assert!(requests.begin());
    requests.finish();
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A release as GitHub's REST API answers it: the version as its tag, the setup as its one asset with the digest GitHub
/// computes on upload.
fn release_json(version: &str, url: &str, size: &str, hash: &str) -> String {
    format!(
        r#"{{"tag_name":"v{version}","name":"{version}","draft":false,"prerelease":false,"assets":[{{"name":"notes.txt","browser_download_url":"https://example.com/n","size":1,"digest":"sha256:{hash}"}},{{"name":"cloudcord-setup.exe","browser_download_url":"{url}","size":{size},"digest":"sha256:{hash}"}}]}}"#
    )
}

fn feed_json(version: &str, url: &str, data: &[u8]) -> String {
    release_json(version, url, &data.len().to_string(), &hex(&digest(data)))
}

/// A scratch folder, deleted when dropped.
struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gc-updater-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- versions ----

#[test]
fn versions_compare_as_semantic_versions() {
    assert!(version("0.1.0") > version("0.0.9"));
    assert!(version("1.0.0") > version("0.99.99"));
    assert!(version("0.10.0") > version("0.9.0"));
    assert!(version("1.0.0") > version("1.0.0-rc.1"));
    assert!(version("1.0.0-rc.2") > version("1.0.0-rc.1"));
    assert!(version("1.0.0-rc.10") > version("1.0.0-rc.9"));
    assert!(version("1.0.0-rc.1") > version("1.0.0-alpha"));
    assert_eq!(version("v1.2.3"), version("1.2.3"));
    assert_eq!(version("1.2.3").to_string(), "1.2.3");
    assert_eq!(version("1.2.3-beta.1").to_string(), "1.2.3-beta.1");
}

#[test]
fn malformed_versions_are_rejected() {
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "a.b.c",
        "1.2.x",
        "1.2.3-",
        "1.2.3-a..b",
        "-1.2.3",
        "1.2.3-é",
    ] {
        assert!(Version::parse(bad).is_err(), "{bad:?} should not parse");
    }
}

#[test]
fn only_a_newer_version_is_an_update_and_a_downgrade_is_refused() {
    let current = version("0.2.0");
    assert!(is_update(&current, &version("0.2.1")));
    assert!(!is_update(&current, &version("0.2.0")));
    assert!(!is_update(&current, &version("0.1.9")));
    assert!(!is_update(&current, &version("0.2.0-rc.1")));
}

#[test]
fn this_build_has_a_version_and_the_default_feed_names_the_repository() {
    let _ = current_version();
    assert_eq!(
        Channel::Stable.feed(env!("CARGO_PKG_REPOSITORY")),
        DEFAULT_FEED
    );
    assert!(Policy::STRICT.feed_url(DEFAULT_FEED).is_ok());
}

// ---- policy ----

#[test]
fn the_feed_address_must_be_https_with_a_host_and_no_credentials() {
    let strict = Policy::STRICT;
    assert!(strict.feed_url("https://example.com/update.json").is_ok());
    assert!(strict.feed_url("http://example.com/update.json").is_err());
    assert!(strict.feed_url("http://127.0.0.1:9/update.json").is_err());
    assert!(strict.feed_url("file:///C:/update.json").is_err());
    assert!(strict.feed_url("ftp://example.com/update.json").is_err());
    assert!(strict.feed_url("not a url").is_err());
    assert!(
        strict
            .feed_url("https://user:pw@example.com/update.json")
            .is_err()
    );
    let loopback = Policy::loopback_for_tests();
    assert!(loopback.feed_url("http://127.0.0.1:9/update.json").is_ok());
    assert!(loopback.feed_url("http://example.com/update.json").is_err());
}

#[test]
fn redirects_stay_on_the_feed_host_and_github_may_use_its_download_host() {
    let strict = Policy::STRICT;
    let feed = Url::parse("https://example.com/a/update.json").unwrap();
    let go = |from: &Url, to: &str| redirect_allowed(from, &Url::parse(to).unwrap(), strict);
    assert!(go(&feed, "https://example.com/b/setup.exe"));
    assert!(go(&feed, "https://EXAMPLE.com/b/setup.exe"));
    assert!(!go(&feed, "https://evil.example.org/setup.exe"));
    assert!(!go(&feed, "https://example.com.evil.org/setup.exe"));
    assert!(!go(&feed, "http://example.com/setup.exe"));
    assert!(!go(&feed, "https://objects.githubusercontent.com/x"));
    let github = Url::parse(DEFAULT_FEED).unwrap();
    assert!(go(
        &github,
        "https://github.com/LoreanXavier/cloudcord/releases/download/v1/cloudcord-setup.exe"
    ));
    assert!(go(
        &github,
        "https://release-assets.githubusercontent.com/x"
    ));
    assert!(!go(&github, "https://githubusercontent.com.evil.org/x"));
    assert!(!go(&github, "https://example.com/x"));
}

// ---- the feed ----

fn feed() -> Url {
    Url::parse("https://example.com/releases/latest/download/update.json").unwrap()
}

#[test]
fn a_good_feed_parses_and_a_relative_setup_address_resolves_against_the_feed() {
    let data = b"setup bytes";
    let json = feed_json("0.3.0", "cloudcord-setup.exe", data);
    let manifest = Manifest::parse(json.as_bytes(), &feed(), Policy::STRICT).unwrap();
    assert_eq!(manifest.version, version("0.3.0"));
    assert_eq!(
        manifest.url.as_str(),
        "https://example.com/releases/latest/download/cloudcord-setup.exe"
    );
    assert_eq!(manifest.size, data.len() as u64);
    assert_eq!(manifest.sha256, digest(data));
    let absolute = feed_json("0.3.0", "https://example.com/dl/setup.exe", data);
    assert!(Manifest::parse(absolute.as_bytes(), &feed(), Policy::STRICT).is_ok());
}

#[test]
fn bad_feeds_are_rejected() {
    let good_hash = hex(&digest(b"x"));
    let parse = |json: &str| Manifest::parse(json.as_bytes(), &feed(), Policy::STRICT);
    let with = release_json;
    assert!(parse(&with("1.0.0", "setup.exe", "10", &good_hash)).is_ok());
    // Not JSON, wrong shapes, missing fields (the digest is mandatory), a draft, no setup asset.
    assert!(parse("").is_err());
    assert!(parse("not json").is_err());
    assert!(parse("[]").is_err());
    let asset = |fields: &str| {
        format!(r#"{{"tag_name":"v1.0.0","assets":[{{"name":"cloudcord-setup.exe",{fields}}}]}}"#)
    };
    assert!(parse(&asset(r#""browser_download_url":"setup.exe","size":10"#)).is_err());
    assert!(
        parse(&asset(
            r#""browser_download_url":"setup.exe","digest":"sha256:00""#
        ))
        .is_err()
    );
    assert!(
        parse(&asset(&format!(
            r#""browser_download_url":"setup.exe","size":10,"digest":"md5:{good_hash}""#
        )))
        .is_err()
    );
    assert!(
        parse(
            &with("1.0.0", "setup.exe", "10", &good_hash)
                .replace("\"draft\":false", "\"draft\":true")
        )
        .is_err()
    );
    assert!(
        parse(
            &with("1.0.0", "setup.exe", "10", &good_hash)
                .replace("cloudcord-setup.exe", "other.exe")
        )
        .is_err()
    );
    // The rolling nightly tag carries its version in the release's name.
    let nightly = with("0.0.0-nightly.202611171830", "setup.exe", "10", &good_hash)
        .replace(
            "\"tag_name\":\"v0.0.0-nightly.202611171830\"",
            "\"tag_name\":\"nightly\"",
        )
        .replace("\"prerelease\":false", "\"prerelease\":true");
    let manifest = parse(&nightly).unwrap();
    assert_eq!(manifest.version, version("0.0.0-nightly.202611171830"));
    assert!(manifest.prerelease);
    // Bad versions, sizes and hashes.
    assert!(parse(&with("one", "setup.exe", "10", &good_hash)).is_err());
    assert!(parse(&with("1.0.0", "setup.exe", "0", &good_hash)).is_err());
    assert!(parse(&with("1.0.0", "setup.exe", "-5", &good_hash)).is_err());
    assert!(parse(&with("1.0.0", "setup.exe", "99999999999", &good_hash)).is_err());
    assert!(parse(&with("1.0.0", "setup.exe", "10", "abc")).is_err());
    assert!(parse(&with("1.0.0", "setup.exe", "10", &"g".repeat(64))).is_err());
    assert!(parse(&with("1.0.0", "setup.exe", "10", "")).is_err());
    // The setup file must be https and on the feed's host.
    assert!(
        parse(&with(
            "1.0.0",
            "http://example.com/setup.exe",
            "10",
            &good_hash
        ))
        .is_err()
    );
    assert!(
        parse(&with(
            "1.0.0",
            "https://other.example.org/setup.exe",
            "10",
            &good_hash
        ))
        .is_err()
    );
    assert!(
        parse(&with(
            "1.0.0",
            "https://example.com:8443/setup.exe",
            "10",
            &good_hash
        ))
        .is_err()
    );
    assert!(
        parse(&with(
            "1.0.0",
            "https://u:p@example.com/setup.exe",
            "10",
            &good_hash
        ))
        .is_err()
    );
    assert!(parse(&with("1.0.0", "file:///C:/setup.exe", "10", &good_hash)).is_err());
    assert!(
        parse(&with(
            "1.0.0",
            "//other.example.org/setup.exe",
            "10",
            &good_hash
        ))
        .is_err()
    );
}

// ---- the file ----

#[test]
fn verification_accepts_the_right_file_and_refuses_a_wrong_size_or_hash() {
    let dir = Scratch::new("verify");
    let path = dir.0.join("setup.exe");
    std::fs::write(&path, b"the real setup").unwrap();
    let hash = digest(b"the real setup");
    assert!(verify_file(&path, 14, &hash).is_ok());
    assert!(verify_file(&path, 13, &hash).is_err());
    assert!(verify_file(&path, 14, &digest(b"another file")).is_err());
    assert!(verify_file(&dir.0.join("missing.exe"), 14, &hash).is_err());
    // Same size, one byte changed.
    std::fs::write(&path, b"the real setuq").unwrap();
    assert!(verify_file(&path, 14, &hash).is_err());
}

// ---- applying ----

fn ready_in(dir: &Path, data: &[u8]) -> Ready {
    let path = dir.join("cloudcord-setup-9.9.9.exe");
    std::fs::write(&path, data).unwrap();
    Ready {
        manifest: Manifest {
            version: version("9.9.9"),
            name: SETUP_ASSET.to_owned(),
            url: Url::parse("https://example.com/setup.exe").unwrap(),
            size: data.len() as u64,
            sha256: digest(data),
            prerelease: false,
            appimage: None,
        },
        path,
    }
}

#[test]
fn the_setup_runs_silently_in_place_and_restarts_the_app() {
    let args = setup_args(Path::new(r"C:\Users\x\AppData\Local\Programs\cloudcord"));
    let args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        [
            "--silent",
            "--launch",
            "--dir",
            r"C:\Users\x\AppData\Local\Programs\cloudcord"
        ]
    );
}

#[test]
fn a_capture_run_never_runs_the_setup() {
    let dir = Scratch::new("capture");
    let ready = ready_in(&dir.0, b"fake setup");
    let mut ran = false;
    let result = apply_with(&ready, &dir.0, true, |_, _| {
        ran = true;
        Ok(())
    });
    assert!(result.is_err());
    assert!(!ran);
}

#[test]
fn a_file_changed_after_download_is_not_run() {
    let dir = Scratch::new("tamper");
    let ready = ready_in(&dir.0, b"fake setup");
    std::fs::write(&ready.path, b"fake setuq").unwrap();
    let mut ran = false;
    let result = apply_with(&ready, &dir.0, false, |_, _| {
        ran = true;
        Ok(())
    });
    assert!(result.is_err());
    assert!(!ran);
}

#[test]
fn a_verified_file_is_run_with_the_installers_arguments() {
    let dir = Scratch::new("run");
    let ready = ready_in(&dir.0, b"fake setup");
    let mut seen = None;
    apply_with(&ready, &dir.0, false, |path, args| {
        seen = Some((path.to_owned(), args.to_vec()));
        Ok(())
    })
    .unwrap();
    let (path, args) = seen.unwrap();
    assert_eq!(path, ready.path);
    assert_eq!(args, setup_args(&dir.0));
}

#[test]
fn only_an_install_is_updated() {
    let dir = Scratch::new("installed");
    let exe = dir.0.join("cloudcord.exe");
    assert_eq!(installed_dir(&exe), None);
    std::fs::write(dir.0.join("install.manifest"), "version 1\n").unwrap();
    assert_eq!(installed_dir(&exe), Some(dir.0.clone()));
}

#[test]
fn sweeping_keeps_only_the_wanted_files() {
    let dir = Scratch::new("sweep");
    for name in ["keep.exe", "keep.exe.part", "old.exe", "other.part"] {
        std::fs::write(dir.0.join(name), b"x").unwrap();
    }
    sweep(
        &dir.0,
        &[dir.0.join("keep.exe"), dir.0.join("keep.exe.part")],
    );
    assert!(dir.0.join("keep.exe").exists() && dir.0.join("keep.exe.part").exists());
    assert!(!dir.0.join("old.exe").exists() && !dir.0.join("other.part").exists());
}

// ---- a local server ----

enum Route {
    /// Answers 200 with everything, whatever range was asked.
    Body(Vec<u8>),
    /// Serves the body and honours `Range: bytes=N-`.
    Ranged(Vec<u8>),
    Redirect(String),
    /// Announces the whole body, sends the first `.1` bytes and closes the connection.
    Truncated(Vec<u8>, usize),
    /// Answers nothing for this long, then closes the connection.
    Stall(Duration),
}

struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Binds 127.0.0.1 on a free port. The routes not listed answer 404.
    fn start(routes: HashMap<&'static str, Route>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let log = Arc::new(Mutex::new(Vec::new()));
        let (stopped, logged) = (stop.clone(), log.clone());
        std::thread::spawn(move || {
            while !stopped.load(AtomicOrdering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        handle(stream, &routes, &logged);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self { port, stop, log }
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}{path}", self.port)).unwrap()
    }

    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }
}

fn handle(
    mut stream: std::net::TcpStream,
    routes: &HashMap<&'static str, Route>,
    log: &Mutex<Vec<String>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() {
        return;
    }
    let mut range: Option<(usize, Option<usize>)> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            let trimmed = value.trim();
            if let Some((start, end)) = trimmed.split_once('-')
                && let Ok(from) = start.parse::<usize>()
            {
                let to = (!end.is_empty()).then(|| end.parse::<usize>().ok()).flatten();
                range = Some((from, to));
            }
        }
    }
    let path = first.split_whitespace().nth(1).unwrap_or("/").to_owned();
    log.lock().unwrap().push(match range {
        Some((from, Some(to))) => format!("{path} range={from}-{to}"),
        Some((from, None)) => format!("{path} range={from}"),
        None => path.clone(),
    });
    let head = |status: &str, extra: &str, length: usize| {
        format!("HTTP/1.1 {status}\r\n{extra}Content-Length: {length}\r\nConnection: close\r\n\r\n")
    };
    match routes.get(path.as_str()) {
        None => {
            let _ = stream.write_all(head("404 Not Found", "", 0).as_bytes());
        }
        Some(Route::Redirect(to)) => {
            let extra = format!("Location: {to}\r\n");
            let _ = stream.write_all(head("302 Found", &extra, 0).as_bytes());
        }
        Some(Route::Stall(wait)) => {
            std::thread::sleep(*wait);
        }
        Some(Route::Truncated(body, sent)) => {
            let _ = stream.write_all(head("200 OK", "", body.len()).as_bytes());
            let _ = stream.write_all(&body[..*sent]);
        }
        Some(Route::Body(body)) => {
            let _ = stream.write_all(head("200 OK", "", body.len()).as_bytes());
            let _ = stream.write_all(body);
        }
        Some(Route::Ranged(body)) => match range {
            Some((from, to)) if from < body.len() => {
                let end = to.map_or(body.len() - 1, |t| t.min(body.len() - 1));
                if end < from {
                    let _ = stream.write_all(head("416 Range Not Satisfiable", "", 0).as_bytes());
                } else {
                    let slice = &body[from..=end];
                    let extra = format!("Content-Range: bytes {from}-{end}/{}\r\n", body.len());
                    let _ =
                        stream.write_all(head("206 Partial Content", &extra, slice.len()).as_bytes());
                    let _ = stream.write_all(slice);
                }
            }
            Some(_) => {
                let _ = stream.write_all(head("416 Range Not Satisfiable", "", 0).as_bytes());
            }
            None => {
                let _ = stream.write_all(head("200 OK", "", body.len()).as_bytes());
                let _ = stream.write_all(body);
            }
        },
    }
    let _ = stream.flush();
}

fn client_for(feed: &Url) -> reqwest::Client {
    build_client(feed, Policy::loopback_for_tests()).unwrap()
}

async fn offered(client: &reqwest::Client, feed: &Url) -> Manifest {
    match check(
        client,
        feed,
        Policy::loopback_for_tests(),
        &version("0.4.0"),
    )
    .await
    .unwrap()
    {
        Check::Available(manifest) => *manifest,
        Check::NoUpdate => panic!("an update is offered"),
    }
}

#[tokio::test]
async fn a_missing_feed_is_no_update_and_not_an_error() {
    let server = Server::start(HashMap::new());
    let feed = server.url("/update.json");
    let outcome = check(
        &client_for(&feed),
        &feed,
        Policy::loopback_for_tests(),
        &version("0.0.0"),
    )
    .await;
    assert_eq!(outcome.unwrap(), Check::NoUpdate);
}

#[tokio::test]
async fn an_unreachable_feed_is_an_error_the_caller_only_logs() {
    // A refused connection: nothing listens on the port.
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let feed = Url::parse(&format!("http://127.0.0.1:{port}/update.json")).unwrap();
    let outcome = check(
        &client_for(&feed),
        &feed,
        Policy::loopback_for_tests(),
        &version("0.0.0"),
    )
    .await;
    assert!(outcome.is_err());
}

#[tokio::test]
async fn the_feed_offers_a_newer_version_and_ignores_an_older_one() {
    let data = b"fake setup file".to_vec();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let server = Server::start(HashMap::from([(
        "/update.json",
        Route::Body(json.into_bytes()),
    )]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let policy = Policy::loopback_for_tests();
    assert_eq!(offered(&client, &feed).await.version, version("0.5.0"));
    assert_eq!(
        check(&client, &feed, policy, &version("0.5.0"))
            .await
            .unwrap(),
        Check::NoUpdate
    );
    assert_eq!(
        check(&client, &feed, policy, &version("0.6.0"))
            .await
            .unwrap(),
        Check::NoUpdate
    );
}

#[tokio::test]
async fn a_bad_feed_from_the_server_is_rejected() {
    let server = Server::start(HashMap::from([(
        "/update.json",
        Route::Body(b"{\"version\":\"9.0.0\"}".to_vec()),
    )]));
    let feed = server.url("/update.json");
    let outcome = check(
        &client_for(&feed),
        &feed,
        Policy::loopback_for_tests(),
        &version("0.0.0"),
    )
    .await;
    assert!(outcome.is_err());
}

#[tokio::test]
async fn download_and_verification_end_to_end_without_running_anything() {
    let data: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Ranged(data.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("download");
    let last = Mutex::new((0, 0));
    let path = download(&client, &manifest, &dir.0, &|done, total| {
        *last.lock().unwrap() = (done, total);
    })
    .await
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert_eq!(
        *last.lock().unwrap(),
        (data.len() as u64, data.len() as u64)
    );
    assert!(path.ends_with("cloudcord-setup-0.5.0.exe"));
    assert!(!path.with_extension("exe.part").exists());
    verify_file(&path, manifest.size, &manifest.sha256).unwrap();
    // A second call finds the verified file and does not ask the server again.
    let before = server.requests().len();
    download(&client, &manifest, &dir.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(server.requests().len(), before);
    // The file only ever reaches a runner through `apply_with`, which here records instead of running.
    let ready = Ready { manifest, path };
    let mut ran = Vec::new();
    apply_with(&ready, &dir.0, false, |path, args| {
        ran.push((path.to_owned(), args.len()));
        Ok(())
    })
    .unwrap();
    assert_eq!(ran.len(), 1);
}

#[tokio::test]
async fn an_interrupted_download_resumes_with_a_range_request() {
    let data: Vec<u8> = (0..100_000u32).map(|n| (n % 241) as u8).collect();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Ranged(data.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("resume");
    std::fs::write(
        dir.0.join("cloudcord-setup-0.5.0.exe.part"),
        &data[..40_000],
    )
    .unwrap();
    let path = download(&client, &manifest, &dir.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(
        server
            .requests()
            .contains(&"/cloudcord-setup.exe range=40000".to_owned())
    );
}

#[tokio::test]
async fn a_server_that_ignores_the_range_restarts_the_file() {
    let data: Vec<u8> = (0..50_000u32).map(|n| (n % 239) as u8).collect();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Body(data.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("norange");
    std::fs::write(
        dir.0.join("cloudcord-setup-0.5.0.exe.part"),
        &data[..10_000],
    )
    .unwrap();
    let path = download(&client, &manifest, &dir.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
}

#[tokio::test]
async fn a_file_that_does_not_match_the_feed_is_discarded() {
    let announced: Vec<u8> = vec![7; 30_000];
    let mut served = announced.clone();
    served[15_000] = 8;
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &announced);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Ranged(served)),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("corrupt");
    assert!(
        download(&client, &manifest, &dir.0, &|_, _| {})
            .await
            .is_err()
    );
    let left: Vec<_> = std::fs::read_dir(&dir.0).unwrap().flatten().collect();
    assert!(left.is_empty(), "nothing may be left behind: {left:?}");
}

#[tokio::test]
async fn a_file_larger_than_announced_is_discarded() {
    let announced = vec![1u8; 10_000];
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &announced);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Ranged(vec![1u8; 20_000])),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("larger");
    assert!(
        download(&client, &manifest, &dir.0, &|_, _| {})
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[tokio::test]
async fn a_redirect_to_another_host_is_refused() {
    let data = b"fake setup".to_vec();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let other = Server::start(HashMap::from([(
        "/cloudcord-setup.exe",
        Route::Body(data.clone()),
    )]));
    // `localhost` is not the feed's host (`127.0.0.1`), even though both are this machine.
    let target = format!("http://localhost:{}/cloudcord-setup.exe", other.port);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Redirect(target)),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("redirect");
    assert!(
        download(&client, &manifest, &dir.0, &|_, _| {})
            .await
            .is_err()
    );
    assert!(
        other.requests().is_empty(),
        "the other host must never be asked"
    );
}

#[tokio::test]
async fn a_redirect_on_the_same_host_is_followed() {
    let data = b"fake setup".to_vec();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        (
            "/cloudcord-setup.exe",
            Route::Redirect("/cdn/setup.bin".to_owned()),
        ),
        ("/cdn/setup.bin", Route::Body(data.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("samehost");
    let path = download(&client, &manifest, &dir.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), data);
}

// ---- channels ----

#[test]
fn nightly_builds_update_in_order_and_channels_do_not_cross_by_themselves() {
    let nightly = Channel::Nightly;
    let stable = Channel::Stable;
    let n1 = version("0.0.0-nightly.202611171830");
    let n2 = version("0.0.0-nightly.202611172045");
    assert!(n1.is_nightly() && !version("0.0.0").is_nightly());
    // Build numbers compare as numbers, later is newer; the same build or an older one is not offered.
    assert!(is_offer(&n1, &n2, nightly));
    assert!(!is_offer(&n2, &n2, nightly));
    assert!(!is_offer(&n2, &n1, nightly));
    assert!(is_offer(
        &version("0.0.0-nightly.999999999999"),
        &version("0.0.0-nightly.1000000000000"),
        nightly
    ));
    // A stable install on the stable channel takes only newer stable releases.
    assert!(is_offer(&version("0.1.0"), &version("0.2.0"), stable));
    assert!(!is_offer(&version("0.2.0"), &version("0.2.0"), stable));
    // A nightly sorts below its stable release, so after a switch either way any other build replaces it.
    assert!(n2 < version("0.0.0"));
    assert!(is_offer(&n2, &version("0.0.0"), stable));
    assert!(is_offer(&version("0.0.0"), &n1, nightly));
    assert!(!is_offer(&version("0.0.0"), &version("0.0.0"), nightly));
}

#[test]
fn each_channel_has_a_feed_on_github_and_its_downloads_are_allowed() {
    let repository = "https://github.com/LoreanXavier/cloudcord";
    assert_eq!(Channel::Stable.feed(repository), DEFAULT_FEED);
    let nightly = Channel::Nightly.feed(&format!("{repository}/"));
    assert_eq!(
        nightly,
        "https://api.github.com/repos/LoreanXavier/cloudcord/releases/tags/nightly"
    );
    let feed = Policy::STRICT.feed_url(&nightly).unwrap();
    let go = |to: &str| redirect_allowed(&feed, &Url::parse(to).unwrap(), Policy::STRICT);
    assert!(go(
        "https://github.com/LoreanXavier/cloudcord/releases/download/nightly/cloudcord-setup.exe"
    ));
    assert!(go("https://release-assets.githubusercontent.com/x"));
    assert!(go("https://objects.githubusercontent.com/x"));
    assert!(!go("https://example.com/x"));
    // The API names the file on github.com, which the API's answer may point at; another host may not.
    let at =
        "https://github.com/LoreanXavier/cloudcord/releases/download/nightly/cloudcord-setup.exe";
    let json = feed_json("0.0.0-nightly.202611171830", at, b"x");
    let manifest = Manifest::parse(json.as_bytes(), &feed, Policy::STRICT).unwrap();
    assert_eq!(manifest.url.as_str(), at);
    let elsewhere = feed_json(
        "0.0.0-nightly.202611171830",
        "https://example.com/setup.exe",
        b"x",
    );
    assert!(Manifest::parse(elsewhere.as_bytes(), &feed, Policy::STRICT).is_err());
}

#[tokio::test]
async fn a_nightly_feed_is_offered_and_downloaded_end_to_end() {
    let data = b"nightly setup".to_vec();
    let json = feed_json("0.0.0-nightly.202611172045", "cloudcord-setup.exe", &data);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Body(data.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let current = version("0.0.0-nightly.202611171830");
    let accept = |offered: &Version| is_offer(&current, offered, Channel::Nightly);
    let Check::Available(manifest) =
        check_offer(&client, &feed, Policy::loopback_for_tests(), Asset::Setup, &accept)
            .await
            .unwrap()
    else {
        panic!("a newer nightly must be offered");
    };
    let dir = Scratch::new("nightly");
    let seen = std::sync::Mutex::new(Vec::new());
    let path = download(&client, &manifest, &dir.0, &|done, total| {
        seen.lock().unwrap().push((done, total));
    })
    .await
    .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), data);
    assert_eq!(
        seen.lock().unwrap().last(),
        Some(&(data.len() as u64, data.len() as u64))
    );
    // The same build is not offered again.
    let same = version("0.0.0-nightly.202611172045");
    let again = |offered: &Version| is_offer(&same, offered, Channel::Nightly);
    assert_eq!(
        check_offer(&client, &feed, Policy::loopback_for_tests(), Asset::Setup, &again)
            .await
            .unwrap(),
        Check::NoUpdate
    );
}

// ---- the signature ----

fn test_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[42; 32])
}

fn signed_setup(body: &[u8], version: &str, key: &ed25519_dalek::SigningKey) -> Vec<u8> {
    use ed25519_dalek::Signer;
    let manifest = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "version": version,
        "channel": "nightly",
        "package": {"name": "cloudcord-setup.exe", "size": body.len(), "sha256": hex(&digest(body))},
    }))
    .unwrap();
    let signature = key.sign(&manifest).to_bytes();
    dc_release::append(body, &manifest, &signature).unwrap()
}

#[test]
fn only_a_setup_signed_with_the_release_key_for_the_offered_version_passes() {
    let dir = Scratch::new("signed");
    let path = dir.0.join("setup.exe");
    let key = test_key();
    let public = key.verifying_key().to_bytes();
    let offered = version("0.0.0-nightly.202611172045");
    let body = b"stub and payload".to_vec();
    let check = |bytes: &[u8], key: &[u8; 32]| {
        std::fs::write(&path, bytes).unwrap();
        verify_signed(&path, &offered, key)
    };
    let good = signed_setup(&body, "0.0.0-nightly.202611172045", &key);
    assert!(check(&good, &public).is_ok());
    // Another key, another version, an unsigned file, a changed body, a changed manifest.
    let other = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    assert!(check(&good, &other.verifying_key().to_bytes()).is_err());
    assert!(
        check(
            &signed_setup(&body, "0.0.0-nightly.202611171830", &key),
            &public
        )
        .is_err()
    );
    assert!(check(&body, &public).is_err());
    let mut changed = good.clone();
    changed[0] ^= 1;
    assert!(check(&changed, &public).is_err());
    let at = body.len() + 12;
    let mut forged = good.clone();
    forged[at] ^= 1;
    assert!(check(&forged, &public).is_err());
    // The release key built into the app is a valid Ed25519 key.
    assert!(ed25519_dalek::VerifyingKey::from_bytes(&crate::release_key::PUBLIC_KEY).is_ok());
}

/// A setup signed with Authenticode after packaging (`dc_release::authenticode`): the certificate table after the
/// manifest and the header fields signtool rewrites do not break the manifest; any other change still does.
#[test]
fn a_setup_signed_with_authenticode_after_packaging_still_passes() {
    let dir = Scratch::new("authenticode");
    let path = dir.0.join("setup.exe");
    let key = test_key();
    let public = key.verifying_key().to_bytes();
    let offered = version("0.3.1");
    let mut body = dc_release::authenticode::test_image(8192);
    body.extend_from_slice(b"payload");
    let unsigned = signed_setup(&body, "0.3.1", &key);
    let mut signed = unsigned.clone();
    dc_release::authenticode::attach(&mut signed, &[0x30; 2048]);
    let check = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        verify_signed(&path, &offered, &public)
    };
    assert!(check(&unsigned).is_ok());
    assert!(check(&signed).is_ok(), "{:?}", check(&signed));
    let mut changed = signed.clone();
    changed[5000] ^= 1;
    assert!(check(&changed).is_err());
    // A table the security directory does not describe is not cut off: the trailer is not at the end.
    let mut longer = signed.clone();
    longer.push(0);
    assert!(check(&longer).is_err());
}

#[tokio::test]
async fn a_truncated_download_keeps_its_part_and_the_next_try_resumes_it() {
    let data: Vec<u8> = (0..120_000u32).map(|n| (n % 239) as u8).collect();
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &data);
    let cut = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.clone().into_bytes())),
        (
            "/cloudcord-setup.exe",
            Route::Truncated(data.clone(), 50_000),
        ),
    ]));
    let feed = cut.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let dir = Scratch::new("truncated");
    assert!(
        download(&client, &manifest, &dir.0, &|_, _| {})
            .await
            .is_err()
    );
    let part = dir.0.join("cloudcord-setup-0.5.0.exe.part");
    assert_eq!(std::fs::read(&part).unwrap(), data[..50_000]);
    assert!(!dir.0.join("cloudcord-setup-0.5.0.exe").exists());
    // The app closed mid-download and started again: the same file, asked from where it stopped.
    let whole = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Ranged(data.clone())),
    ]));
    let feed = whole.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let path = download(&client, &manifest, &dir.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(
        whole
            .requests()
            .contains(&"/cloudcord-setup.exe range=50000".to_owned())
    );
    assert!(!part.exists());
}

#[tokio::test]
async fn parallel_range_download_assembles_resumes_and_falls_back_on_200() {
    let size: usize = 5 * 1024 * 1024 + 12345;
    let data: Vec<u8> = (0..size)
        .map(|n| ((n.wrapping_mul(31) ^ (n >> 7)) & 0xff) as u8)
        .collect();
    let json = feed_json("0.9.0", "cloudcord-setup.exe", &data);

    // 1. Fresh 5 MiB download over Range-capable server uses parallel 2 MiB ranges and verifies SHA-256.
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.clone().into_bytes())),
        ("/cloudcord-setup.exe", Route::Ranged(data.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let Check::Available(manifest) =
        check(&client, &feed, Policy::loopback_for_tests(), &version("0.1.0"))
            .await
            .unwrap()
    else {
        panic!("expected update");
    };
    let dir = Scratch::new("parallel-fresh");
    let path = download(&client, &manifest, &dir.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(
        server
            .requests()
            .iter()
            .filter(|r| r.starts_with("/cloudcord-setup.exe range="))
            .count()
            >= 3
    );

    // 2. Resuming from an existing 512 KiB `.exe.part` fetches only the tail in parallel ranges.
    let dir_resume = Scratch::new("parallel-resume");
    let part = dir_resume.0.join("cloudcord-setup-0.9.0.exe.part");
    std::fs::write(&part, &data[..512 * 1024]).unwrap();
    let path = download(&client, &manifest, &dir_resume.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(!part.exists());

    // 3. Server ignoring Range (200 OK) streams cleanly from byte 0 with zero wasted requests.
    let plain_server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Body(data.clone())),
    ]));
    let plain_feed = plain_server.url("/update.json");
    let plain_client = client_for(&plain_feed);
    let Check::Available(plain_manifest) = check(
        &plain_client,
        &plain_feed,
        Policy::loopback_for_tests(),
        &version("0.1.0"),
    )
    .await
    .unwrap()
    else {
        panic!("expected update");
    };
    let dir_plain = Scratch::new("parallel-fallback");
    let path = download(&plain_client, &plain_manifest, &dir_plain.0, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert_eq!(
        plain_server
            .requests()
            .iter()
            .filter(|r| r.starts_with("/cloudcord-setup.exe"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_setup_with_the_right_digest_but_a_bad_signature_is_deleted_and_never_ready() {
    let key = test_key();
    let public = key.verifying_key().to_bytes();
    let other = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let dir = Scratch::new("badsig");
    for (name, setup) in [
        (
            "other key",
            signed_setup(b"stub and payload", "0.5.0", &other),
        ),
        (
            "other version",
            signed_setup(b"stub and payload", "0.4.9", &key),
        ),
        ("unsigned", b"stub and payload".to_vec()),
    ] {
        // GitHub's digest is of the file as served, so it matches: only the signature can refuse it.
        let json = feed_json("0.5.0", "cloudcord-setup.exe", &setup);
        let server = Server::start(HashMap::from([
            ("/update.json", Route::Body(json.into_bytes())),
            ("/cloudcord-setup.exe", Route::Body(setup)),
        ]));
        let feed = server.url("/update.json");
        let client = client_for(&feed);
        let manifest = offered(&client, &feed).await;
        assert!(
            fetch_verified(&client, &manifest, &dir.0, &public, &|_, _| {})
                .await
                .is_err(),
            "{name}"
        );
        let left: Vec<_> = std::fs::read_dir(&dir.0).unwrap().flatten().collect();
        assert!(left.is_empty(), "{name}: nothing may be left: {left:?}");
    }
    // The same flow with a good signature gives the file.
    let setup = signed_setup(b"stub and payload", "0.5.0", &key);
    let json = feed_json("0.5.0", "cloudcord-setup.exe", &setup);
    let server = Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Body(setup.clone())),
    ]));
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let manifest = offered(&client, &feed).await;
    let path = fetch_verified(&client, &manifest, &dir.0, &public, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), setup);
}

// ---- a staged update ----

/// A verified setup for `version` already in `dir`, as a finished download leaves it.
fn staged_in(dir: &Path, version: &str, key: &ed25519_dalek::SigningKey) -> Ready {
    let setup = signed_setup(format!("setup {version}").as_bytes(), version, key);
    let version = self::version(version);
    let path = dir.join(final_name(&version));
    std::fs::write(&path, &setup).unwrap();
    Ready {
        manifest: Manifest {
            version,
            name: SETUP_ASSET.to_owned(),
            url: Url::parse("https://example.com/setup.exe").unwrap(),
            size: setup.len() as u64,
            sha256: digest(&setup),
            prerelease: false,
            appimage: None,
        },
        path,
    }
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Serves `setup` as the feed's release `version`.
fn serve_release(version: &str, setup: Vec<u8>) -> Server {
    let json = feed_json(version, "cloudcord-setup.exe", &setup);
    Server::start(HashMap::from([
        ("/update.json", Route::Body(json.into_bytes())),
        ("/cloudcord-setup.exe", Route::Body(setup)),
    ]))
}

async fn refresh_against(
    server: &Server,
    dir: &Path,
    key: &ed25519_dalek::SigningKey,
    staged: Option<&Ready>,
    begun: &std::sync::atomic::AtomicUsize,
) -> Result<Option<Ready>> {
    let feed = server.url("/update.json");
    let client = client_for(&feed);
    let public = key.verifying_key().to_bytes();
    let source = Source {
        client: &client,
        feed: &feed,
        policy: Policy::loopback_for_tests(),
        public_key: &public,
        dir,
        kind: Asset::Setup,
        running: None,
    };
    refresh(
        &source,
        &version("0.4.0"),
        Channel::Stable,
        staged,
        &|_| false,
        &|_| {
            begun.fetch_add(1, AtomicOrdering::SeqCst);
        },
        &|_, _| {},
    )
    .await
}

#[tokio::test]
async fn a_staged_older_version_is_replaced_when_the_feed_has_a_newer_one() {
    let key = test_key();
    let dir = Scratch::new("replace");
    let staged = staged_in(&dir.0, "0.5.0", &key);
    // A leftover partial file of some other version goes too.
    std::fs::write(dir.0.join("cloudcord-setup-0.4.9.exe.part"), b"half").unwrap();
    let server = serve_release("0.6.0", signed_setup(b"setup 0.6.0", "0.6.0", &key));
    let begun = std::sync::atomic::AtomicUsize::new(0);
    let ready = refresh_against(&server, &dir.0, &key, Some(&staged), &begun)
        .await
        .unwrap()
        .expect("the newer version replaces the staged one");
    assert_eq!(ready.manifest.version, version("0.6.0"));
    assert_eq!(ready.path, dir.0.join("cloudcord-setup-0.6.0.exe"));
    assert_eq!(begun.load(AtomicOrdering::SeqCst), 1);
    // The prior staged setup stays intact on disk until the ready slot swaps.
    assert_eq!(
        files_in(&dir.0),
        [
            "cloudcord-setup-0.5.0.exe",
            "cloudcord-setup-0.6.0.exe"
        ]
    );
    let slot = Mutex::new(Some(staged));
    let committed = install_staged(&slot, &dir.0, ready.clone());
    assert_eq!(committed, "0.6.0");
    assert_eq!(
        slot.lock().unwrap().as_ref().unwrap().manifest.version,
        version("0.6.0")
    );
    assert_eq!(files_in(&dir.0), ["cloudcord-setup-0.6.0.exe"]);
    verify_file(&ready.path, ready.manifest.size, &ready.manifest.sha256).unwrap();
}

#[test]
fn channel_switch_during_an_in_flight_check_queues_an_immediate_recheck() {
    let requests = CheckRequests::default();
    assert!(requests.request_or_recheck(false, true));
    assert!(!requests.take_recheck());
    // While busy, a second request_or_recheck queues a recheck once instead of dropping the switch.
    assert!(!requests.request_or_recheck(false, true));
    assert!(requests.take_recheck());
    assert!(!requests.take_recheck());
    // Capture runs and disabled states never queue.
    assert!(!requests.request_or_recheck(true, true));
    assert!(!requests.request_or_recheck(false, false));
    assert!(!requests.take_recheck());
    requests.finish();
}

#[tokio::test]
async fn an_equal_or_older_feed_version_leaves_the_staged_one_alone() {
    let key = test_key();
    for offered in ["0.5.0", "0.4.5"] {
        let dir = Scratch::new(&format!("keep-{offered}"));
        let staged = staged_in(&dir.0, "0.5.0", &key);
        let before = std::fs::read(&staged.path).unwrap();
        let server = serve_release(offered, signed_setup(b"other", offered, &key));
        let begun = std::sync::atomic::AtomicUsize::new(0);
        let found = refresh_against(&server, &dir.0, &key, Some(&staged), &begun)
            .await
            .unwrap();
        assert!(found.is_none(), "{offered}");
        assert_eq!(begun.load(AtomicOrdering::SeqCst), 0, "{offered}");
        assert_eq!(files_in(&dir.0), ["cloudcord-setup-0.5.0.exe"], "{offered}");
        assert_eq!(std::fs::read(&staged.path).unwrap(), before, "{offered}");
        assert!(
            !server
                .requests()
                .iter()
                .any(|request| request.starts_with("/cloudcord-setup.exe")),
            "{offered}: nothing is downloaded"
        );
    }
}

#[tokio::test]
async fn a_newer_setup_that_fails_verification_costs_the_staged_one_nothing() {
    let key = test_key();
    let other = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let dir = Scratch::new("badnewer");
    let staged = staged_in(&dir.0, "0.5.0", &key);
    let server = serve_release("0.6.0", signed_setup(b"setup 0.6.0", "0.6.0", &other));
    let begun = std::sync::atomic::AtomicUsize::new(0);
    assert!(
        refresh_against(&server, &dir.0, &key, Some(&staged), &begun)
            .await
            .is_err()
    );
    assert_eq!(files_in(&dir.0), ["cloudcord-setup-0.5.0.exe"]);
    verify_file(&staged.path, staged.manifest.size, &staged.manifest.sha256).unwrap();
}

#[test]
fn the_ready_state_still_allows_a_check_and_a_download_does_not() {
    let ready = State::Ready {
        version: "0.5.0".to_owned(),
    };
    let downloading = State::Downloading {
        version: "0.5.0".to_owned(),
    };
    assert!(State::NotAvailable.allows_check());
    assert!(ready.allows_check());
    assert!(!downloading.allows_check());
    let requests = CheckRequests::default();
    assert!(requests.request(false, ready.allows_check()));
    requests.finish();
    assert!(!requests.request(false, downloading.allows_check()));
}

#[test]
fn a_staged_version_raises_the_bar_for_what_a_check_accepts() {
    let current = version("0.0.0-nightly.202611171830");
    let staged = version("0.0.0-nightly.202611172045");
    let rule =
        |offered: &str| offer_rule(&current, Channel::Nightly, Some(&staged), &version(offered));
    assert!(rule("0.0.0-nightly.202611180900"));
    assert!(!rule("0.0.0-nightly.202611172045"));
    assert!(!rule("0.0.0-nightly.202611171900"));
    // Without a staged one the same older-than-staged build is an update over the running one.
    assert!(offer_rule(
        &current,
        Channel::Nightly,
        None,
        &version("0.0.0-nightly.202611171900")
    ));
}

// ---- the AppImage ----

const APPIMAGE: &str = "cloudcord-0.6.0-x86_64.AppImage";

/// An AppImage release as GitHub answers it: the AppImage with its digest, its control file and its signed manifest.
fn appimage_release_json(version: &str, image: &[u8], base: &Url) -> String {
    let asset = |name: &str, size: usize| {
        format!(
            r#"{{"name":"{name}","browser_download_url":"{}","size":{size},"digest":"sha256:{}"}}"#,
            base.join(name).unwrap(),
            hex(&digest(image))
        )
    };
    format!(
        r#"{{"tag_name":"v{version}","name":"{version}","draft":false,"prerelease":false,"assets":[{},{},{},{}]}}"#,
        asset(SETUP_ASSET, 1),
        asset(APPIMAGE, image.len()),
        asset(&format!("{APPIMAGE}.zsync"), 1),
        asset(&format!("{APPIMAGE}.manifest"), 1)
    )
}

/// The signed manifest `cargo xtask package-linux --appimage` writes.
fn appimage_manifest(version: &str, name: &str, image: &[u8], key: &ed25519_dalek::SigningKey) -> Vec<u8> {
    use ed25519_dalek::Signer;
    let manifest = serde_json::json!({
        "format": 1,
        "version": version,
        "channel": "stable",
        "package": {"name": name, "size": image.len(), "sha256": hex(&digest(image))},
    })
    .to_string();
    let signature: String = key
        .sign(manifest.as_bytes())
        .to_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    serde_json::to_vec(&serde_json::json!({"manifest": manifest, "signature": signature})).unwrap()
}

#[cfg(target_os = "linux")]
fn control_file(image: &[u8]) -> Vec<u8> {
    let control = zsync_rs::ControlFile::generate(
        &mut std::io::Cursor::new(image),
        APPIMAGE,
        APPIMAGE,
        Some(2048),
    )
    .unwrap();
    let mut out = Vec::new();
    control.write(&mut out).unwrap();
    out
}

fn appimage_bytes(seed: u8) -> Vec<u8> {
    (0..64 * 1024).map(|index| (index as u8).wrapping_mul(31) ^ seed).collect()
}

#[test]
fn an_appimage_release_names_its_appimage_control_file_and_signed_manifest() {
    let base = Url::parse("https://github.com/o/r/releases/download/v0.6.0/").unwrap();
    let image = appimage_bytes(1);
    let json = appimage_release_json("0.6.0", &image, &base);
    let feed = Url::parse("https://api.github.com/repos/o/r/releases/latest").unwrap();
    let manifest = Manifest::parse_for(json.as_bytes(), &feed, Policy::STRICT, Asset::AppImage).unwrap();
    assert_eq!(manifest.name, APPIMAGE);
    assert_eq!(manifest.size, image.len() as u64);
    let assets = manifest.appimage.unwrap();
    assert!(assets.zsync.as_str().ends_with(".AppImage.zsync"));
    assert!(assets.manifest.as_str().ends_with(".AppImage.manifest"));
    // The setup is what a Windows copy takes from the same release.
    assert_eq!(Manifest::parse(json.as_bytes(), &feed, Policy::STRICT).unwrap().name, SETUP_ASSET);
    // Without its signed manifest an AppImage release is no update.
    let unsigned = json.replace(&format!("{APPIMAGE}.manifest"), "other.txt");
    assert!(Manifest::parse_for(unsigned.as_bytes(), &feed, Policy::STRICT, Asset::AppImage).is_err());
}

#[test]
fn only_an_appimage_manifest_signed_for_this_release_passes() {
    let key = test_key();
    let public = key.verifying_key().to_bytes();
    let image = appimage_bytes(2);
    let base = Url::parse("https://github.com/o/r/releases/download/v0.6.0/").unwrap();
    let feed = Url::parse("https://api.github.com/repos/o/r/releases/latest").unwrap();
    let release = Manifest::parse_for(
        appimage_release_json("0.6.0", &image, &base).as_bytes(),
        &feed,
        Policy::STRICT,
        Asset::AppImage,
    )
    .unwrap();
    let good = appimage_manifest("0.6.0", APPIMAGE, &image, &key);
    assert_eq!(verify_appimage_manifest(&good, &release, &public).unwrap(), digest(&image));
    let other_key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    for (bad, why) in [
        (appimage_manifest("0.6.0", APPIMAGE, &image, &other_key), "another key"),
        (appimage_manifest("0.5.0", APPIMAGE, &image, &key), "another version"),
        (appimage_manifest("0.6.0", "evil.AppImage", &image, &key), "another name"),
        (appimage_manifest("0.6.0", APPIMAGE, &appimage_bytes(3), &key), "other bytes"),
        (b"{}".to_vec(), "no manifest"),
    ] {
        assert!(verify_appimage_manifest(&bad, &release, &public).is_err(), "{why}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_appimage_update_is_assembled_from_the_running_file_and_verified() {
    let key = test_key();
    let public = key.verifying_key().to_bytes();
    let dir = Scratch::new("appimage");
    let image = appimage_bytes(4);
    // The running file already holds every block, so nothing needs a range request.
    let running = dir.0.join("running.AppImage");
    std::fs::write(&running, &image).unwrap();
    let staging = dir.0.join("update");
    let serve = |manifest: Vec<u8>| {
        let server = Server::start(HashMap::from([
            ("/update.json", Route::Body(Vec::new())),
            ("/cloudcord-0.6.0-x86_64.AppImage.zsync", Route::Body(control_file(&image))),
            ("/cloudcord-0.6.0-x86_64.AppImage.manifest", Route::Body(manifest)),
        ]));
        let release = Manifest::parse_for(
            appimage_release_json("0.6.0", &image, &server.url("/")).as_bytes(),
            &server.url("/update.json"),
            Policy::loopback_for_tests(),
            Asset::AppImage,
        )
        .unwrap();
        (server, release)
    };
    let (server, release) = serve(appimage_manifest("0.6.0", APPIMAGE, &image, &key));
    let client = client_for(&server.url("/update.json"));
    let path = fetch_appimage(&client, &release, &staging, &public, &running, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), image);
    std::fs::remove_file(&path).unwrap();
    // A manifest signed by another key stops it before anything is assembled.
    let other_key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let (server, release) = serve(appimage_manifest("0.6.0", APPIMAGE, &image, &other_key));
    let client = client_for(&server.url("/update.json"));
    assert!(
        fetch_appimage(&client, &release, &staging, &public, &running, &|_, _| {})
            .await
            .is_err()
    );
    assert!(!staging.join(APPIMAGE).exists());
}

#[cfg(target_os = "linux")]
#[test]
fn the_appimage_is_replaced_whole_and_started_again_but_never_from_a_capture_run() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("replace-appimage");
    let target = dir.0.join("cloudcord.AppImage");
    std::fs::write(&target, b"old").unwrap();
    let staged = dir.0.join("staged");
    std::fs::write(&staged, b"new image").unwrap();
    let ready = Ready {
        manifest: Manifest {
            version: version("0.6.0"),
            name: APPIMAGE.to_owned(),
            url: Url::parse("https://example.com/a").unwrap(),
            size: 9,
            sha256: digest(b"new image"),
            prerelease: false,
            appimage: None,
        },
        path: staged.clone(),
    };
    assert!(replace_appimage(&ready, &target, true, |_| Ok(())).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    let started = Mutex::new(None);
    replace_appimage(&ready, &target, false, |path| {
        *started.lock().unwrap() = Some(path.to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"new image");
    assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(started.lock().unwrap().as_deref(), Some(target.as_path()));
    assert!(!staged.exists(), "the staged copy is gone once placed");
}

// ---- updating at launch ----

mod at_launch {
    use super::super::launch::*;
    use super::*;
    use std::time::Instant;

    /// A scratch folder under the build's target folder when it is named, else the system's temporary folder.
    struct Folder(PathBuf);
    impl Folder {
        fn new(tag: &str) -> Self {
            let base = std::env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            let dir = base
                .join("launch-update-tests")
                .join(format!("{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    type Runs = Mutex<Vec<(PathBuf, Vec<OsString>)>>;

    fn recorder(runs: &Runs) -> impl Fn(&Path, &[OsString]) -> std::io::Result<()> + '_ {
        move |path, args| {
            runs.lock().unwrap().push((path.to_owned(), args.to_vec()));
            Ok(())
        }
    }

    fn open_gate() -> Gate {
        Gate {
            capture: false,
            debug_build: false,
            windows: true,
            installed: true,
            primary: true,
        }
    }

    #[test]
    fn only_an_installed_release_holding_the_instance_claim_updates_at_launch() {
        assert_eq!(gate(&open_gate()), Ok(()));
        let with = |change: fn(&mut Gate)| {
            let mut gate_in = open_gate();
            change(&mut gate_in);
            gate(&gate_in)
        };
        assert_eq!(with(|g| g.capture = true), Err(Skip::Capture));
        assert_eq!(with(|g| g.debug_build = true), Err(Skip::DevelopmentBuild));
        assert_eq!(with(|g| g.windows = false), Err(Skip::Unsupported));
        assert_eq!(with(|g| g.installed = false), Err(Skip::NotInstalled));
        assert_eq!(with(|g| g.primary = false), Err(Skip::NoInstanceClaim));
        // A capture run is refused before anything else is looked at.
        let everything_wrong = Gate {
            capture: true,
            debug_build: true,
            windows: false,
            installed: false,
            primary: false,
        };
        assert_eq!(gate(&everything_wrong), Err(Skip::Capture));
    }

    fn record(version: &str, channel: &str, prerelease: bool) -> StagedRecord {
        StagedRecord {
            version: version.to_owned(),
            url: "https://example.com/setup.exe".to_owned(),
            size: 1,
            sha256: "00".repeat(32),
            prerelease,
            channel: channel.to_owned(),
        }
    }

    fn tried(version: &str, from: &str) -> AttemptRecord {
        AttemptRecord {
            version: version.to_owned(),
            from: from.to_owned(),
        }
    }

    #[test]
    fn a_staged_setup_is_installed_only_when_newer_on_this_channel_and_not_tried_before() {
        let current = version("0.4.0");
        let plan = |rec: &StagedRecord, attempt: Option<&AttemptRecord>| {
            plan_staged(&current, Channel::Stable, rec, attempt)
        };
        assert_eq!(
            plan(&record("0.5.0", "stable", false), None),
            StagedPlan::Install
        );
        // Not newer, the same version, another channel's, a pre-release on stable, no version at all.
        for rec in [
            record("0.3.9", "stable", false),
            record("0.4.0", "stable", false),
            record("0.5.0", "nightly", false),
            record("0.5.0", "stable", true),
            record("nonsense", "stable", false),
        ] {
            assert!(
                matches!(plan(&rec, None), StagedPlan::Discard(_)),
                "{rec:?}"
            );
        }
        // Tried from this version already: left to the button. Tried from another version: tried again.
        assert!(matches!(
            plan(
                &record("0.5.0", "stable", false),
                Some(&tried("0.5.0", "0.4.0"))
            ),
            StagedPlan::Keep(_)
        ));
        assert_eq!(
            plan(
                &record("0.5.0", "stable", false),
                Some(&tried("0.5.0", "0.3.0"))
            ),
            StagedPlan::Install
        );
        // An attempt at another version does not hold this one back.
        assert_eq!(
            plan(
                &record("0.5.1", "stable", false),
                Some(&tried("0.5.0", "0.4.0"))
            ),
            StagedPlan::Install
        );
        // After a switch from nightly to stable, the stable release replaces the nightly that sorts below it.
        let nightly = version("0.5.0-nightly.202611171830");
        assert_eq!(
            plan_staged(
                &nightly,
                Channel::Stable,
                &record("0.4.0", "stable", false),
                None
            ),
            StagedPlan::Install
        );
    }

    #[test]
    fn attempts_compare_by_equality() {
        let attempt = tried("0.4.0", "0.5.0-nightly.1");
        assert!(attempted(
            Some(&attempt),
            &version("0.5.0-nightly.1"),
            &version("0.4.0")
        ));
        assert!(!attempted(
            Some(&attempt),
            &version("0.5.0-nightly.2"),
            &version("0.4.0")
        ));
        assert!(!attempted(
            Some(&attempt),
            &version("0.5.0-nightly.1"),
            &version("0.4.1")
        ));
        assert!(!attempted(
            None,
            &version("0.5.0-nightly.1"),
            &version("0.4.0")
        ));
    }

    /// A signed setup for `version` staged in `dir` with its note, as a finished download leaves it.
    fn stage(dir: &Path, version: &str, channel: Channel) -> Ready {
        let ready = staged_in(dir, version, &test_key());
        record_staged(dir, &ready, channel);
        ready
    }

    fn env<'a>(
        dir: &'a Path,
        public: &'a [u8; 32],
        current: &'a Version,
        run: &'a dyn Fn(&Path, &[OsString]) -> std::io::Result<()>,
    ) -> Env<'a> {
        Env {
            dir,
            install_dir: dir,
            public_key: public,
            current,
            channel: Channel::Stable,
            carried: &NO_ARGS,
            run,
        }
    }

    static NO_ARGS: Carried = Carried {
        minimized: false,
        inactive: false,
        link: None,
    };

    #[test]
    fn a_staged_newer_setup_is_installed_once_and_left_to_the_button_after() {
        let folder = Folder::new("staged");
        let dir = &folder.0;
        let ready = stage(dir, "0.5.0", Channel::Stable);
        let public = test_key().verifying_key().to_bytes();
        let current = version("0.4.0");
        let runs = Runs::default();
        let run = recorder(&runs);
        let outcome = staged_step(&env(dir, &public, &current, &run));
        assert_eq!(outcome, StagedOutcome::Installed);
        let ran = runs.lock().unwrap().clone();
        assert_eq!(ran, vec![(ready.path.clone(), setup_args(dir))]);
        let attempt: AttemptRecord =
            serde_json::from_slice(&std::fs::read(dir.join(ATTEMPT_RECORD)).unwrap()).unwrap();
        assert_eq!(attempt, tried("0.5.0", "0.4.0"));
        // The setup failed and the old version started again: the staged setup stays behind the button.
        match staged_step(&env(dir, &public, &current, &run)) {
            StagedOutcome::Kept(kept) => assert_eq!(kept.path, ready.path),
            other => panic!("expected the staged setup to be kept, got {other:?}"),
        }
        assert_eq!(
            runs.lock().unwrap().len(),
            1,
            "never a second automatic install"
        );
        // The update worked: the new version deletes the setup, its note and the attempt.
        let updated = version("0.5.0");
        assert_eq!(
            staged_step(&env(dir, &public, &updated, &run)),
            StagedOutcome::Nothing
        );
        assert_eq!(files_in(dir), Vec::<String>::new());
        assert_eq!(runs.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_staged_setup_changed_on_disk_is_deleted_and_never_run() {
        let public = test_key().verifying_key().to_bytes();
        let current = version("0.4.0");
        let runs = Runs::default();
        let run = recorder(&runs);
        // One byte of the file changed: the note's digest no longer matches.
        let folder = Folder::new("tampered");
        let ready = stage(&folder.0, "0.5.0", Channel::Stable);
        let mut bytes = std::fs::read(&ready.path).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&ready.path, &bytes).unwrap();
        assert_eq!(
            staged_step(&env(&folder.0, &public, &current, &run)),
            StagedOutcome::Nothing
        );
        assert_eq!(files_in(&folder.0), Vec::<String>::new());
        // The note rewritten to match the changed file: only the release signature can refuse it, and does.
        let folder = Folder::new("forged-note");
        let ready = stage(&folder.0, "0.5.0", Channel::Stable);
        let mut bytes = std::fs::read(&ready.path).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&ready.path, &bytes).unwrap();
        let mut forged = ready.clone();
        forged.manifest.sha256 = digest(&bytes);
        record_staged(&folder.0, &forged, Channel::Stable);
        assert_eq!(
            staged_step(&env(&folder.0, &public, &current, &run)),
            StagedOutcome::Nothing
        );
        assert_eq!(files_in(&folder.0), Vec::<String>::new());
        // A setup signed with another key.
        let folder = Folder::new("other-key");
        stage(&folder.0, "0.5.0", Channel::Stable);
        let other = ed25519_dalek::SigningKey::from_bytes(&[7; 32])
            .verifying_key()
            .to_bytes();
        assert_eq!(
            staged_step(&env(&folder.0, &other, &current, &run)),
            StagedOutcome::Nothing
        );
        assert!(
            runs.lock().unwrap().is_empty(),
            "nothing unverified is ever run"
        );
    }

    #[test]
    fn the_staged_file_is_found_by_its_version_never_by_a_path_in_the_note() {
        let folder = Folder::new("by-version");
        let dir = &folder.0;
        let ready = stage(dir, "0.5.0", Channel::Stable);
        // The verified file under another name: the note's version names a file that is not there.
        std::fs::rename(&ready.path, dir.join("elsewhere.exe")).unwrap();
        let public = test_key().verifying_key().to_bytes();
        assert!(verify_staged(dir, &ready_record(dir), &public).is_err());
        let current = version("0.4.0");
        let runs = Runs::default();
        let run = recorder(&runs);
        assert_eq!(
            staged_step(&env(dir, &public, &current, &run)),
            StagedOutcome::Nothing
        );
        assert!(runs.lock().unwrap().is_empty());
    }

    fn ready_record(dir: &Path) -> StagedRecord {
        serde_json::from_slice(&std::fs::read(dir.join(STAGED_RECORD)).unwrap()).unwrap()
    }

    #[test]
    fn a_staged_setup_of_the_other_channel_is_deleted() {
        let folder = Folder::new("channel");
        stage(&folder.0, "0.5.0", Channel::Nightly);
        let public = test_key().verifying_key().to_bytes();
        let current = version("0.4.0");
        let runs = Runs::default();
        let run = recorder(&runs);
        assert_eq!(
            staged_step(&env(&folder.0, &public, &current, &run)),
            StagedOutcome::Nothing
        );
        assert_eq!(files_in(&folder.0), Vec::<String>::new());
        assert!(runs.lock().unwrap().is_empty());
    }

    #[test]
    fn a_setup_that_does_not_start_stays_behind_the_button() {
        let folder = Folder::new("no-start");
        let ready = stage(&folder.0, "0.5.0", Channel::Stable);
        let public = test_key().verifying_key().to_bytes();
        let current = version("0.4.0");
        let refuse = |_: &Path, _: &[OsString]| Err(std::io::Error::other("blocked"));
        match staged_step(&env(&folder.0, &public, &current, &refuse)) {
            StagedOutcome::Kept(kept) => assert_eq!(*kept, ready),
            other => panic!("expected the staged setup to be kept, got {other:?}"),
        }
    }

    #[test]
    fn sweeping_keeps_the_launch_notes() {
        let folder = Folder::new("sweep-notes");
        for name in [STAGED_RECORD, ATTEMPT_RECORD, RELAUNCH_RECORD, "old.exe"] {
            std::fs::write(folder.0.join(name), b"x").unwrap();
        }
        sweep(&folder.0, &[]);
        assert_eq!(
            files_in(&folder.0),
            vec![
                ATTEMPT_RECORD.to_owned(),
                RELAUNCH_RECORD.to_owned(),
                STAGED_RECORD.to_owned()
            ]
        );
    }

    // ---- the launch's arguments across the update ----

    const LINK: &str = "discord://-/channels/1/2/3";

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("cloudcord.exe")
            .chain(list.iter().copied())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_launchs_arguments_are_read_and_merged_with_those_an_update_carried() {
        let plain = Carried::from_args(args(&[]));
        assert_eq!(plain, NO_ARGS.clone());
        let boot = Carried::from_args(args(&["--start-inactive", "--start-minimized"]));
        assert!(boot.minimized && boot.inactive && boot.link.is_none());
        let link = Carried::from_args(args(&[LINK]));
        assert_eq!(link.link.as_deref(), Some(LINK));
        // A link the app does not open is not carried.
        assert_eq!(Carried::from_args(args(&["discord-bad://x"])).link, None);
        let merged = link.clone().merged(Some(boot.clone()));
        assert!(merged.minimized && merged.inactive);
        assert_eq!(merged.link.as_deref(), Some(LINK));
        assert_eq!(boot.clone().merged(None), boot);
    }

    #[test]
    fn an_install_leaves_the_arguments_for_the_new_version_once() {
        let folder = Folder::new("carry");
        let dir = &folder.0;
        stage(dir, "0.5.0", Channel::Stable);
        let public = test_key().verifying_key().to_bytes();
        let current = version("0.4.0");
        let runs = Runs::default();
        let run = recorder(&runs);
        let carried = Carried {
            minimized: true,
            inactive: true,
            link: Some(LINK.to_owned()),
        };
        let mut with_args = env(dir, &public, &current, &run);
        with_args.carried = &carried;
        assert_eq!(staged_step(&with_args), StagedOutcome::Installed);
        // The setup is started with its own arguments only.
        assert_eq!(runs.lock().unwrap()[0].1, setup_args(dir));
        let now = unix_now_for_tests();
        // The old version reading it (the setup failed) ignores and drops it.
        let written = std::fs::read(dir.join(RELAUNCH_RECORD)).unwrap();
        assert_eq!(take_relaunch(dir, &current, now), None);
        assert!(!dir.join(RELAUNCH_RECORD).exists());
        // The new version takes it once.
        std::fs::write(dir.join(RELAUNCH_RECORD), &written).unwrap();
        assert_eq!(
            take_relaunch(dir, &version("0.5.0"), now),
            Some(carried.clone())
        );
        assert_eq!(take_relaunch(dir, &version("0.5.0"), now), None);
    }

    fn unix_now_for_tests() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn relaunch(dir: &Path, from: &str, to: &str, written: u64, link: &str) {
        let record = RelaunchRecord {
            from: from.to_owned(),
            to: to.to_owned(),
            written,
            carried: Carried {
                minimized: true,
                inactive: false,
                link: Some(link.to_owned()),
            },
        };
        std::fs::write(
            dir.join(RELAUNCH_RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn carried_arguments_are_refused_when_stale_misdated_or_for_another_version() {
        let folder = Folder::new("carry-refused");
        let dir = &folder.0;
        let now = 1_800_000_000;
        let new = version("0.5.0");
        let window = CARRY_FOR.as_secs();
        for (from, to, written) in [
            ("0.4.0", "0.5.0", now - window - 1),
            ("0.4.0", "0.5.0", now + 3600),
            ("0.4.0", "0.5.1", now),
            ("0.5.0", "0.5.0", now),
            ("x", "y", now),
        ] {
            relaunch(dir, from, to, written, LINK);
            assert_eq!(
                take_relaunch(dir, &new, now),
                None,
                "{from} -> {to} at {written}"
            );
            assert!(!dir.join(RELAUNCH_RECORD).exists());
        }
        std::fs::write(dir.join(RELAUNCH_RECORD), b"{not json").unwrap();
        assert_eq!(take_relaunch(dir, &new, now), None);
        assert!(!dir.join(RELAUNCH_RECORD).exists());
        // Fresh and for this version, but its link is not one the app opens: the flags stay, the link does not.
        relaunch(dir, "0.4.0", "0.5.0", now - window, "https://example.com/");
        let carried = take_relaunch(dir, &new, now).unwrap();
        assert!(carried.minimized);
        assert_eq!(carried.link, None);
    }

    #[test]
    fn an_install_without_arguments_drops_an_older_note() {
        let folder = Folder::new("carry-none");
        let dir = &folder.0;
        stage(dir, "0.5.0", Channel::Stable);
        relaunch(dir, "0.3.0", "0.4.0", 0, LINK);
        let public = test_key().verifying_key().to_bytes();
        let current = version("0.4.0");
        let runs = Runs::default();
        let run = recorder(&runs);
        assert_eq!(
            staged_step(&env(dir, &public, &current, &run)),
            StagedOutcome::Installed
        );
        assert!(!dir.join(RELAUNCH_RECORD).exists());
    }

    #[test]
    fn a_staged_install_is_handed_over_and_the_start_does_not_wait() {
        let progress = Progress::handed_over();
        assert_eq!(progress.phase(), Phase::Handover);
        assert_eq!(progress.wait_decided(Instant::now()), Phase::Handover);
    }

    // ---- the check at launch ----

    struct Launch {
        folder: Folder,
        public: [u8; 32],
        current: Version,
        runs: Runs,
        progress: Progress,
    }

    impl Launch {
        fn new(tag: &str) -> Self {
            Self {
                folder: Folder::new(tag),
                public: test_key().verifying_key().to_bytes(),
                current: version("0.4.0"),
                runs: Runs::default(),
                progress: Progress::default(),
            }
        }

        async fn check(
            &self,
            feed: &Url,
            attempt: Option<&AttemptRecord>,
            deadline: Duration,
        ) -> Option<Ready> {
            let client = client_for(feed);
            let source = Source {
                client: &client,
                feed,
                policy: Policy::loopback_for_tests(),
                public_key: &self.public,
                dir: &self.folder.0,
                kind: Asset::Setup,
                running: None,
            };
            let run = recorder(&self.runs);
            let env = env(&self.folder.0, &self.public, &self.current, &run);
            let (kept, phase) = run_check(
                &source,
                &env,
                None,
                attempt,
                tokio::time::Instant::now() + deadline,
                &self.progress,
            )
            .await;
            self.progress.set(phase);
            kept
        }
    }

    #[tokio::test]
    async fn an_offered_update_is_downloaded_verified_and_installed_at_launch() {
        let launch = Launch::new("check-install");
        let setup = signed_setup(b"setup 0.5.0", "0.5.0", &test_key());
        let server = serve_release("0.5.0", setup.clone());
        let kept = launch
            .check(&server.url("/update.json"), None, Duration::from_secs(5))
            .await;
        assert_eq!(kept, None);
        assert_eq!(launch.progress.phase(), Phase::Quit);
        let path = launch.folder.0.join("cloudcord-setup-0.5.0.exe");
        assert_eq!(std::fs::read(&path).unwrap(), setup);
        assert_eq!(
            launch.runs.lock().unwrap().clone(),
            vec![(path, setup_args(&launch.folder.0))]
        );
        let attempt: AttemptRecord =
            serde_json::from_slice(&std::fs::read(launch.folder.0.join(ATTEMPT_RECORD)).unwrap())
                .unwrap();
        assert_eq!(attempt, tried("0.5.0", "0.4.0"));
    }

    #[tokio::test]
    async fn nothing_newer_or_a_bad_setup_starts_normally() {
        let launch = Launch::new("check-none");
        let server = serve_release("0.4.0", signed_setup(b"same", "0.4.0", &test_key()));
        let kept = launch
            .check(&server.url("/update.json"), None, Duration::from_secs(5))
            .await;
        assert_eq!(kept, None);
        assert_eq!(launch.progress.phase(), Phase::Start);
        assert_eq!(server.requests(), vec!["/update.json".to_owned()]);
        // A newer release whose setup is signed with another key: downloaded, refused, deleted, never run.
        let launch = Launch::new("check-badsig");
        let other = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let server = serve_release("0.5.0", signed_setup(b"setup 0.5.0", "0.5.0", &other));
        let kept = launch
            .check(&server.url("/update.json"), None, Duration::from_secs(5))
            .await;
        assert_eq!(kept, None);
        assert_eq!(launch.progress.phase(), Phase::Start);
        assert!(launch.runs.lock().unwrap().is_empty());
        assert_eq!(files_in(&launch.folder.0), Vec::<String>::new());
    }

    #[tokio::test]
    async fn an_offline_feed_starts_normally() {
        let launch = Launch::new("check-offline");
        // A port nothing listens on.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let feed = Url::parse(&format!("http://127.0.0.1:{port}/update.json")).unwrap();
        let kept = launch.check(&feed, None, Duration::from_secs(5)).await;
        assert_eq!(kept, None);
        assert_eq!(launch.progress.phase(), Phase::Start);
        assert!(launch.runs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_feed_that_does_not_answer_is_given_up_at_the_deadline() {
        let launch = Launch::new("check-stall");
        let server = Server::start(HashMap::from([(
            "/update.json",
            Route::Stall(Duration::from_secs(4)),
        )]));
        let started = Instant::now();
        let kept = launch
            .check(
                &server.url("/update.json"),
                None,
                Duration::from_millis(300),
            )
            .await;
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(kept, None);
        assert_eq!(launch.progress.phase(), Phase::Start);
        assert!(launch.runs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_version_tried_before_from_this_version_is_not_downloaded_again() {
        let launch = Launch::new("check-tried");
        let server = serve_release("0.5.0", signed_setup(b"setup 0.5.0", "0.5.0", &test_key()));
        let attempt = tried("0.5.0", "0.4.0");
        let kept = launch
            .check(
                &server.url("/update.json"),
                Some(&attempt),
                Duration::from_secs(5),
            )
            .await;
        assert_eq!(kept, None);
        assert_eq!(launch.progress.phase(), Phase::Start);
        assert_eq!(server.requests(), vec!["/update.json".to_owned()]);
        assert!(launch.runs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_download_the_start_stopped_waiting_for_is_kept_for_the_button() {
        let launch = Launch::new("check-abandoned");
        // The start gave up waiting before the check offered anything.
        assert_eq!(launch.progress.wait_decided(Instant::now()), Phase::Start);
        let server = serve_release("0.5.0", signed_setup(b"setup 0.5.0", "0.5.0", &test_key()));
        let kept = launch
            .check(&server.url("/update.json"), None, Duration::from_secs(5))
            .await;
        let kept = kept.expect("the verified setup is handed back for the button");
        assert_eq!(kept.manifest.version, version("0.5.0"));
        assert!(
            launch.runs.lock().unwrap().is_empty(),
            "never installed once the start moved on"
        );
        assert!(!launch.folder.0.join(ATTEMPT_RECORD).exists());
        assert_eq!(launch.progress.phase(), Phase::Start);
    }

    #[test]
    fn the_start_waits_for_a_decision_until_its_deadline_only() {
        let progress = Arc::new(Progress::default());
        let started = Instant::now();
        assert_eq!(
            progress.wait_decided(started + Duration::from_millis(100)),
            Phase::Start
        );
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert_eq!(progress.phase(), Phase::Start);
    }

    #[test]
    fn next_check_interval_polls_faster_on_nightly_and_when_staged() {
        assert_eq!(next_check_interval(Channel::Stable, false), CHECK_INTERVAL);
        assert_eq!(
            next_check_interval(Channel::Nightly, false),
            NIGHTLY_CHECK_INTERVAL
        );
        assert_eq!(
            next_check_interval(Channel::Stable, true),
            STAGED_CHECK_INTERVAL
        );
        assert_eq!(
            next_check_interval(Channel::Nightly, true),
            STAGED_CHECK_INTERVAL
        );
        assert!(STAGED_CHECK_INTERVAL < NIGHTLY_CHECK_INTERVAL);
        assert!(NIGHTLY_CHECK_INTERVAL < CHECK_INTERVAL);
    }

    #[tokio::test]
    async fn staged_superseded_detects_newer_nightly_before_installing_stale_build() {
        let dir = Scratch::new("staged-superseded");
        let key = test_key();
        let old_setup = signed_setup(b"old nightly", "0.5.3-nightly.202612081510", &key);
        let old_path = dir.0.join(final_name(&version("0.5.3-nightly.202612081510")));
        std::fs::write(&old_path, &old_setup).unwrap();
        let ready = Ready {
            manifest: Manifest {
                version: version("0.5.3-nightly.202612081510"),
                name: SETUP_ASSET.to_owned(),
                url: Url::parse("https://github.com/LoreanXavier/cloudcord/releases/download/nightly/cloudcord-setup.exe").unwrap(),
                size: old_setup.len() as u64,
                sha256: Sha256::digest(&old_setup).into(),
                prerelease: true,
                appimage: None,
            },
            path: old_path,
        };
        record_staged(&dir.0, &ready, Channel::Nightly);

        let new_setup = signed_setup(b"new nightly", "0.5.3-nightly.202612081531", &key);
        let server = serve_release("0.5.3-nightly.202612081531", new_setup);
        let feed = server.url("/update.json");
        let client = client_for(&feed);
        assert!(
            staged_superseded_with(
                &dir.0,
                &version("0.5.3-nightly.202612081400"),
                Channel::Nightly,
                &client,
                &feed,
                Policy::loopback_for_tests(),
                Duration::from_secs(2),
            )
            .await
        );

        // Same version on the feed: not superseded, install staged build directly.
        let same_server = serve_release("0.5.3-nightly.202612081510", old_setup);
        let same_feed = same_server.url("/update.json");
        let same_client = client_for(&same_feed);
        assert!(
            !staged_superseded_with(
                &dir.0,
                &version("0.5.3-nightly.202612081400"),
                Channel::Nightly,
                &same_client,
                &same_feed,
                Policy::loopback_for_tests(),
                Duration::from_secs(2),
            )
            .await
        );
    }
}
