//! The ScreenCast desktop portal: the desktop's own picker chooses a screen or a window, and the approved stream comes
//! back as a PipeWire node behind a remote only this session may open. Never enumerates other apps. Adapted from
//! Serein's `screen/portal_linux.rs` (`crates/discord-voice`, MIT OR Apache-2.0), on zbus's async-io runtime instead
//! of tokio.

use futures_util::{FutureExt as _, StreamExt as _};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use zbus::{
    Connection, MatchRule, Message, MessageStream, Proxy,
    proxy::CacheProperties,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
pub(super) const UNAVAILABLE: &str = "Screen sharing needs a working ScreenCast desktop portal";
const INVALID: &str = "The screen sharing portal returned an invalid response";
pub(super) const CANCELLED: &str = "Screen sharing was cancelled";
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the desktop's picker may stay open.
pub(super) const PICKER_TIMEOUT: Duration = Duration::from_secs(180);
const RESPONSE_BYTES: usize = 64 * 1024;

/// `SelectSources` source types.
pub(super) const MONITOR: u32 = 1;
pub(super) const WINDOW: u32 = 2;

type Properties = HashMap<String, OwnedValue>;

pub(super) struct Portal {
    connection: Connection,
    closed: MessageStream,
    closed_seen: bool,
    owner: String,
    session: OwnedObjectPath,
    pub(super) node_id: u32,
    pub(super) pipewire_serial: Option<u64>,
}

impl Portal {
    /// Opens a session and shows the desktop's picker for `types` (a mix of [`MONITOR`] and [`WINDOW`]); returns once
    /// the user chose. `stop` cancels a picker that is still open.
    pub(super) async fn open(
        types: u32,
        cursor: bool,
        stop: &AtomicBool,
    ) -> Result<Self, &'static str> {
        if stop.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        // A connection of this capture's own: disconnecting revokes the session, even one whose handle never came back.
        let builder = zbus::connection::Builder::session()
            .map_err(|_| UNAVAILABLE)?
            .method_timeout(CALL_TIMEOUT);
        let connection = wait(builder.build(), stop, CALL_TIMEOUT)
            .await?
            .map_err(|_| UNAVAILABLE)?;
        match Self::start(&connection, types, cursor, stop).await {
            Ok(portal) => Ok(portal),
            Err(error) => {
                let _ = wait(
                    connection.close(),
                    &AtomicBool::new(false),
                    Duration::from_secs(1),
                )
                .await;
                Err(error)
            }
        }
    }

    async fn start(
        connection: &Connection,
        wanted: u32,
        cursor: bool,
        stop: &AtomicBool,
    ) -> Result<Self, &'static str> {
        let initial = proxy(connection, DESTINATION, DESKTOP, SCREENCAST).await?;
        let available: u32 = wait(
            initial.get_property("AvailableSourceTypes"),
            stop,
            CALL_TIMEOUT,
        )
        .await?
        .map_err(|_| UNAVAILABLE)?;
        // A desktop that cannot pick only windows (or only screens) offers what it has rather than nothing.
        let types = if available & wanted != 0 {
            available & wanted
        } else {
            available & (MONITOR | WINDOW)
        };
        if types == 0 {
            return Err("The desktop portal cannot share a screen or a window");
        }
        let modes: u32 = wait(
            initial.get_property("AvailableCursorModes"),
            stop,
            CALL_TIMEOUT,
        )
        .await?
        .unwrap_or(1);

        // Pin the service's unique owner: a well-known sender match alone cannot authenticate an unsolicited unicast
        // signal. Reading the property above activated the portal.
        let dbus = proxy(
            connection,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .await?;
        let owner: String = wait(
            dbus.call("GetNameOwner", &(DESTINATION,)),
            stop,
            CALL_TIMEOUT,
        )
        .await?
        .map_err(|_| UNAVAILABLE)?;
        let portal = proxy(connection, &owner, DESKTOP, SCREENCAST).await?;
        let sender = connection.unique_name().ok_or(UNAVAILABLE)?.as_str()[1..].replace('.', "_");
        static TOKENS: AtomicU64 = AtomicU64::new(0);
        let token = format!("gravecord{}", TOKENS.fetch_add(1, Ordering::Relaxed));
        let session = OwnedObjectPath::try_from(format!(
            "/org/freedesktop/portal/desktop/session/{sender}/{token}"
        ))
        .map_err(|_| INVALID)?;
        let closed = signals(
            connection,
            &owner,
            session.as_str(),
            SESSION,
            "Closed",
            stop,
        )
        .await?;
        let create = format!("{token}_create");
        let options = HashMap::from([
            ("handle_token", Value::from(create.as_str())),
            ("session_handle_token", Value::from(token.as_str())),
        ]);
        let response = request(
            connection,
            &owner,
            &sender,
            &create,
            stop,
            CALL_TIMEOUT,
            portal.call_method("CreateSession", &options),
        )
        .await?;
        // The specification gives session_handle as a string.
        let returned = response
            .get("session_handle")
            .and_then(|value| <&str>::try_from(value).ok());
        if returned != Some(session.as_str()) {
            return Err(INVALID);
        }

        let cursor_mode = if cursor && modes & 2 != 0 { 2u32 } else { 1u32 };
        if modes & cursor_mode == 0 {
            return Err("The desktop portal cannot provide the requested cursor mode");
        }
        let select = format!("{token}_select");
        let options = HashMap::from([
            ("handle_token", Value::from(select.as_str())),
            ("types", Value::from(types)),
            ("multiple", Value::from(false)),
            ("cursor_mode", Value::from(cursor_mode)),
            ("persist_mode", Value::from(0u32)),
        ]);
        request(
            connection,
            &owner,
            &sender,
            &select,
            stop,
            CALL_TIMEOUT,
            portal.call_method("SelectSources", &(&session, &options)),
        )
        .await?;
        let begin = format!("{token}_start");
        let options = HashMap::from([("handle_token", Value::from(begin.as_str()))]);
        let mut response = request(
            connection,
            &owner,
            &sender,
            &begin,
            stop,
            PICKER_TIMEOUT,
            portal.call_method("Start", &(&session, "", &options)),
        )
        .await?;
        let streams: Vec<(u32, Properties)> = response
            .remove("streams")
            .ok_or(INVALID)?
            .try_into()
            .map_err(|_| INVALID)?;
        if streams.len() != 1 || streams[0].0 == 0 {
            return Err(INVALID);
        }
        let node_id = streams[0].0;
        let pipewire_serial = streams[0]
            .1
            .get("pipewire-serial")
            .map(u64::try_from)
            .transpose()
            .map_err(|_| INVALID)?;
        drop(portal);
        let mut result = Self {
            connection: connection.clone(),
            closed,
            closed_seen: false,
            owner,
            session,
            node_id,
            pipewire_serial,
        };
        if result.is_closed() {
            return Err("The desktop stopped screen sharing");
        }
        Ok(result)
    }

    /// The PipeWire connection the approved stream is read through.
    pub(super) async fn open_remote(&self, stop: &AtomicBool) -> Result<OwnedFd, &'static str> {
        let portal = proxy(&self.connection, &self.owner, DESKTOP, SCREENCAST).await?;
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        let message = wait(
            portal.call_method("OpenPipeWireRemote", &(&self.session, &options)),
            stop,
            CALL_TIMEOUT,
        )
        .await?
        .map_err(|_| UNAVAILABLE)?;
        if message.body().len() > RESPONSE_BYTES {
            return Err(INVALID);
        }
        message.body().deserialize().map_err(|_| INVALID)
    }

    /// Whether the desktop ended the session (its indicator's stop button, or the portal going away).
    pub(super) fn is_closed(&mut self) -> bool {
        self.closed_seen |= self.closed.next().now_or_never().is_some();
        self.closed_seen
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        // Ending the session takes the desktop's sharing indicator down at once; the connection closes with the last
        // clone either way.
        let connection = self.connection.clone();
        let owner = self.owner.clone();
        let session = self.session.clone();
        let _ = std::thread::Builder::new()
            .name("dc-media-portal-close".into())
            .spawn(move || {
                zbus::block_on(async move {
                    close_object(&connection, &owner, session.as_str(), SESSION).await;
                    let _ = wait(
                        connection.close(),
                        &AtomicBool::new(false),
                        Duration::from_secs(1),
                    )
                    .await;
                });
            });
    }
}

