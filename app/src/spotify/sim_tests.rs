//! Listen Along timing against a simulated Spotify Connect player.
//!
//! The simulator serves the Web API calls the worker makes (`PUT /me/player`, `/me/player/play`,
//! `/me/player/seek`, `GET /me/player`, `/me/player/devices`) on loopback and plays the dealer's role by
//! publishing observations on the session's `watch` channel. Audio is modelled as segments: a play or seek
//! issued at `t` lands at `t + latency` on its position and advances in real time from there. A cold device
//! can ignore `position_ms` on its first play (starting at 0:00), and seeks can be dropped without a frame.
//!
//! The host is a fake timeline: its presence says `timestamps.start = now - 52 s`. Each scenario reports the
//! time from the Listen Along start until the listener's audio is within `TOLERANCE_MS` of the host for
//! good, and the listener's drift once the worker is done.

use super::*;
use dc_state::spotify::{SpotifyStore, SyncStep};
use std::sync::Mutex;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// The listener counts as on the host's position within this.
const TOLERANCE_MS: i64 = 400;
/// The host is this far into the track when Listen Along starts.
const HOST_AT_MS: i64 = 52_000;
const TRACK_MS: i64 = 200_000;

fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

#[derive(Clone, Copy)]
struct Device {
    /// Time from a play request to audio at its position.
    play_latency_ms: i64,
    /// Time from a seek request to audio at its position.
    seek_latency_ms: i64,
    /// Time from audio landing to the dealer frame describing it.
    dealer_delay_ms: i64,
    /// Whether the device is the active Connect device before Listen Along starts.
    warm: bool,
    /// Whether a play on an inactive device starts at 0:00 whatever `position_ms` says.
    cold_ignores_position: bool,
    /// Whether the first play starts at 0:00 whatever `position_ms` says, even on an active device.
    first_play_ignores_position: bool,
    /// How many seeks are accepted with 204 and then never happen.
    dropped_seeks: u32,
}

const FAST_DESKTOP: Device = Device {
    play_latency_ms: 300,
    seek_latency_ms: 150,
    dealer_delay_ms: 60,
    warm: true,
    cold_ignores_position: false,
    first_play_ignores_position: false,
    dropped_seeks: 0,
};

#[derive(Default)]
struct Player {
    active: bool,
    track: Option<String>,
    /// `(wall ms the audio reaches the position, position)`, in order.
    segments: Vec<(i64, i64)>,
    dropped_seeks: u32,
    plays: u32,
}

impl Player {
    fn position_at(&self, at: i64) -> Option<i64> {
        self.segments
            .iter()
            .rev()
            .find(|(start, _)| *start <= at)
            .map(|(start, position)| position + (at - start))
    }
}

struct Sim {
    device: Device,
    player: Mutex<Player>,
    obs_tx: watch::Sender<Option<ObservedPlayer>>,
}

