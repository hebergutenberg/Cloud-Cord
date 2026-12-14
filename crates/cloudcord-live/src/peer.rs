//! Direct WebRTC peer negotiation without public STUN/TURN services.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::{sync::Arc, time::{Duration, Instant}};

use tokio::sync::mpsc;
use rtc::{
    media::Sample,
    media_stream::MediaStreamTrack,
    rtp_transceiver::rtp_sender::{RTCRtpCodec, RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind},
};
use webrtc::data_channel::{DataChannel, RTCDataChannelInit};
use webrtc::media_stream::{
    Track,
    track_local::{TrackLocal, static_sample::TrackLocalStaticSample},
    track_remote::{TrackRemote, TrackRemoteEvent},
};
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, Registry,
    RTCConfigurationBuilder, RTCIceCandidateInit, RTCPeerConnectionIceEvent,
    RTCPeerConnectionState, RTCSessionDescription, register_default_interceptors,
};
use webrtc::rtp_transceiver::RtpSender;

use crate::signaling::SignalMessage;

const MAX_PENDING_CANDIDATES: usize = 128;
const MAX_RTP_PAYLOAD_BYTES: usize = 2048;

/// Dropping a Tokio handle detaches its worker; owner cancellation must abort it.
struct AbortOnDrop<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    fn new(task: tokio::task::JoinHandle<T>) -> Self {
        Self(Some(task))
    }

    fn handle_mut(&mut self) -> &mut tokio::task::JoinHandle<T> {
        self.0.as_mut().expect("task guard is armed")
    }

    async fn finish(mut self, timeout: Duration) -> bool {
        match tokio::time::timeout(timeout, self.handle_mut()).await {
            Ok(Ok(_)) => {
                drop(self.0.take());
                false
            }
            Ok(Err(_)) => {
                drop(self.0.take());
                true
            }
            Err(_) => {
                if let Some(task) = self.0.take() {
                    task.abort();
                    let _ = task.await;
                }
                true
            }
        }
    }

    async fn abort_and_wait(mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

/// Select the local interface the OS would use to reach this P2P signaling endpoint.
/// UDP `connect` updates routing state only; it sends no packet.
pub fn local_route_ip(endpoint: &str) -> Result<IpAddr, PeerError> {
    let url = super::validate_p2p_endpoint(endpoint).map_err(|_| PeerError::InvalidAddress)?;
    let remote_ip = super::endpoint_ip(&url).ok_or(PeerError::InvalidAddress)?;
    if !super::is_p2p_route_ip(remote_ip) || matches!(remote_ip, IpAddr::V6(ip) if ip.is_unicast_link_local()) {
        return Err(PeerError::InvalidAddress);
    }
    let port = url.port_or_known_default().ok_or(PeerError::InvalidAddress)?;
    let bind_ip = match remote_ip {
        IpAddr::V4(_) => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
    };
    let route = UdpSocket::bind(SocketAddr::new(bind_ip, 0)).map_err(|_| PeerError::InvalidAddress)?;
    route.connect(SocketAddr::new(remote_ip, port)).map_err(|_| PeerError::InvalidAddress)?;
    let local_ip = route.local_addr().map_err(|_| PeerError::InvalidAddress)?.ip();
    if !super::is_p2p_route_ip(local_ip) || matches!(local_ip, IpAddr::V6(ip) if ip.is_unicast_link_local()) {
        return Err(PeerError::InvalidAddress);
    }
    Ok(local_ip)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerError {
    InvalidAddress,
    BuildFailed,
    NegotiationFailed,
    SignalingFailed,
    Closed,
}

impl std::fmt::Display for PeerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "Selecione um endereço local ou IPv6 global direto para esta sala.",
            Self::BuildFailed => "Não foi possível preparar a conexão WebRTC local.",
            Self::NegotiationFailed => "A negociação WebRTC não foi concluída.",
            Self::SignalingFailed => "A conexão local de sinalização foi encerrada.",
            Self::Closed => "A conexão WebRTC foi encerrada.",
        })
    }
}

