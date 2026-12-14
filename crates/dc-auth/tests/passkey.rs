//! The passkey sign in ("Or sign in with a passkey") against a fake Discord: `POST /auth/passwordless/start`, the
//! credential of the system prompt, then `POST /auth/conditional/finish`. Test values only; nothing leaves the machine,
//! and no system prompt is opened (the credential is a made-up string).

use dc_auth::flow::{Command, Config, Event, spawn};
use dc_auth::{CaptchaAnswer, remote};
use dc_proto::identity::Identity;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    /// The body as sent, before any parsing.
    raw: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn body(&self) -> Value {
        serde_json::from_slice(&self.raw).unwrap_or(Value::Null)
    }
}

struct Rest {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Rest {
    fn requests_to(&self, path: &str) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| seen.path == path)
            .cloned()
            .collect()
    }
}

/// A local HTTP/1.1 server answering each request with `handler`.
async fn rest_server(handler: impl Fn(&Seen) -> (u16, Value) + Send + Sync + 'static) -> Rest {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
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
                    let seen = Seen {
                        method,
                        path,
                        headers,
                        raw: body,
                    };
                    let (status, answer) = handler(&seen);
                    log.lock().unwrap().push(seen);
                    let text = answer.to_string();
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{text}",
                        text.len()
                    );
                    if stream.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    Rest { base, seen }
}

fn config(rest: &Rest) -> Config {
    Config {
        api_base: rest.base.clone(),
        remote: remote::Config {
            url: "ws://127.0.0.1:9/".to_owned(),
            origin: remote::ORIGIN.to_owned(),
        },
        identity: Identity::new(),
    }
}

async fn next(events: &mut UnboundedReceiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(20), events.recv())
        .await
        .expect("an event in time")
        .expect("the controller is alive")
}

/// The options document the API sends: any passkey of discord.com (no `allowCredentials`).
const OPTIONS: &str = r#"{"publicKey":{"challenge":"dGVzdC1jaGFsbGVuZ2U","timeout":60000,"rpId":"discord.com","allowCredentials":[],"userVerification":"preferred"}}"#;
/// A made-up credential in the shape the prompt gives.
const CREDENTIAL: &str = r#"{"id":"AQIDBA","rawId":"AQIDBA","type":"public-key","response":{"authenticatorData":"AQ","clientDataJSON":"e30","signature":"AQ","userHandle":"MTIz"},"clientExtensionResults":{},"authenticatorAttachment":"platform"}"#;

fn routes(seen: &Seen) -> (u16, Value) {
    match seen.path.as_str() {
        "/experiments" => (200, json!({"fingerprint": "123.test-fingerprint"})),
        "/auth/passwordless/start" => (
            200,
            json!({"challenge": OPTIONS, "ticket": "TEST-PASSKEY-TICKET"}),
        ),
        "/auth/conditional/finish" => (
            200,
            json!({"token": "TEST.PASSKEY.TOKEN", "user_id": "1", "required_actions": []}),
        ),
        _ => (404, json!({"message": "404: Not Found", "code": 0})),
    }
}

fn captcha_body() -> Value {
    json!({"captcha_key": ["captcha-required"], "captcha_service": "hcaptcha",
           "captcha_sitekey": "TEST-SITEKEY", "captcha_session_id": "TEST-SESSION",
           "captcha_rqdata": "TEST-RQDATA", "captcha_rqtoken": "TEST-RQTOKEN"})
}

fn answer() -> CaptchaAnswer {
    CaptchaAnswer {
        key: "TEST-ANSWER".into(),
        rqtoken: Some("TEST-RQTOKEN".into()),
        session_id: Some("TEST-SESSION".into()),
    }
}

#[tokio::test]
async fn a_passkey_signs_in_with_the_official_requests() {
    let rest = rest_server(routes).await;
    let (commands, mut events) = spawn(config(&rest)).unwrap();
    commands.send(Command::Passkey).unwrap();
    let Event::PasskeyPrompt(options) = next(&mut events).await else {
        panic!("no prompt")
    };
    // The prompt gets the challenge document as the API sent it.
    assert_eq!(options, OPTIONS);
    let request = dc_webauthn::AssertionRequest::parse(&options).expect("options the prompt reads");
    assert_eq!(request.rp_id, "discord.com");
    assert!(request.allow.is_empty(), "any passkey of the site");

    let start = &rest.requests_to("/auth/passwordless/start")[0];
    assert_eq!(start.method, "POST");
    // No body at all, as `YS` in module 917136 posts one.
    assert!(
        start.raw.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&start.raw)
    );
    assert!(start.header("authorization").is_none());
    assert_eq!(start.header("x-fingerprint"), Some("123.test-fingerprint"));
    assert!(start.header("x-super-properties").is_some());
    assert_eq!(start.header("origin"), Some(dc_proto::pin::WEBAPP_ORIGIN));

    commands
        .send(Command::PasskeyCredential(CREDENTIAL.to_owned()))
        .unwrap();
    let Event::Success(token) = next(&mut events).await else {
        panic!("no token")
    };
    assert_eq!(token.expose(), "TEST.PASSKEY.TOKEN");
    let finish = &rest.requests_to("/auth/conditional/finish")[0];
    assert_eq!(finish.method, "POST");
    // `{credential, ticket}` only: the button passes no `source` and no `giftCodeSKUId`.
    assert_eq!(
        finish.body(),
        json!({"credential": CREDENTIAL, "ticket": "TEST-PASSKEY-TICKET"})
    );
    assert!(finish.header("authorization").is_none());
    assert_eq!(finish.header("x-fingerprint"), Some("123.test-fingerprint"));
}

