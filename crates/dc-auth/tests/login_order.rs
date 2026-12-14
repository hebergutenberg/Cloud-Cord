//! Request ordering and identity-header parity across QR login's captcha resend against a fake Discord.
//! Proves `/experiments` (and `/apex/experiments` fallback when needed) finishes before send #1, runs on login page
//! load even when `X-Installation-ID` is already known from storage, and that send #1 and send #2 carry identical
//! identity headers and cookies with only the three captcha headers added.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use dc_auth::CaptchaAnswer;
use dc_auth::flow::{Command, Config, Event, spawn};
use dc_auth::remote::{self, RemoteEvent};
use dc_proto::identity::Identity;
use futures_util::{SinkExt, StreamExt};
use rsa::pkcs8::{DecodePublicKey, EncodePublicKey};
use rsa::{Oaep, RsaPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn cookies(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for (k, v) in &self.headers {
            if k == "cookie" {
                for part in v.split(';') {
                    if let Some((name, val)) = part.trim().split_once('=') {
                        pairs.push((name.to_owned(), val.to_owned()));
                    }
                }
            }
        }
        pairs.sort();
        pairs
    }
}

struct Reply {
    status: u16,
    delay: Duration,
    set_cookies: Vec<String>,
    body: Value,
}

struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn all(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn requests_to(&self, path: &str) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|req| req.path == path)
            .cloned()
            .collect()
    }
}

async fn start_rest(
    prefix: &str,
    handler: impl Fn(&Seen) -> Reply + Send + Sync + 'static,
) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}{prefix}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(handler);
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let handler = handler.clone();
            let log = log.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                loop {
                    let (head, rest) = loop {
                        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                            let rest = buffer.split_off(at + 4);
                            break (String::from_utf8_lossy(&buffer).into_owned(), rest);
                        }
                        let mut chunk = [0u8; 4096];
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let mut lines = head.split("\r\n");
                    let mut first = lines.next().unwrap().split(' ');
                    let method = first.next().unwrap().to_owned();
                    let path = first.next().unwrap().split('?').next().unwrap().to_owned();
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|line| line.split_once(": "))
                        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_owned()))
                        .collect();
                    let length: usize = headers
                        .iter()
                        .find(|(k, _)| k == "content-length")
                        .and_then(|(_, v)| v.parse().ok())
                        .unwrap_or(0);
                    let mut body = rest;
                    while body.len() < length {
                        let mut chunk = [0u8; 4096];
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => body.extend_from_slice(&chunk[..n]),
                        }
                    }
                    buffer = body.split_off(length);
                    let req = Seen {
                        method,
                        path,
                        headers,
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    };
                    let reply = handler(&req);
                    if !reply.delay.is_zero() {
                        tokio::time::sleep(reply.delay).await;
                    }
                    log.lock().unwrap().push(req);
                    let mut extra = String::new();
                    for cookie in &reply.set_cookies {
                        extra.push_str("set-cookie: ");
                        extra.push_str(cookie);
                        extra.push_str("\r\n");
                    }
                    let text = reply.body.to_string();
                    let response = format!(
                        "HTTP/1.1 {} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\n\r\n{text}",
                        reply.status,
                        text.len()
                    );
                    if stream.write_all(response.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    Server { base, seen }
}

fn encrypt_to(public: &RsaPublicKey, plain: &[u8]) -> String {
    let cipher = public
        .encrypt(&mut rsa::rand_core::OsRng, Oaep::new::<Sha256>(), plain)
        .unwrap();
    STANDARD.encode(cipher)
}

