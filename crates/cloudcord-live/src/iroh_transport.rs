//! Temporary internet-wide P2P transport using `n0-computer/iroh` (QUIC + UDP hole punching + E2E encrypted relay fallback).
//! Supports live screen-frame streaming over QUIC unidirectional streams with zero VPN and zero port forwarding.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{Endpoint, NodeAddr};
use std::sync::Arc;
use tokio::sync::{oneshot, watch};

/// ALPN protocol identifier for Cloud Cord Live P2P over Iroh.
pub const ALPN: &[u8] = b"/cloudcord-live/iroh/1";
const TICKET_PREFIX: &str = "cc-p2p-";
/// Maximum single compressed JPEG frame size accepted over P2P (4 MiB).
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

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

/// Runs the Host accept loop until `shutdown` fires, forwarding screen frames from `frames_rx`
/// to the connected peer over a QUIC stream.
pub async fn serve_host<F>(
    endpoint: Endpoint,
    mut frames_rx: watch::Receiver<Option<Arc<Vec<u8>>>>,
    mut shutdown: oneshot::Receiver<()>,
    mut on_status: F,
) where
    F: FnMut(String),
{
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                break;
            }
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
                        on_status(format!("Peer conectado via P2P direto ({remote})! Pronto para transmitir tela."));
                        if let Ok((mut send, mut recv)) = conn.accept_bi().await {
                            let _ = send.write_all(b"CLOUDCORD-P2P-OK").await;
                            let _ = send.finish();
                            let mut buf = [0u8; 64];
                            let _ = recv.read(&mut buf).await;
                        }

                        // Open a unidirectional QUIC stream for pushing live JPEG screen frames.
                        let mut video_send = conn.open_uni().await.ok();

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
                                changed = frames_rx.changed() => {
                                    if changed.is_err() {
                                        break;
                                    }
                                    let frame = frames_rx.borrow().clone();
                                    if let (Some(bytes), Some(stream)) = (frame, video_send.as_mut())
                                        && !bytes.is_empty()
                                        && bytes.len() <= MAX_FRAME_BYTES
                                    {
                                        let len = (bytes.len() as u32).to_be_bytes();
                                        if stream.write_all(&len).await.is_err()
                                            || stream.write_all(&bytes).await.is_err()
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
/// delivering received JPEG screen frames to `on_frame`.
pub async fn connect_guest<F, G>(
    ticket: &str,
    mut shutdown: oneshot::Receiver<()>,
    mut on_status: F,
    mut on_frame: G,
) -> Result<(), String>
where
    F: FnMut(String),
    G: FnMut(Vec<u8>),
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
        let _ = send.write_all(b"CLOUDCORD-HELLO").await;
        let _ = send.finish();
        let mut buf = [0u8; 64];
        let _ = recv.read(&mut buf).await;
    }

    let remote = conn
        .remote_node_id()
        .map(|id| id.fmt_short())
        .unwrap_or_else(|_| "host".to_string());
    on_status(format!(
        "Conectado ao Host ({remote}) via P2P criptografado! Aguardando transmissão de tela..."
    ));

    // Accept the Host's unidirectional video stream and read length-prefixed JPEG frames.
    tokio::select! {
        _ = &mut shutdown => {
            conn.close(0u32.into(), b"guest closed");
        }
        _ = conn.closed() => {
            on_status("Host encerrou a sala P2P.".to_string());
        }
        uni = conn.accept_uni() => {
            if let Ok(mut recv) = uni {
                let mut len_buf = [0u8; 4];
                loop {
                    tokio::select! {
                        _ = &mut shutdown => {
                            conn.close(0u32.into(), b"guest closed");
                            break;
                        }
                        res = recv.read_exact(&mut len_buf) => {
                            if res.is_err() {
                                break;
                            }
                            let len = u32::from_be_bytes(len_buf) as usize;
                            if len == 0 || len > MAX_FRAME_BYTES {
                                break;
                            }
                            let mut frame = vec![0u8; len];
                            if recv.read_exact(&mut frame).await.is_err() {
                                break;
                            }
                            on_frame(frame);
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
    async fn iroh_host_and_guest_connect_with_temporary_ticket() {
        let (host_ep, ticket) = bind_host().await.expect("bind host");
        assert!(ticket.starts_with(TICKET_PREFIX));
        let (frames_tx, frames_rx) = watch::channel::<Option<Arc<Vec<u8>>>>(None);
        let (host_tx, host_rx) = oneshot::channel();
        let host_task = tokio::spawn(async move {
            serve_host(host_ep, frames_rx, host_rx, |_| {}).await;
        });

        let (received_tx, received_rx) = oneshot::channel::<Vec<u8>>();
        let mut received_tx = Some(received_tx);
        let (guest_tx, guest_rx) = oneshot::channel();
        let guest_ticket = ticket.clone();
        let guest_task = tokio::spawn(async move {
            connect_guest(
                &guest_ticket,
                guest_rx,
                |_| {},
                move |frame| {
                    if let Some(tx) = received_tx.take() {
                        let _ = tx.send(frame);
                    }
                },
            )
            .await
        });

        // Push a synthetic JPEG payload once connected.
        let sample = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0xFF, 0xD9];
        let sample_clone = sample.clone();
        tokio::spawn(async move {
            for _ in 0..20 {
                let _ = frames_tx.send(Some(Arc::new(sample_clone.clone())));
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        });

        let got = tokio::time::timeout(std::time::Duration::from_secs(10), received_rx)
            .await
            .expect("frame received within 10s")
            .expect("frame channel");
        assert_eq!(got, sample);

        let _ = guest_tx.send(());
        let _ = host_tx.send(());
        guest_task.await.expect("guest join").expect("guest ok");
        host_task.await.expect("host join");
    }
}
