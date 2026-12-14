//! Read-only checks against the real Discord hosts, skipped unless asked for (`cargo test -p dc-auth --test live --
//! --ignored`). They open the remote auth socket up to the code it shows and keep it through a few heartbeats, ask
//! the logged-out page's `GET /experiments`, and fetch a public CDN picture. Nothing is posted and nothing is
//! scanned; the log carries op names, timings and statuses only.

use dc_auth::api::AuthApi;
use dc_auth::remote::{self, RemoteAuth, RemoteEvent};
use dc_proto::identity::Identity;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn log() {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(std::io::stderr)
        .try_init();
}

#[tokio::test]
#[ignore = "opens the real remote auth socket"]
async fn live_remote_auth_socket_shows_a_code_and_stays_open() {
    log();
    let api = Arc::new(AuthApi::pinned(Identity::new()).unwrap());
    let mut config = remote::Config::default();
    if let Ok(origin) = std::env::var("GRAVECORD_LIVE_ORIGIN") {
        config.origin = origin;
    }
    let hold = std::env::var("GRAVECORD_LIVE_HOLD_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(130);
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let started = Instant::now();
    let _remote = RemoteAuth::spawn(api, config, events);
    let mut code_at = None;
    let mut restarts_after_code = 0;
    let deadline = tokio::time::sleep(Duration::from_secs(hold));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            () = &mut deadline => break,
            event = received.recv() => {
                let Some(event) = event else { break };
                let ms = started.elapsed().as_millis();
                match event {
                    RemoteEvent::Initializing => {
                        eprintln!("[{ms}ms] event initializing");
                        if code_at.is_some() {
                            restarts_after_code += 1;
                        }
                    }
                    RemoteEvent::Code { fingerprint } => {
                        eprintln!("[{ms}ms] event code ({} chars)", fingerprint.len());
                        code_at.get_or_insert(ms);
                    }
                    other => eprintln!("[{ms}ms] unexpected {other:?}"),
                }
            }
        }
    }
    assert!(code_at.is_some(), "no code was shown");
    assert_eq!(restarts_after_code, 0, "the session ended after the code");
}

#[tokio::test]
#[ignore = "asks the real API"]
async fn live_experiments_answers_in_time() {
    log();
    let api = AuthApi::pinned(Identity::new()).unwrap();
    let started = Instant::now();
    let installation = tokio::time::timeout(Duration::from_secs(30), api.installation()).await;
    eprintln!(
        "[{}ms] experiments done, in time: {}, installation id known: {}",
        started.elapsed().as_millis(),
        installation.is_ok(),
        matches!(installation, Ok(Some(_)))
    );
    assert!(installation.is_ok());
}

#[tokio::test]
#[ignore = "fetches from the real CDN"]
async fn live_cdn_picture_without_a_token() {
    log();
    let client = dc_http::Client::new(dc_proto::secrets::Token::new(""), Identity::new()).unwrap();
    // `GRAVECORD_LIVE_AVATAR=<user>/<hash>` checks an account picture; the default is a default avatar.
    let url = match std::env::var("GRAVECORD_LIVE_AVATAR") {
        Ok(path) => format!("https://cdn.discordapp.com/avatars/{path}.png?size=240"),
        Err(_) => "https://cdn.discordapp.com/embed/avatars/0.png".to_owned(),
    };
    let started = Instant::now();
    let bytes = client.fetch_public(&url).await;
    eprintln!(
        "[{}ms] cdn: {:?}",
        started.elapsed().as_millis(),
        bytes
            .as_ref()
            .map(|bytes| (bytes.len(), bytes.starts_with(b"\x89PNG")))
            .map_err(|error| error.to_string())
    );
    assert!(bytes.unwrap().starts_with(b"\x89PNG"));
}
