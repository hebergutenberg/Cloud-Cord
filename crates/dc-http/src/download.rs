//! A file from an address outside the API routes (an attachment to save, a sound, a video): through the Discord
//! client ([`crate::chromium`]) for a Discord host, the plain client ([`crate::plain`]) for any other.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// How a file is fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fetch {
    /// The largest body read; a longer one fails with [`Failure::TooLarge`].
    pub max_bytes: usize,
    pub timeout: Option<Duration>,
    /// The redirects followed (0: none).
    pub redirects: usize,
    /// Whether a redirect must stay on `https`.
    pub https_redirects: bool,
}

impl Default for Fetch {
    /// Up to ten redirects, as a browser follows them, no timeout and no size limit.
    fn default() -> Self {
        Self {
            max_bytes: usize::MAX,
            timeout: None,
            redirects: 10,
            https_redirects: false,
        }
    }
}

/// A fetched file and its `Content-Type` (empty when the answer names none).
#[derive(Debug)]
pub struct File {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error("status {0}")]
    Status(u16),
    #[error("file too large")]
    TooLarge,
    /// The request failed on the wire; the text shows no query of the address.
    #[error("{0}")]
    Transport(String),
}

#[derive(Clone)]
enum Http {
    Chromium(wreq::Client),
    Plain(reqwest::Client),
}

fn chromium(fetch: Fetch, compact: bool) -> Result<wreq::Client, Failure> {
    let https = fetch.https_redirects;
    let limit = fetch.redirects;
    let mut builder = crate::chromium::builder_for(compact).redirect(if limit == 0 {
        wreq::redirect::Policy::none()
    } else {
        wreq::redirect::Policy::custom(move |attempt| {
            if attempt.previous.len() > limit {
                attempt.error("too many redirects")
            } else if https && attempt.uri.scheme_str() != Some("https") {
                attempt.error("refusing non-HTTPS redirect")
            } else if attempt
                .previous
                .last()
                .is_some_and(|previous| crate::chromium::may_follow(previous, &attempt.uri))
            {
                attempt.follow()
            } else {
                attempt.error("redirect away from Discord refused")
            }
        })
    });
    if let Some(timeout) = fetch.timeout {
        builder = builder.timeout(timeout);
    }
    builder
        .build()
        .map_err(|error| Failure::Transport(crate::redact::text(&error.to_string()).into_owned()))
}

fn plain(fetch: Fetch) -> Result<reqwest::Client, Failure> {
    let https = fetch.https_redirects;
    let limit = fetch.redirects;
    let mut builder = crate::plain::builder().redirect(if limit == 0 {
        reqwest::redirect::Policy::none()
    } else {
        reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > limit {
                attempt.error("too many redirects")
            } else if https && attempt.url().scheme() != "https" {
                attempt.error("refusing non-HTTPS redirect")
            } else {
                attempt.follow()
            }
        })
    });
    if let Some(timeout) = fetch.timeout {
        builder = builder.timeout(timeout);
    }
    builder
        .build()
        .map_err(|error| Failure::Transport(crate::redact::text(&error.to_string()).into_owned()))
}

type ClientCache = Mutex<HashMap<(bool, bool, Fetch), Http>>;

/// One client per `(discord, compact, Fetch)`, kept for the run so downloads pick up compact TLS immediately after
/// a PQ stall.
fn client_for(url: &str, fetch: Fetch, compact: bool) -> Result<Http, Failure> {
    static CLIENTS: OnceLock<ClientCache> = OnceLock::new();
    let discord = crate::plain::is_discord_url(url);
    let compact = discord && (compact || crate::chromium::compact_tls_active());
    let mut clients = CLIENTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(known) = clients.get(&(discord, compact, fetch)) {
        return Ok(known.clone());
    }
    let made = if discord {
        Http::Chromium(chromium(fetch, compact)?)
    } else {
        Http::Plain(plain(fetch)?)
    };
    clients.insert((discord, compact, fetch), made.clone());
    Ok(made)
}

fn transport(error: impl std::fmt::Display) -> Failure {
    Failure::Transport(crate::redact::text(&error.to_string()).into_owned())
}

async fn read_wreq_file(response: wreq::Response, fetch: Fetch) -> Result<File, Failure> {
    let content_length = response.content_length();
    let content_type = check(
        response.status(),
        response.headers(),
        content_length,
        fetch,
    )?;
    let mut stream = std::pin::pin!(response.bytes_stream());
    let cap = content_length
        .map(|len| (len as usize).min(fetch.max_bytes))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(cap);
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        append(&mut bytes, &chunk.map_err(transport)?, fetch)?;
    }
    Ok(File {
        bytes,
        content_type,
    })
}

/// The `Range` header of a request for the bytes `from..=to` (`to` open: to the end).
fn range_value(from: u64, to: Option<u64>) -> String {
    match to {
        Some(to) => format!("bytes={from}-{to}"),
        None => format!("bytes={from}-"),
    }
}

