//! The file upload of a message with the progress the placeholder row shows: `XMLHttpRequest.upload.onprogress`
//! of module 48325 (`createResumeAwareProgressFn`, throttled to 50 ms) as a body that reports the bytes it has
//! handed to the connection, and the pieces of its resumable upload (`getResumePosition` and
//! `startOrResumeUpload`): asking the signed address how much it already holds and sending the rest.

use super::{Client, Error, Http};
use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

/// What one read of the body hands the connection.
const CHUNK: usize = 64 * 1024;
/// `getResumePosition`'s `timeout: {deadline: 30 s}`.
const POSITION_DEADLINE: Duration = Duration::from_secs(30);

/// Called with `(sent, total)` after each chunk.
pub type Progress = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// How much of a file the signed address holds (`getResumePosition` of module 48325).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadPosition {
    /// It answered 200 or 201: the whole file is there.
    Complete,
    /// It answered 308: the next byte to send (`Range: bytes=0-N` gives `N + 1`, no range gives 0).
    ResumeAt(u64),
}

/// The status a failed upload request was answered with, if it was answered at all.
pub fn upload_failure_status(error: &Error) -> Option<u16> {
    match error {
        Error::Status { status, .. } => Some(status.as_u16()),
        Error::RateLimited { .. } => Some(429),
        Error::Transport(transport) => transport.status().map(|status| status.as_u16()),
        Error::Header => None,
    }
}

/// `ResumableUploadError.canRetry` of module 48325: a server error, a 429 or a failure on the wire is tried again
/// after a wait; any other answer ends the upload.
pub fn upload_failure_is_retried(error: &Error) -> bool {
    match upload_failure_status(error) {
        Some(status) => (500..600).contains(&status) || status == 429,
        None => matches!(error, Error::Transport(_)),
    }
}

/// `parseRangeHeader`: `bytes=0-N` (with an optional `/total`) as the next byte to send.
fn resume_from(range: &str) -> Option<u64> {
    let rest = range.strip_prefix("bytes=")?;
    let rest = rest.split('/').next()?;
    let (first, last) = rest.split_once('-')?;
    first.parse::<u64>().ok()?;
    last.parse::<u64>().ok().map(|last| last + 1)
}

/// `startOrResumeUpload` takes only 200 and 201 as the end of the upload; any other answer (a 308 says bytes are
/// still missing) fails the attempt.
fn finished(url: &str, status: u16) -> Result<(), Error> {
    if matches!(status, 200 | 201) {
        return Ok(());
    }
    Err(Error::Status {
        route: url.to_owned(),
        status: reqwest::StatusCode::from_u16(status)
            .unwrap_or(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
        body: serde_json::Value::Null,
    })
}

struct ProgressBody {
    data: Bytes,
    sent: usize,
    /// The bytes the address already held: progress counts from there (`createResumeAwareProgressFn(start)`).
    offset: u64,
    total: u64,
    report: Progress,
}

impl Body for ProgressBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let length = self.data.len();
        if self.sent >= length {
            return Poll::Ready(None);
        }
        let end = (self.sent + CHUNK).min(length);
        let chunk = self.data.slice(self.sent..end);
        self.sent = end;
        // Keep chunk-buffered progress strictly below 100% until the server confirms the PUT,
        // so small photos/videos do not snap straight to "Processing..." while bytes are still in flight.
        let total = self.total;
        let reached = self.offset + end as u64;
        let reported = if total > 1 { reached.min(total - 1) } else { 0 };
        (self.report)(reported, total);
        Poll::Ready(Some(Ok(Frame::data(chunk))))
    }

    fn is_end_stream(&self) -> bool {
        self.sent >= self.data.len()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact((self.data.len() - self.sent) as u64)
    }
}

impl Client {
    /// [`Client::put_upload`] that reports how much of the file has gone out.
    pub async fn put_upload_with_progress(
        &self,
        url: &str,
        bytes: Vec<u8>,
        report: Progress,
    ) -> Result<(), Error> {
        self.put_upload_from(url, Bytes::from(bytes), 0, report)
            .await
    }

    /// `startOrResumeUpload` of module 48325: the file from byte `start` on, with
    /// `Content-Range: bytes {start}-{last}/{total}` when it resumes, reporting progress over the whole file.
    pub async fn put_upload_from(
        &self,
        url: &str,
        file: Bytes,
        start: u64,
        report: Progress,
    ) -> Result<(), Error> {
        let total = file.len() as u64;
        let start = start.min(total);
        let finish_report = report.clone();
        let body = ProgressBody {
            data: file.slice(start as usize..),
            sent: 0,
            offset: start,
            total,
            report,
        };
        let range = (start > 0).then(|| format!("bytes {start}-{}/{total}", total - 1));
        match self.public_http(url) {
            Http::Chromium(http) => {
                let mut request = http
                    .put(url)
                    .header("content-type", "application/octet-stream");
                if let Some(range) = &range {
                    request = request.header("content-range", range);
                }
                let answer = request
                    .body(wreq::Body::wrap(body))
                    .send()
                    .await?
                    .error_for_status()?;
                finished(url, answer.status().as_u16())?;
            }
            Http::Plain(http) => {
                let mut request = http
                    .put(url)
                    .header("content-type", "application/octet-stream");
                if let Some(range) = &range {
                    request = request.header("content-range", range);
                }
                let answer = request
                    .body(reqwest::Body::wrap(body))
                    .send()
                    .await?
                    .error_for_status()?;
                finished(url, answer.status().as_u16())?;
            }
        }
        (finish_report)(total, total);
        Ok(())
    }

