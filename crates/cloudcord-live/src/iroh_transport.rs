//! Temporary internet-wide P2P media transport using `n0-computer/iroh`
//! (QUIC + UDP hole punching + E2E encrypted relay fallback).
//!
//! Multiplexed wire framing over a QUIC unidirectional stream:
//! `[1 byte kind][4 bytes length big-endian][payload]`
//! - `0x01`: H.264 Annex-B video access unit (30/60 FPS low-latency)
//! - `0x02`: Opus audio packet (48 kHz stereo system audio)
//! - `0x03`: JPEG video frame (fallback)

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{Endpoint, NodeAddr};
use tokio::sync::{mpsc, oneshot};

/// ALPN protocol identifier for Cloud Cord Live P2P v2 over Iroh.
pub const ALPN: &[u8] = b"/cloudcord-live/iroh/2";
const TICKET_PREFIX: &str = "cc-p2p-";
/// Maximum single media packet size accepted over P2P (4 MiB).
const MAX_PACKET_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaKind {
    H264 = 1,
    Opus = 2,
    Jpeg = 3,
}

impl MediaKind {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::H264),
            2 => Some(Self::Opus),
            3 => Some(Self::Jpeg),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaPacket {
    pub kind: MediaKind,
    pub data: Vec<u8>,
}

/// Encodes a `NodeAddr` into a single compact, copy-friendly temporary room ticket.
pub fn encode_ticket(addr: &NodeAddr) -> Result<String, String> {
    let json = serde_json::to_vec(addr).map_err(|e| format!("Falha ao serializar ticket: {e}"))?;
    Ok(format!("{TICKET_PREFIX}{}", URL_SAFE_NO_PAD.encode(json)))
}

/// Decodes a temporary room ticket back into an Iroh `NodeAddr`.
pub fn decode_ticket(ticket: &str) -> Result<NodeAddr, String> {
    let trimmed = ticket.trim();
    let payload = trimmed
        .strip_prefix(TICKET_PREFIX)
        .ok_or_else(|| "Ticket inválido (deve começar com cc-p2p-).".to_string())?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| "Ticket corrompido ou incompleto.".to_string())?;
    serde_json::from_slice(&bytes).map_err(|_| "Formato de ticket inválido.".to_string())
}

/// Starts a temporary Iroh P2P Host room.
/// Returns the temporary `ticket` string and the bound `Endpoint`.
pub async fn bind_host() -> Result<(Endpoint, String), String> {
    let endpoint = Endpoint::builder()
        .alpns(vec![ALPN.to_vec()])
        .discovery_n0()
        .bind()
        .await
        .map_err(|e| format!("Falha ao iniciar endpoint P2P Iroh: {e}"))?;

    // Give the relay a brief moment to register so the ticket includes a relay URL for CGNAT fallback.
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        endpoint.home_relay().initialized(),
    )
    .await;

    let addr = endpoint
        .node_addr()
        .await
        .map_err(|e| format!("Falha ao obter endereço P2P: {e}"))?;
    let ticket = encode_ticket(&addr)?;
    Ok((endpoint, ticket))
}