async fn start_fast_gateway(key_slot: Arc<Mutex<Option<RsaPublicKey>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/?v=2", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let send = |value: Value| Message::text(value.to_string());
        socket
            .send(send(
                json!({"op": "hello", "timeout_ms": 120000, "heartbeat_interval": 5000}),
            ))
            .await
            .unwrap();
        let mut public: Option<RsaPublicKey> = None;
        let nonce = [7u8; 32];
        while let Some(Ok(frame)) = socket.next().await {
            let Message::Text(text) = frame else {
                continue;
            };
            let message: Value = serde_json::from_str(&text).unwrap();
            match message["op"].as_str().unwrap() {
                "heartbeat" => {
                    socket
                        .send(send(json!({"op": "heartbeat_ack"})))
                        .await
                        .unwrap();
                }
                "init" => {
                    let der = STANDARD
                        .decode(message["encoded_public_key"].as_str().unwrap())
                        .unwrap();
                    let key = RsaPublicKey::from_public_key_der(&der).unwrap();
                    socket
                        .send(send(
                            json!({"op": "nonce_proof", "encrypted_nonce": encrypt_to(&key, &nonce)}),
                        ))
                        .await
                        .unwrap();
                    *key_slot.lock().unwrap() = Some(key.clone());
                    public = Some(key);
                }
                "nonce_proof" => {
                    let key = public.clone().unwrap();
                    let der = key.to_public_key_der().unwrap().as_bytes().to_vec();
                    let fp = URL_SAFE_NO_PAD.encode(Sha256::digest(&der));
                    socket
                        .send(send(
                            json!({"op": "pending_remote_init", "fingerprint": fp}),
                        ))
                        .await
                        .unwrap();
                    // Approve immediately so `pending_login` arrives while slow `/experiments` is still in flight.
                    let record = encrypt_to(&key, b"123456789012345678:0:0:TestUser");
                    socket
                        .send(send(
                            json!({"op": "pending_ticket", "encrypted_user_payload": record}),
                        ))
                        .await
                        .unwrap();
                    socket
                        .send(send(
                            json!({"op": "pending_login", "ticket": "TEST-TICKET"}),
                        ))
                        .await
                        .unwrap();
                }
                _ => {}
            }
        }
    });
    url
}

async fn next_event(events: &mut UnboundedReceiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(20), events.recv())
        .await
        .expect("an event in time")
        .expect("controller alive")
}