impl std::error::Error for PeerError {}

struct CandidateHandler {
    candidates: mpsc::Sender<SignalMessage>,
    states: mpsc::Sender<String>,
    remote_video: mpsc::Sender<RemoteVideoPacket>,
    remote_audio: mpsc::Sender<RemoteAudioPacket>,
    remote_readers: mpsc::Sender<AbortOnDrop<()>>,
    data_channels: mpsc::Sender<Arc<dyn DataChannel>>,
}

async fn register_remote_reader(
    readers: &mpsc::Sender<AbortOnDrop<()>>,
    reader: AbortOnDrop<()>,
) {
    // Keep track callbacks non-blocking so a full queue cannot stall peer shutdown.
    if let Err(mpsc::error::TrySendError::Full(reader) | mpsc::error::TrySendError::Closed(reader)) =
        readers.try_send(reader)
    {
        reader.abort_and_wait().await;
    }
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for CandidateHandler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        let Ok(candidate) = event.candidate.to_json() else { return; };
        let signal = if candidate.candidate.is_empty() {
            SignalMessage::EndOfCandidates {
                sdp_mid: candidate.sdp_mid,
                sdp_mline_index: candidate.sdp_mline_index,
                username_fragment: candidate.username_fragment,
            }
        } else {
            SignalMessage::IceCandidate {
                candidate: candidate.candidate,
                sdp_mid: candidate.sdp_mid,
                sdp_mline_index: candidate.sdp_mline_index,
                username_fragment: candidate.username_fragment,
            }
        };
        let _ = self.candidates.send(signal).await;
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let _ = self.states.try_send(state.to_string());
    }

    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        let valid = channel.label().await.ok().as_deref() == Some(crate::file_transfer::DATA_CHANNEL_LABEL)
            && channel.ordered().await.unwrap_or(false)
            && channel.max_packet_life_time().await.unwrap_or(Some(0)).is_none()
            && channel.max_retransmits().await.unwrap_or(Some(0)).is_none()
            && channel.protocol().await.ok().as_deref() == Some("cloudcord-file-transfer-v1")
            && !channel.negotiated().await.unwrap_or(true);
        if valid {
            if self.data_channels.try_send(channel.clone()).is_err() {
                let _ = channel.close().await;
            }
        } else {
            let _ = channel.close().await;
        }
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let kind = track.kind().await;
        if kind == RtpCodecKind::Audio {
            let Some(ssrc) = track.ssrcs().await.first().copied() else { return; };
            let Some(codec) = track.codec(ssrc).await else { return; };
            if !codec.mime_type.eq_ignore_ascii_case("audio/opus") {
                let _ = self.states.try_send(format!("unsupported-audio:{}", codec.mime_type));
                return;
            }
            let packets = self.remote_audio.clone();
            let reader = AbortOnDrop::new(tokio::spawn(async move {
                while let Some(event) = track.poll().await {
                    if let TrackRemoteEvent::OnRtpPacket(packet) = event {
                        if packet.payload.is_empty() || packet.payload.len() > 1275 {
                            continue;
                        }
                        let _ = packets.try_send(RemoteAudioPacket { payload: packet.payload.to_vec() });
                    }
                }
            }));
            register_remote_reader(&self.remote_readers, reader).await;
            return;
        }
        if kind != RtpCodecKind::Video {
            return;
        }
        let Some(ssrc) = track.ssrcs().await.first().copied() else { return; };
        let Some(codec) = track.codec(ssrc).await else { return; };
        if !codec.mime_type.eq_ignore_ascii_case("video/h264") {
            let _ = self.states.try_send(format!("unsupported-video:{}", codec.mime_type));
            return;
        }
        let packets = self.remote_video.clone();
        let reader = AbortOnDrop::new(tokio::spawn(async move {
            while let Some(event) = track.poll().await {
                if let TrackRemoteEvent::OnRtpPacket(packet) = event {
                    if packet.payload.len() > MAX_RTP_PAYLOAD_BYTES {
                        continue;
                    }
                    let incoming = RemoteVideoPacket {
                        ssrc: packet.header.ssrc,
                        sequence: packet.header.sequence_number,
                        timestamp: packet.header.timestamp,
                        marker: packet.header.marker,
                        payload: packet.payload.to_vec(),
                    };
                    let _ = packets.try_send(incoming);
                }
            }
        }));
        register_remote_reader(&self.remote_readers, reader).await;
    }
}