impl Sim {
    fn publish_after(self: &Arc<Self>, delay_ms: i64) {
        let sim = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms.max(0) as u64)).await;
            let now = wall_ms();
            let (track, position) = {
                let player = sim.player.lock().unwrap();
                (player.track.clone(), player.position_at(now))
            };
            let Some(position) = position else { return };
            let _ = sim.obs_tx.send(Some(ObservedPlayer {
                captured_mono: Instant::now(),
                captured_server_ms: now,
                track_id: track.clone(),
                raw_id: track,
                linked_from_id: None,
                is_playing: true,
                is_ad: false,
                position_ms: position,
            }));
        });
    }

    fn handle(self: &Arc<Self>, method: &str, path: &str, body: &Value) -> (u16, String) {
        let now = wall_ms();
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let param = |name: &str| {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                .map(str::to_owned)
        };
        let mut player = self.player.lock().unwrap();
        match (method, route) {
            ("PUT", "/me/player") => {
                player.active = true;
                (204, String::new())
            }
            ("PUT", "/me/player/play") => {
                let cold = !player.active;
                player.active = true;
                let uri = body["offset"]["uri"]
                    .as_str()
                    .or_else(|| body["uris"][0].as_str())
                    .unwrap_or_default();
                player.track = uri.rsplit(':').next().map(str::to_owned);
                let requested = body["position_ms"].as_i64().unwrap_or(0);
                player.plays += 1;
                let ignored = (cold && self.device.cold_ignores_position)
                    || (player.plays == 1 && self.device.first_play_ignores_position);
                let position = if ignored {
                    0
                } else {
                    requested
                };
                player
                    .segments
                    .push((now + self.device.play_latency_ms, position));
                drop(player);
                self.publish_after(self.device.play_latency_ms + self.device.dealer_delay_ms);
                (204, String::new())
            }
            ("PUT", "/me/player/seek") => {
                if player.dropped_seeks > 0 {
                    player.dropped_seeks -= 1;
                    return (204, String::new());
                }
                let position = param("position_ms")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0);
                player
                    .segments
                    .push((now + self.device.seek_latency_ms, position));
                drop(player);
                self.publish_after(self.device.seek_latency_ms + self.device.dealer_delay_ms);
                (204, String::new())
            }
            ("GET", "/me/player/devices") => (
                200,
                json!({"devices": [{"id": "pc", "name": "PC", "type": "Computer",
                    "is_active": player.active, "is_restricted": false, "volume_percent": 50}]})
                .to_string(),
            ),
            ("GET", "/me/player") => match (player.track.clone(), player.position_at(now)) {
                (Some(track), Some(position)) => (
                    200,
                    json!({"is_playing": true, "progress_ms": position, "timestamp": now,
                        "currently_playing_type": "track", "repeat_state": "off", "shuffle_state": false,
                        "device": {"id": "pc", "name": "PC", "type": "Computer", "is_active": true,
                            "is_restricted": false, "volume_percent": 50},
                        "item": {"type": "track", "id": track, "name": "Song", "duration_ms": TRACK_MS,
                            "artists": [], "album": {"id": "album", "name": "Album", "images": []}}})
                    .to_string(),
                ),
                _ => (204, String::new()),
            },
            _ => (204, String::new()),
        }
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, Value)> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(at) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&data[..header_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while data.len() < header_end + length {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
    }
    let mut parts = head.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let body = serde_json::from_slice(&data[header_end..]).unwrap_or(Value::Null);
    Some((method, path, body))
}

async fn serve(sim: Arc<Sim>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let sim = sim.clone();
            tokio::spawn(async move {
                let Some((method, path, body)) = read_request(&mut stream).await else {
                    return;
                };
                let (status, body) = sim.handle(&method, &path, &body);
                let head = format!(
                    "HTTP/1.1 {status} Sim\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

async fn token_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"access_token":"tok"}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
        }
    });
    format!("http://{addr}")
}

/// A listener store with one linked account whose only device is `pc`.
fn listener_store(warm: bool) -> SpotifyStore {
    let mut store = SpotifyStore::default();
    store.dispatch(
        "READY",
        &json!({"connected_accounts": [{"id": "spot", "type": "spotify", "show_activity": true}]}),
        0,
    );
    store.dispatch(
        "SPOTIFY_ACCOUNT_ACCESS_TOKEN",
        &json!({"accountId": "spot"}),
        0,
    );
    store.dispatch(
        "SPOTIFY_SET_DEVICES",
        &json!({"accountId": "spot", "devices": [{"id": "pc", "name": "PC", "type": "Computer", "is_active": warm}]}),
        0,
    );
    if !warm {
        store.dispatch(
            "SPOTIFY_SET_ACTIVE_DEVICE",
            &json!({"accountId": "spot", "deviceId": "pc"}),
            0,
        );
    }
    store
}

fn host_activity(start: i64) -> Value {
    json!({"type": 2, "name": "Spotify", "details": "Song", "state": "Artist", "sync_id": "trk",
        "party": {"id": "spotify:2"}, "timestamps": {"start": start, "end": start + TRACK_MS},
        "metadata": {"type": "track", "album_id": "album", "artist_ids": []}})
}