fn wreq_request(
    client: &wreq::Client,
    target: &str,
    range: Option<(u64, Option<u64>)>,
) -> wreq::RequestBuilder {
    let request = client.get(target);
    match range {
        // A media element's ranged request: the body's bytes are the file's, never re-encoded.
        Some((from, to)) => request
            .header(wreq::header::RANGE, range_value(from, to))
            .header(wreq::header::ACCEPT_ENCODING, "identity"),
        None => request,
    }
}

/// Sends `GET target` through the Discord client, hedged with the compact TLS profile when the first connection is
/// slow, as [`get`] does.
async fn send_chromium(
    url: &str,
    target: &str,
    fetch: Fetch,
    range: Option<(u64, Option<u64>)>,
    client: wreq::Client,
    primary_compact: bool,
) -> Result<wreq::Response, Failure> {
    const COMPACT_HEDGE_AFTER: Duration = Duration::from_millis(1000);
    if !target.starts_with("https://") || primary_compact {
        return wreq_request(&client, target, range)
            .send()
            .await
            .map_err(transport);
    }
    let first = wreq_request(&client, target, range).send();
    tokio::pin!(first);
    let first_err = tokio::select! {
        res = &mut first => match res {
            Ok(response) => return Ok(response),
            Err(err) if !(err.is_connect() || err.is_timeout()) => {
                return Err(transport(err));
            }
            Err(err) => Some(err),
        },
        () = tokio::time::sleep(COMPACT_HEDGE_AFTER) => None,
    };
    let Http::Chromium(compact_client) = client_for(url, fetch, true)? else {
        unreachable!("discord url uses chromium client");
    };
    let second = wreq_request(&compact_client, target, range).send();
    if let Some(err) = first_err {
        return match second.await {
            Ok(response) => {
                crate::chromium::enable_compact_tls_fallback();
                Ok(response)
            }
            Err(_) => Err(transport(err)),
        };
    }
    tokio::pin!(second);
    tokio::select! {
        res = &mut first => match res {
            Ok(response) => Ok(response),
            Err(_) => {
                let response = second.await.map_err(transport)?;
                crate::chromium::enable_compact_tls_fallback();
                Ok(response)
            }
        },
        res = &mut second => match res {
            Ok(response) => {
                crate::chromium::enable_compact_tls_fallback();
                Ok(response)
            }
            Err(_) => first.await.map_err(transport),
        },
    }
}

/// `GET url` (rewritten onto the replay server in a replay run), its body read up to `fetch.max_bytes`. The client is
/// chosen on the address the app asked for.
pub async fn get(url: &str, fetch: Fetch) -> Result<File, Failure> {
    let target = dc_proto::replay::rewrite(url).into_owned();
    let primary_compact = crate::chromium::compact_tls_active();
    match client_for(url, fetch, primary_compact)? {
        Http::Chromium(client) => {
            let response =
                send_chromium(url, &target, fetch, None, client, primary_compact).await?;
            read_wreq_file(response, fetch).await
        }
        Http::Plain(client) => {
            let mut response = client.get(&target).send().await.map_err(transport)?;
            let content_length = response.content_length();
            let content_type = check(
                response.status(),
                response.headers(),
                content_length,
                fetch,
            )?;
            let cap = content_length
                .map(|len| (len as usize).min(fetch.max_bytes))
                .unwrap_or(0);
            let mut bytes = Vec::with_capacity(cap);
            while let Some(chunk) = response.chunk().await.map_err(transport)? {
                append(&mut bytes, &chunk, fetch)?;
            }
            Ok(File {
                bytes,
                content_type,
            })
        }
    }
}

/// What a streamed answer said before its body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    /// The server answered the range asked for (206); a 200 is the whole file from its first byte.
    pub partial: bool,
    /// Where the body starts in the file.
    pub start: u64,
    /// The whole file's length: from `Content-Range` on a 206, from `Content-Length` on a 200.
    pub total: Option<u64>,
    pub content_type: String,
}

/// `start` and the whole length of `Content-Range: bytes <start>-<end>/<total>` (`*` for an unknown total).
pub fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let spec = value.trim().strip_prefix("bytes")?.trim_start();
    let (span, total) = spec.split_once('/')?;
    let (start, _) = span.split_once('-')?;
    let start = start.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        total => Some(total.parse().ok()?),
    };
    Some((start, total))
}

fn head_of(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    content_length: Option<u64>,
    fetch: Fetch,
) -> Result<Head, Failure> {
    let partial = status == reqwest::StatusCode::PARTIAL_CONTENT;
    let (start, total) = if partial {
        headers
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_content_range)
            .ok_or_else(|| Failure::Transport("partial answer without Content-Range".to_owned()))?
    } else {
        (0, content_length)
    };
    // The cap is on the body this answer carries: a small piece of a long file passes.
    let content_type = check(status, headers, content_length, fetch)?;
    Ok(Head {
        partial,
        start,
        total,
        content_type,
    })
}