/// One inbound H.264 RTP payload from the negotiated peer.
pub struct RemoteVideoPacket {
    pub ssrc: u32,
    pub sequence: u16,
    pub timestamp: u32,
    pub marker: bool,
    pub payload: Vec<u8>,
}

/// One bounded decoded 48 kHz stereo block from the negotiated peer.
pub struct RemoteAudioPacket {
    pub payload: Vec<u8>,
}

/// A two-person WebRTC peer. Callers publish `next_candidate()` results over
/// [`crate::signaling::LocalSignalClient`] and feed received signals back in.
pub struct LocalPeerConnection {
    peer: Arc<dyn PeerConnection>,
    video_track: Arc<TrackLocalStaticSample>,
    video_sender: Arc<dyn RtpSender>,
    video_send_info: Option<(u32, u8)>,
    audio_track: Arc<TrackLocalStaticSample>,
    audio_sender: Arc<dyn RtpSender>,
    audio_send_info: Option<(u32, u8)>,
    candidates: Option<mpsc::Receiver<SignalMessage>>,
    transport_states: Option<mpsc::Receiver<String>>,
    remote_readers: Option<mpsc::Receiver<AbortOnDrop<()>>>,
    data_channels: Option<mpsc::Receiver<Arc<dyn DataChannel>>>,
    data_channel_tx: mpsc::Sender<Arc<dyn DataChannel>>,
    local_data_channel: Option<Arc<dyn DataChannel>>,
    remote_description_set: bool,
    pending_remote_candidates: Vec<RTCIceCandidateInit>,
}