struct Run {
    sim: Arc<Sim>,
    api: Arc<Spotify>,
    commands: mpsc::UnboundedSender<(u64, Operation)>,
    updates: mpsc::UnboundedReceiver<Update>,
    _worker: OwnedTask,
}

async fn start(device: Device) -> Run {
    let (obs_tx, obs_rx) = watch::channel(None);
    let sim = Arc::new(Sim {
        device,
        player: Mutex::new(Player {
            active: device.warm,
            dropped_seeks: device.dropped_seeks,
            ..Player::default()
        }),
        obs_tx: obs_tx.clone(),
    });
    let api_base = serve(sim.clone()).await;
    let discord = Arc::new(
        Client::new(
            dc_proto::secrets::Token::new("fixture-discord"),
            dc_proto::identity::Identity::new(),
        )
        .unwrap()
        .with_api_base(token_stub().await),
    );
    let api = Arc::new(
        Spotify::new(discord, "spot".into())
            .unwrap()
            .with_loopback_endpoints(
                api_base,
                "ws://127.0.0.1:1/".into(),
                Duration::from_millis(5),
            )
            .unwrap(),
    );
    let (updates_tx, updates) = mpsc::unbounded_channel();
    let (commands, receiver) = mpsc::unbounded_channel();
    let worker = OwnedTask(tokio::spawn(perform(
        api.clone(),
        updates_tx,
        "spot".into(),
        receiver,
        LastContext::default(),
        obs_tx,
        obs_rx,
        LatencyMap::default(),
    )));
    Run {
        sim,
        api,
        commands,
        updates,
        _worker: worker,
    }
}

impl Run {
    /// Waits for the reply to `request`, then returns the time from `started` (wall ms) until the listener's
    /// audio was on the host's position for good (`None` if it is not) and the listener's drift now.
    async fn settle(&mut self, request: u64, started: i64, host_start: i64) -> (Option<i64>, i64) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(remaining, self.updates.recv()).await {
                Ok(Some(Update::SpotifyReply { request: done, .. })) if done == request => break,
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => panic!("the worker never answered request {request}"),
            }
        }
        // Let the last command's audio land before judging it.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = wall_ms();
        let player = self.sim.player.lock().unwrap();
        let drift = player.position_at(now).unwrap_or(0) - (now - host_start);
        let on_position_since = player
            .segments
            .iter()
            .rev()
            .take_while(|(start, position)| (position - (start - host_start)).abs() <= TOLERANCE_MS)
            .last()
            .map(|(start, _)| start - started);
        (
            on_position_since.filter(|_| drift.abs() <= TOLERANCE_MS),
            drift,
        )
    }

    /// Starts Listen Along through the store and the worker, as `spotify_begin_sync` does.
    async fn join(&mut self, store: &mut SpotifyStore) -> (Option<i64>, i64) {
        let started = wall_ms();
        let host_start = started - HOST_AT_MS;
        let plan = store
            .start_sync(2, &host_activity(host_start), self.api.server_now_ms())
            .expect("a playable device takes the host's track");
        self.commands.send((1, Operation::SyncPlay(plan))).unwrap();
        self.settle(1, started, host_start).await
    }
}

fn line(name: &str, (latency, drift): (Option<i64>, i64)) -> String {
    let latency = latency.map_or_else(|| "never".to_owned(), |ms| format!("{ms} ms"));
    format!("{name}: on the host's position after {latency}, drift {drift} ms")
}

