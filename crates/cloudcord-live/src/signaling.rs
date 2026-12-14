//! Local WebSocket signaling for two Cloud Cord peers.
//!
//! The signaling actor keeps a key dedicated to authentication and relays
//! offer/answer/ICE packets encrypted with a separate invitation-derived key.
//! It does not inspect SDP or persist room secrets. It shares each connected
//! peer's observed source IP in an authenticated control event so clients can
//! reject ICE candidates aimed at a different private/shared-VPN host.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::{Aead, Payload}};
use futures_util::{SinkExt, StreamExt};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore, mpsc, oneshot},
    task::JoinSet,
    time::{Instant, MissedTickBehavior, interval, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
    accept_async_with_config, connect_async_with_config,
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) const SIGNAL_PATH: &str = "/cloudcord-live/v4";
const PROTOCOL_CONTEXT: &[u8] = b"CloudCord local P2P signaling v4";
const PACKET_MAGIC: &[u8; 4] = b"CCP4";
const RELAY_AUTH_KEY_INFO: &[u8] = b"relay authentication";
const SIGNAL_ENCRYPTION_KEY_INFO: &[u8] = b"signal encryption";
const PACKET_HEADER: usize = 4 + 8 + 8 + 12;
const MAX_SIGNAL_BYTES: usize = 64 * 1024;
const MAX_PACKET_BYTES: usize = 128 * 1024;
const MAX_SEEN_NONCES: usize = 4096;
const PEER_LIMIT: usize = 2;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(45);

type HmacSha256 = Hmac<Sha256>;
type ClientSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type RelayAuthKey = Zeroizing<[u8; 32]>;

/// Invitation text kept in zeroizing memory and redacted from debug output.
pub struct InvitationSecret(Zeroizing<String>);

impl InvitationSecret {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn as_mut_string(&mut self) -> &mut String {
        &mut *self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.zeroize();
    }
}

impl Clone for InvitationSecret {
    fn clone(&self) -> Self {
        Self::new(self.as_str().to_owned())
    }
}