impl LocalPeerConnection {
    pub async fn new(
        local_ip: IpAddr,
        remote_video: mpsc::Sender<RemoteVideoPacket>,
        remote_audio: mpsc::Sender<RemoteAudioPacket>,
    ) -> Result<Self, PeerError> {
        if !super::is_p2p_route_ip(local_ip)
            || matches!(local_ip, IpAddr::V6(ip) if ip.is_unicast_link_local())
        {
            return Err(PeerError::InvalidAddress);
        }
        let (candidate_tx, candidates) = mpsc::channel(64);
        let (state_tx, transport_states) = mpsc::channel(16);
        let (remote_reader_tx, remote_readers) = mpsc::channel(8);
        let (data_channel_tx, data_channels_rx) = mpsc::channel(1);
        let udp_address = SocketAddr::new(local_ip, 0).to_string();
        let mut media_engine = MediaEngine::default();
        media_engine.register_default_codecs().map_err(|_| PeerError::BuildFailed)?;
        let interceptors = register_default_interceptors(Registry::new(), &mut media_engine)
            .map_err(|_| PeerError::BuildFailed)?;
        let peer = PeerConnectionBuilder::new()
            .with_configuration(RTCConfigurationBuilder::new().build())
            .with_media_engine(media_engine)
            .with_interceptor_registry(interceptors)
            .with_handler(Arc::new(CandidateHandler {
                candidates: candidate_tx,
                states: state_tx,
                remote_video,
                remote_audio,
                remote_readers: remote_reader_tx,
                data_channels: data_channel_tx.clone(),
            }))
            .with_data_channel_send_buffer_limit(64 * 1024)
            .with_udp_addrs(vec![udp_address])
            .build()
            .await
            .map_err(|_| PeerError::BuildFailed)?;
        let mut ssrc_bytes = [0_u8; 4];
        getrandom::fill(&mut ssrc_bytes).map_err(|_| PeerError::BuildFailed)?;
        let ssrc = u32::from_ne_bytes(ssrc_bytes).max(1);
        let video_codec = RTCRtpCodec {
            mime_type: "video/H264".into(),
            clock_rate: 90_000,
            channels: 0,
            sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42001f".into(),
            rtcp_feedback: Vec::new(),
        };
        let video_track = Arc::new(
            TrackLocalStaticSample::new(
                Instant::now(),
                MediaStreamTrack::new(
                    "cloudcord-live-stream".into(),
                    "cloudcord-live-video".into(),
                    "Tela compartilhada".into(),
                    RtpCodecKind::Video,
                    vec![RTCRtpEncodingParameters {
                        rtp_coding_parameters: RTCRtpCodingParameters {
                            ssrc: Some(ssrc),
                            ..Default::default()
                        },
                        codec: video_codec,
                        ..Default::default()
                    }],
                ),
            )
            .map_err(|_| PeerError::BuildFailed)?,
        );
        let video_sender = peer
            .add_track(video_track.clone() as Arc<dyn TrackLocal>)
            .await
            .map_err(|_| PeerError::BuildFailed)?;

        let mut audio_ssrc_bytes = [0_u8; 4];
        getrandom::fill(&mut audio_ssrc_bytes).map_err(|_| PeerError::BuildFailed)?;
        let audio_ssrc = u32::from_ne_bytes(audio_ssrc_bytes).max(1);
        let audio_track = Arc::new(
            TrackLocalStaticSample::new(
                Instant::now(),
                MediaStreamTrack::new(
                    "cloudcord-live-stream".into(),
                    "cloudcord-live-audio".into(),
                    "Áudio do sistema".into(),
                    RtpCodecKind::Audio,
                    vec![RTCRtpEncodingParameters {
                        rtp_coding_parameters: RTCRtpCodingParameters {
                            ssrc: Some(audio_ssrc),
                            ..Default::default()
                        },
                        codec: RTCRtpCodec {
                            mime_type: "audio/opus".into(),
                            clock_rate: 48_000,
                            channels: 2,
                            sdp_fmtp_line: "minptime=10;useinbandfec=1".into(),
                            rtcp_feedback: Vec::new(),
                        },
                        ..Default::default()
                    }],
                ),
            )
            .map_err(|_| PeerError::BuildFailed)?,
        );
        let audio_sender = peer
            .add_track(audio_track.clone() as Arc<dyn TrackLocal>)
            .await
            .map_err(|_| PeerError::BuildFailed)?;

        Ok(Self {
            peer: Arc::new(peer),
            video_track,
            video_sender,
            video_send_info: None,
            audio_track,
            audio_sender,
            audio_send_info: None,
            candidates: Some(candidates),
            transport_states: Some(transport_states),
            remote_readers: Some(remote_readers),
            data_channels: Some(data_channels_rx),
            data_channel_tx,
            local_data_channel: None,
            remote_description_set: false,
            pending_remote_candidates: Vec::new(),
        })
    }

    pub async fn create_offer(&mut self) -> Result<String, PeerError> {
        if self.local_data_channel.is_none() {
            let mut options = RTCDataChannelInit::default();
            options.protocol = "cloudcord-file-transfer-v1".into();
            let channel = self.peer
                .create_data_channel(crate::file_transfer::DATA_CHANNEL_LABEL, Some(options))
                .await
                .map_err(|_| PeerError::NegotiationFailed)?;
            self.data_channel_tx.send(channel.clone()).await.map_err(|_| PeerError::Closed)?;
            self.local_data_channel = Some(channel);
        }
        let offer = self.peer.create_offer(None).await.map_err(|_| PeerError::NegotiationFailed)?;
        self.peer.set_local_description(offer.clone()).await.map_err(|_| PeerError::NegotiationFailed)?;
        Ok(offer.sdp)
    }