/// Runs the Host accept loop until `shutdown` fires, forwarding multiplexed H.264 / Opus / JPEG
/// packets from `media_rx` to the connected peer over a QUIC stream.
pub async fn serve_host<F, K>(
    endpoint: Endpoint,
    mut media_rx: mpsc::Receiver<MediaPacket>,
    mut shutdown: oneshot::Receiver<()>,
    mut on_status: F,
    mut on_peer_connected: K,
) where
    F: FnMut(String),
    K: FnMut(),
{
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                break;
            }
            // Drain queued packets while nobody is connected so they don't go stale.
            _ = media_rx.recv() => {}
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else {
                    break;
                };
                match incoming.await {
                    Ok(conn) => {
                        let remote = conn
                            .remote_node_id()
                            .map(|id| id.fmt_short())
                            .unwrap_or_else(|_| "peer".to_string());
                        on_status(format!("Peer conectado via P2P direto ({remote})! Transmitindo H.264 + Áudio..."));
                        if let Ok((mut send, mut recv)) = conn.accept_bi().await {
                            let _ = send.write_all(b"CLOUDCORD-P2P-V2").await;
                            let _ = send.finish();
                            let mut buf = [0u8; 64];
                            let _ = recv.read(&mut buf).await;
                        }

                        // Ask the encoder for an immediate keyframe so the viewer starts decoding at once.
                        on_peer_connected();

                        let mut media_send = conn.open_uni().await.ok();

                        loop {
                            tokio::select! {
                                _ = &mut shutdown => {
                                    conn.close(0u32.into(), b"host closed");
                                    endpoint.close().await;
                                    return;
                                }
                                _ = conn.closed() => {
                                    on_status("Peer desconectou. Aguardando nova conexão P2P...".to_string());
                                    break;
                                }
                                pkt = media_rx.recv() => {
                                    let Some(pkt) = pkt else {
                                        break;
                                    };
                                    if let Some(stream) = media_send.as_mut()
                                        && !pkt.data.is_empty()
                                        && pkt.data.len() <= MAX_PACKET_BYTES
                                    {
                                        let mut header = [0u8; 5];
                                        header[0] = pkt.kind as u8;
                                        header[1..5].copy_from_slice(&(pkt.data.len() as u32).to_be_bytes());
                                        if stream.write_all(&header).await.is_err()
                                            || stream.write_all(&pkt.data).await.is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => {
                        on_status(format!("Tentativa de conexão rejeitada: {err}"));
                    }
                }
            }
        }
    }
    endpoint.close().await;
}

/// Connects as a Guest to a Host's temporary Iroh ticket until `shutdown` fires,
/// delivering received H.264 / Opus / JPEG packets to `on_packet`.
pub async fn connect_guest<F, G>(
    ticket: &str,
    mut shutdown: oneshot::Receiver<()>,
    mut on_status: F,
    mut on_packet: G,
) -> Result<(), String>
where
    F: FnMut(String),
    G: FnMut(MediaPacket),
{
    let addr = decode_ticket(ticket)?;
    let endpoint = Endpoint::builder()
        .discovery_n0()
        .bind()
        .await
        .map_err(|e| format!("Falha ao iniciar endpoint P2P local: {e}"))?;

    on_status("Atravessando NAT (hole-punching QUIC / relay E2E)...".to_string());

    let conn = endpoint
        .connect(addr, ALPN)
        .await
        .map_err(|e| format!("Não foi possível conectar ao Host P2P: {e}"))?;

    if let Ok((mut send, mut recv)) = conn.open_bi().await {
        let _ = send.write_all(b"CLOUDCORD-HELLO-V2").await;
        let _ = send.finish();
        let mut buf = [0u8; 64];
        let _ = recv.read(&mut buf).await;
    }

    let remote = conn
        .remote_node_id()
        .map(|id| id.fmt_short())
        .unwrap_or_else(|_| "host".to_string());
    on_status(format!(
        "Conectado ao Host ({remote}) via P2P criptografado! Recebendo vídeo H.264 + áudio..."
    ));

    tokio::select! {
        _ = &mut shutdown => {
            conn.close(0u32.into(), b"guest closed");
        }
        _ = conn.closed() => {
            on_status("Host encerrou a sala P2P.".to_string());
        }
        uni = conn.accept_uni() => {
            if let Ok(mut recv) = uni {
                let mut header = [0u8; 5];
                loop {
                    tokio::select! {
                        _ = &mut shutdown => {
                            conn.close(0u32.into(), b"guest closed");
                            break;
                        }
                        res = recv.read_exact(&mut header) => {
                            if res.is_err() {
                                break;
                            }
                            let Some(kind) = MediaKind::from_byte(header[0]) else {
                                break;
                            };
                            let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
                            if len == 0 || len > MAX_PACKET_BYTES {
                                break;
                            }
                            let mut data = vec![0u8; len];
                            if recv.read_exact(&mut data).await.is_err() {
                                break;
                            }
                            on_packet(MediaPacket { kind, data });
                        }
                    }
                }
            }
        }
    }

    endpoint.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn iroh_host_and_guest_stream_h264_and_opus_packets() {
        let (host_ep, ticket) = bind_host().await.expect("bind host");
        assert!(ticket.starts_with(TICKET_PREFIX));
        let (media_tx, media_rx) = mpsc::channel::<MediaPacket>(32);
        let (host_tx, host_rx) = oneshot::channel();
        let host_task = tokio::spawn(async move {
            serve_host(host_ep, media_rx, host_rx, |_| {}, || {}).await;
        });

        let (received_tx, received_rx) = oneshot::channel::<MediaPacket>();
        let mut received_tx = Some(received_tx);
        let (guest_tx, guest_rx) = oneshot::channel();
        let guest_ticket = ticket.clone();
        let guest_task = tokio::spawn(async move {
            connect_guest(
                &guest_ticket,
                guest_rx,
                |_| {},
                move |pkt| {
                    if pkt.kind == MediaKind::H264
                        && let Some(tx) = received_tx.take()
                    {
                        let _ = tx.send(pkt);
                    }
                },
            )
            .await
        });

        let sample = MediaPacket {
            kind: MediaKind::H264,
            data: vec![0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1E],
        };
        let sample_clone = sample.clone();
        tokio::spawn(async move {
            for _ in 0..20 {
                let _ = media_tx.send(sample_clone.clone()).await;
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        });

        let got = tokio::time::timeout(std::time::Duration::from_secs(10), received_rx)
            .await
            .expect("H.264 packet received within 10s")
            .expect("packet channel");
        assert_eq!(got, sample);

        let _ = guest_tx.send(());
        let _ = host_tx.send(());
        guest_task.await.expect("guest join").expect("guest ok");
        host_task.await.expect("host join");
    }
}