impl Default for InvitationSecret {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl std::fmt::Debug for InvitationSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("InvitationSecret([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PeerId(u64);

impl PeerId {
    pub fn get(self) -> u64 {
        self.0
    }
}

/// An invitation secret. Its debug representation is intentionally omitted.
pub struct InviteCode([u8; 32]);

impl InviteCode {
    pub fn generate() -> Result<Self, SignalError> {
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|_| SignalError::RandomUnavailable)?;
        Ok(Self(secret))
    }

    pub fn parse(value: &str) -> Result<Self, SignalError> {
        decode_hex::<32>(value).map(Self).ok_or(SignalError::InvalidInvite)
    }

    pub fn expose_for_invitation(&self) -> InvitationSecret {
        InvitationSecret::new(encode_hex(&self.0))
    }
}

impl Drop for InviteCode {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SignalMessage {
    Offer { sdp: String },
    Answer { sdp: String },
    IceCandidate {
        candidate: String,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u16>,
        username_fragment: Option<String>,
    },
    EndOfCandidates {
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u16>,
        username_fragment: Option<String>,
    },
}

impl SignalMessage {
    fn validate(&self) -> Result<(), SignalError> {
        match self {
            Self::Offer { sdp } | Self::Answer { sdp }
                if !sdp.is_empty()
                    && sdp.len() <= MAX_SIGNAL_BYTES
                    && !sdp.contains('\0')
                    && sdp_candidates_are_supported(sdp) =>
            {
                Ok(())
            }
            Self::IceCandidate { candidate, sdp_mid, username_fragment, .. }
                if candidate.len() <= 4096
                    && !candidate.contains('\0')
                    && is_host_candidate_supported(candidate)
                    && sdp_mid.as_ref().is_none_or(|value| value.len() <= 128 && !value.contains('\0'))
                    && username_fragment.as_ref().is_none_or(|value| value.len() <= 128 && !value.contains('\0')) =>
            {
                Ok(())
            }
            Self::EndOfCandidates { sdp_mid, username_fragment, .. }
                if sdp_mid.as_ref().is_none_or(|value| value.len() <= 128 && !value.contains('\0'))
                    && username_fragment.as_ref().is_none_or(|value| value.len() <= 128 && !value.contains('\0')) =>
            {
                Ok(())
            }
            _ => Err(SignalError::InvalidSignal),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalEvent {
    PeerJoined { peer: PeerId, address: IpAddr },
    PeerLeft(PeerId),
    Message { from: PeerId, signal: SignalMessage },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalError {
    InvalidAddress,
    AddressInUse,
    AddressUnavailable,
    ConnectionRefused,
    ConnectionTimeout,
    InvalidInvite,
    InvalidSignal,
    AuthenticationFailed,
    PeerUnavailable,
    PeerLimitReached,
    RoomClosed,
    RandomUnavailable,
    SocketFailure,
    ProtocolFailure,
}

impl std::fmt::Display for SignalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "O endereço de sinalização precisa ser local e compatível com esta versão do Cloud Cord.",
            Self::AddressInUse => "A porta local escolhida já está em uso. Encerre o aplicativo que a está usando ou escolha outra porta.",
            Self::AddressUnavailable => "O IP escolhido não está disponível neste dispositivo. Confira o endereço global ou detecte novamente os endereços da LAN/VPN.",
            Self::ConnectionRefused => "O endereço recusou a conexão. Confirme se o host criou a sala, revise o IP/porta e as regras locais de firewall.",
            Self::ConnectionTimeout => "A conexão à sala P2P excedeu 10 segundos. Confirme o IP/porta do host e a rota do firewall.",
            Self::InvalidInvite => "O convite local é inválido.",
            Self::InvalidSignal => "A mensagem de sinalização é inválida ou excede o limite.",
            Self::AuthenticationFailed => "Não foi possível autenticar o convite local.",
            Self::PeerUnavailable => "A outra pessoa ainda não está conectada à sala local.",
            Self::PeerLimitReached => "A sala P2P local aceita apenas duas pessoas.",
            Self::RoomClosed => "A conexão local foi encerrada.",
            Self::RandomUnavailable => "Não foi possível gerar um segredo seguro para o convite.",
            Self::SocketFailure => "Falha na conexão local de sinalização.",
            Self::ProtocolFailure => "A mensagem recebida não segue o protocolo local do Cloud Cord.",
        })
    }
}

impl std::error::Error for SignalError {}

fn sdp_candidates_are_supported(sdp: &str) -> bool {
    sdp.lines().all(|line| {
        if line.trim() != line {
            return false;
        }

        let Some((field, value)) = line.split_once('=') else { return false };
        if field.eq_ignore_ascii_case("c") {
            return sdp_connection_address_supported(value);
        }
        if field.eq_ignore_ascii_case("o") {
            return sdp_origin_address_supported(value);
        }
        if !field.eq_ignore_ascii_case("a") {
            return true;
        }

        let Some((name, value)) = value.split_once(':') else {
            return !value.eq_ignore_ascii_case("candidate")
                && !value.eq_ignore_ascii_case("remote-candidates");
        };
        if name.eq_ignore_ascii_case("candidate") {
            is_host_candidate_supported(value)
        } else if name.eq_ignore_ascii_case("remote-candidates") {
            false
        } else if name.eq_ignore_ascii_case("rtcp") {
            sdp_rtcp_address_supported(value)
        } else {
            true
        }
    })
}

fn sdp_origin_address_supported(value: &str) -> bool {
    let fields: Vec<_> = value.split_ascii_whitespace().collect();
    if fields.len() != 6 || !fields[3].eq_ignore_ascii_case("IN") {
        return false;
    }
    let Ok(address) = fields[5].parse::<std::net::IpAddr>() else { return false };
    let family_matches = match fields[4] {
        value if value.eq_ignore_ascii_case("IP4") => address.is_ipv4(),
        value if value.eq_ignore_ascii_case("IP6") => address.is_ipv6(),
        _ => false,
    };
    family_matches && is_p2p_or_unspecified_ip(address)
}

fn sdp_connection_address_supported(value: &str) -> bool {
    let fields: Vec<_> = value.split_ascii_whitespace().collect();
    if fields.len() != 3 || !fields[0].eq_ignore_ascii_case("IN") {
        return false;
    }
    let Ok(address) = fields[2].parse::<std::net::IpAddr>() else { return false };
    let family_matches = match fields[1] {
        value if value.eq_ignore_ascii_case("IP4") => address.is_ipv4(),
        value if value.eq_ignore_ascii_case("IP6") => address.is_ipv6(),
        _ => false,
    };
    family_matches && is_p2p_or_unspecified_ip(address)
}

fn sdp_rtcp_address_supported(value: &str) -> bool {
    let fields: Vec<_> = value.split_ascii_whitespace().collect();
    if fields.first().and_then(|port| port.parse::<u16>().ok()).is_none() {
        return false;
    }
    if fields.len() == 1 {
        return true;
    }
    if fields.len() != 4 || !fields[1].eq_ignore_ascii_case("IN") {
        return false;
    }
    let Ok(address) = fields[3].parse::<std::net::IpAddr>() else { return false };
    let family_matches = match fields[2] {
        value if value.eq_ignore_ascii_case("IP4") => address.is_ipv4(),
        value if value.eq_ignore_ascii_case("IP6") => address.is_ipv6(),
        _ => false,
    };
    family_matches && is_p2p_or_unspecified_ip(address)
}

fn is_p2p_or_unspecified_ip(address: std::net::IpAddr) -> bool {
    address.is_unspecified() || super::is_p2p_route_ip(address)
}

fn is_host_candidate_supported(candidate: &str) -> bool {
    let candidate = candidate.strip_prefix("candidate:").unwrap_or(candidate);
    let fields: Vec<_> = candidate.split_ascii_whitespace().collect();
    if fields.len() < 8 || !fields[6].eq_ignore_ascii_case("typ") || !fields[7].eq_ignore_ascii_case("host") {
        return false;
    }
    if fields.len() > 8 && (fields.len() - 8) % 2 != 0 {
        return false;
    }
    if !fields[4].parse::<std::net::IpAddr>().is_ok_and(super::is_p2p_route_ip) {
        return false;
    }
    fields[8..].chunks_exact(2).all(|extension| {
        !extension[0].eq_ignore_ascii_case("raddr")
            || extension[1]
                .parse::<std::net::IpAddr>()
                .is_ok_and(super::is_p2p_route_ip)
    })
}

fn is_peer_address(address: IpAddr) -> bool {
    super::is_p2p_route_ip(address)
        && !address.is_unspecified()
        && !matches!(address, IpAddr::V6(ip) if ip.is_unicast_link_local())
}

fn parse_peer_address(address: &str) -> Result<IpAddr, SignalError> {
    let address = address.parse::<IpAddr>().map_err(|_| SignalError::ProtocolFailure)?;
    is_peer_address(address).then_some(address).ok_or(SignalError::ProtocolFailure)
}

fn candidate_targets_peer(candidate: &str, peer_address: IpAddr) -> bool {
    let candidate = candidate.strip_prefix("candidate:").unwrap_or(candidate);
    let fields: Vec<_> = candidate.split_ascii_whitespace().collect();
    if fields.len() < 8 || !fields[6].eq_ignore_ascii_case("typ") || !fields[7].eq_ignore_ascii_case("host") {
        return false;
    }
    if (fields.len() - 8) % 2 != 0 {
        return false;
    }
    if fields[8..].chunks_exact(2).any(|extension| {
        extension[0].eq_ignore_ascii_case("raddr")
            && extension[1].parse::<IpAddr>().ok() != Some(peer_address)
    }) {
        return false;
    }
    fields[4].parse::<IpAddr>().ok() == Some(peer_address)
}

fn signal_targets_peer(signal: &SignalMessage, peer_address: IpAddr) -> bool {
    match signal {
        SignalMessage::Offer { sdp } | SignalMessage::Answer { sdp } => sdp.lines().all(|line| {
            let Some((field, value)) = line.split_once('=') else { return false };
            if !field.eq_ignore_ascii_case("a") {
                return true;
            }
            let Some((name, candidate)) = value.split_once(':') else { return true };
            !name.eq_ignore_ascii_case("candidate") || candidate_targets_peer(candidate, peer_address)
        }),
        SignalMessage::IceCandidate { candidate, .. } => candidate_targets_peer(candidate, peer_address),
        SignalMessage::EndOfCandidates { .. } => true,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum SignalFrame {
    Challenge { nonce: String },
    Join { client_nonce: String, proof: String },
    Joined { peer_id: u64, server_proof: String },
    PeerJoined { peer_id: u64, peer_address: String, sequence: u64, proof: String },
    PeerLeft { peer_id: u64, sequence: u64, proof: String },
    Rejected { reason: String },
}

#[derive(Clone, Copy)]
enum PeerControl {
    Joined,
    Left,
}

impl PeerControl {
    fn label(self) -> &'static [u8] {
        match self {
            Self::Joined => b"peer-joined",
            Self::Left => b"peer-left",
        }
    }
}

struct PeerSession {
    sender: mpsc::Sender<Message>,
    remote_ip: IpAddr,
    server_nonce: [u8; 32],
    client_nonce: [u8; 32],
    next_control_sequence: u64,
}

struct RoomState {
    next_peer_id: u64,
    peers: BTreeMap<PeerId, PeerSession>,
}

/// A direct signaling listener. `bind` prepares it; `serve` starts it.
pub struct LocalSignalServer {
    listener: TcpListener,
    invite: InviteCode,
    relay_auth_key: RelayAuthKey,
}

impl LocalSignalServer {
    pub async fn bind(address: SocketAddr) -> Result<Self, SignalError> {
        if !super::is_p2p_route_ip(address.ip())
            || matches!(address, SocketAddr::V6(ip) if ip.ip().is_unicast_link_local())
        {
            return Err(SignalError::InvalidAddress);
        }
        let listener = TcpListener::bind(address).await.map_err(|error| match error.kind() {
            std::io::ErrorKind::AddrInUse => SignalError::AddressInUse,
            std::io::ErrorKind::AddrNotAvailable => SignalError::AddressUnavailable,
            _ => SignalError::SocketFailure,
        })?;
        let invite = InviteCode::generate()?;
        let relay_auth_key = derive_relay_auth_key(&invite)?;
        Ok(Self { listener, invite, relay_auth_key })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, SignalError> {
        self.listener.local_addr().map_err(|_| SignalError::SocketFailure)
    }

    pub fn endpoint(&self) -> Result<String, SignalError> {
        let address = self.local_addr()?;
        Ok(format!("ws://{address}{SIGNAL_PATH}"))
    }

    /// Return this once to share out-of-band with the other participant.
    pub fn invitation_code(&self) -> InvitationSecret {
        self.invite.expose_for_invitation()
    }

    /// Run until the caller sends on `shutdown`; no listener starts implicitly.
    pub async fn serve(self, mut shutdown: oneshot::Receiver<()>) -> Result<(), SignalError> {
        let state = Arc::new(Mutex::new(RoomState { next_peer_id: 1, peers: BTreeMap::new() }));
        let LocalSignalServer { listener, invite: server_invite, relay_auth_key } = self;
        // The serving actor receives only the authentication subkey. The
        // invitation root is needed by clients to derive the separate signal key.
        drop(server_invite);
        let relay_auth_key = Arc::new(relay_auth_key);
        let connection_limit = Arc::new(Semaphore::new(8));
        let mut tasks = JoinSet::new();

        loop {
            tokio::select! {
                result = listener.accept() => {
                    let (stream, remote) = result.map_err(|_| SignalError::SocketFailure)?;
                    if is_peer_address(remote.ip()) {
                        if let Ok(permit) = Arc::clone(&connection_limit).try_acquire_owned() {
                            let state = Arc::clone(&state);
                            let relay_auth_key = Arc::clone(&relay_auth_key);
                            let remote_ip = remote.ip();
                            tasks.spawn(async move {
                                handle_connection(stream, remote_ip, state, relay_auth_key, permit).await;
                            });
                        }
                    }
                }
                result = tasks.join_next(), if !tasks.is_empty() => {
                    let _ = result;
                }
                _ = &mut shutdown => {
                    let senders: Vec<_> = state.lock().await.peers.values().map(|peer| peer.sender.clone()).collect();
                    for sender in senders {
                        let _ = sender.try_send(Message::Close(None));
                    }
                    break;
                }
            }
        }

        if !tasks.is_empty() {
            let drain = async { while tasks.join_next().await.is_some() {} };
            if timeout(Duration::from_secs(2), drain).await.is_err() {
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            }
        }
        Ok(())
    }
}

/// Parse a bindable `ws://IP:PORT` endpoint for the P2P relay. Hostnames are
/// limited to `.localhost`; a direct internet room must use a literal global IPv6.
pub fn local_signal_address(endpoint: &str) -> Result<SocketAddr, SignalError> {
    let url = super::validate_p2p_endpoint(endpoint).map_err(|_| SignalError::InvalidAddress)?;
    if url.scheme() != "ws" || !matches!(url.path(), "/" | SIGNAL_PATH) {
        return Err(SignalError::InvalidAddress);
    }
    let ip = super::endpoint_ip(&url).ok_or(SignalError::InvalidAddress)?;
    let port = url.port_or_known_default().filter(|port| *port != 0).ok_or(SignalError::InvalidAddress)?;
    Ok(SocketAddr::new(ip, port))
}

/// An authenticated connection to a direct P2P signaling room.
pub struct LocalSignalClient {
    socket: ClientSocket,
    invite: InviteCode,
    relay_auth_key: RelayAuthKey,
    peer_id: PeerId,
    server_nonce: [u8; 32],
    client_nonce: [u8; 32],
    next_control_sequence: u64,
    remote_peer: Option<PeerId>,
    remote_peer_address: Option<IpAddr>,
    seen_nonces: HashSet<[u8; 12]>,
}

impl LocalSignalClient {
    /// Connect while zeroizing the caller-owned invitation after parsing/handshake.
    pub async fn connect_owned(endpoint: &str, invite: InvitationSecret) -> Result<Self, SignalError> {
        Self::connect(endpoint, invite.as_str()).await
    }

    pub async fn connect(endpoint: &str, invite: &str) -> Result<Self, SignalError> {
        let mut url = super::validate_p2p_endpoint(endpoint).map_err(|_| SignalError::InvalidAddress)?;
        if url.path() == "/" {
            url.set_path(SIGNAL_PATH);
        } else if url.path() != SIGNAL_PATH {
            return Err(SignalError::InvalidAddress);
        }
        let invite = InviteCode::parse(invite)?;
        let relay_auth_key = derive_relay_auth_key(&invite)?;
        let client_config = websocket_config();
        let (mut socket, _) = timeout(Duration::from_secs(10), connect_async_with_config(url.as_str(), Some(client_config), false))
            .await
            .map_err(|_| SignalError::ConnectionTimeout)?
            .map_err(|error| match error {
                tokio_tungstenite::tungstenite::Error::Io(error)
                    if error.kind() == std::io::ErrorKind::ConnectionRefused => SignalError::ConnectionRefused,
                _ => SignalError::SocketFailure,
            })?;

        let challenge = receive_frame(&mut socket).await?;
        let SignalFrame::Challenge { nonce } = challenge else {
            return Err(SignalError::ProtocolFailure);
        };
        let server_nonce = decode_hex::<32>(&nonce).ok_or(SignalError::ProtocolFailure)?;
        let mut client_nonce = [0; 32];
        getrandom::fill(&mut client_nonce).map_err(|_| SignalError::RandomUnavailable)?;
        let client_proof = make_proof(&relay_auth_key[..], b"client", &server_nonce, &client_nonce, 0)?;
        send_frame(
            &mut socket,
            &SignalFrame::Join {
                client_nonce: encode_hex(&client_nonce),
                proof: encode_hex(&client_proof),
            },
        )
        .await?;

        let joined = receive_frame(&mut socket).await?;
        let SignalFrame::Joined { peer_id, server_proof } = joined else {
            return Err(SignalError::AuthenticationFailed);
        };
        let peer_id = PeerId(peer_id);
        let supplied = decode_hex::<32>(&server_proof).ok_or(SignalError::AuthenticationFailed)?;
        let mut verifier = <HmacSha256 as Mac>::new_from_slice(&relay_auth_key[..])
            .map_err(|_| SignalError::AuthenticationFailed)?;
        verifier.update(PROTOCOL_CONTEXT);
        verifier.update(b"server");
        verifier.update(&server_nonce);
        verifier.update(&client_nonce);
        verifier.update(&peer_id.0.to_be_bytes());
        verifier.verify_slice(&supplied).map_err(|_| SignalError::AuthenticationFailed)?;
        Ok(Self {
            socket,
            invite,
            relay_auth_key,
            peer_id,
            server_nonce,
            client_nonce,
            next_control_sequence: 0,
            remote_peer: None,
            remote_peer_address: None,
            seen_nonces: HashSet::new(),
        })
    }

    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }

    pub async fn send(&mut self, signal: &SignalMessage) -> Result<(), SignalError> {
        let remote = self.remote_peer.ok_or(SignalError::PeerUnavailable)?;
        let packet = encode_signal(&self.invite, self.peer_id, remote, signal)?;
        timeout(Duration::from_secs(2), self.socket.send(Message::Binary(packet.into())))
            .await
            .map_err(|_| SignalError::SocketFailure)?
            .map_err(|_| SignalError::SocketFailure)
    }

    pub async fn next_event(&mut self) -> Result<SignalEvent, SignalError> {
        loop {
            let message = match timeout(HEARTBEAT_TIMEOUT, self.socket.next()).await {
                Ok(Some(Ok(message))) => message,
                Ok(Some(Err(_))) => return Err(SignalError::SocketFailure),
                Ok(None) => return Err(SignalError::RoomClosed),
                Err(_) => {
                    let _ = timeout(Duration::from_secs(2), self.socket.close(None)).await;
                    return Err(SignalError::SocketFailure);
                }
            };
            match message {
                Message::Text(text) => match parse_frame(text.as_str())? {
                    SignalFrame::PeerJoined { peer_id, peer_address, sequence, proof } => {
                        let peer = PeerId(peer_id);
                        let address = parse_peer_address(&peer_address)?;
                        verify_peer_control(
                            &self.relay_auth_key[..],
                            &self.server_nonce,
                            &self.client_nonce,
                            self.peer_id,
                            &mut self.next_control_sequence,
                            peer,
                            Some(address),
                            sequence,
                            PeerControl::Joined,
                            &proof,
                        )?;
                        if self.remote_peer.is_some() {
                            return Err(SignalError::ProtocolFailure);
                        }
                        self.remote_peer = Some(peer);
                        self.remote_peer_address = Some(address);
                        return Ok(SignalEvent::PeerJoined { peer, address });
                    }
                    SignalFrame::PeerLeft { peer_id, sequence, proof } => {
                        let peer = PeerId(peer_id);
                        verify_peer_control(
                            &self.relay_auth_key[..],
                            &self.server_nonce,
                            &self.client_nonce,
                            self.peer_id,
                            &mut self.next_control_sequence,
                            peer,
                            None,
                            sequence,
                            PeerControl::Left,
                            &proof,
                        )?;
                        if self.remote_peer != Some(peer) {
                            return Err(SignalError::ProtocolFailure);
                        }
                        self.remote_peer = None;
                        self.remote_peer_address = None;
                        return Ok(SignalEvent::PeerLeft(peer));
                    }
                    SignalFrame::Rejected { .. } => return Err(SignalError::ProtocolFailure),
                    _ => return Err(SignalError::ProtocolFailure),
                },
                Message::Binary(packet) => {
                    let (from, signal, nonce) = decode_signal(&self.invite, self.peer_id, &packet)?;
                    if self.remote_peer != Some(from)
                        || !self.remote_peer_address.is_some_and(|address| signal_targets_peer(&signal, address))
                        || !self.seen_nonces.insert(nonce)
                    {
                        return Err(SignalError::ProtocolFailure);
                    }
                    if self.seen_nonces.len() > MAX_SEEN_NONCES {
                        return Err(SignalError::ProtocolFailure);
                    }
                    return Ok(SignalEvent::Message { from, signal });
                }
                Message::Ping(data) => {
                    timeout(Duration::from_secs(2), self.socket.send(Message::Pong(data)))
                        .await
                        .map_err(|_| SignalError::SocketFailure)?
                        .map_err(|_| SignalError::SocketFailure)?;
                }
                Message::Close(_) => return Err(SignalError::RoomClosed),
                Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }

    pub async fn close(mut self) -> Result<(), SignalError> {
        timeout(Duration::from_secs(2), self.socket.close(None))
            .await
            .map_err(|_| SignalError::SocketFailure)?
            .map_err(|_| SignalError::SocketFailure)
    }

    /// Drive the client as an actor so WebRTC can send candidates while it
    /// receives the other peer's offer, answer, and candidates.
    pub async fn run(
        self,
        mut outgoing: mpsc::Receiver<SignalMessage>,
        incoming: mpsc::Sender<Result<SignalEvent, SignalError>>,
    ) {
        let Self {
            socket,
            invite,
            relay_auth_key,
            peer_id: self_peer,
            server_nonce,
            client_nonce,
            mut next_control_sequence,
            mut remote_peer,
            mut remote_peer_address,
            mut seen_nonces,
        } = self;
        let (mut sink, mut source) = socket.split();
        let mut pending_outgoing = VecDeque::new();
        let mut last_server_activity = Instant::now();
        let mut heartbeat_watchdog = interval(HEARTBEAT_INTERVAL);
        heartbeat_watchdog.set_missed_tick_behavior(MissedTickBehavior::Skip);
        heartbeat_watchdog.tick().await;
        loop {
            tokio::select! {
                _ = heartbeat_watchdog.tick() => {
                    if last_server_activity.elapsed() >= HEARTBEAT_TIMEOUT {
                        let _ = incoming.try_send(Err(SignalError::SocketFailure));
                        break;
                    }
                }
                message = source.next() => {
                    let message = match message {
                        Some(Ok(message)) => {
                            last_server_activity = Instant::now();
                            message
                        },
                        Some(Err(_)) => {
                            let _ = deliver_client_event(&incoming, Err(SignalError::SocketFailure)).await;
                            break;
                        }
                        None => {
                            let _ = deliver_client_event(&incoming, Err(SignalError::RoomClosed)).await;
                            break;
                        }
                    };
                    let event = match message {
                        Message::Text(text) => match parse_frame(text.as_str()) {
                            Ok(SignalFrame::PeerJoined { peer_id, peer_address, sequence, proof }) => {
                                let peer = PeerId(peer_id);
                                let verified_address = parse_peer_address(&peer_address).and_then(|address| {
                                    verify_peer_control(
                                        &relay_auth_key[..],
                                        &server_nonce,
                                        &client_nonce,
                                        self_peer,
                                        &mut next_control_sequence,
                                        peer,
                                        Some(address),
                                        sequence,
                                        PeerControl::Joined,
                                        &proof,
                                    )?;
                                    Ok(address)
                                });
                                match verified_address {
                                    Err(error) => Some(Err(error)),
                                    Ok(_) if remote_peer.is_some() => Some(Err(SignalError::ProtocolFailure)),
                                    Ok(address) => {
                                        remote_peer = Some(peer);
                                        remote_peer_address = Some(address);
                                        let mut flush_error = None;
                                        while let Some(signal) = pending_outgoing.pop_front() {
                                            let packet = match encode_signal(&invite, self_peer, peer, &signal) {
                                                Ok(packet) => packet,
                                                Err(error) => { flush_error = Some(error); break; }
                                            };
                                            let sent = timeout(Duration::from_secs(2), sink.send(Message::Binary(packet.into()))).await;
                                            if !matches!(sent, Ok(Ok(()))) {
                                                flush_error = Some(SignalError::SocketFailure);
                                                break;
                                            }
                                        }
                                        match flush_error {
                                            Some(error) => Some(Err(error)),
                                            None => Some(Ok(SignalEvent::PeerJoined { peer, address })),
                                        }
                                    }
                                }
                            }
                            Ok(SignalFrame::PeerLeft { peer_id, sequence, proof }) => {
                                let peer = PeerId(peer_id);
                                match verify_peer_control(
                                    &relay_auth_key[..],
                                    &server_nonce,
                                    &client_nonce,
                                    self_peer,
                                    &mut next_control_sequence,
                                    peer,
                                    None,
                                    sequence,
                                    PeerControl::Left,
                                    &proof,
                                ) {
                                    Err(error) => Some(Err(error)),
                                    Ok(()) if remote_peer != Some(peer) => Some(Err(SignalError::ProtocolFailure)),
                                    Ok(()) => {
                                        remote_peer = None;
                                        remote_peer_address = None;
                                        Some(Ok(SignalEvent::PeerLeft(peer)))
                                    }
                                }
                            }
                            Ok(SignalFrame::Rejected { .. }) | Err(_) => Some(Err(SignalError::ProtocolFailure)),
                            _ => Some(Err(SignalError::ProtocolFailure)),
                        },
                        Message::Binary(packet) => match decode_signal(&invite, self_peer, &packet) {
                            Ok((from, signal, nonce))
                                if remote_peer == Some(from)
                                    && remote_peer_address.is_some_and(|address| signal_targets_peer(&signal, address))
                                    && seen_nonces.insert(nonce) =>
                            {
                                if seen_nonces.len() > MAX_SEEN_NONCES {
                                    Some(Err(SignalError::ProtocolFailure))
                                } else {
                                    Some(Ok(SignalEvent::Message { from, signal }))
                                }
                            }
                            Ok(_) => Some(Err(SignalError::ProtocolFailure)),
                            Err(error) => Some(Err(error)),
                        },
                        Message::Ping(data) => {
                            let sent = timeout(Duration::from_secs(2), sink.send(Message::Pong(data))).await;
                            if !matches!(sent, Ok(Ok(()))) {
                                Some(Err(SignalError::SocketFailure))
                            } else {
                                None
                            }
                        }
                        Message::Close(_) => Some(Err(SignalError::RoomClosed)),
                        Message::Pong(_) | Message::Frame(_) => None,
                    };
                    if let Some(event) = event {
                        let close = event.is_err();
                        if !deliver_client_event(&incoming, event).await || close { break; }
                    }
                }
                signal = outgoing.recv() => match signal {
                    Some(signal) => {
                        let Some(remote) = remote_peer else {
                            if pending_outgoing.len() >= 128 {
                                let _ = deliver_client_event(&incoming, Err(SignalError::PeerUnavailable)).await;
                                break;
                            }
                            pending_outgoing.push_back(signal);
                            continue;
                        };
                        let packet = match encode_signal(&invite, self_peer, remote, &signal) {
                            Ok(packet) => packet,
                            Err(error) => {
                                if !deliver_client_event(&incoming, Err(error)).await { break; }
                                continue;
                            }
                        };
                        let result = timeout(Duration::from_secs(2), sink.send(Message::Binary(packet.into()))).await;
                        if !matches!(result, Ok(Ok(()))) {
                            let _ = deliver_client_event(&incoming, Err(SignalError::SocketFailure)).await;
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
        let _ = timeout(Duration::from_secs(2), sink.close()).await;
    }
}

async fn deliver_client_event(
    incoming: &mpsc::Sender<Result<SignalEvent, SignalError>>,
    event: Result<SignalEvent, SignalError>,
) -> bool {
    matches!(
        timeout(Duration::from_secs(2), incoming.send(event)).await,
        Ok(Ok(()))
    )
}

fn verify_peer_control(
    relay_auth_key: &[u8],
    server_nonce: &[u8; 32],
    client_nonce: &[u8; 32],
    recipient: PeerId,
    next_sequence: &mut u64,
    peer: PeerId,
    peer_address: Option<IpAddr>,
    sequence: u64,
    event: PeerControl,
    proof: &str,
) -> Result<(), SignalError> {
    if peer.0 == 0 || peer == recipient || sequence != *next_sequence {
        return Err(SignalError::ProtocolFailure);
    }
    let supplied = decode_hex::<32>(proof).ok_or(SignalError::ProtocolFailure)?;
    let verifier = control_mac(relay_auth_key, server_nonce, client_nonce, recipient, peer, peer_address, sequence, event)?;
    verifier.verify_slice(&supplied).map_err(|_| SignalError::ProtocolFailure)?;
    *next_sequence = sequence.checked_add(1).ok_or(SignalError::ProtocolFailure)?;
    Ok(())
}

async fn handle_connection(
    stream: TcpStream,
    remote_ip: IpAddr,
    state: Arc<Mutex<RoomState>>,
    relay_auth_key: Arc<RelayAuthKey>,
    _permit: tokio::sync::OwnedSemaphorePermit,
) {
    let config = websocket_config();
    let Ok(Ok(mut socket)) = timeout(
        Duration::from_secs(10),
        accept_async_with_config(stream, Some(config)),
    ).await else { return; };
    let mut server_nonce = [0; 32];
    if getrandom::fill(&mut server_nonce).is_err() {
        let _ = send_frame(&mut socket, &SignalFrame::Rejected { reason: "random".into() }).await;
        return;
    }
    if send_frame(&mut socket, &SignalFrame::Challenge { nonce: encode_hex(&server_nonce) }).await.is_err() {
        return;
    }
    let request = receive_frame(&mut socket).await;
    let Ok(SignalFrame::Join { client_nonce, proof }) = request else {
        let _ = send_frame(&mut socket, &SignalFrame::Rejected { reason: "handshake".into() }).await;
        return;
    };
    let Some(client_nonce) = decode_hex::<32>(&client_nonce) else {
        let _ = send_frame(&mut socket, &SignalFrame::Rejected { reason: "invite".into() }).await;
        return;
    };
    let Some(proof) = decode_hex::<32>(&proof) else {
        let _ = send_frame(&mut socket, &SignalFrame::Rejected { reason: "invite".into() }).await;
        return;
    };
    let Ok(mut verifier) = <HmacSha256 as Mac>::new_from_slice(&relay_auth_key[..]) else { return; };
    verifier.update(PROTOCOL_CONTEXT);
    verifier.update(b"client");
    verifier.update(&server_nonce);
    verifier.update(&client_nonce);
    if verifier.verify_slice(&proof).is_err() {
        let _ = send_frame(&mut socket, &SignalFrame::Rejected { reason: "invite".into() }).await;
        return;
    }

    let (peer_id, old_peer, receiver, proof) = {
        let mut state = state.lock().await;
        if state.peers.len() >= PEER_LIMIT {
            drop(state);
            let _ = send_frame(&mut socket, &SignalFrame::Rejected { reason: "full".into() }).await;
            return;
        }
        let peer_id = PeerId(state.next_peer_id);
        let Some(next_id) = state.next_peer_id.checked_add(1) else { return; };
        state.next_peer_id = next_id;
        let (sender, receiver) = mpsc::channel(16);
        let old_peer = state.peers.keys().next().copied();
        state.peers.insert(peer_id, PeerSession {
            sender,
            remote_ip,
            server_nonce,
            client_nonce,
            next_control_sequence: 0,
        });
        let proof = match make_proof(&relay_auth_key[..], b"server", &server_nonce, &client_nonce, peer_id.0) {
            Ok(proof) => proof,
            Err(_) => {
                state.peers.remove(&peer_id);
                return;
            }
        };
        (peer_id, old_peer, receiver, proof)
    };

    if send_frame(&mut socket, &SignalFrame::Joined { peer_id: peer_id.0, server_proof: encode_hex(&proof) }).await.is_err() {
        remove_peer(&state, &relay_auth_key[..], peer_id, false).await;
        return;
    }
    if let Some(old_peer) = old_peer {
        let (old_notified, new_notified) = {
            let mut state = state.lock().await;
            let old_notified = send_peer_control_locked(
                &mut state,
                &relay_auth_key[..],
                old_peer,
                PeerControl::Joined,
                peer_id,
            ).is_ok();
            let new_notified = old_notified
                && send_peer_control_locked(
                    &mut state,
                    &relay_auth_key[..],
                    peer_id,
                    PeerControl::Joined,
                    old_peer,
                ).is_ok();
            (old_notified, new_notified)
        };
        if !old_notified {
            remove_peer(&state, &relay_auth_key[..], peer_id, false).await;
            return;
        }
        if !new_notified {
            remove_peer(&state, &relay_auth_key[..], peer_id, true).await;
            return;
        }
    }

    let (mut sink, mut source) = socket.split();
    let mut outgoing = receiver;
    let mut heartbeat = interval(HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.tick().await;
    let mut last_pong = Instant::now();
    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                if last_pong.elapsed() >= HEARTBEAT_TIMEOUT {
                    break;
                }
                let sent = timeout(
                    Duration::from_secs(2),
                    sink.send(Message::Ping(Vec::new().into())),
                ).await;
                if !matches!(sent, Ok(Ok(()))) {
                    break;
                }
            }
            incoming = source.next() => match incoming {
                Some(Ok(Message::Binary(packet))) => {
                    if packet.len() < PACKET_HEADER + 16 || packet.len() > MAX_PACKET_BYTES || &packet[..4] != PACKET_MAGIC {
                        break;
                    }
                    let Ok(from_bytes) = <[u8; 8]>::try_from(&packet[4..12]) else { break; };
                    let Ok(to_bytes) = <[u8; 8]>::try_from(&packet[12..20]) else { break; };
                    let from = PeerId(u64::from_be_bytes(from_bytes));
                    let to = PeerId(u64::from_be_bytes(to_bytes));
                    if from != peer_id || to == peer_id {
                        break;
                    }
                    let recipient = state.lock().await.peers.get(&to).map(|peer| peer.sender.clone());
                    let Some(recipient) = recipient else {
                        break;
                    };
                    let delivery = timeout(Duration::from_secs(2), recipient.send(Message::Binary(packet))).await;
                    if !matches!(delivery, Ok(Ok(()))) {
                        break;
                    }
                }
                Some(Ok(Message::Ping(data))) => {
                    let sent = timeout(Duration::from_secs(2), sink.send(Message::Pong(data))).await;
                    if !matches!(sent, Ok(Ok(()))) { break; }
                }
                Some(Ok(Message::Pong(_))) => {
                    last_pong = Instant::now();
                }
                Some(Ok(Message::Close(frame))) => {
                    let _ = timeout(Duration::from_secs(2), sink.send(Message::Close(frame))).await;
                    break;
                }
                Some(Ok(_)) => break,
                Some(Err(_)) | None => break,
            },
            message = outgoing.recv() => match message {
                Some(message) => {
                    let close = matches!(message, Message::Close(_));
                    let sent = timeout(Duration::from_secs(2), sink.send(message)).await;
                    if !matches!(sent, Ok(Ok(()))) || close { break; }
                }
                None => break,
            }
        }
    }
    remove_peer(&state, &relay_auth_key[..], peer_id, true).await;
}

async fn remove_peer(
    state: &Arc<Mutex<RoomState>>,
    relay_auth_key: &[u8],
    peer_id: PeerId,
    announce_left: bool,
) {
    let mut state = state.lock().await;
    if state.peers.remove(&peer_id).is_some() && announce_left {
        let remaining: Vec<_> = state.peers.keys().copied().collect();
        for recipient in remaining {
            let _ = send_peer_control_locked(
                &mut state,
                relay_auth_key,
                recipient,
                PeerControl::Left,
                peer_id,
            );
        }
    }
}

fn send_peer_control_locked(
    state: &mut RoomState,
    relay_auth_key: &[u8],
    recipient: PeerId,
    event: PeerControl,
    peer: PeerId,
) -> Result<(), SignalError> {
    let peer_address = if matches!(event, PeerControl::Joined) {
        Some(state.peers.get(&peer).ok_or(SignalError::PeerUnavailable)?.remote_ip)
    } else {
        None
    };
    let session = state.peers.get_mut(&recipient).ok_or(SignalError::PeerUnavailable)?;
    let sequence = session.next_control_sequence;
    let next_sequence = sequence.checked_add(1).ok_or(SignalError::ProtocolFailure)?;
    let proof = make_control_proof(
        relay_auth_key,
        &session.server_nonce,
        &session.client_nonce,
        recipient,
        peer,
        peer_address,
        sequence,
        event,
    )?;
    let frame = match event {
        PeerControl::Joined => SignalFrame::PeerJoined {
            peer_id: peer.0,
            peer_address: peer_address.ok_or(SignalError::ProtocolFailure)?.to_string(),
            sequence,
            proof: encode_hex(&proof),
        },
        PeerControl::Left => SignalFrame::PeerLeft { peer_id: peer.0, sequence, proof: encode_hex(&proof) },
    };
    let text = serde_json::to_string(&frame).map_err(|_| SignalError::ProtocolFailure)?;
    session.sender.try_send(Message::Text(text.into())).map_err(|_| SignalError::SocketFailure)?;
    session.next_control_sequence = next_sequence;
    Ok(())
}

async fn send_frame<S>(socket: &mut WebSocketStream<S>, frame: &SignalFrame) -> Result<(), SignalError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let text = serde_json::to_string(frame).map_err(|_| SignalError::ProtocolFailure)?;
    timeout(Duration::from_secs(2), socket.send(Message::Text(text.into())))
        .await
        .map_err(|_| SignalError::SocketFailure)?
        .map_err(|_| SignalError::SocketFailure)
}

async fn receive_frame<S>(socket: &mut WebSocketStream<S>) -> Result<SignalFrame, SignalError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let message = timeout(Duration::from_secs(10), socket.next()).await
        .map_err(|_| SignalError::SocketFailure)?
        .ok_or(SignalError::RoomClosed)?
        .map_err(|_| SignalError::SocketFailure)?;
    match message {
        Message::Text(text) => parse_frame(text.as_str()),
        _ => Err(SignalError::ProtocolFailure),
    }
}

fn parse_frame(value: &str) -> Result<SignalFrame, SignalError> {
    serde_json::from_str(value).map_err(|_| SignalError::ProtocolFailure)
}

fn websocket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8 * 1024)
        .max_message_size(Some(MAX_PACKET_BYTES))
        .max_frame_size(Some(MAX_PACKET_BYTES))
        .max_write_buffer_size(512 * 1024)
}

fn make_proof(
    key: &[u8],
    role: &[u8],
    server_nonce: &[u8; 32],
    client_nonce: &[u8; 32],
    peer_id: u64,
) -> Result<[u8; 32], SignalError> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).map_err(|_| SignalError::AuthenticationFailed)?;
    mac.update(PROTOCOL_CONTEXT);
    mac.update(role);
    mac.update(server_nonce);
    mac.update(client_nonce);
    if peer_id != 0 {
        mac.update(&peer_id.to_be_bytes());
    }
    let digest = mac.finalize().into_bytes();
    let mut proof = [0; 32];
    proof.copy_from_slice(&digest);
    Ok(proof)
}

fn control_mac(
    relay_auth_key: &[u8],
    server_nonce: &[u8; 32],
    client_nonce: &[u8; 32],
    recipient: PeerId,
    peer: PeerId,
    peer_address: Option<IpAddr>,
    sequence: u64,
    event: PeerControl,
) -> Result<HmacSha256, SignalError> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(relay_auth_key).map_err(|_| SignalError::ProtocolFailure)?;
    mac.update(PROTOCOL_CONTEXT);
    mac.update(b"server-control");
    mac.update(event.label());
    mac.update(server_nonce);
    mac.update(client_nonce);
    mac.update(&recipient.0.to_be_bytes());
    mac.update(&peer.0.to_be_bytes());
    match peer_address {
        Some(IpAddr::V4(address)) => {
            mac.update(&[4]);
            mac.update(&address.octets());
        }
        Some(IpAddr::V6(address)) => {
            mac.update(&[6]);
            mac.update(&address.octets());
        }
        None => mac.update(&[0]),
    }
    mac.update(&sequence.to_be_bytes());
    Ok(mac)
}

fn make_control_proof(
    relay_auth_key: &[u8],
    server_nonce: &[u8; 32],
    client_nonce: &[u8; 32],
    recipient: PeerId,
    peer: PeerId,
    peer_address: Option<IpAddr>,
    sequence: u64,
    event: PeerControl,
) -> Result<[u8; 32], SignalError> {
    let digest = control_mac(
        relay_auth_key,
        server_nonce,
        client_nonce,
        recipient,
        peer,
        peer_address,
        sequence,
        event,
    )?
    .finalize()
    .into_bytes();
    let mut proof = [0; 32];
    proof.copy_from_slice(&digest);
    Ok(proof)
}

fn encode_signal(invite: &InviteCode, from: PeerId, to: PeerId, signal: &SignalMessage) -> Result<Vec<u8>, SignalError> {
    signal.validate()?;
    let plaintext = serde_json::to_vec(signal).map_err(|_| SignalError::InvalidSignal)?;
    if plaintext.len() > MAX_SIGNAL_BYTES {
        return Err(SignalError::InvalidSignal);
    }
    let mut packet = Vec::with_capacity(PACKET_HEADER + plaintext.len() + 16);
    packet.extend_from_slice(PACKET_MAGIC);
    packet.extend_from_slice(&from.0.to_be_bytes());
    packet.extend_from_slice(&to.0.to_be_bytes());
    let mut nonce_bytes = [0; 12];
    getrandom::fill(&mut nonce_bytes).map_err(|_| SignalError::RandomUnavailable)?;
    packet.extend_from_slice(&nonce_bytes);

    let mut key = derive_signal_key(invite)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| SignalError::ProtocolFailure)?;
    key.zeroize();
    let aad = packet[..20].to_vec();
    let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: &plaintext, aad: &aad })
        .map_err(|_| SignalError::ProtocolFailure)?;
    packet.extend_from_slice(&ciphertext);
    if packet.len() > MAX_PACKET_BYTES {
        return Err(SignalError::InvalidSignal);
    }
    Ok(packet)
}