    /// Send one encoded Baseline H.264 access unit over the negotiated video track.
    pub async fn send_video_frame(&mut self, data: Vec<u8>) -> Result<(), PeerError> {
        let (ssrc, payload_type) = if let Some(info) = self.video_send_info {
            info
        } else {
            let ssrc = self.video_track.ssrcs().await.first().copied().ok_or(PeerError::NegotiationFailed)?;
            let parameters = self.video_sender.get_parameters().await.map_err(|_| PeerError::NegotiationFailed)?;
            let payload_type = parameters.rtp_parameters.codecs.iter()
                .find(|codec| {
                    codec.rtp_codec.mime_type.eq_ignore_ascii_case("video/h264")
                        && codec.rtp_codec.sdp_fmtp_line.contains("packetization-mode=1")
                        && codec.rtp_codec.sdp_fmtp_line.contains("profile-level-id=42")
                })
                .map(|codec| codec.payload_type)
                .ok_or(PeerError::NegotiationFailed)?;
            self.video_send_info = Some((ssrc, payload_type));
            (ssrc, payload_type)
        };
        self.video_track.sample_writer(ssrc, payload_type)
            .write_sample(&Sample {
                data: data.into(),
                duration: Duration::from_secs_f64(1.0 / 30.0),
                ..Sample::new(Instant::now())
            })
            .await
            .map_err(|_| PeerError::Closed)
    }

    /// Send one encoded Opus packet after the caller has checked capture readiness.
    pub async fn send_audio_packet(&mut self, data: Vec<u8>) -> Result<(), PeerError> {
        if data.is_empty() || data.len() > 1275 {
            return Err(PeerError::NegotiationFailed);
        }
        let (ssrc, payload_type) = if let Some(info) = self.audio_send_info {
            info
        } else {
            let ssrc = self.audio_track.ssrcs().await.first().copied().ok_or(PeerError::NegotiationFailed)?;
            let parameters = self.audio_sender.get_parameters().await.map_err(|_| PeerError::NegotiationFailed)?;
            let payload_type = parameters.rtp_parameters.codecs.iter()
                .find(|codec| codec.rtp_codec.mime_type.eq_ignore_ascii_case("audio/opus"))
                .map(|codec| codec.payload_type)
                .ok_or(PeerError::NegotiationFailed)?;
            self.audio_send_info = Some((ssrc, payload_type));
            (ssrc, payload_type)
        };
        self.audio_track.sample_writer(ssrc, payload_type)
            .write_sample(&Sample {
                data: data.into(),
                duration: Duration::from_millis(20),
                ..Sample::new(Instant::now())
            })
            .await
            .map_err(|_| PeerError::Closed)?;
        Ok(())
    }

    /// Apply a received signal; returns answer SDP when the signal was an offer.
    pub async fn handle_signal(&mut self, signal: SignalMessage) -> Result<Option<String>, PeerError> {
        let candidate = match signal {
            SignalMessage::IceCandidate { candidate, sdp_mid, sdp_mline_index, username_fragment } => {
                RTCIceCandidateInit { candidate, sdp_mid, sdp_mline_index, username_fragment, url: None }
            }
            SignalMessage::EndOfCandidates { sdp_mid, sdp_mline_index, username_fragment } => RTCIceCandidateInit {
                candidate: String::new(),
                sdp_mid,
                sdp_mline_index,
                username_fragment,
                url: None,
            },
            SignalMessage::Offer { sdp } => {
                let offer = RTCSessionDescription::offer(sdp).map_err(|_| PeerError::NegotiationFailed)?;
                self.peer.set_remote_description(offer).await.map_err(|_| PeerError::NegotiationFailed)?;
                self.remote_description_set = true;
                self.flush_remote_candidates().await?;
                let answer = self.peer.create_answer(None).await.map_err(|_| PeerError::NegotiationFailed)?;
                self.peer.set_local_description(answer.clone()).await.map_err(|_| PeerError::NegotiationFailed)?;
                return Ok(Some(answer.sdp));
            }
            SignalMessage::Answer { sdp } => {
                let answer = RTCSessionDescription::answer(sdp).map_err(|_| PeerError::NegotiationFailed)?;
                self.peer.set_remote_description(answer).await.map_err(|_| PeerError::NegotiationFailed)?;
                self.remote_description_set = true;
                self.flush_remote_candidates().await?;
                return Ok(None);
            }
        };
        self.queue_or_add_candidate(candidate).await?;
        Ok(None)
    }

