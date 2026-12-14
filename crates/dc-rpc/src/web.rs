//! Local WebSocket and HTTP RPC transport (`127.0.0.1:6463..=6472`): handles browser invite deep-links from
//! discord.com (`INVITE_BROWSER`) alongside the named-pipe IPC server.

use crate::commands::COMMANDS;
use crate::{Event, RpcError, Shared, codes};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, Cursor};
use std::ops::RangeInclusive;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use url::Url;

/// Official port range probed by discord.com browser tabs (`6463..=6472`).
pub const DEFAULT_PORTS: RangeInclusive<u16> = 6463..=6472;
const MAX_HTTP_HEAD: usize = 16 * 1024;
const MAX_HTTP_BODY: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    PrivateWeb,
    ClientOnly,
}

/// Validates an HTTP `Origin` header against Discord's official web origins (`https://([a-z]+\.)?(discord|discordapp).com`,
/// excluding `staging`).
pub fn is_discord_origin(origin: &str) -> bool {
    let Ok(parsed) = Url::parse(origin) else {
        return false;
    };
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if matches!(host, "discord.com" | "discordapp.com") {
        return true;
    }
    let Some(sub) = host
        .strip_suffix(".discord.com")
        .or_else(|| host.strip_suffix(".discordapp.com"))
    else {
        return false;
    };
    !sub.is_empty() && sub.bytes().all(|b| b.is_ascii_lowercase()) && sub != "staging"
}

/// Binds the first free loopback port in `ports` and spawns its accept loop.
pub fn bind(
    ports: RangeInclusive<u16>,
    shared: Arc<Shared>,
    stop: watch::Receiver<bool>,
) -> io::Result<(u16, JoinHandle<()>)> {
    let mut last_err = None;
    for port in ports {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(std_listener) => {
                std_listener.set_nonblocking(true)?;
                let listener = TcpListener::from_std(std_listener)?;
                let task = tokio::spawn(accept_loop(listener, shared, stop));
                return Ok((port, task));
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("no RPC web port available")))
}

async fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let shared = shared.clone();
                let stop = stop.clone();
                conns.spawn(async move {
                    handle_connection(stream, shared, stop).await;
                });
            }
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    break;
                }
            }
        }
    }
    drop(listener);
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while conns.join_next().await.is_some() {}
    })
    .await;
}

struct PrefixedStream {
    prefix: Cursor<Vec<u8>>,
    stream: TcpStream,
}

impl AsyncRead for PrefixedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let pos = self.prefix.position() as usize;
        let len = self.prefix.get_ref().len();
        if pos < len {
            let avail = &self.prefix.get_ref()[pos..];
            let take = avail.len().min(buf.remaining());
            buf.put_slice(&avail[..take]);
            self.prefix.set_position((pos + take) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

struct HttpHead {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    header_end: usize,
    raw: Vec<u8>,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    if let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(idx + 4)
    } else {
        buf.windows(2).position(|w| w == b"\n\n").map(|i| i + 2)
    }
}

async fn read_http_head(mut stream: TcpStream, timeout: Duration) -> io::Result<(HttpHead, TcpStream)> {
    let mut raw = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = tokio::time::timeout(timeout, async {
        loop {
            if let Some(end) = find_header_end(&raw) {
                return Ok(end);
            }
            if raw.len() >= MAX_HTTP_HEAD {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "http head too large"));
            }
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof before http headers"));
            }
            raw.extend_from_slice(&chunk[..n]);
        }
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "http header timeout"))??;

    let head_text = std::str::from_utf8(&raw[..header_end])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf8 headers"))?;
    let mut lines = head_text.lines();
    let request_line = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request line"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let target = parts.next().unwrap_or_default();
    let (path, raw_query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q),
        None => (target.to_owned(), ""),
    };
    let query: HashMap<String, String> = url::form_urlencoded::parse(raw_query.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let mut headers = HashMap::new();
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            break;
        }
        if let Some((name, val)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), val.trim().to_owned());
        }
    }
    Ok((
        HttpHead {
            method,
            path,
            query,
            headers,
            header_end,
            raw,
        },
        stream,
    ))
}

async fn write_http(
    stream: &mut TcpStream,
    status: &str,
    origin: Option<&str>,
    body: Option<&[u8]>,
) {
    let mut resp = format!("HTTP/1.1 {status}\r\n");
    if let Some(origin) = origin {
        resp.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\n\
             Access-Control-Allow-Credentials: true\r\n\
             Access-Control-Allow-Methods: POST, GET, PUT, PATCH, DELETE\r\n\
             Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
             Vary: Origin\r\n"
        ));
    }
    if let Some(bytes) = body {
        resp.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        ));
        let _ = stream.write_all(resp.as_bytes()).await;
        let _ = stream.write_all(bytes).await;
    } else {
        resp.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(resp.as_bytes()).await;
    }
    let _ = stream.shutdown().await;
}

