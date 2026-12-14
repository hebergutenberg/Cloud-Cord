//! Temporary internet-wide P2P transport using `n0-computer/iroh` (QUIC + UDP hole punching + E2E encrypted relay fallback).
//! No VPN, no router port-forwarding, and no static IP required: each room generates a single temporary ticket.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{Endpoint, NodeAddr};
use tokio::sync::oneshot;

/// ALPN protocol identifier for Cloud Cord Live P2P over Iroh.
pub const ALPN: &[u8] = b"/cloudcord-live/iroh/1";
const TICKET_PREFIX: &str = "cc-p2p-";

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
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), endpoint.home_relay().initialized()).await;

    let addr = endpoint
        .node_addr()
        .await
        .map_err(|e| format!("Falha ao obter endereço P2P: {e}"))?;
    let ticket = encode_ticket(&addr)?;
    Ok((endpoint, ticket))
}

/// Runs the Host accept loop until `shutdown` fires, notifying `on_status` on peer connect/disconnect.
pub async fn serve_host<F>(
    endpoint: Endpoint,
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
                        on_status(format!("Peer conectado via P2P direto ({remote})! Sessão criptografada QUIC ativa."));
                        if let Ok((mut send, mut recv)) = conn.accept_bi().await {
                            let _ = send.write_all(b"CLOUDCORD-P2P-OK").await;
                            let _ = send.finish();
                            let mut buf = [0u8; 64];
                            let _ = recv.read(&mut buf).await;
                        }
                        tokio::select! {
                            _ = &mut shutdown => {
                                conn.close(0u32.into(), b"host closed");
                                break;
                            }
                            _ = conn.closed() => {
                                on_status("Peer desconectou. Aguardando nova conexão P2P...".to_string());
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

/// Connects as a Guest to a Host's temporary Iroh ticket until `shutdown` fires.
pub async fn connect_guest<F>(
    ticket: &str,
    mut shutdown: oneshot::Receiver<()>,
    mut on_status: F,
) -> Result<(), String>
where
    F: FnMut(String),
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
    on_status(format!("Conectado ao Host ({remote}) via P2P criptografado (sem VPN)!"));

    tokio::select! {
        _ = &mut shutdown => {
            conn.close(0u32.into(), b"guest closed");
        }
        _ = conn.closed() => {
            on_status("Host encerrou a sala P2P.".to_string());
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
        let (host_tx, host_rx) = oneshot::channel();
        let host_task = tokio::spawn(async move {
            serve_host(host_ep, host_rx, |_| {}).await;
        });

        let (connected_tx, connected_rx) = oneshot::channel::<()>();
        let mut connected_tx = Some(connected_tx);
        let (guest_tx, guest_rx) = oneshot::channel();
        let guest_ticket = ticket.clone();
        let guest_task = tokio::spawn(async move {
            connect_guest(&guest_ticket, guest_rx, move |msg| {
                if msg.starts_with("Conectado ao Host")
                    && let Some(tx) = connected_tx.take()
                {
                    let _ = tx.send(());
                }
            })
            .await
        });

        tokio::time::timeout(std::time::Duration::from_secs(10), connected_rx)
            .await
            .expect("guest connected within 10s")
            .expect("connected signal");
        let _ = guest_tx.send(());
        let _ = host_tx.send(());
        guest_task.await.expect("guest join").expect("guest ok");
        host_task.await.expect("host join");
    }
}