#[test]
fn the_fake_host_timeline_starts_the_listener_at_the_live_position() {
    // The host has been playing for 52 s; the click is handled 1.3 s after the presence arrived.
    let presence_at = 1_000_000;
    let mut store = listener_store(true);
    let play = store
        .start_sync(
            2,
            &host_activity(presence_at - HOST_AT_MS),
            presence_at + 1_300,
        )
        .unwrap();
    assert_eq!(play.position_ms, HOST_AT_MS + 1_300);
    assert_eq!(play.host_start_ms, Some(presence_at - HOST_AT_MS));
    // Sent 250 ms later with a 300 ms lead, the request asks for the position the audio will be at.
    assert_eq!(
        play.live_position_ms(presence_at + 1_550, 300),
        HOST_AT_MS + 1_550 + 300
    );
    // Neither an end timestamp nor seconds are taken for the start.
    assert!(play.position_ms < TRACK_MS);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listen_along_reaches_the_hosts_live_position_on_a_simulated_player() {
    let scenarios = [
        ("warm device", FAST_DESKTOP),
        (
            "cold device ignoring position_ms",
            Device {
                warm: false,
                cold_ignores_position: true,
                ..FAST_DESKTOP
            },
        ),
        (
            "device ignoring position_ms on its first play",
            Device {
                first_play_ignores_position: true,
                ..FAST_DESKTOP
            },
        ),
        (
            "device ignoring position_ms on its first play, first correction seek dropped",
            Device {
                first_play_ignores_position: true,
                dropped_seeks: 1,
                ..FAST_DESKTOP
            },
        ),
    ];
    let mut report = Vec::new();
    let mut results = Vec::new();
    for (name, device) in scenarios {
        let mut run = start(device).await;
        let mut store = listener_store(device.warm);
        let result = run.join(&mut store).await;
        report.push(line(name, result));
        results.push((name, result));
    }

    // A host scrub from 12 s to 52 s while in sync, with the follow seek dropped once.
    let mut run = start(Device {
        dropped_seeks: 0,
        ..FAST_DESKTOP
    })
    .await;
    let mut store = listener_store(true);
    let started = wall_ms();
    let early_start = started - 12_000;
    let plan = store
        .start_sync(2, &host_activity(early_start), run.api.server_now_ms())
        .unwrap();
    run.commands.send((1, Operation::SyncPlay(plan))).unwrap();
    run.settle(1, started, early_start).await;
    store.dispatch(
        "SPOTIFY_PLAYER_STATE",
        &json!({"accountId": "spot", "isPlaying": true, "position": 12_500,
            "track": {"id": "trk", "duration": TRACK_MS}, "device": {"id": "pc", "type": "Computer", "is_active": true}}),
        run.api.server_now_ms(),
    );
    run.sim.player.lock().unwrap().dropped_seeks = 1;
    let scrubbed = wall_ms();
    let host_start = scrubbed - HOST_AT_MS;
    let step = store.presence_step(
        &json!({"user": {"id": "2"}, "activities": [host_activity(host_start)]}),
        run.api.server_now_ms(),
    );
    let SyncStep::Seek(seek) = step else {
        panic!("a same-track host scrub is followed with a seek, got {step:?}");
    };
    run.commands.send((2, Operation::SyncSeek(seek))).unwrap();
    let result = run.settle(2, scrubbed, host_start).await;
    let name = "host scrub 12 s -> 52 s, follow seek dropped";
    report.push(line(name, result));
    results.push((name, result));

    eprintln!("{}", report.join("\n"));
    for (name, (latency, drift)) in results {
        assert!(
            drift.abs() <= TOLERANCE_MS,
            "{name}: listener left {drift} ms from the host"
        );
        assert!(
            latency.is_some_and(|ms| ms < 3_000),
            "{name}: took {latency:?} to reach the host"
        );
    }
}

/// The port's worker (46e761d4) sent one `PUT /me/player/play` with the position computed at plan time and no
/// pre-activation, verification or correction. Replayed on the same simulator as a baseline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_unverified_single_play_baseline_stays_where_a_cold_device_starts() {
    let device = Device {
        warm: false,
        cold_ignores_position: true,
        ..FAST_DESKTOP
    };
    let run = start(device).await;
    let mut store = listener_store(device.warm);
    let started = wall_ms();
    let host_start = started - HOST_AT_MS;
    let plan = store
        .start_sync(2, &host_activity(host_start), run.api.server_now_ms())
        .unwrap();
    run.api
        .play(&plan.device_id, &plan.body(), plan.repeat)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let now = wall_ms();
    let drift = run.sim.player.lock().unwrap().position_at(now).unwrap() - (now - host_start);
    eprintln!(
        "{}",
        line("single unverified play, cold device", (None, drift))
    );
    assert!(drift < -HOST_AT_MS + 2_000);
}
