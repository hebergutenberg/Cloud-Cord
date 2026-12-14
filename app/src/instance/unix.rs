//! One instance per profile on Linux: the first launch listens on a Unix socket named after the data folder, a later
//! launch connects, asks for the window and waits for the running instance to answer that it restored it.

use super::Launch;
use md5::{Digest, Md5};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, channel, error::TrySendError};

/// How long a later launch waits for the running instance to say it handled the request.
const ACK_WAIT: Duration = Duration::from_secs(3);
const SHOW: u8 = b's';
const SHOWN: u8 = b'k';

/// Later launches waiting for their answer.
type Waiting = Arc<Mutex<Vec<UnixStream>>>;

/// Answers every launch that asked for the window since the last answer.
#[derive(Clone)]
pub struct Acknowledger(Waiting);
impl Acknowledger {
    pub fn acknowledge(&self) {
        let waiting = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        for mut stream in waiting {
            let _ = stream.write_all(&[SHOWN]);
        }
    }
}

pub struct Instance {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    waiting: Waiting,
    worker: Option<JoinHandle<()>>,
    requests: Option<Receiver<()>>,
}
impl Instance {
    pub fn take_requests(&mut self) -> Option<Receiver<()>> {
        self.requests.take()
    }
    pub fn acknowledger(&self) -> Acknowledger {
        Acknowledger(self.waiting.clone())
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wakes the accept loop so it sees the stop flag.
        let woke = UnixStream::connect(&self.path).is_ok();
        let _ = std::fs::remove_file(&self.path);
        if woke && let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The runtime folder (`$XDG_RUNTIME_DIR`, private to the user), else the temporary folder.
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn socket_path(dir: &Path, profile: &Path) -> PathBuf {
    let normalized = profile.to_string_lossy();
    let normalized = normalized.trim_end_matches('/');
    dir.join(format!(
        "cloudcord.{:x}.sock",
        Md5::digest(normalized.as_bytes())
    ))
}

pub fn claim() -> anyhow::Result<Launch> {
    if crate::storage::is_capture_run() || std::env::args().any(|arg| arg == "--multi-instance") {
        return Ok(Launch::Primary(None));
    }
    let Some(profile) = crate::storage::data_dir() else {
        return Ok(Launch::Primary(None));
    };
    let link = crate::deep_link::url_from_args(std::env::args());
    claim_at(&socket_path(&runtime_dir(), &profile), ACK_WAIT, || {
        if let Some(link) = &link
            && let Err(error) = crate::deep_link::write_pending(&profile, link)
        {
            tracing::warn!(%error, "the link could not be handed to the running instance");
        }
    })
}

/// Asks the instance at `path` for the window. `None`: nobody listens there.
fn forward(path: &Path, ack_wait: Duration, before_signal: impl FnOnce()) -> Option<Launch> {
    let mut stream = UnixStream::connect(path).ok()?;
    before_signal();
    if stream.write_all(&[SHOW]).is_err() {
        return Some(Launch::Unresponsive);
    }
    let _ = stream.set_read_timeout(Some(ack_wait));
    let mut answer = [0u8];
    Some(match stream.read_exact(&mut answer) {
        Ok(()) if answer[0] == SHOWN => Launch::Forwarded,
        _ => Launch::Unresponsive,
    })
}

/// `before_signal` runs only when an instance already exists, just before the request is sent to it.
fn claim_at(
    path: &Path,
    ack_wait: Duration,
    before_signal: impl FnOnce(),
) -> anyhow::Result<Launch> {
    // Launches take turns: between finding nobody listening and binding, no other launch may remove the socket.
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    if let Some(launch) = forward(path, ack_wait, before_signal) {
        return Ok(launch);
    }
    // Nobody answers: a socket file left by an instance that died is removed before binding.
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    Ok(Launch::Primary(Some(serve(path, listener)?)))
}

fn serve(path: &Path, listener: UnixListener) -> anyhow::Result<Instance> {
    let waiting: Waiting = Arc::default();
    // Multiple launches only need one pending restore; a hidden window cannot accumulate a queue.
    let (sender, requests) = channel(1);
    let queue = waiting.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let worker = std::thread::Builder::new()
        .name("cloudcord-instance".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let mut request = [0u8];
                if stream.read_exact(&mut request).is_err() || request[0] != SHOW {
                    continue;
                }
                queue.lock().unwrap_or_else(|e| e.into_inner()).push(stream);
                match sender.try_send(()) {
                    Ok(()) | Err(TrySendError::Full(())) => {}
                    Err(TrySendError::Closed(())) => break,
                }
            }
        })?;
    Ok(Instance {
        path: path.to_owned(),
        stop,
        waiting,
        worker: Some(worker),
        requests: Some(requests),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cloudcord-instance-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("i.sock")
    }

    #[test]
    fn profiles_with_a_trailing_slash_share_a_claim_but_other_profiles_do_not() {
        let dir = Path::new("/run/user/1000");
        assert_eq!(
            socket_path(dir, Path::new("/home/a/.config/cloudcord/")),
            socket_path(dir, Path::new("/home/a/.config/cloudcord"))
        );
        assert_ne!(
            socket_path(dir, Path::new("/home/a/.config/cloudcord")),
            socket_path(dir, Path::new("/home/b/.config/cloudcord"))
        );
    }

    #[test]
    fn a_later_launch_is_forwarded_once_the_window_is_restored() {
        let path = temp("forward");
        let Launch::Primary(Some(mut first)) = claim_at(&path, ACK_WAIT, || {}).unwrap() else {
            panic!("the first launch must be primary");
        };
        let mut requests = first.take_requests().unwrap();
        let ack = first.acknowledger();
        let answer = std::thread::spawn(move || {
            requests.blocking_recv().unwrap();
            ack.acknowledge();
        });
        let mut signalled = false;
        let later = claim_at(&path, ACK_WAIT, || signalled = true).unwrap();
        assert!(matches!(later, Launch::Forwarded));
        assert!(signalled);
        answer.join().unwrap();
        drop(first);
        assert!(!path.exists());
    }

    #[test]
    fn an_instance_that_never_answers_is_reported_unresponsive() {
        let path = temp("silent");
        let Launch::Primary(Some(first)) = claim_at(&path, ACK_WAIT, || {}).unwrap() else {
            panic!("the first launch must be primary");
        };
        let later = claim_at(&path, Duration::from_millis(200), || {}).unwrap();
        assert!(matches!(later, Launch::Unresponsive));
        drop(first);
    }

    #[test]
    fn launches_at_the_same_moment_make_one_primary() {
        let path = temp("race");
        let launches: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    claim_at(&path, Duration::from_millis(100), || {}).unwrap()
                })
            })
            .collect();
        let outcomes: Vec<Launch> = launches
            .into_iter()
            .map(|launch| launch.join().unwrap())
            .collect();
        let primaries = outcomes
            .iter()
            .filter(|launch| matches!(launch, Launch::Primary(Some(_))))
            .count();
        assert_eq!(primaries, 1);
    }

    #[test]
    fn a_socket_left_by_a_dead_instance_is_claimed_again() {
        let path = temp("stale");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let launch = claim_at(&path, ACK_WAIT, || panic!("nobody to signal")).unwrap();
        assert!(matches!(launch, Launch::Primary(Some(_))));
    }
}
