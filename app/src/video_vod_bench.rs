//! A local file server for the VOD loader's tests, and the start bench that times a video from its play to its first
//! picture and its sound over a paced connection.
//!
//! The bench is ignored by default. Run it with
//! `CLOUDCORD_VOD_BENCH_DIR=<folder of videos> cargo test -p cloudcord vod_start_bench -- --ignored --nocapture`;
//! `CLOUDCORD_VOD_BENCH_RATES` (MB/s, default `1,5,25`) and `CLOUDCORD_VOD_BENCH_MODES` (`range`, `norange`; default
//! both) choose the cases.

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// What the server serves and how.
pub(crate) struct ServerConfig {
    pub files: Mutex<std::collections::HashMap<String, Arc<Vec<u8>>>>,
    /// Answer `Range` with 206; off, every answer is the whole file with 200.
    pub ranges: AtomicBool,
    /// Bytes per second of each answer's body (0: unpaced).
    pub rate: AtomicU64,
    /// Milliseconds before each answer's head.
    pub latency_ms: AtomicU64,
    /// Requests seen, and the `Range` headers they carried.
    pub requests: AtomicUsize,
    pub ranges_seen: Mutex<Vec<String>>,
    /// Body bytes written over all answers.
    pub sent: AtomicU64,
}

impl ServerConfig {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            files: Mutex::new(std::collections::HashMap::new()),
            ranges: AtomicBool::new(true),
            rate: AtomicU64::new(0),
            latency_ms: AtomicU64::new(0),
            requests: AtomicUsize::new(0),
            ranges_seen: Mutex::new(Vec::new()),
            sent: AtomicU64::new(0),
        })
    }
}

/// Starts the server on a free local port; `http://127.0.0.1:<port>/<name>` serves the file named `name`.
pub(crate) fn serve(config: Arc<ServerConfig>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let config = Arc::clone(&config);
            std::thread::spawn(move || answer(stream, &config));
        }
    });
    port
}

/// Parses `bytes=a-b` / `bytes=a-` into an inclusive range clamped to `len`.
fn parse_range(header: &str, len: usize) -> Option<(usize, usize)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    let (first, last) = spec.split_once('-')?;
    let first: usize = first.trim().parse().ok()?;
    let last = match last.trim() {
        "" => len.checked_sub(1)?,
        value => value.parse::<usize>().ok()?.min(len.checked_sub(1)?),
    };
    (first <= last && first < len).then_some((first, last))
}