fn decode_signal(
    invite: &InviteCode,
    recipient: PeerId,
    packet: &[u8],
) -> Result<(PeerId, SignalMessage, [u8; 12]), SignalError> {
    if packet.len() < PACKET_HEADER + 16 || packet.len() > MAX_PACKET_BYTES || &packet[..4] != PACKET_MAGIC {
        return Err(SignalError::ProtocolFailure);
    }
    let from = PeerId(u64::from_be_bytes(packet[4..12].try_into().map_err(|_| SignalError::ProtocolFailure)?));
    let to = PeerId(u64::from_be_bytes(packet[12..20].try_into().map_err(|_| SignalError::ProtocolFailure)?));
    if from == recipient || to != recipient {
        return Err(SignalError::ProtocolFailure);
    }
    let nonce: [u8; 12] = packet[20..32].try_into().map_err(|_| SignalError::ProtocolFailure)?;
    let mut key = derive_signal_key(invite)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| SignalError::ProtocolFailure)?;
    key.zeroize();
    let plaintext = cipher.decrypt(
        Nonce::from_slice(&nonce),
        Payload { msg: &packet[PACKET_HEADER..], aad: &packet[..20] },
    ).map_err(|_| SignalError::AuthenticationFailed)?;
    if plaintext.len() > MAX_SIGNAL_BYTES {
        return Err(SignalError::InvalidSignal);
    }
    let signal: SignalMessage = serde_json::from_slice(&plaintext).map_err(|_| SignalError::InvalidSignal)?;
    signal.validate()?;
    Ok((from, signal, nonce))
}

fn derive_signal_key(invite: &InviteCode) -> Result<Zeroizing<[u8; 32]>, SignalError> {
    let hkdf = Hkdf::<Sha256>::new(Some(PROTOCOL_CONTEXT), &invite.0);
    let mut key = Zeroizing::new([0; 32]);
    hkdf.expand(SIGNAL_ENCRYPTION_KEY_INFO, key.as_mut()).map_err(|_| SignalError::ProtocolFailure)?;
    Ok(key)
}

fn derive_relay_auth_key(invite: &InviteCode) -> Result<RelayAuthKey, SignalError> {
    let hkdf = Hkdf::<Sha256>::new(Some(PROTOCOL_CONTEXT), &invite.0);
    let mut key = Zeroizing::new([0; 32]);
    hkdf.expand(RELAY_AUTH_KEY_INFO, key.as_mut()).map_err(|_| SignalError::ProtocolFailure)?;
    Ok(key)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn decode_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != N * 2 || !value.is_ascii() {
        return None;
    }
    let mut output = [0; N];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        output[index] = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Some(output)
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}