/// Verifies send #1 and send #2 carry identical identity headers, cookies and body, with only the three captcha
/// headers added on send #2.
fn assert_captcha_retry_identity_identical(
    first: &Seen,
    second: &Seen,
    expected_fp: &str,
    expected_install: &str,
    expected_cookies: &[(&str, &str)],
) {
    assert_eq!(first.method, "POST");
    assert_eq!(second.method, "POST");
    assert_eq!(first.body, json!({"ticket": "TEST-TICKET"}));
    assert_eq!(second.body, first.body);

    assert_eq!(first.header("x-fingerprint"), Some(expected_fp));
    assert_eq!(second.header("x-fingerprint"), Some(expected_fp));
    assert_eq!(first.header("x-installation-id"), Some(expected_install));
    assert_eq!(second.header("x-installation-id"), Some(expected_install));

    let expected_cookie_pairs: Vec<(String, String)> = {
        let mut pairs: Vec<(String, String)> = expected_cookies
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        pairs.sort();
        pairs
    };
    assert_eq!(first.cookies(), expected_cookie_pairs);
    assert_eq!(second.cookies(), expected_cookie_pairs);

    // Decode `X-Super-Properties` on both and confirm identical launch ids, app state, locale and no heartbeat id.
    let decode_sp = |req: &Seen| -> Value {
        let raw = STANDARD
            .decode(req.header("x-super-properties").expect("super properties"))
            .unwrap();
        serde_json::from_slice(&raw).unwrap()
    };
    let sp1 = decode_sp(first);
    let sp2 = decode_sp(second);
    assert_eq!(sp1, sp2);
    assert!(
        sp1["client_launch_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        sp1["launch_signature"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(sp1.get("client_heartbeat_session_id").is_none());
    assert_eq!(sp1["client_app_state"], "focused");

    // Every non-cookie header except the three captcha headers must be byte-for-byte identical.
    let non_cookie_map = |req: &Seen| -> BTreeMap<String, Vec<String>> {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (k, v) in &req.headers {
            if k != "cookie" {
                map.entry(k.clone()).or_default().push(v.clone());
            }
        }
        map
    };
    let map1 = non_cookie_map(first);
    let mut map2 = non_cookie_map(second);
    assert!(!map1.contains_key("x-captcha-key"));
    assert!(!map1.contains_key("x-captcha-rqtoken"));
    assert!(!map1.contains_key("x-captcha-session-id"));
    assert_eq!(
        map2.remove("x-captcha-key"),
        Some(vec!["TEST-CAPTCHA-ANSWER".to_owned()])
    );
    assert_eq!(
        map2.remove("x-captcha-rqtoken"),
        Some(vec!["TEST-RQTOKEN".to_owned()])
    );
    assert_eq!(
        map2.remove("x-captcha-session-id"),
        Some(vec!["TEST-SESSION".to_owned()])
    );
    assert_eq!(
        map1, map2,
        "send #1 and send #2 must differ only by the three captcha headers"
    );
}

#[tokio::test]
async fn qr_login_waits_for_experiments_and_sends_identical_headers_on_captcha_retry() {
    // Phase 1: fresh install (no stored installation id yet), with slow `/experiments` and slow `/apex/experiments`.
    // `pending_login` fires immediately while both are still in flight; send #1 must wait for both and match send #2.
    dc_http::set_focused(true);
    let slot = Arc::new(Mutex::new(None));
    let gateway_url = start_fast_gateway(slot.clone()).await;
    let rest = start_rest("/fresh", move |seen| match seen.path.as_str() {
        "/fresh/experiments" => Reply {
            status: 200,
            delay: Duration::from_millis(120),
            set_cookies: vec![
                "__dcfduid=dc-fresh; Path=/fresh".to_owned(),
                "_cfuvid=cf-fresh; Path=/fresh".to_owned(),
            ],
            body: json!({"fingerprint": "12345.fresh-fp"}),
        },
        "/fresh/apex/experiments" => Reply {
            status: 200,
            delay: Duration::from_millis(100),
            set_cookies: vec!["__sdcfduid=sd-fresh; Path=/fresh".to_owned()],
            body: json!({"installation": "install-from-apex"}),
        },
        "/fresh/users/@me/remote-auth/login" if seen.header("x-captcha-key").is_none() => Reply {
            status: 400,
            delay: Duration::ZERO,
            set_cookies: vec![],
            body: json!({
                "captcha_key": ["captcha-required"],
                "captcha_service": "hcaptcha",
                "captcha_sitekey": "TEST-SITEKEY",
                "captcha_session_id": "TEST-SESSION",
                "captcha_rqdata": "TEST-RQDATA",
                "captcha_rqtoken": "TEST-RQTOKEN"
            }),
        },
        "/fresh/users/@me/remote-auth/login" => {
            let key = slot.lock().unwrap().clone().unwrap();
            Reply {
                status: 200,
                delay: Duration::ZERO,
                set_cookies: vec![],
                body: json!({"encrypted_token": encrypt_to(&key, b"TEST.FRESH.TOKEN")}),
            }
        }
        _ => Reply {
            status: 404,
            delay: Duration::ZERO,
            set_cookies: vec![],
            body: json!({}),
        },
    })
    .await;

    let (commands, mut events) = spawn(Config {
        api_base: rest.base.clone(),
        remote: remote::Config {
            url: gateway_url,
            origin: remote::ORIGIN.to_owned(),
        },
        identity: Identity::new(),
    })
    .unwrap();
    commands.send(Command::StartQr).unwrap();
    loop {
        match next_event(&mut events).await {
            Event::Qr(RemoteEvent::Captcha(challenge)) => {
                // Flip window focus while solving the captcha in an external browser; send #2 must still match #1.
                dc_http::set_focused(false);
                commands
                    .send(Command::CaptchaSolved(CaptchaAnswer {
                        key: "TEST-CAPTCHA-ANSWER".to_owned(),
                        rqtoken: challenge.rqtoken,
                        session_id: challenge.session_id,
                    }))
                    .unwrap();
            }
            Event::Success(token) => {
                assert_eq!(token.expose(), "TEST.FRESH.TOKEN");
                break;
            }
            Event::Qr(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }

    let order: Vec<String> = rest.all().into_iter().map(|req| req.path).collect();
    assert_eq!(
        order,
        vec![
            "/fresh/experiments",
            "/fresh/apex/experiments",
            "/fresh/users/@me/remote-auth/login",
            "/fresh/users/@me/remote-auth/login",
        ],
        "send #1 must wait for both /experiments and /apex/experiments"
    );
    let exp = &rest.requests_to("/fresh/experiments")[0];
    assert_eq!(
        exp.header("x-context-properties"),
        Some("eyJsb2NhdGlvbiI6IkxvZ2luIn0=")
    );
    let apex = &rest.requests_to("/fresh/apex/experiments")[0];
    assert_eq!(apex.header("x-fingerprint"), Some("12345.fresh-fp"));

    let posts = rest.requests_to("/fresh/users/@me/remote-auth/login");
    assert_eq!(posts.len(), 2);
    assert_captcha_retry_identity_identical(
        &posts[0],
        &posts[1],
        "12345.fresh-fp",
        "install-from-apex",
        &[
            ("__dcfduid", "dc-fresh"),
            ("__sdcfduid", "sd-fresh"),
            ("_cfuvid", "cf-fresh"),
        ],
    );

    // Phase 2: installation id is already known before the login page opens (reproducing a profile with
    // `installation_id_v3` on disk). `/experiments` must still run immediately on `spawn` before any QR request.
    assert_eq!(
        dc_http::installation_id().as_deref(),
        Some("install-from-apex")
    );
    dc_http::set_focused(true);

    let slot2 = Arc::new(Mutex::new(None));
    let gateway_url2 = start_fast_gateway(slot2.clone()).await;
    let rest2 = start_rest("/stored", move |seen| match seen.path.as_str() {
        "/stored/experiments" => Reply {
            status: 200,
            delay: Duration::ZERO,
            set_cookies: vec![
                "__dcfduid=dc-stored; Path=/stored".to_owned(),
                "__sdcfduid=sd-stored; Path=/stored".to_owned(),
                "_cfuvid=cf-stored; Path=/stored".to_owned(),
            ],
            body: json!({"fingerprint": "67890.stored-fp"}),
        },
        "/stored/users/@me/remote-auth/login" if seen.header("x-captcha-key").is_none() => Reply {
            status: 400,
            delay: Duration::ZERO,
            set_cookies: vec![],
            body: json!({
                "captcha_key": ["captcha-required"],
                "captcha_service": "hcaptcha",
                "captcha_sitekey": "TEST-SITEKEY",
                "captcha_session_id": "TEST-SESSION",
                "captcha_rqdata": "TEST-RQDATA",
                "captcha_rqtoken": "TEST-RQTOKEN"
            }),
        },
        "/stored/users/@me/remote-auth/login" => {
            let key = slot2.lock().unwrap().clone().unwrap();
            Reply {
                status: 200,
                delay: Duration::ZERO,
                set_cookies: vec![],
                body: json!({"encrypted_token": encrypt_to(&key, b"TEST.STORED.TOKEN")}),
            }
        }
        _ => Reply {
            status: 404,
            delay: Duration::ZERO,
            set_cookies: vec![],
            body: json!({}),
        },
    })
    .await;

    let (commands2, mut events2) = spawn(Config {
        api_base: rest2.base.clone(),
        remote: remote::Config {
            url: gateway_url2,
            origin: remote::ORIGIN.to_owned(),
        },
        identity: Identity::new(),
    })
    .unwrap();

    // Wait for page-load `/experiments` BEFORE starting QR at all.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while rest2.requests_to("/stored/experiments").is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "login page load must fetch /experiments even when X-Installation-ID is already known"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        rest2.requests_to("/stored/experiments")[0].header("x-installation-id"),
        Some("install-from-apex")
    );
    assert!(rest2.requests_to("/stored/apex/experiments").is_empty());

    commands2.send(Command::StartQr).unwrap();
    loop {
        match next_event(&mut events2).await {
            Event::Qr(RemoteEvent::Captcha(challenge)) => {
                dc_http::set_focused(false);
                commands2
                    .send(Command::CaptchaSolved(CaptchaAnswer {
                        key: "TEST-CAPTCHA-ANSWER".to_owned(),
                        rqtoken: challenge.rqtoken,
                        session_id: challenge.session_id,
                    }))
                    .unwrap();
            }
            Event::Success(token) => {
                assert_eq!(token.expose(), "TEST.STORED.TOKEN");
                break;
            }
            Event::Qr(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    dc_http::set_focused(true);

    let order2: Vec<String> = rest2.all().into_iter().map(|req| req.path).collect();
    assert_eq!(
        order2,
        vec![
            "/stored/experiments",
            "/stored/users/@me/remote-auth/login",
            "/stored/users/@me/remote-auth/login",
        ]
    );
    let posts2 = rest2.requests_to("/stored/users/@me/remote-auth/login");
    assert_captcha_retry_identity_identical(
        &posts2[0],
        &posts2[1],
        "67890.stored-fp",
        "install-from-apex",
        &[
            ("__dcfduid", "dc-stored"),
            ("__sdcfduid", "sd-stored"),
            ("_cfuvid", "cf-stored"),
        ],
    );
}
