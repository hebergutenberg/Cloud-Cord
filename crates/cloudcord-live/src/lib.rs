#![forbid(unsafe_code)]

use std::net::IpAddr;

use url::{Host, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointError {
    InvalidUrl,
    UnsupportedScheme,
    UnsafeUrlComponents,
    InvalidPort,
    InvalidSignalPath,
    UnsupportedAddressScope,
    NotLocal,
    NotDirectP2pAddress,
}

impl std::fmt::Display for EndpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidUrl => "Endereço inválido.",
            Self::UnsupportedScheme => "Use ws:// ou wss:// para um endereço de sinalização.",
            Self::UnsafeUrlComponents => "A URL não pode conter credenciais, parâmetros ou fragmentos.",
            Self::InvalidPort => "A porta 0 não é válida para um endpoint de sinalização.",
            Self::InvalidSignalPath => "Use a raiz do endpoint ou o caminho de sinalização do Cloud Cord Live.",
            Self::UnsupportedAddressScope => "IPv6 link-local exige um identificador de interface que este endpoint não suporta.",
            Self::NotLocal => "O endereço precisa apontar para localhost ou para a rede local.",
            Self::NotDirectP2pAddress => "Use localhost, um endereço de LAN/VPN ou um IPv6 global literal; domínios fora de .localhost e IPv4 público não são aceitos.",
        })
    }
}

impl std::error::Error for EndpointError {}

pub fn validate_local_endpoint(value: &str) -> Result<Url, EndpointError> {
    let mut url = parse_endpoint(value)?;
    if !endpoint_ip(&url).is_some_and(is_local_ip) {
        return Err(EndpointError::NotLocal);
    }
    canonicalize_localhost_alias(&mut url)?;
    Ok(url)
}

/// Whether a valid local SFU endpoint sends its authentication token without TLS
/// across a non-loopback local network. The settings UI uses this to show a warning.
pub fn is_cleartext_non_loopback_local_endpoint(value: &str) -> bool {
    let Ok(url) = validate_local_endpoint(value) else { return false };
    is_cleartext_non_loopback_url(&url)
}

/// Whether a valid P2P endpoint exposes signaling metadata without TLS off-host.
pub fn is_cleartext_non_loopback_p2p_endpoint(value: &str) -> bool {
    let Ok(url) = validate_p2p_endpoint(value) else { return false };
    is_cleartext_non_loopback_url(&url)
}

fn is_cleartext_non_loopback_url(url: &Url) -> bool {
    if url.scheme() != "ws" {
        return false;
    }
    match url.host() {
        Some(Host::Ipv4(ip)) => !ip.is_loopback(),
        Some(Host::Ipv6(ip)) => !ip.is_loopback(),
        Some(Host::Domain(host)) => {
            let normalized = host.trim_end_matches('.');
            !normalized.eq_ignore_ascii_case("localhost")
                && !normalized.to_ascii_lowercase().ends_with(".localhost")
        }
        None => false,
    }
}

/// Validate a Cloud Cord Live P2P endpoint. Local LAN/VPN endpoints remain
/// supported; direct internet mode accepts only a literal globally routable
/// IPv6 address, which the user must enter explicitly. Public hostnames and
/// IPv4 addresses are rejected so this never silently resolves a remote host.
pub fn validate_p2p_endpoint(value: &str) -> Result<Url, EndpointError> {
    let mut url = parse_endpoint(value)?;
    if !matches!(url.path(), "/" | crate::signaling::SIGNAL_PATH) {
        return Err(EndpointError::InvalidSignalPath);
    }
    if matches!(url.host(), Some(Host::Ipv6(ip)) if ip.is_unicast_link_local()) {
        return Err(EndpointError::UnsupportedAddressScope);
    }
    let host = endpoint_ip(&url).ok_or(EndpointError::NotDirectP2pAddress)?;
    if is_local_ip(host) || is_direct_ipv6_ip(host) {
        canonicalize_localhost_alias(&mut url)?;
        Ok(url)
    } else {
        Err(EndpointError::NotDirectP2pAddress)
    }
}

/// True when a P2P endpoint is explicitly using a global IPv6 literal.
pub fn is_direct_ipv6_endpoint(value: &str) -> bool {
    validate_p2p_endpoint(value).is_ok_and(|url| {
        matches!(url.host(), Some(Host::Ipv6(ip)) if is_direct_ipv6_ip(IpAddr::V6(ip)))
    })
}

pub(crate) fn endpoint_ip(url: &Url) -> Option<IpAddr> {
    match url.host()? {
        Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
        Host::Ipv6(ip) => Some(IpAddr::V6(ip)),
        Host::Domain(host) => {
            let host = host.trim_end_matches('.');
            (host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost"))
                .then_some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        }
    }
}

fn canonicalize_localhost_alias(url: &mut Url) -> Result<(), EndpointError> {
    if matches!(url.host(), Some(Host::Domain(_))) {
        url.set_host(Some("127.0.0.1")).map_err(|_| EndpointError::InvalidUrl)?;
    }
    Ok(())
}

fn parse_endpoint(value: &str) -> Result<Url, EndpointError> {
    let url = Url::parse(value).map_err(|_| EndpointError::InvalidUrl)?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(EndpointError::UnsupportedScheme);
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(EndpointError::UnsafeUrlComponents);
    }
    if url.port() == Some(0) {
        return Err(EndpointError::InvalidPort);
    }
    Ok(url)
}