/// `GET url`, asking for the bytes `from..=to` of the file when `range` is given, its body handed to `chunk` piece by
/// piece as it arrives. `head` sees the answer's head first; either callback returning `false` ends the body there
/// (the connection is dropped). At most `fetch.max_bytes` of body are read, and a file announced larger fails with
/// [`Failure::TooLarge`] before its body. Waiting longer than `idle` for the answer or for the next piece fails.
pub async fn stream(
    url: &str,
    fetch: Fetch,
    range: Option<(u64, Option<u64>)>,
    idle: Duration,
    head: impl FnOnce(&Head) -> bool,
    mut chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), Failure> {
    let stalled = || Failure::Transport("the server stopped sending".to_owned());
    let target = dc_proto::replay::rewrite(url).into_owned();
    let primary_compact = crate::chromium::compact_tls_active();
    let mut read = 0usize;
    let mut take = |piece: &[u8]| -> Result<bool, Failure> {
        if piece.len() > fetch.max_bytes - read {
            return Err(Failure::TooLarge);
        }
        read += piece.len();
        Ok(chunk(piece))
    };
    match client_for(url, fetch, primary_compact)? {
        Http::Chromium(client) => {
            let response = tokio::time::timeout(
                idle,
                send_chromium(url, &target, fetch, range, client, primary_compact),
            )
            .await
            .map_err(|_| stalled())??;
            let answer = head_of(
                response.status(),
                response.headers(),
                response.content_length(),
                fetch,
            )?;
            if !head(&answer) {
                return Ok(());
            }
            let mut body = std::pin::pin!(response.bytes_stream());
            while let Some(piece) =
                tokio::time::timeout(idle, futures_util::StreamExt::next(&mut body))
                    .await
                    .map_err(|_| stalled())?
            {
                if !take(&piece.map_err(transport)?)? {
                    break;
                }
            }
        }
        Http::Plain(client) => {
            let mut request = client.get(&target);
            if let Some((from, to)) = range {
                request = request
                    .header(reqwest::header::RANGE, range_value(from, to))
                    .header(reqwest::header::ACCEPT_ENCODING, "identity");
            }
            let mut response = tokio::time::timeout(idle, request.send())
                .await
                .map_err(|_| stalled())?
                .map_err(transport)?;
            let answer = head_of(
                response.status(),
                response.headers(),
                response.content_length(),
                fetch,
            )?;
            if !head(&answer) {
                return Ok(());
            }
            while let Some(piece) = tokio::time::timeout(idle, response.chunk())
                .await
                .map_err(|_| stalled())?
                .map_err(transport)?
            {
                if !take(&piece)? {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// The answer's status and announced length checked, its `Content-Type` read.
fn check(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    length: Option<u64>,
    fetch: Fetch,
) -> Result<String, Failure> {
    if !status.is_success() {
        return Err(Failure::Status(status.as_u16()));
    }
    if length.is_some_and(|size| size > fetch.max_bytes as u64) {
        return Err(Failure::TooLarge);
    }
    Ok(headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned())
}

fn append(bytes: &mut Vec<u8>, chunk: &[u8], fetch: Fetch) -> Result<(), Failure> {
    if chunk.len() > fetch.max_bytes - bytes.len() {
        return Err(Failure::TooLarge);
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_piece_of_a_long_file_fits_a_small_cap() {
        let fetch = Fetch {
            max_bytes: 1024,
            ..Fetch::default()
        };
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_RANGE,
            "bytes 99000-99999/100000".parse().unwrap(),
        );
        let head = head_of(
            reqwest::StatusCode::PARTIAL_CONTENT,
            &headers,
            Some(1000),
            fetch,
        )
        .unwrap();
        assert_eq!((head.partial, head.start, head.total), (true, 99_000, Some(100_000)));
        let whole = head_of(
            reqwest::StatusCode::OK,
            &reqwest::header::HeaderMap::new(),
            Some(100_000),
            fetch,
        );
        assert!(matches!(whole, Err(Failure::TooLarge)));
    }

    #[test]
    fn content_range_gives_the_start_and_the_whole_length() {
        assert_eq!(
            parse_content_range("bytes 0-1023/146515"),
            Some((0, Some(146_515)))
        );
        assert_eq!(
            parse_content_range("bytes 4096-8191/*"),
            Some((4096, None))
        );
        assert_eq!(parse_content_range("bytes */146515"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
    }

    #[test]
    fn a_range_header_names_an_open_or_closed_span() {
        assert_eq!(range_value(0, None), "bytes=0-");
        assert_eq!(range_value(100, Some(199)), "bytes=100-199");
    }
}