    async fn queue_or_add_candidate(&mut self, candidate: RTCIceCandidateInit) -> Result<(), PeerError> {
        if self.remote_description_set {
            self.peer.add_ice_candidate(candidate).await.map_err(|_| PeerError::NegotiationFailed)
        } else if self.pending_remote_candidates.len() < MAX_PENDING_CANDIDATES {
            self.pending_remote_candidates.push(candidate);
            Ok(())
        } else {
            Err(PeerError::NegotiationFailed)
        }
    }

    async fn flush_remote_candidates(&mut self) -> Result<(), PeerError> {
        let candidates = std::mem::take(&mut self.pending_remote_candidates);
        for candidate in candidates {
            self.peer.add_ice_candidate(candidate).await.map_err(|_| PeerError::NegotiationFailed)?;
        }
        Ok(())
    }

    pub async fn next_candidate(&mut self) -> Result<SignalMessage, PeerError> {
        self.candidates.as_mut().ok_or(PeerError::Closed)?.recv().await.ok_or(PeerError::Closed)
    }

    pub fn take_candidates(&mut self) -> Option<mpsc::Receiver<SignalMessage>> {
        self.candidates.take()
    }

    pub fn take_transport_states(&mut self) -> Option<mpsc::Receiver<String>> {
        self.transport_states.take()
    }

    fn take_remote_readers(&mut self) -> Option<mpsc::Receiver<AbortOnDrop<()>>> {
        self.remote_readers.take()
    }

    pub fn take_data_channels(&mut self) -> Option<mpsc::Receiver<Arc<dyn DataChannel>>> {
        self.data_channels.take()
    }