fn answer(stream: TcpStream, config: &ServerConfig) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    });
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    let mut range_header = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("range")
        {
            range_header = Some(value.trim().to_owned());
        }
    }
    config.requests.fetch_add(1, Ordering::SeqCst);
    if let Some(range) = &range_header
        && let Ok(mut seen) = config.ranges_seen.lock()
    {
        seen.push(range.clone());
    }
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let name = path.rsplit('/').next().unwrap_or("").to_owned();
    let file = config
        .files
        .lock()
        .ok()
        .and_then(|files| files.get(&name).cloned());
    std::thread::sleep(Duration::from_millis(
        config.latency_ms.load(Ordering::SeqCst),
    ));
    let mut stream = stream;
    let Some(file) = file else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let ranged = config
        .ranges
        .load(Ordering::SeqCst)
        .then(|| {
            range_header
                .as_deref()
                .and_then(|range| parse_range(range, file.len()))
        })
        .flatten();
    let (first, last, head) = match ranged {
        Some((first, last)) => (
            first,
            last,
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {first}-{last}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                file.len(),
                last + 1 - first
            ),
        ),
        None => (
            0,
            file.len().saturating_sub(1),
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                file.len()
            ),
        ),
    };
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let rate = config.rate.load(Ordering::SeqCst);
    let began = Instant::now();
    let mut sent = 0u64;
    let body = if file.is_empty() {
        &file[..0]
    } else {
        &file[first..=last]
    };
    for chunk in body.chunks(16 * 1024) {
        if rate > 0 {
            let due = Duration::from_secs_f64(sent as f64 / rate as f64);
            if let Some(wait) = due.checked_sub(began.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        if stream.write_all(chunk).is_err() {
            return;
        }
        sent += chunk.len() as u64;
        config.sent.fetch_add(chunk.len() as u64, Ordering::SeqCst);
    }
    let _ = stream.flush();
    let mut rest = Vec::new();
    let _ = reader.read_to_end(&mut rest);
}

/// Points every HTTPS download of this test process at the local server (through the replay rewrite), once.
pub(crate) fn route_to(port: u16) {
    dc_proto::replay::set_endpoint(&format!("http://127.0.0.1:{port}"));
}

fn opt(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"))
}

#[test]
#[ignore = "times real files over a paced local server; set CLOUDCORD_VOD_BENCH_DIR"]
fn vod_start_bench() {
    let Some(dir) = std::env::var_os("CLOUDCORD_VOD_BENCH_DIR").map(PathBuf::from) else {
        eprintln!("CLOUDCORD_VOD_BENCH_DIR is not set");
        return;
    };
    let rates: Vec<f64> = std::env::var("CLOUDCORD_VOD_BENCH_RATES")
        .unwrap_or_else(|_| "1,5,25".to_owned())
        .split(',')
        .filter_map(|rate| rate.trim().parse().ok())
        .collect();
    let modes: Vec<String> = std::env::var("CLOUDCORD_VOD_BENCH_MODES")
        .unwrap_or_else(|_| "range,norange".to_owned())
        .split(',')
        .map(|mode| mode.trim().to_owned())
        .collect();
    let config = ServerConfig::new();
    config.latency_ms.store(40, Ordering::SeqCst);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("bench folder")
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".mp4") || name.ends_with(".webm"))
        .collect();
    names.sort();
    for name in &names {
        let bytes = std::fs::read(dir.join(name)).expect("bench file");
        config
            .files
            .lock()
            .expect("files")
            .insert(name.clone(), Arc::new(bytes));
    }
    let port = serve(Arc::clone(&config));
    route_to(port);
    println!(
        "file,MBps,mode,size_MB,container,codec,backend,first_byte_ms,indexed_ms,decoder_ms,first_picture_ms,shown_ms,audio_ms,downloaded_ms,requests,sent_MB"
    );
    let mut run = 0;
    for name in &names {
        let size = config.files.lock().expect("files")[name].len();
        for &rate in &rates {
            for mode in &modes {
                run += 1;
                config.ranges.store(mode == "range", Ordering::SeqCst);
                config
                    .rate
                    .store((rate * 1_000_000.0) as u64, Ordering::SeqCst);
                config.requests.store(0, Ordering::SeqCst);
                config.sent.store(0, Ordering::SeqCst);
                let mut player = VodPlayer::new(
                    format!("bench:{run}"),
                    format!("https://media.example/{name}"),
                    None,
                );
                player.play(1.0, true);
                let began = Instant::now();
                while player.last_start.is_none() && began.elapsed() < Duration::from_secs(120) {
                    let _ = player.tick();
                    std::thread::sleep(Duration::from_millis(2));
                }
                let (span, timeline) = player.last_start.expect("the start span finished");
                let since = |at: Option<Instant>| {
                    at.map(|at| at.saturating_duration_since(span.asked).as_secs_f64() * 1000.0)
                };
                println!(
                    "{name},{rate},{mode},{:.1},{},{},{},{},{},{},{},{},{},{},{},{:.1}",
                    size as f64 / 1_000_000.0,
                    timeline.container,
                    timeline.codec,
                    timeline.backend,
                    opt(since(timeline.first_byte)),
                    opt(since(timeline.indexed)),
                    opt(since(timeline.decoder_open)),
                    opt(since(timeline.first_picture)),
                    opt(since(span.shown)),
                    opt(since(span.audio)),
                    opt(since(timeline.downloaded)),
                    config.requests.load(Ordering::SeqCst),
                    config.sent.load(Ordering::SeqCst) as f64 / 1_000_000.0,
                );
                drop(player);
                // Let the dropped worker's download stop before the next case shares the line.
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }
}