    /// `getResumePosition` of module 48325: an empty PUT with `Content-Range: bytes */*`, given 30 seconds.
    pub async fn upload_position(&self, url: &str) -> Result<UploadPosition, Error> {
        let (status, range) = match self.public_http(url) {
            Http::Chromium(http) => {
                let answer = http
                    .put(url)
                    .header("content-range", "bytes */*")
                    .timeout(POSITION_DEADLINE)
                    .send()
                    .await?;
                let range = answer
                    .headers()
                    .get("range")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                (answer.status().as_u16(), range)
            }
            Http::Plain(http) => {
                let answer = http
                    .put(url)
                    .header("content-range", "bytes */*")
                    .timeout(POSITION_DEADLINE)
                    .send()
                    .await?;
                let range = answer
                    .headers()
                    .get("range")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                (answer.status().as_u16(), range)
            }
        };
        match status {
            200 | 201 => Ok(UploadPosition::Complete),
            308 => Ok(UploadPosition::ResumeAt(
                range.as_deref().and_then(resume_from).unwrap_or(0),
            )),
            other => Err(Error::Status {
                route: url.to_owned(),
                status: reqwest::StatusCode::from_u16(other)
                    .unwrap_or(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
                body: serde_json::Value::Null,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_proto::identity::Identity;
    use dc_proto::secrets::Token;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A one-shot HTTP server: reads a whole PUT and answers 200.
    async fn serve_one() -> (String, tokio::task::JoinHandle<(String, usize)>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0_u8; 16 * 1024];
            let (head_end, length) = loop {
                let read = stream.read(&mut buffer).await.unwrap();
                seen.extend_from_slice(&buffer[..read]);
                if let Some(at) = seen.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&seen[..at]).to_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    break (at + 4, length);
                }
            };
            while seen.len() < head_end + length {
                let read = stream.read(&mut buffer).await.unwrap();
                seen.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .await
                .unwrap();
            (
                String::from_utf8_lossy(&seen[..head_end]).into_owned(),
                length,
            )
        });
        (format!("http://{address}/upload"), task)
    }

    #[tokio::test]
    async fn the_whole_file_goes_out_in_steps_that_end_at_the_total() {
        let (url, server) = serve_one().await;
        let client = Client::new(Token::new("fixture"), Identity::new()).unwrap();
        let steps = Arc::new(Mutex::new(Vec::new()));
        let record = steps.clone();
        let size = 3 * CHUNK + 100;
        client
            .put_upload_with_progress(
                &url,
                vec![7; size],
                Arc::new(move |sent, total| record.lock().unwrap().push((sent, total))),
            )
            .await
            .unwrap();
        let (head, received) = server.await.unwrap();
        assert_eq!(received, size);
        assert!(head.to_lowercase().contains("content-length: "));
        assert!(!head.to_lowercase().contains("authorization"));
        let steps = steps.lock().unwrap();
        assert_eq!(steps.len(), 5);
        assert!(steps[..4].iter().all(|(sent, _)| *sent < size as u64));
        assert!(steps.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(*steps.last().unwrap(), (size as u64, size as u64));
    }

    #[tokio::test]
    async fn a_resumed_upload_sends_the_rest_with_its_range_and_counts_from_there() {
        let (url, server) = serve_one().await;
        let client = Client::new(Token::new("fixture"), Identity::new()).unwrap();
        let steps = Arc::new(Mutex::new(Vec::new()));
        let record = steps.clone();
        let size = CHUNK + 500;
        client
            .put_upload_from(
                &url,
                Bytes::from(vec![7; size]),
                400,
                Arc::new(move |sent, total| record.lock().unwrap().push((sent, total))),
            )
            .await
            .unwrap();
        let (head, received) = server.await.unwrap();
        assert_eq!(received, size - 400);
        assert!(
            head.to_lowercase()
                .contains(&format!("content-range: bytes 400-{}/{size}", size - 1))
        );
        let steps = steps.lock().unwrap();
        assert!(steps.first().unwrap().0 > 400);
        assert_eq!(*steps.last().unwrap(), (size as u64, size as u64));
    }

    #[test]
    fn the_range_the_address_holds_names_the_next_byte() {
        assert_eq!(resume_from("bytes=0-1023"), Some(1_024));
        assert_eq!(resume_from("bytes=0-1023/4096"), Some(1_024));
        assert_eq!(resume_from("bytes=0-"), None);
        assert_eq!(resume_from(""), None);
    }

    #[test]
    fn server_errors_429_and_broken_connections_are_tried_again() {
        let status = |code: u16| Error::Status {
            route: "/upload".into(),
            status: reqwest::StatusCode::from_u16(code).unwrap(),
            body: serde_json::Value::Null,
        };
        assert!(upload_failure_is_retried(&status(503)));
        assert!(upload_failure_is_retried(&status(429)));
        assert!(!upload_failure_is_retried(&status(403)));
        assert!(!upload_failure_is_retried(&status(404)));
        assert_eq!(upload_failure_status(&status(404)), Some(404));
    }
}
