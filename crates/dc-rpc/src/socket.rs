//! The Unix domain socket: `discord-ipc-N` under `$XDG_RUNTIME_DIR` (else `$TMPDIR`, `$TMP`, `$TEMP`, `/tmp`), as
//! `discord_rpc` `RPCIPC.js` picks it on Linux and macOS. A path is free when connecting to it fails; a free path is
//! unlinked first, so a socket file left by a process that died is reused, and a socket another process still
//! serves is skipped. The same server also answers in the sandbox folders of `Config::sandbox_names`.

use crate::{Shared, session};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

/// The folder the sockets live in (`RPCIPC.js`: `XDG_RUNTIME_DIR || TMPDIR || TMP || TEMP || '/tmp'`).
pub fn base_dir() -> PathBuf {
    ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// `getAvailableSocket`: a connection that succeeds means somebody serves the path.
fn in_use(path: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

/// Binds the first free socket and starts its accept loop.
pub fn bind(
    shared: Arc<Shared>,
    stop: watch::Receiver<bool>,
) -> io::Result<(String, JoinHandle<()>)> {
    let names = shared.config.pipe_names.clone();
    bind_first(&names, shared, stop)
}

/// Binds the first free socket of each sandbox folder (made private when missing), and starts their accept loops.
pub fn bind_sandboxes(shared: Arc<Shared>, stop: watch::Receiver<bool>) -> Vec<JoinHandle<()>> {
    let groups = shared.config.sandbox_names.clone();
    groups
        .iter()
        .filter_map(|names| {
            if let Some(folder) = names.first().and_then(|name| Path::new(name).parent()) {
                use std::os::unix::fs::DirBuilderExt;
                let _ = std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(folder);
            }
            bind_first(names, shared.clone(), stop.clone())
                .ok()
                .map(|(_, task)| task)
        })
        .collect()
}

fn bind_first(
    names: &[String],
    shared: Arc<Shared>,
    stop: watch::Receiver<bool>,
) -> io::Result<(String, JoinHandle<()>)> {
    let mut last = None;
    for name in names {
        let path = PathBuf::from(name);
        if in_use(&path) {
            last = Some(io::Error::new(io::ErrorKind::AddrInUse, "socket in use"));
            continue;
        }
        let _ = std::fs::remove_file(&path);
        match UnixListener::bind(&path) {
            Ok(listener) => {
                let name = name.clone();
                let task = tokio::spawn(accept_loop(path, listener, shared, stop));
                return Ok((name, task));
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no socket path to try")))
}

async fn accept_loop(
    path: PathBuf,
    listener: UnixListener,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
) {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((client, _)) = accepted else { break };
                let shared = shared.clone();
                let stop = stop.clone();
                clients.spawn(async move { session::serve(client, &shared, stop).await });
            }
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    break;
                }
            }
        }
    }
    drop(listener);
    let _ = std::fs::remove_file(&path);
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while clients.join_next().await.is_some() {}
    })
    .await;
    clients.shutdown().await;
}