async fn handle_connection(stream: TcpStream, shared: Arc<Shared>, stop: watch::Receiver<bool>) {
    let Ok((head, mut stream)) = read_http_head(stream, shared.config.handshake_timeout).await else {
        return;
    };
    let origin = head.headers.get("origin").map(String::as_str).unwrap_or("");
    let is_upgrade = head
        .headers
        .get("upgrade")
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));

    if is_upgrade {
        let v_ok = head.query.get("v").is_some_and(|v| v == "1");
        let enc_ok = head
            .query
            .get("encoding")
            .is_none_or(|e| e.eq_ignore_ascii_case("json"));
        if !v_ok || !enc_ok {
            write_http(&mut stream, "400 Bad Request", None, None).await;
            return;
        }
        let client_id = head
            .query
            .get("client_id")
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let scope = if client_id.is_empty() {
            if !is_discord_origin(origin) {
                write_http(&mut stream, "403 Forbidden", None, None).await;
                return;
            }
            Scope::PrivateWeb
        } else {
            // Valid client_id requires an existing application in Directory; origin stays private only for Discord origins.
            if shared.cache.application(shared.dir.as_ref(), client_id).await.is_none() {
                write_http(&mut stream, "401 Unauthorized", None, None).await;
                return;
            }
            if is_discord_origin(origin) {
                Scope::PrivateWeb
            } else {
                Scope::ClientOnly
            }
        };
        let prefixed = PrefixedStream {
            prefix: Cursor::new(head.raw),
            stream,
        };
        serve_ws(prefixed, shared, scope, stop).await;
        return;
    }

    if !head.path.starts_with("/rpc") {
        write_http(&mut stream, "404 Not Found", None, None).await;
        return;
    }

    if !is_discord_origin(origin) {
        write_http(&mut stream, "403 Forbidden", None, None).await;
        return;
    }

    if head.method == "OPTIONS" {
        write_http(&mut stream, "204 No Content", Some(origin), None).await;
        return;
    }

    if head.method != "POST" || head.query.get("v").is_none_or(|v| v != "1") {
        write_http(&mut stream, "400 Bad Request", Some(origin), None).await;
        return;
    }

    let content_len = head
        .headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_HTTP_BODY {
        write_http(&mut stream, "413 Payload Too Large", Some(origin), None).await;
        return;
    }

    let mut body = head.raw[head.header_end..].to_vec();
    if body.len() < content_len {
        let old_len = body.len();
        body.resize(content_len, 0);
        if stream.read_exact(&mut body[old_len..]).await.is_err() {
            write_http(&mut stream, "400 Bad Request", Some(origin), None).await;
            return;
        }
    } else if content_len > 0 {
        body.truncate(content_len);
    }

    let reply = match serde_json::from_slice::<Value>(&body) {
        Ok(payload) => handle_rpc_request(Scope::PrivateWeb, &shared, &payload),
        Err(_) => error_reply(
            Value::Null,
            Value::Null,
            RpcError::new(codes::INVALID_PAYLOAD, "Invalid JSON payload"),
        ),
    };
    let bytes = serde_json::to_vec(&reply).unwrap_or_else(|_| b"{}".to_vec());
    write_http(&mut stream, "200 OK", Some(origin), Some(&bytes)).await;
}

