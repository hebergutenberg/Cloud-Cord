#![cfg(feature = "p2p")]

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use cloudcord_live::signaling::{
    InviteCode, LocalSignalClient, LocalSignalServer, SignalEvent, SignalMessage,
};
use tokio::sync::oneshot;
use tokio::time::timeout;

#[tokio::test]
async fn two_peers_complete_v4_encrypted_signaling_and_reject_third_or_wrong_invite() {
    let server = LocalSignalServer::bind("127.0.0.1:0".parse().unwrap())
        .await
        .expect("bind local signal server");
    let endpoint = server.endpoint().expect("server endpoint");
    let invite = server.invitation_code();

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server_task = tokio::spawn(server.serve(shutdown_rx));

    // Wrong invite must be rejected by HMAC auth.
    let wrong_invite = InviteCode::generate().unwrap().expose_for_invitation();
    let wrong_res = timeout(
        Duration::from_secs(5),
        LocalSignalClient::connect(&endpoint, wrong_invite.as_str()),
    )
    .await
    .expect("wrong invite connect timed out");
    assert!(wrong_res.is_err(), "wrong invite must be rejected");

    // Two valid peers connect.
    let mut peer_a = timeout(
        Duration::from_secs(5),
        LocalSignalClient::connect(&endpoint, invite.as_str()),
    )
    .await
    .expect("peer A connect timed out")
    .expect("peer A connect");

    let mut peer_b = timeout(
        Duration::from_secs(5),
        LocalSignalClient::connect(&endpoint, invite.as_str()),
    )
    .await
    .expect("peer B connect timed out")
    .expect("peer B connect");

    assert_ne!(peer_a.peer_id(), peer_b.peer_id());

    // A third peer must be rejected (2-peer room limit).
    let peer_c_res = timeout(
        Duration::from_secs(5),
        LocalSignalClient::connect(&endpoint, invite.as_str()),
    )
    .await
    .expect("peer C connect timed out");
    assert!(peer_c_res.is_err(), "third peer must be rejected");

    // Both peers observe each other joining from 127.0.0.1.
    let ev_a = timeout(Duration::from_secs(5), peer_a.next_event())
        .await
        .expect("peer A join event timed out")
        .expect("peer A join event");
    assert_eq!(
        ev_a,
        SignalEvent::PeerJoined {
            peer: peer_b.peer_id(),
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        }
    );

    let ev_b = timeout(Duration::from_secs(5), peer_b.next_event())
        .await
        .expect("peer B join event timed out")
        .expect("peer B join event");
    assert_eq!(
        ev_b,
        SignalEvent::PeerJoined {
            peer: peer_a.peer_id(),
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        }
    );

    // Peer A sends an encrypted SDP Offer -> Peer B decrypts and receives it.
    let offer = SignalMessage::Offer {
        sdp: "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n".to_string(),
    };
    peer_a.send(&offer).await.expect("peer A send offer");

    let recv_b = timeout(Duration::from_secs(5), peer_b.next_event())
        .await
        .expect("peer B offer timed out")
        .expect("peer B offer");
    assert_eq!(
        recv_b,
        SignalEvent::Message {
            from: peer_a.peer_id(),
            signal: offer,
        }
    );

    // Peer B sends an encrypted SDP Answer -> Peer A decrypts and receives it.
    let answer = SignalMessage::Answer {
        sdp: "v=0\r\no=- 3 4 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n".to_string(),
    };
    peer_b.send(&answer).await.expect("peer B send answer");

    let recv_a = timeout(Duration::from_secs(5), peer_a.next_event())
        .await
        .expect("peer A answer timed out")
        .expect("peer A answer");
    assert_eq!(
        recv_a,
        SignalEvent::Message {
            from: peer_b.peer_id(),
            signal: answer,
        }
    );

    peer_a.close().await.expect("peer A close");
    peer_b.close().await.expect("peer B close");
    let _ = shutdown_tx.send(());
    let _ = timeout(Duration::from_secs(5), server_task).await;
}