async fn proxy<'a>(
    connection: &Connection,
    destination: &'a str,
    path: &'a str,
    interface: &'a str,
) -> Result<Proxy<'a>, &'static str> {
    zbus::proxy::Builder::new(connection)
        .destination(destination)
        .map_err(|_| INVALID)?
        .path(path)
        .map_err(|_| INVALID)?
        .interface(interface)
        .map_err(|_| INVALID)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|_| UNAVAILABLE)
}

async fn signals(
    connection: &Connection,
    owner: &str,
    path: &str,
    interface: &str,
    member: &str,
    stop: &AtomicBool,
) -> Result<MessageStream, &'static str> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(owner)
        .map_err(|_| INVALID)?
        .path(path)
        .map_err(|_| INVALID)?
        .interface(interface)
        .map_err(|_| INVALID)?
        .member(member)
        .map_err(|_| INVALID)?
        .build();
    wait(
        MessageStream::for_match_rule(rule, connection, Some(1)),
        stop,
        CALL_TIMEOUT,
    )
    .await?
    .map_err(|_| UNAVAILABLE)
}

async fn request(
    connection: &Connection,
    owner: &str,
    sender: &str,
    token: &str,
    stop: &AtomicBool,
    timeout: Duration,
    call: impl Future<Output = zbus::Result<Message>>,
) -> Result<Properties, &'static str> {
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    // Subscribed before the call, so an immediate response is kept.
    let mut responses = signals(connection, owner, &path, REQUEST, "Response", stop).await?;
    let result = wait(
        async {
            let reply = call.await.map_err(|_| UNAVAILABLE)?;
            if reply.body().len() > RESPONSE_BYTES {
                return Err(INVALID);
            }
            let returned: OwnedObjectPath = reply.body().deserialize().map_err(|_| INVALID)?;
            if returned.as_str() != path {
                return Err(INVALID);
            }
            let response = responses
                .next()
                .await
                .ok_or(UNAVAILABLE)?
                .map_err(|_| UNAVAILABLE)?;
            if response.body().len() > RESPONSE_BYTES {
                return Err(INVALID);
            }
            let (status, properties): (u32, Properties) =
                response.body().deserialize().map_err(|_| INVALID)?;
            match status {
                0 => Ok(properties),
                1 => Err(CANCELLED),
                _ => Err("The desktop could not start screen sharing"),
            }
        },
        stop,
        timeout,
    )
    .await
    .and_then(|result| result);
    if result.is_err() {
        close_object(connection, owner, &path, REQUEST).await;
    }
    result
}

async fn close_object(connection: &Connection, owner: &str, path: &str, interface: &str) {
    let _ = wait(
        connection.call_method(Some(owner), path, Some(interface), "Close", &()),
        &AtomicBool::new(false),
        Duration::from_millis(500),
    )
    .await;
}

/// `future`, unless `stop` is set first or `timeout` passes.
async fn wait<T>(
    future: impl Future<Output = T>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<T, &'static str> {
    let deadline = Instant::now() + timeout;
    let mut future = std::pin::pin!(future);
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        if Instant::now() >= deadline {
            return Err("The screen sharing portal timed out");
        }
        let tick = async {
            async_io::Timer::after(Duration::from_millis(50)).await;
            None
        };
        if let Some(value) =
            futures_lite::future::or(async { Some(future.as_mut().await) }, tick).await
        {
            return Ok(value);
        }
    }
}