#[tokio::test]
async fn a_refused_or_cancelled_passkey_ends_quietly() {
    let rest = rest_server(|seen| match seen.path.as_str() {
        "/auth/conditional/finish" => {
            (400, json!({"message": "Invalid credential", "code": 50035}))
        }
        _ => routes(seen),
    })
    .await;
    let (commands, mut events) = spawn(config(&rest)).unwrap();
    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyPrompt(_)));
    commands
        .send(Command::PasskeyCredential(CREDENTIAL.to_owned()))
        .unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyFailed));

    // A prompt closed without a credential: the ticket is gone, so a late credential is not sent.
    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyPrompt(_)));
    commands.send(Command::PasskeyCancelled).unwrap();
    commands
        .send(Command::PasskeyCredential(CREDENTIAL.to_owned()))
        .unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyFailed));
    assert_eq!(rest.requests_to("/auth/conditional/finish").len(), 1);
}

#[tokio::test]
async fn a_failed_start_ends_quietly_and_a_suspended_account_gets_its_notice() {
    let rest = rest_server(|seen| match seen.path.as_str() {
        "/auth/passwordless/start" => (500, Value::Null),
        _ => routes(seen),
    })
    .await;
    let (commands, mut events) = spawn(config(&rest)).unwrap();
    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyFailed));

    let rest = rest_server(|seen| match seen.path.as_str() {
        "/auth/conditional/finish" => (403, json!({"suspended_user_token": "TEST-SUSPENDED"})),
        _ => routes(seen),
    })
    .await;
    let (commands, mut events) = spawn(config(&rest)).unwrap();
    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyPrompt(_)));
    commands
        .send(Command::PasskeyCredential(CREDENTIAL.to_owned()))
        .unwrap();
    assert!(matches!(next(&mut events).await, Event::Suspended));
}

#[tokio::test]
async fn a_captcha_on_finish_resends_the_same_credential_with_its_answer() {
    let rest = rest_server(|seen| match seen.path.as_str() {
        "/auth/conditional/finish" if seen.header("x-captcha-key").is_none() => {
            (400, captcha_body())
        }
        _ => routes(seen),
    })
    .await;
    let (commands, mut events) = spawn(config(&rest)).unwrap();
    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyPrompt(_)));
    commands
        .send(Command::PasskeyCredential(CREDENTIAL.to_owned()))
        .unwrap();
    let Event::Captcha(challenge) = next(&mut events).await else {
        panic!("no captcha")
    };
    assert_eq!(challenge.sitekey, "TEST-SITEKEY");
    assert_eq!(challenge.rqdata.as_deref(), Some("TEST-RQDATA"));
    commands.send(Command::CaptchaSolved(answer())).unwrap();
    let Event::Success(token) = next(&mut events).await else {
        panic!("no token")
    };
    assert_eq!(token.expose(), "TEST.PASSKEY.TOKEN");
    let finishes = rest.requests_to("/auth/conditional/finish");
    assert_eq!(finishes.len(), 2);
    assert_eq!(finishes[1].body(), finishes[0].body());
    assert_eq!(finishes[1].header("x-captcha-key"), Some("TEST-ANSWER"));
    assert_eq!(
        finishes[1].header("x-captcha-rqtoken"),
        Some("TEST-RQTOKEN")
    );
    assert_eq!(
        finishes[1].header("x-captcha-session-id"),
        Some("TEST-SESSION")
    );
}

#[tokio::test]
async fn a_captcha_on_start_asks_again_and_a_dismissed_one_ends_the_attempt() {
    let rest = rest_server(|seen| match seen.path.as_str() {
        "/auth/passwordless/start" if seen.header("x-captcha-key").is_none() => {
            (400, captcha_body())
        }
        _ => routes(seen),
    })
    .await;
    let (commands, mut events) = spawn(config(&rest)).unwrap();
    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::Captcha(_)));
    commands.send(Command::CaptchaSolved(answer())).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyPrompt(_)));
    let starts = rest.requests_to("/auth/passwordless/start");
    assert_eq!(starts[1].header("x-captcha-key"), Some("TEST-ANSWER"));
    assert!(starts[1].raw.is_empty());

    commands.send(Command::Passkey).unwrap();
    assert!(matches!(next(&mut events).await, Event::Captcha(_)));
    commands.send(Command::CaptchaDismissed).unwrap();
    assert!(matches!(next(&mut events).await, Event::PasskeyFailed));
}