async fn serve_ws(
    stream: PrefixedStream,
    shared: Arc<Shared>,
    scope: Scope,
    mut stop: watch::Receiver<bool>,
) {
    let active = shared.active.fetch_add(1, Ordering::SeqCst) + 1;
    if active > shared.config.max_connections {
        shared.active.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        shared.active.fetch_sub(1, Ordering::SeqCst);
        return;
    };

    // Module 223769 (`handleConnect`): WebSocket/HTTP `READY` omits `user`.
    let ready = json!({
        "cmd": "DISPATCH",
        "evt": "READY",
        "nonce": null,
        "data": {
            "v": 1,
            "config": {
                "cdn_host": "cdn.discordapp.com",
                "api_endpoint": "//discord.com/api",
                "environment": "production",
            },
        },
    });
    if ws.send(WsMessage::Text(ready.to_string().into())).await.is_err() {
        shared.active.fetch_sub(1, Ordering::SeqCst);
        return;
    }

    loop {
        tokio::select! {
            msg = ws.next() => {
                match msg {
                    Some(Ok(WsMessage::Text(text))) => {
                        let reply = match serde_json::from_str::<Value>(&text) {
                            Ok(payload) => handle_rpc_request(scope, &shared, &payload),
                            Err(_) => error_reply(
                                Value::Null,
                                Value::Null,
                                RpcError::new(codes::INVALID_PAYLOAD, "Invalid JSON payload"),
                            ),
                        };
                        if ws.send(WsMessage::Text(reply.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        if ws.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    let _ = ws.close(None).await;
                    break;
                }
            }
        }
    }
    shared.active.fetch_sub(1, Ordering::SeqCst);
}

fn error_reply(nonce: Value, cmd: Value, error: RpcError) -> Value {
    let cmd = if cmd.is_null() {
        json!("DISPATCH")
    } else {
        cmd
    };
    json!({
        "cmd": cmd,
        "data": { "code": error.code, "message": error.message },
        "evt": "ERROR",
        "nonce": nonce,
    })
}

fn valid_invite_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn optional_id(args: &serde_json::Map<String, Value>, camel: &str, snake: &str) -> Result<Option<String>, &'static str> {
    let Some(val) = args.get(camel).or_else(|| args.get(snake)).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let Some(text) = val.as_str() else {
        return Err("Optional invite field must be a string");
    };
    if text.is_empty() || text.len() > 64 || !text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("Invalid optional invite field");
    }
    Ok(Some(text.to_owned()))
}

fn handle_rpc_request(scope: Scope, shared: &Shared, request: &Value) -> Value {
    let nonce = request.get("nonce").cloned().unwrap_or(Value::Null);
    let cmd = request.get("cmd").cloned().unwrap_or(Value::Null);
    if nonce.is_null() || nonce.as_str() == Some("") {
        return error_reply(
            nonce,
            cmd,
            RpcError::new(codes::INVALID_PAYLOAD, "Payload requires a nonce"),
        );
    }
    let name = cmd.as_str().unwrap_or("");
    if !COMMANDS.contains(&name) {
        let shown = match &cmd {
            Value::String(text) => text.clone(),
            Value::Null => "undefined".to_owned(),
            other => other.to_string(),
        };
        return error_reply(
            nonce,
            cmd,
            RpcError::new(codes::INVALID_COMMAND, format!("Invalid command: {shown}")),
        );
    }
    match name {
        "INVITE_BROWSER" => {
            if scope != Scope::PrivateWeb {
                return error_reply(
                    nonce,
                    cmd,
                    RpcError::new(codes::INVALID_PERMISSIONS, "Not authenticated or invalid scope"),
                );
            }
            let Some(args) = request.get("args").and_then(Value::as_object) else {
                return error_reply(
                    nonce,
                    cmd,
                    RpcError::new(codes::INVALID_PAYLOAD, "args must be an object"),
                );
            };
            let Some(code) = args.get("code").and_then(Value::as_str).filter(|c| valid_invite_code(c)) else {
                return error_reply(
                    nonce,
                    cmd,
                    RpcError::new(codes::INVALID_PAYLOAD, "Invalid invite code"),
                );
            };
            let target_channel_id = match optional_id(args, "targetChannelId", "target_channel_id") {
                Ok(v) => v,
                Err(msg) => return error_reply(nonce, cmd, RpcError::new(codes::INVALID_PAYLOAD, msg)),
            };
            let target_message_id = match optional_id(args, "targetMessageId", "target_message_id") {
                Ok(v) => v,
                Err(msg) => return error_reply(nonce, cmd, RpcError::new(codes::INVALID_PAYLOAD, msg)),
            };
            let guild_scheduled_event_id =
                match optional_id(args, "guildScheduledEventId", "guild_scheduled_event_id") {
                    Ok(v) => v,
                    Err(msg) => return error_reply(nonce, cmd, RpcError::new(codes::INVALID_PAYLOAD, msg)),
                };
            shared.emit(Event::InviteBrowser {
                code: code.to_owned(),
                target_channel_id,
                target_message_id,
                guild_scheduled_event_id,
            });
            json!({
                "cmd": "INVITE_BROWSER",
                "evt": null,
                "nonce": nonce,
                "data": { "code": code },
            })
        }
        _ => error_reply(
            nonce,
            cmd,
            RpcError::new(codes::INVALID_PERMISSIONS, "Not authenticated or invalid scope"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoxFuture, Config, Directory};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    struct DummyDir;
    impl Directory for DummyDir {
        fn application(&self, _id: &str) -> BoxFuture<'_, Option<Value>> {
            Box::pin(async { None })
        }
        fn assets(&self, _id: &str) -> BoxFuture<'_, Option<Vec<Value>>> {
            Box::pin(async { None })
        }
        fn external_assets(&self, _id: &str, _urls: Vec<String>) -> BoxFuture<'_, Option<Vec<Value>>> {
            Box::pin(async { None })
        }
        fn current_user(&self) -> Option<Value> {
            None
        }
    }

    #[test]
    fn discord_origin_rules_match_official() {
        assert!(is_discord_origin("https://discord.com"));
        assert!(is_discord_origin("https://ptb.discord.com"));
        assert!(is_discord_origin("https://canary.discord.com"));
        assert!(is_discord_origin("https://discordapp.com"));
        assert!(is_discord_origin("https://canary.discordapp.com"));

        assert!(!is_discord_origin("https://staging.discord.com"));
        assert!(!is_discord_origin("https://staging.discordapp.com"));
        assert!(!is_discord_origin("http://discord.com"));
        assert!(!is_discord_origin("https://evil.com"));
        assert!(!is_discord_origin("https://discord.com.evil.com"));
        assert!(!is_discord_origin("https://a.b.discord.com"));
        assert!(!is_discord_origin("https://discord.com:8443"));
    }

    #[tokio::test]
    async fn ws_and_http_invite_browser_work_without_client_id_for_discord_origin() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(Arc::new(DummyDir), tx, Config::default()));
        let (stop_tx, stop_rx) = watch::channel(false);
        let (port, task) = bind(16463..=16472, shared, stop_rx).expect("ephemeral web rpc bind");

        // 1. WebSocket with Origin: https://discord.com and NO client_id connects and triggers InviteBrowser.
        let mut req = format!("ws://127.0.0.1:{port}/?v=1&encoding=json")
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("Origin", "https://discord.com".parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let ready_txt = match ws.next().await.unwrap().unwrap() {
            WsMessage::Text(t) => t,
            other => panic!("expected text ready, got {other:?}"),
        };
        let ready: Value = serde_json::from_str(&ready_txt).unwrap();
        assert_eq!(ready["evt"], "READY");
        assert!(ready["data"].get("user").is_none());

        let invite_req = json!({
            "cmd": "INVITE_BROWSER",
            "args": {
                "code": "rust-lang",
                "targetChannelId": "111222333",
                "guildScheduledEventId": "444555"
            },
            "nonce": "n-1"
        });
        ws.send(WsMessage::Text(invite_req.to_string().into()))
            .await
            .unwrap();
        let reply_txt = match ws.next().await.unwrap().unwrap() {
            WsMessage::Text(t) => t,
            other => panic!("expected reply, got {other:?}"),
        };
        let reply: Value = serde_json::from_str(&reply_txt).unwrap();
        assert_eq!(reply["cmd"], "INVITE_BROWSER");
        assert_eq!(reply["nonce"], "n-1");
        assert_eq!(reply["data"]["code"], "rust-lang");

        assert_eq!(
            rx.recv().await,
            Some(Event::InviteBrowser {
                code: "rust-lang".into(),
                target_channel_id: Some("111222333".into()),
                target_message_id: None,
                guild_scheduled_event_id: Some("444555".into()),
            })
        );
        let _ = ws.close(None).await;

        // 2. WebSocket with missing client_id and unauthorized origin is refused.
        let mut bad_req = format!("ws://127.0.0.1:{port}/?v=1&encoding=json")
            .into_client_request()
            .unwrap();
        bad_req
            .headers_mut()
            .insert("Origin", "https://evil.example".parse().unwrap());
        assert!(tokio_tungstenite::connect_async(bad_req).await.is_err());

        // 3. HTTP OPTIONS preflight + POST /rpc?v=1 works for valid Discord origin.
        let mut opt_stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        opt_stream
            .write_all(
                format!(
                    "OPTIONS /rpc?v=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://canary.discord.com\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut opt_buf = Vec::new();
        opt_stream.read_to_end(&mut opt_buf).await.unwrap();
        let opt_resp = String::from_utf8_lossy(&opt_buf);
        assert!(opt_resp.starts_with("HTTP/1.1 204 No Content"), "{opt_resp}");
        assert!(opt_resp.contains("Access-Control-Allow-Origin: https://canary.discord.com"));

        let payload = json!({
            "cmd": "INVITE_BROWSER",
            "args": {"code": "post-code"},
            "nonce": "n-2"
        })
        .to_string();
        let mut post_stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        post_stream
            .write_all(
                format!(
                    "POST /rpc?v=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://discord.com\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
                    payload.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut post_buf = Vec::new();
        post_stream.read_to_end(&mut post_buf).await.unwrap();
        let post_resp = String::from_utf8_lossy(&post_buf);
        assert!(post_resp.starts_with("HTTP/1.1 200 OK"), "{post_resp}");
        assert!(post_resp.contains("\"post-code\""), "{post_resp}");
        assert_eq!(
            rx.recv().await,
            Some(Event::InviteBrowser {
                code: "post-code".into(),
                target_channel_id: None,
                target_message_id: None,
                guild_scheduled_event_id: None,
            })
        );

        let _ = stop_tx.send(true);
        let _ = task.await;
    }
}