    pub async fn close(&self) -> Result<(), PeerError> {
        self.peer.close().await.map_err(|_| PeerError::Closed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerSessionEvent {
    WaitingForPeer,
    Negotiating,
    Negotiated,
    TransportState(String),
    PeerLeft,
    MediaError,
}

/// Exchange SDP and ICE over the authenticated direct relay. This establishes an
/// H.264 video track without audio; capture and publishing start only after an
/// explicit screen-share command.
pub async fn negotiate_session(
    signal: crate::signaling::LocalSignalClient,
    local_ip: IpAddr,
    mut cancel: tokio::sync::oneshot::Receiver<()>,
    mut video_frames: mpsc::Receiver<Vec<u8>>,
    mut audio_packets: mpsc::Receiver<(u64, Vec<u8>)>,
    audio_share: tokio::sync::watch::Receiver<(u64, bool)>,
    remote_video: mpsc::Sender<RemoteVideoPacket>,
    remote_audio: mpsc::Sender<RemoteAudioPacket>,
    events: mpsc::Sender<PeerSessionEvent>,
    data_channels: mpsc::Sender<Arc<dyn DataChannel>>,
) -> Result<(), PeerError> {
    let local_peer_id = signal.peer_id();
    let mut peer = LocalPeerConnection::new(local_ip, remote_video, remote_audio).await?;
    let mut candidates = peer.take_candidates().ok_or(PeerError::Closed)?;
    let mut transport_states = peer.take_transport_states().ok_or(PeerError::Closed)?;
    let mut remote_readers = peer.take_remote_readers().ok_or(PeerError::Closed)?;
    let mut local_data_channels = peer.take_data_channels().ok_or(PeerError::Closed)?;
    let (outgoing_tx, outgoing_rx) = mpsc::channel(128);
    let (incoming_tx, mut incoming_rx) = mpsc::channel(128);
    let signal_task = AbortOnDrop::new(tokio::spawn(signal.run(outgoing_rx, incoming_tx)));
    let mut remote_reader_tasks = Vec::with_capacity(2);
    let _ = events.send(PeerSessionEvent::WaitingForPeer).await;

    let mut transport_connected = false;
    let mut video_frames_open = true;
    let mut audio_packets_open = true;
    let mut remote_readers_open = true;
    let mut reported_video_error = false;
    let result = loop {
        tokio::select! {
            _ = &mut cancel => break Ok(()),
            frame = video_frames.recv(), if video_frames_open => match frame {
                Some(frame) if transport_connected => {
                    if peer.send_video_frame(frame).await.is_err() {
                        if !reported_video_error {
                            reported_video_error = true;
                            let _ = events.send(PeerSessionEvent::MediaError).await;
                        }
                    } else {
                        reported_video_error = false;
                    }
                }
                Some(_) => {}
                None => video_frames_open = false,
            },
            packet = audio_packets.recv(), if audio_packets_open => match packet {
                Some((generation, packet)) if transport_connected && *audio_share.borrow() == (generation, true) => {
                    if peer.send_audio_packet(packet).await.is_err() {
                        if !reported_video_error {
                            reported_video_error = true;
                            let _ = events.send(PeerSessionEvent::MediaError).await;
                        }
                    }
                }
                Some(_) => {}
                None => audio_packets_open = false,
            },
            candidate = candidates.recv() => match candidate {
                Some(candidate) => {
                    if outgoing_tx.send(candidate).await.is_err() {
                        break Err(PeerError::SignalingFailed);
                    }
                }
                None => break Err(PeerError::Closed),
            },
            state = transport_states.recv() => match state {
                Some(state) => {
                    transport_connected = state == "connected";
                    if transport_connected {
                        reported_video_error = false;
                    } else {
                        while audio_packets.try_recv().is_ok() {}
                    }
                    if events.send(PeerSessionEvent::TransportState(state)).await.is_err() {
                        break Ok(());
                    }
                }
                None => break Err(PeerError::Closed),
            },
            reader = remote_readers.recv(), if remote_readers_open => match reader {
                Some(reader) => remote_reader_tasks.push(reader),
                None => remote_readers_open = false,
            },
            channel = local_data_channels.recv() => match channel {
                Some(channel) => {
                    if data_channels.send(channel).await.is_err() {
                        break Ok(());
                    }
                }
                None => break Err(PeerError::Closed),
            },
            event = incoming_rx.recv() => match event {
                Some(Ok(crate::signaling::SignalEvent::PeerJoined { peer: remote, .. })) => {
                    if local_peer_id < remote {
                        let offer = match peer.create_offer().await {
                            Ok(offer) => offer,
                            Err(error) => break Err(error),
                        };
                        if outgoing_tx.send(SignalMessage::Offer { sdp: offer }).await.is_err() {
                            break Err(PeerError::SignalingFailed);
                        }
                        let _ = events.send(PeerSessionEvent::Negotiating).await;
                    }
                }
                Some(Ok(crate::signaling::SignalEvent::PeerLeft(_))) => {
                    let _ = events.send(PeerSessionEvent::PeerLeft).await;
                    break Ok(());
                }
                Some(Ok(crate::signaling::SignalEvent::Message { signal, .. })) => {
                    let answer_received = matches!(&signal, SignalMessage::Answer { .. });
                    match peer.handle_signal(signal).await {
                        Ok(Some(answer)) => {
                            if outgoing_tx.send(SignalMessage::Answer { sdp: answer }).await.is_err() {
                                break Err(PeerError::SignalingFailed);
                            }
                            let _ = events.send(PeerSessionEvent::Negotiated).await;
                        }
                        Ok(None) if answer_received => {
                            let _ = events.send(PeerSessionEvent::Negotiated).await;
                        }
                        Ok(None) => {}
                        Err(error) => break Err(error),
                    }
                }
                Some(Err(_)) | None => break Err(PeerError::SignalingFailed),
            },
        }
    };

    drop(outgoing_tx);
    candidates.close();
    transport_states.close();
    remote_readers.close();
    signal_task.finish(Duration::from_secs(2)).await;
    let _ = peer.close().await;
    drop(peer);
    while let Ok(reader) = remote_readers.try_recv() {
        reader.abort_and_wait().await;
    }
    for reader in remote_reader_tasks {
        reader.abort_and_wait().await;
    }
    result
}