/// A conservative global IPv6 allowlist for manual, direct P2P endpoints.
/// IANA allocates global unicast from 2000::/3. Exclude the protocol-assignment
/// block, 6to4 and documentation ranges rather than relying on `is_global`,
/// which is nightly-only in Rust 1.100.
fn is_direct_ipv6_ip(ip: IpAddr) -> bool {
    let IpAddr::V6(ip) = ip else { return false };
    let segments = ip.segments();
    (segments[0] & 0xe000) == 0x2000
        && !(segments[0] == 0x2001 && segments[1] < 0x0200)
        && !(segments[0] == 0x2001 && segments[1] == 0x0db8)
        && segments[0] != 0x2002
        && !(segments[0] == 0x3fff && (segments[1] & 0xf000) == 0)
}

pub(crate) fn is_p2p_route_ip(ip: IpAddr) -> bool {
    is_local_ip(ip) || is_direct_ipv6_ip(ip)
}

pub(crate) fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let octets = ip.octets();
            let shared_address_space = octets[0] == 100 && (64..=127).contains(&octets[1]);
            ip.is_loopback() || ip.is_private() || shared_address_space || (octets[0] == 169 && octets[1] == 254)
        }
        IpAddr::V6(ip) => {
            let first = ip.segments()[0];
            ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

#[cfg(feature = "sfu")]
pub mod sfu {
    use livekit::prelude::{Room, RoomEvent, RoomOptions};
    use std::sync::Arc;
    use tokio::sync::mpsc;
    use zeroize::Zeroizing;

    pub type SfuToken = Zeroizing<String>;

    pub struct SfuSession {
        room: Arc<Room>,
        pub events: mpsc::Receiver<RoomEvent>,
        event_forwarder: Option<tokio::task::JoinHandle<()>>,
        room_close_started: bool,
    }

    impl SfuSession {
        /// Borrow the connected LiveKit room for track and participant operations.
        pub fn room(&self) -> &Room {
            &self.room
        }

        /// Gracefully close the LiveKit room and wait for its event-forwarding task.
        pub async fn close(mut self) {
            self.events.close();
            // Keep cleanup alive if this `close` future is itself cancelled. Dropping a Tokio
            // JoinHandle detaches its task, so the room can finish its async teardown.
            let room = Arc::clone(&self.room);
            let room_close = tokio::spawn(async move { room.close().await });
            self.room_close_started = true;
            let _ = room_close.await;
            if let Some(mut event_forwarder) = self.event_forwarder.take() {
                if tokio::time::timeout(std::time::Duration::from_secs(2), &mut event_forwarder)
                    .await
                    .is_err()
                {
                    event_forwarder.abort();
                    let _ = event_forwarder.await;
                }
            }
        }
    }

    impl Drop for SfuSession {
        fn drop(&mut self) {
            // Drop cannot await. Schedule the SDK's async teardown unless `close` already
            // transferred ownership of that work to its detached cleanup task.
            if !self.room_close_started {
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    let room = Arc::clone(&self.room);
                    runtime.spawn(async move {
                        let _ = room.close().await;
                    });
                }
            }
            if let Some(event_forwarder) = &self.event_forwarder {
                event_forwarder.abort();
            }
        }
    }

    pub async fn connect(
        server_url: &str,
        short_lived_token: SfuToken,
    ) -> Result<SfuSession, String> {
        let server_url = super::validate_local_endpoint(server_url).map_err(|error| error.to_string())?;
        if short_lived_token.trim().is_empty() {
            return Err("O token temporário da sala está vazio.".to_owned());
        }
        if short_lived_token.len() > 8192 {
            return Err("O token temporário excede o tamanho permitido.".to_owned());
        }

        let (room, mut source_events) =
            Room::connect(server_url.as_str(), short_lived_token.as_str(), RoomOptions::default())
            .await
            .map_err(|_| "Não foi possível conectar ao servidor Cloud Cord Live local.".to_owned())?;
        let (sender, events) = mpsc::channel(64);
        let event_forwarder = tokio::spawn(async move {
            while let Some(event) = source_events.recv().await {
                if sender.send(event).await.is_err() {
                    break;
                }
            }
        });

        Ok(SfuSession {
            room: Arc::new(room),
            events,
            event_forwarder: Some(event_forwarder),
            room_close_started: false,
        })
    }
}

#[cfg(feature = "p2p")]
pub use webrtc as p2p_sdk;

#[cfg(feature = "p2p")]
pub mod signaling;

#[cfg(feature = "p2p")]
pub mod peer;

#[cfg(feature = "p2p")]
pub mod file_transfer;

#[cfg(feature = "iroh")]
pub mod iroh_transport;
