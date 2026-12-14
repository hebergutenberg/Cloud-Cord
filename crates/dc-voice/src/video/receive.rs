//! Receiving video: RTP of announced sources is reordered, repaired (NACK, RTX), reassembled into access units and,
//! once DAVE has opened them, decoded on one thread per source. Everything is bounded; nothing here blocks the caller.
//!
//! Adapted from Serein `crates/discord-voice/src/video_receive.rs` (`Receivers`, `decode_loop` in outline) and
//! `transport.rs` (`decrypt_video`, `receive_video`), MIT OR Apache-2.0. Differences: H.264 only, one decoder thread per
//! source whose results go straight to the app's sink, and no playout buffer (a camera is shown as it arrives).
use super::{
    RemoteFrame, VideoHub, VideoSource, depacketize::Assembler, playout::Playout, reorder::Window,
};
use crate::{
    rtp::{self, Rtp},
    signal::{CodecTable, VideoCodec},
    transport_cc::TransportFeedback,
};
use dc_media::decode::{DecodeError, LiveDecoder};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};
use tokio::time::Instant;

/// Sources one connection accepts (Serein's `MAX_SOURCES`).
pub(crate) const MAX_SOURCES: usize = 16;
/// Decoder threads one connection runs (Serein's `MAX_DECODERS`).
const MAX_DECODERS: usize = 8;
/// Access units waiting for one decoder: sized to match `MAX_HELD` (32) so 60 fps RTX repair bursts
/// up to `MAX_REPAIR_AGE` (400 ms = 24 frames) never overflow the queue and trigger keyframe freeze loops.
const DECODER_QUEUE: usize = 32;
/// Access units a decoder thread holds for their playout time; past this the oldest is decoded at once.
const MAX_HELD: usize = 32;
/// The longest a decoder thread sleeps before it looks for new access units again.
const HOLD_STEP: Duration = Duration::from_millis(10);
/// A source that wants a keyframe is asked again this often while none comes (libwebrtc's video receive stream:
/// `max_wait_for_keyframe`, 200 ms).
const PLI_INTERVAL: Duration = Duration::from_millis(200);
/// Audio sources a connection keeps reception statistics for; a new one replaces the longest silent.
const MAX_AUDIO_SOURCES: usize = 64;
/// A decoder that failed to start is not tried again for this long.
const DECODER_RETRY: Duration = Duration::from_secs(5);
/// A source that has waited this long for a keyframe while its packets keep coming is frozen: a warning goes to the
/// log with what explains it.
const FREEZE_WARN: Duration = Duration::from_secs(2);
/// After this long the receive window and the depacketizer of a frozen source start over (whatever state they hold
/// can no longer produce a picture), and the keyframe requests go on; again each time this passes.
const RESYNC_AFTER: Duration = Duration::from_secs(3);
/// Packets that came within this long count as "packets keep coming".
const RECENT_PACKETS: Duration = Duration::from_secs(1);
/// A decoder thread fed for this long without giving a picture is replaced by a fresh decoder.
const DECODER_STALL: Duration = Duration::from_secs(3);
/// Maximum time a DAVE undecryptable-frame PLI hold stays armed without another failed decrypt.
const DECRYPT_HOLD_STALE: Duration = Duration::from_secs(5);

/// One complete access unit, still DAVE ciphertext.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Received {
    pub user: u64,
    pub ssrc: u32,
    pub codec: VideoCodec,
    pub timestamp: u32,
    pub data: Vec<u8>,
}

struct Source {
    ssrc: u32,
    rtx: u32,
    user: u64,
    codec: Option<VideoCodec>,
    payload_type: u8,
    assembler: Assembler,
    window: Window,
    /// The decoder or the depacketizer lost the reference chain; only a keyframe restarts the picture.
    awaiting: bool,
    /// Keyframe requests and freeze resyncs are held while frames cannot be decrypted by DAVE.
    decrypt_held: bool,
    last_undecryptable: Option<Instant>,
    last_pli: Option<Instant>,
    stats: Stats,
    bytes_received: u64,
    nacks: u64,
    plis: u64,
    /// Times a window bound gave up on the reference chain.
    resets: u64,
    /// Since when the source has waited for a keyframe, and whether that wait was reported as a freeze.
    awaiting_since: Option<Instant>,
    freeze_warned: bool,
    last_resync: Option<Instant>,
    resyncs: u64,
    /// Freezes over [`FREEZE_WARN`] and their summed length.
    freezes: u64,
    frozen_ms: u64,
    keyframes_accepted: u64,
    last_keyframe: Option<Instant>,
}

impl Source {
    fn new(ssrc: u32, rtx: u32, user: u64) -> Self {
        Self {
            ssrc,
            rtx,
            user,
            codec: None,
            payload_type: rtp::H264_PAYLOAD_TYPE,
            assembler: Assembler::default(),
            window: Window::default(),
            // A decoder cannot start from a delta picture.
            awaiting: true,
            decrypt_held: false,
            last_undecryptable: None,
            last_pli: None,
            stats: Stats::new(VIDEO_CLOCK),
            bytes_received: 0,
            nacks: 0,
            plis: 0,
            resets: 0,
            awaiting_since: None,
            freeze_warned: false,
            last_resync: None,
            resyncs: 0,
            freezes: 0,
            frozen_ms: 0,
            keyframes_accepted: 0,
            last_keyframe: None,
        }
    }

    /// A source that waits for a keyframe while its packets keep coming: a warning past [`FREEZE_WARN`], and past
    /// [`RESYNC_AFTER`] the receive window and the depacketizer start over. Returns whether they did.
    fn watch_freeze(&mut self, now: Instant) -> bool {
        if !self.awaiting {
            if let Some(since) = self.awaiting_since.take() {
                let lasted = now.saturating_duration_since(since);
                if self.freeze_warned {
                    self.frozen_ms += lasted.as_millis() as u64;
                    tracing::info!(
                        frozen_ms = lasted.as_millis() as u64,
                        resyncs = self.resyncs,
                        "received video resumed with a keyframe"
                    );
                }
            }
            self.freeze_warned = false;
            return false;
        }
        let since = *self.awaiting_since.get_or_insert(now);
        let waited = now.saturating_duration_since(since);
        let arriving = self
            .stats
            .last_arrival
            .is_some_and(|at| now.saturating_duration_since(at) < RECENT_PACKETS);
        // A source that has never sent a keyframe yet is starting, not frozen; one that sends nothing is paused.
        if !arriving || (self.keyframes_accepted == 0 && waited < RESYNC_AFTER * 2) {
            return false;
        }
        if waited >= FREEZE_WARN && !self.freeze_warned {
            self.freeze_warned = true;
            self.freezes += 1;
            tracing::warn!(
                waited_ms = waited.as_millis() as u64,
                since_keyframe_ms = self
                    .last_keyframe
                    .map(|at| now.saturating_duration_since(at).as_millis() as u64),
                plis = self.plis,
                nacks = self.nacks,
                repaired = self.window.repaired,
                expired = self.window.expired_packets,
                window_resets = self.resets,
                packets_lost = self.stats.packets_lost(),
                "received video frozen: packets arrive but no keyframe restarted the picture"
            );
        }
        if waited >= RESYNC_AFTER
            && self
                .last_resync
                .is_none_or(|at| now.saturating_duration_since(at) >= RESYNC_AFTER)
        {
            self.last_resync = Some(now);
            self.resyncs += 1;
            self.window.restart();
            self.assembler = Assembler::new(self.assembler.codec());
            // Ask again at once rather than at the next interval.
            self.last_pli = None;
            tracing::warn!(
                waited_ms = waited.as_millis() as u64,
                resyncs = self.resyncs,
                "received video still frozen; the receive window and depacketizer start over"
            );
            return true;
        }
        false
    }
}

/// What the receiving side did so far, summed over its video sources, for the tally line of the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReceiveTally {
    pub video_bytes: u64,
    pub nacks: u64,
    pub plis: u64,
    /// Holes filled by a retransmission, and holes given up on.
    pub repaired: u64,
    pub expired: u64,
    /// Retransmissions (RFC 4588) bound to a source, retransmissions on an SSRC no source announced as its RTX
    /// SSRC, retransmissions of a packet the window no longer waits for (already there, given up on, older than
    /// the window, or of the codec the source switched away from), and video packets dropped for a payload type
    /// outside the codec table.
    pub rtx_received: u64,
    pub rtx_unknown_ssrc: u64,
    pub rtx_outside_window: u64,
    pub unknown_payload_type: u64,
    /// Retransmissions of a hole the window had already given up on (counted in `rtx_outside_window` too), and
    /// original video packets on an SSRC no source announced.
    pub rtx_late: u64,
    pub video_unknown_ssrc: u64,
    pub window_resets: u64,
    /// Transport-wide feedback messages built, and packets reported again after a message called them missing.
    pub feedback_reports: u64,
    pub feedback_late: u64,
    /// Statuses the transport-wide feedback reported as not received.
    pub feedback_missing: u64,
    pub receiver_reports: u64,
    /// Pictures DAVE could not open, pictures refused while the chain waited for a keyframe, pictures the decoder's
    /// queue had no room for, and keyframe requests from the decoder itself.
    pub dave_failures: u64,
    pub refused: u64,
    pub decoder_dropped: u64,
    pub decoder_lost: u64,
    /// Pictures of a user DAVE does not know yet, keyframes accepted, freezes over two seconds and their summed
    /// length, receive state restarted on a freeze, and decoders replaced after they stalled.
    pub dave_unknown: u64,
    pub keyframes: u64,
    pub freezes: u64,
    pub frozen_ms: u64,
    pub resyncs: u64,
    pub decoder_restarts: u64,
}

impl ReceiveTally {
    /// The counts since `earlier`, and the video payload rate in kbit/s over `elapsed`.
    pub fn since(&self, earlier: &Self, elapsed: Duration) -> (Self, u64) {
        let delta = Self {
            video_bytes: self.video_bytes.saturating_sub(earlier.video_bytes),
            nacks: self.nacks.saturating_sub(earlier.nacks),
            plis: self.plis.saturating_sub(earlier.plis),
            repaired: self.repaired.saturating_sub(earlier.repaired),
            expired: self.expired.saturating_sub(earlier.expired),
            rtx_received: self.rtx_received.saturating_sub(earlier.rtx_received),
            rtx_unknown_ssrc: self
                .rtx_unknown_ssrc
                .saturating_sub(earlier.rtx_unknown_ssrc),
            rtx_outside_window: self
                .rtx_outside_window
                .saturating_sub(earlier.rtx_outside_window),
            unknown_payload_type: self
                .unknown_payload_type
                .saturating_sub(earlier.unknown_payload_type),
            rtx_late: self.rtx_late.saturating_sub(earlier.rtx_late),
            video_unknown_ssrc: self
                .video_unknown_ssrc
                .saturating_sub(earlier.video_unknown_ssrc),
            window_resets: self.window_resets.saturating_sub(earlier.window_resets),
            feedback_reports: self
                .feedback_reports
                .saturating_sub(earlier.feedback_reports),
            feedback_late: self.feedback_late.saturating_sub(earlier.feedback_late),
            feedback_missing: self
                .feedback_missing
                .saturating_sub(earlier.feedback_missing),
            receiver_reports: self
                .receiver_reports
                .saturating_sub(earlier.receiver_reports),
            dave_failures: self.dave_failures.saturating_sub(earlier.dave_failures),
            refused: self.refused.saturating_sub(earlier.refused),
            decoder_dropped: self.decoder_dropped.saturating_sub(earlier.decoder_dropped),
            decoder_lost: self.decoder_lost.saturating_sub(earlier.decoder_lost),
            dave_unknown: self.dave_unknown.saturating_sub(earlier.dave_unknown),
            keyframes: self.keyframes.saturating_sub(earlier.keyframes),
            freezes: self.freezes.saturating_sub(earlier.freezes),
            frozen_ms: self.frozen_ms.saturating_sub(earlier.frozen_ms),
            resyncs: self.resyncs.saturating_sub(earlier.resyncs),
            decoder_restarts: self
                .decoder_restarts
                .saturating_sub(earlier.decoder_restarts),
        };
        let seconds = elapsed.as_secs_f64().max(0.001);
        let kbps = (delta.video_bytes as f64 * 8.0 / seconds / 1000.0).round() as u64;
        (delta, kbps)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InboundVideoSourceSnapshot {
    pub user: u64,
    pub ssrc: u32,
    pub rtx_ssrc: u32,
    pub codec: VideoCodec,
    pub payload_type: u8,
    pub packets_received: u64,
    pub packets_lost: u64,
    pub bytes_received: u64,
    pub jitter_ms: f32,
    pub nacks: u64,
    pub plis: u64,
}

impl Default for InboundVideoSourceSnapshot {
    fn default() -> Self {
        Self {
            user: 0,
            ssrc: 0,
            rtx_ssrc: 0,
            codec: VideoCodec::H264,
            payload_type: rtp::H264_PAYLOAD_TYPE,
            packets_received: 0,
            packets_lost: 0,
            bytes_received: 0,
            jitter_ms: 0.0,
            nacks: 0,
            plis: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DecodedVideoSnapshot {
    pub width: u32,
    pub height: u32,
    pub frames_received: u64,
    pub frames_decoded: u64,
    pub keyframes_decoded: u64,
    pub decoder_name: Option<String>,
}

/// RTP clock rates of the two media kinds.
const VIDEO_CLOCK: u32 = 90_000;
const AUDIO_CLOCK: u32 = 48_000;

/// RFC 3550 reception statistics of one source, for the receiver report: loss over the original packets only (a
/// repair through RTX is not a received original, as libwebrtc counts it), interarrival jitter (appendix A.8) and the
/// echo of the last sender report.
struct Stats {
    /// RTP clock rate: 90 kHz video, 48 kHz Opus.
    clock: u32,
    base: u32,
    highest: Option<u32>,
    received: u32,
    expected_prior: u32,
    received_prior: u32,
    /// Where arrival times are counted from, and the last relative transit time in clock units.
    epoch: Option<Instant>,
    transit: Option<u32>,
    last_timestamp: Option<u32>,
    /// Interarrival jitter times 16, as appendix A.8 keeps it.
    jitter: u32,
    /// The middle 32 bits of the last sender report's NTP time, and when it arrived.
    last_sender_report: Option<(u32, Instant)>,
    last_arrival: Option<Instant>,
}

/// A source that sent nothing for this long is left out of receiver reports (libwebrtc's `kStatisticsTimeoutMs`).
const STATISTICS_TIMEOUT: Duration = Duration::from_secs(8);

impl Stats {
    fn new(clock: u32) -> Self {
        Self {
            clock,
            base: 0,
            highest: None,
            received: 0,
            expected_prior: 0,
            received_prior: 0,
            epoch: None,
            transit: None,
            last_timestamp: None,
            jitter: 0,
            last_sender_report: None,
            last_arrival: None,
        }
    }

    fn observe(&mut self, sequence: u16, timestamp: u32, now: Instant) {
        self.received = self.received.wrapping_add(1);
        self.last_arrival = Some(now);
        let in_order = match self.highest {
            None => {
                self.base = u32::from(sequence);
                self.highest = Some(u32::from(sequence));
                true
            }
            Some(highest) => {
                let delta = sequence.wrapping_sub(highest as u16);
                if delta != 0 && delta < 0x8000 {
                    self.highest = Some(highest.wrapping_add(u32::from(delta)));
                    true
                } else if delta >= 0x8000
                    && (highest as u16).wrapping_sub(sequence)
                        > super::reorder::BACKWARD_RESTART_THRESHOLD
                {
                    // Stream sequence restart: re-baseline counters so RTCP RR loss does not spike.
                    self.base = u32::from(sequence);
                    self.highest = Some(u32::from(sequence));
                    self.received = 1;
                    self.expected_prior = 0;
                    self.received_prior = 0;
                    self.transit = None;
                    self.last_timestamp = None;
                    true
                } else {
                    false
                }
            }
        };
        // Jitter from packets in order with a new timestamp: the packets of one picture leave together.
        if in_order && self.last_timestamp != Some(timestamp) {
            self.last_timestamp = Some(timestamp);
            let epoch = *self.epoch.get_or_insert(now);
            let arrival = (now.saturating_duration_since(epoch).as_micros()
                * u128::from(self.clock)
                / 1_000_000) as u32;
            let transit = arrival.wrapping_sub(timestamp);
            if let Some(previous) = self.transit {
                let difference = (transit.wrapping_sub(previous) as i32).unsigned_abs();
                // J += (|D| - J) / 16, with J kept times 16.
                self.jitter = self
                    .jitter
                    .wrapping_add(difference)
                    .wrapping_sub((self.jitter + 8) >> 4);
            }
            self.transit = Some(transit);
        }
    }

    fn packets_lost(&self) -> u64 {
        let Some(highest) = self.highest else {
            return 0;
        };
        let expected = i64::from(highest.wrapping_sub(self.base).wrapping_add(1));
        (expected - i64::from(self.received)).max(0) as u64
    }

    fn jitter_ms(&self) -> f32 {
        (self.jitter >> 4) as f32 * 1000.0 / self.clock.max(1) as f32
    }

    /// The block for the interval since the last one, or `None` before the first packet.
    fn block(&mut self, ssrc: u32, now: Instant) -> Option<rtp::ReportBlock> {
        let highest = self.highest?;
        if self
            .last_arrival
            .is_none_or(|at| now.saturating_duration_since(at) >= STATISTICS_TIMEOUT)
        {
            return None;
        }
        let expected = highest.wrapping_sub(self.base).wrapping_add(1);
        let lost = i64::from(expected) - i64::from(self.received);
        let expected_interval = expected.wrapping_sub(self.expected_prior);
        let received_interval = self.received.wrapping_sub(self.received_prior);
        self.expected_prior = expected;
        self.received_prior = self.received;
        let lost_interval = i64::from(expected_interval) - i64::from(received_interval);
        let fraction = if expected_interval == 0 || lost_interval <= 0 {
            0
        } else {
            ((lost_interval << 8) / i64::from(expected_interval)).min(255) as u8
        };
        let (last_sender_report, delay) = self.last_sender_report.map_or((0, 0), |(middle, at)| {
            (
                middle,
                (now.saturating_duration_since(at).as_secs_f64() * 65_536.0) as u32,
            )
        });
        Some(rtp::ReportBlock {
            ssrc,
            fraction_lost: fraction,
            cumulative_lost: lost.clamp(-0x80_0000, 0x7f_ffff) as i32,
            highest,
            jitter: self.jitter >> 4,
            last_sender_report,
            delay,
        })
    }
}

pub(crate) struct Receivers {
    codecs: CodecTable,
    sources: Vec<Source>,
    audio: Vec<(u32, Stats)>,
    next_report: Option<Instant>,
    transport: Option<TransportFeedback>,
    receiver_reports: u64,
    /// What `hand_over` did with complete pictures; see `ReceiveTally`.
    handed: ReceiveTally,
    /// Decoding is paused (`VideoHub::set_decode_paused`): complete pictures are dropped and no keyframe is asked for.
    paused: bool,
    /// Last observed DAVE `(epochs, protocol)` so epoch transitions release held keyframe requests once.
    dave_key_state: Option<(u16, u16)>,
    /// The last SSRC a retransmission came on that no source announced, so each new one is logged once.
    unknown_rtx_ssrc: u32,
    /// Transport-wide feedback as it was before the back window (`TransportFeedback::drop_late`).
    #[cfg(test)]
    pub drop_late_feedback: bool,
}

impl Default for Receivers {
    fn default() -> Self {
        Self::with_codecs(CodecTable::h264_only(true))
    }
}

impl Receivers {
    pub fn with_codecs(codecs: CodecTable) -> Self {
        Self {
            codecs,
            sources: Vec::new(),
            audio: Vec::new(),
            next_report: None,
            transport: None,
            receiver_reports: 0,
            handed: ReceiveTally::default(),
            paused: false,
            dave_key_state: None,
            unknown_rtx_ssrc: 0,
            #[cfg(test)]
            drop_late_feedback: false,
        }
    }
    /// Binds a user's video and RTX SSRC (op 12). A user has one source; a new announcement replaces the old one.
    pub fn announce(&mut self, user: u64, ssrc: u32, rtx: u32) -> Result<(), &'static str> {
        if ssrc == 0 || rtx == 0 || ssrc == rtx {
            return Err("Invalid video SSRC assignment");
        }
        if self.sources.iter().any(|s| {
            (s.ssrc == ssrc || s.rtx == rtx || s.ssrc == rtx || s.rtx == ssrc) && s.user != user
        }) {
            return Err("Video SSRC already belongs to another user");
        }
        if let Some(existing) = self.sources.iter_mut().find(|s| s.user == user) {
            if existing.ssrc == ssrc {
                existing.rtx = rtx;
                return Ok(());
            }
            self.sources.retain(|s| s.user != user);
        }
        if self.sources.len() >= MAX_SOURCES {
            return Err("Too many video sources");
        }
        self.sources.push(Source::new(ssrc, rtx, user));
        Ok(())
    }

    /// The video and RTX SSRC bound to `user`, with the codec and media payload type its packets last came with.
    pub fn source_of(&self, user: u64) -> Option<(u32, u32, Option<VideoCodec>, u8)> {
        self.sources
            .iter()
            .find(|s| s.user == user)
            .map(|s| (s.ssrc, s.rtx, s.codec, s.payload_type))
    }

    /// A video packet whose payload type is outside the codec table, dropped before it reached a source.
    pub fn refuse_payload_type(&mut self) {
        self.handed.unknown_payload_type += 1;
    }

    pub fn remove(&mut self, user: u64) {
        self.sources.retain(|s| s.user != user);
    }

    /// Queues one authenticated video or video-RTX RTP packet accepted by `self.codecs`. Unknown SSRCs are dropped.
    pub fn push(&mut self, mut rtp: Rtp, now: Instant) {
        let (original, codec, media_pt, ssrc, sequence) =
            if let Some(codec) = self.codecs.lookup_media(rtp.payload_type) {
                (true, codec, rtp.payload_type, rtp.ssrc, rtp.sequence)
            } else if let Some(codec) = self.codecs.lookup_rtx(rtp.payload_type) {
                // RFC 4588: the original sequence number leads the payload.
                let Some(source) = self.sources.iter().find(|s| s.rtx == rtp.ssrc) else {
                    self.handed.rtx_unknown_ssrc += 1;
                    if std::mem::replace(&mut self.unknown_rtx_ssrc, rtp.ssrc) != rtp.ssrc {
                        let owner = self
                            .sources
                            .iter()
                            .find(|s| s.ssrc == rtp.ssrc.wrapping_sub(1));
                        tracing::debug!(
                            ssrc = rtp.ssrc,
                            payload_type = rtp.payload_type,
                            video_ssrc_before = owner.map_or(0, |s| s.ssrc),
                            announced_rtx_ssrc = owner.map_or(0, |s| s.rtx),
                            "retransmission on an SSRC no source announced"
                        );
                    }
                    return;
                };
                if rtp.payload.len() < 3 {
                    return;
                }
                self.handed.rtx_received += 1;
                let sequence = u16::from_be_bytes([rtp.payload[0], rtp.payload[1]]);
                rtp.payload.drain(..2);
                let media_pt = self
                    .codecs
                    .entry_for(codec)
                    .map_or(rtp::H264_PAYLOAD_TYPE, |e| e.payload_type);
                (false, codec, media_pt, source.ssrc, sequence)
            } else {
                self.handed.unknown_payload_type += 1;
                return;
            };
        let Some(source) = self.sources.iter_mut().find(|s| s.ssrc == ssrc) else {
            if original {
                self.handed.video_unknown_ssrc += 1;
            }
            return;
        };
        if source.codec.is_some_and(|known| known != codec) && source.window.is_behind(sequence) {
            // A straggler of the codec the sender switched away from (the sequence carries on across a switch):
            // switching back for it would throw the new codec's window away.
            source.window.stale_packets += 1;
            if !original {
                self.handed.rtx_outside_window += 1;
            }
            return;
        }
        if source.codec != Some(codec) {
            let switched = source.codec.is_some();
            if switched {
                tracing::info!(
                    user = source.user,
                    from = ?source.codec,
                    to = codec.wire_name(),
                    payload_type = media_pt,
                    "inbound video codec switched"
                );
            }
            source.codec = Some(codec);
            source.payload_type = media_pt;
            source.assembler = Assembler::new(codec);
            if switched {
                source.window = Window::default();
                source.awaiting = true;
                source.last_pli = None;
            }
        }
        if original {
            source.stats.observe(sequence, rtp.timestamp, now);
        }
        source.bytes_received += rtp.payload.len() as u64;
        let (stale, late) = (source.window.stale_packets, source.window.late_packets);
        let reset = source
            .window
            .push(sequence, rtp.timestamp, rtp.marker, &rtp.payload, now);
        if !original && source.window.stale_packets > stale {
            self.handed.rtx_outside_window += 1;
        }
        if !original && source.window.late_packets > late {
            self.handed.rtx_late += 1;
        }
        if reset {
            // A bound or sequence restart forced the window to give up on the chain.
            source.assembler = Assembler::new(codec);
            if !std::mem::replace(&mut source.awaiting, true) {
                source.last_pli = None;
            }
            source.resets += 1;
        }
    }

    /// Takes every access unit that is ready, in order per source.
    pub fn drain(&mut self, now: Instant, out: &mut Vec<Received>) {
        for source in &mut self.sources {
            loop {
                let (packet, lost) = source.window.pop(now);
                if lost {
                    source.awaiting = true;
                }
                let Some(packet) = packet else { break };
                if let Some(data) = source.assembler.push(
                    packet.sequence,
                    packet.timestamp,
                    packet.marker,
                    &packet.payload,
                ) {
                    out.push(Received {
                        user: source.user,
                        ssrc: source.ssrc,
                        codec: source.codec.unwrap_or(VideoCodec::H264),
                        timestamp: packet.timestamp,
                        data,
                    });
                }
                if std::mem::take(&mut source.assembler.lost) {
                    source.awaiting = true;
                }
            }
        }
    }

    /// One authenticated Opus packet, for the receiver report.
    pub fn observe_audio(&mut self, ssrc: u32, sequence: u16, timestamp: u32, now: Instant) {
        if let Some((_, stats)) = self.audio.iter_mut().find(|(known, _)| *known == ssrc) {
            stats.observe(sequence, timestamp, now);
        } else {
            if self.audio.len() >= MAX_AUDIO_SOURCES
                && let Some(oldest) =
                    (0..self.audio.len()).min_by_key(|i| self.audio[*i].1.last_arrival)
            {
                self.audio.swap_remove(oldest);
            }
            let mut stats = Stats::new(AUDIO_CLOCK);
            stats.observe(sequence, timestamp, now);
            self.audio.push((ssrc, stats));
        }
    }

    /// The transport-wide sequence number of any authenticated media packet (audio or video, extension 5).
    pub fn observe_transport(&mut self, ssrc: u32, sequence: Option<u16>, now: Instant) {
        let feedback = self
            .transport
            .get_or_insert_with(|| TransportFeedback::new(now.into_std()));
        #[cfg(test)]
        {
            feedback.drop_late = self.drop_late_feedback;
        }
        match sequence {
            Some(sequence) => feedback.receive(ssrc, sequence, now.into_std()),
            None => feedback.unnumbered += 1,
        }
    }

    /// Numbered and unnumbered media packets seen so far, for the log.
    pub fn transport_counts(&self) -> (u64, u64) {
        self.transport
            .as_ref()
            .map_or((0, 0), |feedback| (feedback.numbered, feedback.unnumbered))
    }

    /// A decrypted compound RTCP packet from the server: its sender reports are echoed in our receiver reports.
    pub fn sender_reports(&mut self, compound: &[u8], now: Instant) {
        for (ssrc, middle) in rtp::sender_reports(compound) {
            let stats = self
                .sources
                .iter_mut()
                .filter(|source| source.ssrc == ssrc)
                .map(|source| &mut source.stats)
                .chain(
                    self.audio
                        .iter_mut()
                        .filter(|(known, _)| *known == ssrc)
                        .map(|(_, stats)| stats),
                );
            for stats in stats {
                stats.last_sender_report = Some((middle, now));
            }
        }
    }

    /// Pauses or resumes decoding. While paused every source waits for a keyframe without asking for one, so the sender
    /// is not made to send keyframes nobody decodes; on resume each asks at once (no 200 ms wait), and pictures that
    /// predict from what was skipped are refused until the keyframe comes, so the decoder never sees a broken chain.
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        for source in &mut self.sources {
            source.awaiting = true;
            source.last_pli = None;
        }
    }

    /// A dropped or undecodable picture invalidates every later prediction until an IDR.
    pub fn require_keyframe(&mut self, user: u64) {
        for source in self.sources.iter_mut().filter(|s| s.user == user) {
            source.awaiting = true;
        }
    }

    /// An undecryptable picture breaks the reference chain, but PLIs and freeze resyncs are held
    /// until decryption recovers (or DAVE rotates epoch / the hold goes stale), avoiding a 200 ms
    /// PLI storm for keyframes that could not be decrypted yet.
    pub fn hold_keyframe_undecryptable(&mut self, user: u64, now: Instant) {
        for source in self.sources.iter_mut().filter(|s| s.user == user) {
            source.awaiting = true;
            source.last_undecryptable = Some(now);
            source.awaiting_since = None;
            source.freeze_warned = false;
            if !source.decrypt_held {
                source.decrypt_held = true;
                tracing::debug!(
                    user = source.user,
                    ssrc = source.ssrc,
                    "frames not decryptable: keyframe requests held until a frame decrypts"
                );
            }
        }
    }

    /// Releases held keyframe requests after a DAVE epoch/protocol transition so waiting sources
    /// can ask once immediately if no frame is arriving (or re-hold if the next frame still fails).
    fn release_decrypt_hold(&mut self) {
        for source in &mut self.sources {
            if std::mem::take(&mut source.decrypt_held) {
                source.last_undecryptable = None;
                if source.awaiting {
                    source.last_pli = None;
                }
            }
        }
    }

    /// Whether a decrypted access unit may go to the decoder: keyframes always, predictions only while the reference
    /// chain is intact.
    pub fn accept(&mut self, user: u64, keyframe: bool) -> bool {
        let Some(source) = self.sources.iter_mut().find(|s| s.user == user) else {
            return false;
        };
        if std::mem::take(&mut source.decrypt_held) {
            source.last_undecryptable = None;
            if !keyframe {
                source.last_pli = None;
            }
            tracing::debug!(
                user = source.user,
                ssrc = source.ssrc,
                keyframe,
                "frames decryptable again: releasing keyframe request hold"
            );
        }
        if keyframe {
            source.awaiting = false;
            source.keyframes_accepted += 1;
            source.last_keyframe = Some(Instant::now());
            return true;
        }
        !source.awaiting
    }

    /// The feedback to send now: NACKs for the holes that are due, a PLI per source that wants a keyframe (again every
    /// 200 ms while it waits), transport-wide feedback every 100 ms, and a receiver report a second. `own_ssrc` is our
    /// audio SSRC, the RTCP sender. Cheap enough to call on every arrival; most calls return nothing.
    pub fn feedback(&mut self, own_ssrc: u32, now: Instant) -> Vec<([u8; 8], Vec<u8>)> {
        let mut out = Vec::new();
        for source in &mut self.sources {
            if source.decrypt_held
                && source
                    .last_undecryptable
                    .is_some_and(|at| now.saturating_duration_since(at) >= DECRYPT_HOLD_STALE)
            {
                source.decrypt_held = false;
                source.last_undecryptable = None;
                source.last_pli = None;
            }
            // A paused source or one awaiting DAVE keys waits on purpose: that is not a freeze,
            // and its reorder window stays intact until decoding/decryption resumes.
            if self.paused || source.decrypt_held {
                source.awaiting_since = None;
                source.freeze_warned = false;
            } else {
                source.watch_freeze(now);
            }
            // Repairs of pictures that are dropped anyway are not asked for either.
            if !self.paused
                && let Some(nack) = source.window.nack(own_ssrc, source.ssrc, now)
            {
                source.nacks += 1;
                out.push(nack);
            }
            if source.awaiting
                && !self.paused
                && !source.decrypt_held
                && source
                    .last_pli
                    .is_none_or(|at| now.saturating_duration_since(at) >= PLI_INTERVAL)
            {
                source.last_pli = Some(now);
                source.plis += 1;
                let (header, body) = rtp::pli(own_ssrc, source.ssrc);
                out.push((header, body.to_vec()));
            }
        }
        if let Some(transport) = self.transport.as_mut() {
            out.extend(transport.due(own_ssrc, now.into_std()));
        }
        // A receiver report a second keeps the sender's rate control informed (RFC 3550; libwebrtc's video report
        // interval). Audio sources are reported with the video ones.
        if self.next_report.is_none_or(|at| now >= at) {
            self.next_report = Some(now + Duration::from_secs(1));
            let blocks: Vec<_> = self
                .sources
                .iter_mut()
                .filter_map(|s| s.stats.block(s.ssrc, now))
                .chain(
                    self.audio
                        .iter_mut()
                        .filter_map(|(ssrc, stats)| stats.block(*ssrc, now)),
                )
                .collect();
            if !blocks.is_empty() {
                let (header, body) = rtp::receiver_report(own_ssrc, &blocks);
                out.push((header, body));
                self.receiver_reports += 1;
            }
        }
        out
    }

    /// The receiving side's counts so far; sources that were removed take theirs with them.
    pub fn tally(&self) -> ReceiveTally {
        let mut tally = ReceiveTally {
            receiver_reports: self.receiver_reports,
            dave_failures: self.handed.dave_failures,
            refused: self.handed.refused,
            decoder_dropped: self.handed.decoder_dropped,
            decoder_lost: self.handed.decoder_lost,
            dave_unknown: self.handed.dave_unknown,
            decoder_restarts: self.handed.decoder_restarts,
            rtx_received: self.handed.rtx_received,
            rtx_unknown_ssrc: self.handed.rtx_unknown_ssrc,
            rtx_outside_window: self.handed.rtx_outside_window,
            unknown_payload_type: self.handed.unknown_payload_type,
            video_unknown_ssrc: self.handed.video_unknown_ssrc,
            rtx_late: self.handed.rtx_late,
            ..ReceiveTally::default()
        };
        if let Some(transport) = &self.transport {
            tally.feedback_reports = transport.reports;
            tally.feedback_late = transport.late;
            tally.feedback_missing = transport.missing;
        }
        for source in &self.sources {
            tally.video_bytes += source.bytes_received;
            tally.nacks += source.nacks;
            tally.plis += source.plis;
            tally.repaired += source.window.repaired;
            tally.expired += source.window.expired_packets;
            tally.window_resets += source.resets;
            tally.keyframes += source.keyframes_accepted;
            tally.freezes += source.freezes;
            tally.frozen_ms += source.frozen_ms;
            tally.resyncs += source.resyncs;
        }
        tally
    }

    pub fn audio_jitter_ms(&self, ssrc: u32) -> f32 {
        self.audio
            .iter()
            .find(|(known, _)| *known == ssrc)
            .map_or(0.0, |(_, stats)| stats.jitter_ms())
    }

    pub fn video_sources_snapshot(&self) -> Vec<InboundVideoSourceSnapshot> {
        self.sources
            .iter()
            .map(|s| InboundVideoSourceSnapshot {
                user: s.user,
                ssrc: s.ssrc,
                rtx_ssrc: s.rtx,
                codec: s.codec.unwrap_or(VideoCodec::H264),
                payload_type: s.payload_type,
                packets_received: u64::from(s.stats.received),
                packets_lost: s.stats.packets_lost(),
                bytes_received: s.bytes_received,
                jitter_ms: s.stats.jitter_ms(),
                nacks: s.nacks,
                plis: s.plis,
            })
            .collect()
    }
}

/// Opens every access unit that is complete and gives it to its decoder; the units a decoder cannot take, and the
/// sources whose decoder lost its reference, wait for a keyframe. Returns how many went to a decoder.
///
/// The call and the stream loops run this as soon as a packet arrives, not only on their 20 ms tick: on the tick a
/// 60 fps stream was handed over at 50 Hz, one picture in six landed on the same tick as the one before and was never
/// seen (`lossy::a_clean_stream_is_handed_over_evenly_only_when_drained_on_arrival`).
pub(crate) fn hand_over(
    receivers: &mut Receivers,
    decoders: &mut Decoders,
    dave: &mut crate::dave::Dave,
    now: Instant,
) -> u32 {
    let key_state = (dave.epochs(), dave.protocol());
    if receivers
        .dave_key_state
        .replace(key_state)
        .is_some_and(|prev| prev != key_state)
    {
        receivers.release_decrypt_hold();
    }
    let mut ready = Vec::new();
    receivers.drain(now, &mut ready);
    receivers.set_paused(decoders.hub.decode_paused());
    if receivers.paused {
        receivers.handed.refused += ready.len() as u64;
        return 0;
    }
    let mut offered = 0;
    for unit in ready {
        if !dave.contains(unit.user) {
            // The chain is broken for this user whatever comes next, but hold PLIs until DAVE knows them.
            receivers.handed.dave_unknown += 1;
            receivers.hold_keyframe_undecryptable(unit.user, now);
            continue;
        }
        let Ok(plain) = dave.decrypt(unit.user, davey::MediaType::VIDEO, &unit.data) else {
            receivers.handed.dave_failures += 1;
            receivers.hold_keyframe_undecryptable(unit.user, now);
            continue;
        };
        let keyframe = match unit.codec {
            VideoCodec::H264 => dc_media::h264::is_keyframe(&plain),
            VideoCodec::H265 => dc_media::hevc::is_keyframe(&plain),
            VideoCodec::Av1 => dc_media::av1_obu::is_keyframe(&plain),
        };
        if !receivers.accept(unit.user, keyframe) {
            receivers.handed.refused += 1;
            continue;
        }
        offered += 1;
        if decoders.offer(unit.user, unit.codec, plain, unit.timestamp, now) == Offer::Dropped {
            receivers.handed.decoder_dropped += 1;
            receivers.require_keyframe(unit.user);
        }
    }
    for user in decoders.take_lost() {
        receivers.handed.decoder_lost += 1;
        receivers.require_keyframe(user);
    }
    for user in decoders.take_stalled(now) {
        receivers.handed.decoder_restarts += 1;
        receivers.require_keyframe(user);
    }
    offered
}

/// An access unit and when its picture is due on screen.
struct Job {
    data: Vec<u8>,
    due: std::time::Instant,
}

#[derive(Default)]
struct DecoderStats {
    width: AtomicU32,
    height: AtomicU32,
    frames_received: AtomicU64,
    frames_decoded: AtomicU64,
    keyframes_decoded: AtomicU64,
    /// Decode calls that failed.
    errors: AtomicU64,
    backend: Mutex<Option<String>>,
}

struct Slot {
    codec: VideoCodec,
    /// Access units given to the decoder and pictures it gave back, when the stall check last looked, and since when
    /// units went in with no picture coming out.
    checked: (u64, u64),
    starved_since: Option<Instant>,
    send: mpsc::SyncSender<Job>,
    /// The decoder refused something and wants a keyframe.
    lost: Arc<AtomicBool>,
    playout: Playout,
    stats: Arc<DecoderStats>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        // Closing the channel ends the thread; it is not joined here so a slow hardware decoder cannot stall the
        // audio loop.
        let _ = self.thread.take();
    }
}

/// How an access unit fared at the decoders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    Queued,
    /// The queue was full or no decoder is available: the picture was dropped.
    Dropped,
}

/// Evaluates the live zero-copy D3D11VA decode gate from raw environment values.
///
/// Disabled when `GRAVECORD_VIDEO_RGB` is set (CPU BGRA comparison mode) or when `GRAVECORD_LIVE_HW_DECODE` is
/// explicitly turned off (`0`, `false`, `off`).
fn live_hw_decode_allowed(
    hw_decode: Option<&std::ffi::OsStr>,
    video_rgb: Option<&std::ffi::OsStr>,
) -> bool {
    if !cfg!(windows) || video_rgb.is_some() {
        return false;
    }
    let Some(raw) = hw_decode.and_then(|v| v.to_str()) else {
        return true;
    };
    !matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off"
    )
}

fn live_hw_decode_enabled() -> bool {
    live_hw_decode_allowed(
        std::env::var_os("GRAVECORD_LIVE_HW_DECODE").as_deref(),
        std::env::var_os("GRAVECORD_VIDEO_RGB").as_deref(),
    )
}

/// One decoder thread per source. A `LiveDecoder` is `!Send`, so each is created on its own thread.
pub(crate) struct Decoders {
    hub: VideoHub,
    kind: fn(u64) -> VideoSource,
    slots: HashMap<u64, Slot>,
    /// When a user's decoder last failed, and for which codec: a sender that switches codec after the failure (as
    /// it does once the failed codec leaves Op 14) gets a decoder for the new codec at once.
    failed: HashMap<u64, (VideoCodec, Instant)>,
    /// Non-H.264 codecs whose live decoder could not start; drained by the connection to update Op 14.
    unsupported: Vec<VideoCodec>,
}

impl Decoders {
    pub fn new(hub: VideoHub, kind: fn(u64) -> VideoSource) -> Self {
        Self {
            hub,
            kind,
            slots: HashMap::new(),
            failed: HashMap::new(),
            unsupported: Vec::new(),
        }
    }

    /// Codecs whose decoder failed to open since the last call (excluding H.264, which has a software fallback).
    pub fn take_unsupported(&mut self) -> Vec<VideoCodec> {
        std::mem::take(&mut self.unsupported)
    }

    /// Queues an access unit with RTP `timestamp`, complete at `now`, for its source's decoder, which shows the
    /// picture at its playout time (`playout.rs`).
    pub fn offer(
        &mut self,
        user: u64,
        codec: VideoCodec,
        data: Vec<u8>,
        timestamp: u32,
        now: Instant,
    ) -> Offer {
        if !self.hub.has_sink() {
            return Offer::Dropped;
        }
        if self.slots.get(&user).is_some_and(|slot| slot.codec != codec) {
            self.slots.remove(&user);
            self.failed.remove(&user);
        }
        if !self.slots.contains_key(&user) {
            if self.slots.len() >= MAX_DECODERS
                || self.failed.get(&user).is_some_and(|(failed, at)| {
                    *failed == codec && now.saturating_duration_since(*at) < DECODER_RETRY
                })
            {
                return Offer::Dropped;
            }
            match self.spawn(user, codec) {
                Some(slot) => {
                    self.slots.insert(user, slot);
                }
                None => {
                    self.failed.insert(user, (codec, now));
                    if codec != VideoCodec::H264 && !self.unsupported.contains(&codec) {
                        self.unsupported.push(codec);
                    }
                    return Offer::Dropped;
                }
            }
        }
        let Some(slot) = self.slots.get_mut(&user) else {
            return Offer::Dropped;
        };
        slot.stats.frames_received.fetch_add(1, Ordering::Relaxed);
        let due = slot.playout.due(timestamp, now).into_std();
        match slot.send.try_send(Job { data, due }) {
            Ok(()) => Offer::Queued,
            Err(mpsc::TrySendError::Full(_)) => Offer::Dropped,
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.slots.remove(&user);
                self.failed.insert(user, (codec, now));
                Offer::Dropped
            }
        }
    }

    /// Users whose decoder asked for a keyframe since the last call.
    pub fn take_lost(&mut self) -> Vec<u64> {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.lost.swap(false, Ordering::AcqRel))
            .map(|(user, _)| *user)
            .collect()
    }

    pub fn remove(&mut self, user: u64) {
        self.slots.remove(&user);
        self.failed.remove(&user);
    }

    /// Users whose decoder has been given access units for [`DECODER_STALL`] without giving back a picture. Their
    /// decoder is dropped (its thread ends) and a fresh one starts with the next keyframe.
    pub fn take_stalled(&mut self, now: Instant) -> Vec<u64> {
        let mut stalled = Vec::new();
        for (user, slot) in &mut self.slots {
            let fed = slot.stats.frames_received.load(Ordering::Relaxed);
            let decoded = slot.stats.frames_decoded.load(Ordering::Relaxed);
            let (was_fed, was_decoded) = std::mem::replace(&mut slot.checked, (fed, decoded));
            if decoded != was_decoded || fed == was_fed && slot.starved_since.is_none() {
                slot.starved_since = None;
                continue;
            }
            let since = *slot.starved_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= DECODER_STALL {
                tracing::warn!(
                    fed = fed - was_fed,
                    decoded,
                    errors = slot.stats.errors.load(Ordering::Relaxed),
                    stalled_ms = now.saturating_duration_since(since).as_millis() as u64,
                    "video decoder gives no pictures for its access units; starting a new one"
                );
                stalled.push(*user);
            }
        }
        for user in &stalled {
            self.slots.remove(user);
        }
        stalled
    }

    pub fn video_stats(&self, user: u64) -> Option<DecodedVideoSnapshot> {
        let slot = self.slots.get(&user)?;
        Some(DecodedVideoSnapshot {
            width: slot.stats.width.load(Ordering::Relaxed),
            height: slot.stats.height.load(Ordering::Relaxed),
            frames_received: slot.stats.frames_received.load(Ordering::Relaxed),
            frames_decoded: slot.stats.frames_decoded.load(Ordering::Relaxed),
            keyframes_decoded: slot.stats.keyframes_decoded.load(Ordering::Relaxed),
            decoder_name: slot
                .stats
                .backend
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        })
    }

    fn spawn(&self, user: u64, codec: VideoCodec) -> Option<Slot> {
        let (send, receive) = mpsc::sync_channel::<Job>(DECODER_QUEUE);
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        let hub = self.hub.clone();
        let source = (self.kind)(user);
        let stats = Arc::new(DecoderStats::default());
        let decoder_stats = Arc::clone(&stats);
        let (started_send, started) = mpsc::sync_channel::<bool>(1);
        let thread = std::thread::Builder::new()
            .name("dc-voice-decode".into())
            .spawn(move || {
                let _unthrottled = dc_media::throttle::Guard::acquire();
                let waiter = dc_media::throttle::Waiter::new();
                let use_live_gpu = live_hw_decode_enabled();
                let adapter_luid = hub.gpu_adapter_luid();
                let media_codec = codec.to_media();
                let opened = if use_live_gpu {
                    LiveDecoder::new_live_gpu(media_codec, adapter_luid)
                } else {
                    LiveDecoder::new(media_codec)
                };
                let mut decoder = match opened {
                    Ok(decoder) => {
                        *decoder_stats
                            .backend
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) =
                            Some(decoder.backend_name().to_owned());
                        let _ = started_send.send(true);
                        decoder
                    }
                    Err(error) => {
                        tracing::debug!(
                            codec = codec.wire_name(),
                            "video decoder unavailable: {error}"
                        );
                        let _ = started_send.send(false);
                        return;
                    }
                };
                let mut last_backend_name = decoder.backend_name();
                tracing::debug!(
                    codec = codec.wire_name(),
                    backend = last_backend_name,
                    d3d11 = decoder.uses_d3d11(),
                    adapter_luid = ?adapter_luid,
                    "video decoder started"
                );
                // Access units wait here for their playout time, less what a decode takes, using a high-resolution
                // waitable timer so waits don't round up to Windows' 15.6 ms system clock tick.
                let mut held: std::collections::VecDeque<Job> = std::collections::VecDeque::new();
                let mut cost = Duration::from_millis(5);
                // The colour the latest sequence/SPS header of the stream declared.
                let mut colour = dc_media::Colour::default();
                let mut eviction_pli_sent = false;
                loop {
                    loop {
                        match receive.try_recv() {
                            Ok(job) => held.push_back(job),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        }
                    }
                    let Some(front) = held.front() else {
                        match receive.recv() {
                            Ok(job) => {
                                held.push_back(job);
                                continue;
                            }
                            Err(_) => return,
                        }
                    };
                    let start = front.due.checked_sub(cost).unwrap_or(front.due);
                    let now = std::time::Instant::now();
                    if start > now && held.len() <= MAX_HELD {
                        waiter.sleep((start - now).min(HOLD_STEP));
                        continue;
                    }
                    let Some(job) = held.pop_front() else {
                        continue;
                    };
                    let decoding = std::time::Instant::now();
                    match codec {
                        VideoCodec::H264 => {
                            if let Some(sps) = dc_media::h264::nals(&job.data)
                                .find(|nal| nal[0] & 31 == dc_media::h264::NAL_SPS)
                            {
                                colour =
                                    dc_media::Colour::from_signal(dc_media::h264::video_signal(sps));
                            }
                        }
                        VideoCodec::H265 => {
                            if let Some(sps) = dc_media::h264::nals(&job.data)
                                .find(|nal| dc_media::hevc::nal_type(nal) == Some(dc_media::hevc::NAL_SPS))
                            {
                                colour =
                                    dc_media::Colour::from_signal(dc_media::hevc::video_signal(sps));
                            }
                        }
                        VideoCodec::Av1 => {
                            if let Some(signal) = dc_media::av1_obu::video_signal(&job.data) {
                                colour = dc_media::Colour::from_signal(Some(signal));
                            }
                        }
                    }
                    let is_key = match codec {
                        VideoCodec::H264 => dc_media::h264::is_keyframe(&job.data),
                        VideoCodec::H265 => dc_media::hevc::is_keyframe(&job.data),
                        VideoCodec::Av1 => dc_media::av1_obu::is_keyframe(&job.data),
                    };
                    match decoder.decode(&job.data) {
                        Ok(Some(picture)) => {
                            decoder_stats.width.store(picture.width, Ordering::Relaxed);
                            decoder_stats
                                .height
                                .store(picture.height, Ordering::Relaxed);
                            decoder_stats.frames_decoded.fetch_add(1, Ordering::Relaxed);
                            if is_key {
                                decoder_stats
                                    .keyframes_decoded
                                    .fetch_add(1, Ordering::Relaxed);
                            }
                            hub.deliver(RemoteFrame {
                                user,
                                source,
                                picture,
                                colour,
                            });
                        }
                        Ok(None) => {}
                        Err(DecodeError::NeedKeyframe | DecodeError::Failed) => {
                            decoder_stats.errors.fetch_add(1, Ordering::Relaxed);
                            flag.store(true, Ordering::Release);
                        }
                        Err(DecodeError::Invalid) => {}
                    }
                    let current_backend = decoder.backend_name();
                    if current_backend != last_backend_name {
                        last_backend_name = current_backend;
                        *decoder_stats
                            .backend
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = Some(current_backend.to_owned());
                    }
                    cost = (cost * 7 + decoding.elapsed()) / 8;
                    if decoder.needs_keyframe() {
                        flag.store(true, Ordering::Release);
                    }
                    if decoder.eviction_pending() {
                        if !eviction_pli_sent {
                            flag.store(true, Ordering::Release);
                            eviction_pli_sent = true;
                        }
                    } else {
                        eviction_pli_sent = false;
                    }
                }
            })
            .ok()?;
        started
            .recv_timeout(Duration::from_secs(10))
            .ok()
            .filter(|ok| *ok)?;
        Some(Slot {
            codec,
            checked: (0, 0),
            starved_since: None,
            send,
            lost,
            playout: Playout::default(),
            stats,
            thread: Some(thread),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rtp(payload_type: u8, ssrc: u32, sequence: u16, marker: bool, payload: &[u8]) -> Rtp {
        Rtp {
            payload_type,
            marker,
            ssrc,
            sequence,
            timestamp: 1000,
            transport_sequence: None,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn announcements_bind_one_source_per_user_within_limits() {
        let mut receivers = Receivers::default();
        receivers.announce(1, 10, 11).unwrap();
        receivers.announce(1, 10, 12).unwrap();
        assert!(
            receivers.announce(2, 10, 20).is_err(),
            "SSRC of another user"
        );
        assert!(receivers.announce(2, 20, 20).is_err());
        assert!(receivers.announce(2, 0, 21).is_err());
        receivers.announce(1, 30, 31).unwrap();
        assert!(receivers.sources.iter().any(|s| s.user == 1) && receivers.sources.len() == 1);
        for user in 2..=16u64 {
            receivers
                .announce(user, user as u32 * 100, user as u32 * 100 + 1)
                .unwrap();
        }
        assert!(
            receivers.announce(99, 9_000, 9_001).is_err(),
            "source limit"
        );
        receivers.remove(2);
        assert!(!receivers.sources.iter().any(|s| s.user == 2));
    }

    #[test]
    fn a_picture_flows_through_reorder_rtx_and_loss_recovery() {
        let now = Instant::now();
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        let mut out = Vec::new();

        // Keyframe in three packets, the middle one arrives by RTX after a NACK.
        receivers.push(rtp(101, 100, 1, false, &[0x7c, 0x85, 1]), now);
        receivers.push(rtp(101, 100, 3, true, &[0x7c, 0x45, 3]), now);
        receivers.drain(now, &mut out);
        assert!(out.is_empty());
        let feedback = receivers.feedback(7, now + Duration::from_millis(10));
        assert!(
            feedback.iter().any(|(header, _)| header[1] == 205),
            "a NACK for the hole"
        );
        assert!(
            feedback.iter().any(|(header, _)| header[1] == 206),
            "and a PLI: no keyframe yet"
        );
        let mut repair = vec![0, 2];
        repair.extend([0x7c, 0x05, 2]);
        receivers.push(
            rtp(102, 101, 900, false, &repair),
            now + Duration::from_millis(20),
        );
        receivers.drain(now + Duration::from_millis(20), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].user, 5);
        assert_eq!(out[0].data, [0, 0, 0, 1, 0x65, 1, 2, 3]);
        // A keyframe clears the wait; a delta picture is then accepted.
        assert!(receivers.accept(5, true));
        assert!(receivers.accept(5, false));
        receivers.require_keyframe(5);
        assert!(!receivers.accept(5, false));
        assert!(!receivers.accept(6, true), "unknown user");
    }

    #[test]
    fn a_paused_receiver_asks_for_no_keyframe_and_asks_at_once_on_resume() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let is_pli = |(header, _): &([u8; 8], Vec<u8>)| header[1] == 206 && header[0] & 31 == 1;
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        assert!(receivers.feedback(7, at(0)).iter().any(is_pli));
        assert!(receivers.accept(5, true));
        receivers.set_paused(true);
        for ms in [50, 300, 900] {
            assert!(
                !receivers.feedback(7, at(ms)).iter().any(is_pli),
                "no keyframe is asked for while paused"
            );
        }
        // A delta picture right after the pause predicts from skipped ones.
        assert!(!receivers.accept(5, false));
        receivers.set_paused(false);
        assert!(
            receivers.feedback(7, at(950)).iter().any(is_pli),
            "resuming asks at once"
        );
        assert!(!receivers.accept(5, false), "deltas wait for the keyframe");
        assert!(receivers.accept(5, true));
        assert!(receivers.accept(5, false));
    }

    #[test]
    fn reports_carry_loss_of_originals_jitter_sender_report_echo_and_transport_feedback() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        // Ten pictures 33 ms apart (3000 ticks at 90 kHz), the odd ones arriving 2 ms late; sequence 4 is lost and
        // comes back through RTX, which does not count as a received original.
        for n in 0..10u16 {
            if n == 4 {
                continue;
            }
            let mut packet = rtp(101, 100, n, true, &[0x41, 1]);
            packet.timestamp = u32::from(n) * 3000;
            let late = if n % 2 == 1 { 2 } else { 0 };
            receivers.push(packet, at(u64::from(n) * 100 / 3 + late));
            receivers.observe_transport(100, Some(n), at(u64::from(n) * 100 / 3 + late));
        }
        let mut repair = vec![0, 4];
        repair.extend([0x41, 1]);
        receivers.push(rtp(102, 101, 1, true, &repair), at(400));
        receivers.observe_audio(300, 7, 960, at(10));
        receivers.observe_audio(300, 8, 1920, at(30));
        // The server's sender report for the video source, 250 ms before the report.
        let mut report = vec![0x80, 200, 0, 6];
        report.extend(100u32.to_be_bytes());
        report.extend([0, 0, 0xab, 0xcd, 0x12, 0x34, 0, 0]);
        report.extend([0; 12]);
        receivers.sender_reports(&report, at(150));
        let feedback = receivers.feedback(7, at(400));
        let rr = feedback
            .iter()
            .find(|(header, _)| header[1] == 201)
            .expect("a receiver report");
        assert_eq!(rr.0[0] & 0x1f, 2, "video and audio blocks");
        let mut compound = rr.0.to_vec();
        compound.extend(&rr.1);
        let video = &rr.1[..24];
        assert_eq!(&video[..4], &100u32.to_be_bytes());
        assert_eq!(video[4], 25, "one original in ten lost: 25/256");
        assert_eq!(&video[5..8], &[0, 0, 1]);
        assert_eq!(&video[8..12], &9u32.to_be_bytes(), "highest sequence");
        let jitter = u32::from_be_bytes(video[12..16].try_into().unwrap());
        // About 2 ms (180 ticks) of alternating delay, smoothed over 1/16 steps.
        assert!((20..=180).contains(&jitter), "jitter {jitter}");
        assert_eq!(&video[16..20], &0xabcd_1234u32.to_be_bytes(), "LSR");
        let delay = u32::from_be_bytes(video[20..24].try_into().unwrap());
        assert!(
            (16_000..=17_000).contains(&delay),
            "DLSR of 250 ms: {delay}"
        );
        assert_eq!(&rr.1[24..28], &300u32.to_be_bytes());
        // Transport-wide feedback for the nine numbered packets, from our SSRC about the video source.
        let twcc = feedback
            .iter()
            .find(|(header, _)| header[0] == 0x8f && header[1] == 205)
            .expect("transport-wide feedback");
        assert_eq!(&twcc.0[4..8], &7u32.to_be_bytes());
        assert_eq!(&twcc.1[..4], &100u32.to_be_bytes());
        assert_eq!(
            &twcc.1[4..8],
            &[0, 0, 0, 10],
            "base 0, ten statuses with 4 lost"
        );
        assert!(
            receivers.feedback(7, at(450)).is_empty(),
            "nothing due 50 ms later"
        );
    }

    #[test]
    fn a_lost_packet_is_nacked_then_given_up_with_a_pli_and_the_tally_counts_it_all() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        // Each packet's transport-wide number is its RTP sequence less one, so a lost packet is a hole in both.
        let arrive =
            |receivers: &mut Receivers, sequence: u16, marker: bool, payload: &[u8], ms| {
                receivers.observe_transport(100, Some(sequence - 1), at(ms));
                receivers.push(rtp(101, 100, sequence, marker, payload), at(ms));
            };
        // A keyframe in three FU-A packets arrives whole and is accepted.
        arrive(&mut receivers, 1, false, &[0x7c, 0x85, 1], 0);
        arrive(&mut receivers, 2, false, &[0x7c, 0x05, 2], 0);
        arrive(&mut receivers, 3, true, &[0x7c, 0x45, 3], 0);
        let mut out = Vec::new();
        receivers.drain(at(0), &mut out);
        assert_eq!(out.len(), 1);
        assert!(receivers.accept(5, true));
        let first = receivers.feedback(7, at(1));
        assert!(
            first.iter().all(|(header, _)| header[1] != 206),
            "no PLI while the chain is intact"
        );
        // The next picture loses its middle packet: a NACK for 5 once the reorder grace has passed.
        arrive(&mut receivers, 4, false, &[0x7c, 0x81, 4], 33);
        arrive(&mut receivers, 6, true, &[0x7c, 0x41, 6], 34);
        receivers.drain(at(34), &mut out);
        assert_eq!(out.len(), 1, "the picture waits for its repair");
        let nacks: Vec<_> = receivers
            .feedback(7, at(45))
            .into_iter()
            .filter(|(header, _)| header[0] == 0x81 && header[1] == 205)
            .collect();
        assert_eq!(nacks.len(), 1);
        assert_eq!(&nacks[0].1[4..8], &[0, 5, 0, 0], "PID 5, no BLP");
        // No repair comes: past the repair budget the hole is given up, the chain is broken and a PLI goes out.
        receivers.drain(at(200), &mut out);
        assert_eq!(out.len(), 1, "a broken picture is not handed over");
        assert!(!receivers.accept(5, false));
        let late = receivers.feedback(7, at(200));
        let pli = late
            .iter()
            .find(|(header, _)| header[1] == 206)
            .expect("a PLI");
        assert_eq!(pli.0[0], 0x81, "FMT 1");
        assert_eq!(&pli.1[..], &100u32.to_be_bytes());
        let tally = receivers.tally();
        assert_eq!(tally.video_bytes, 15);
        assert_eq!((tally.plis, tally.repaired, tally.expired), (1, 0, 1));
        assert!(tally.nacks >= 1);
        assert!(tally.feedback_reports >= 1 && tally.receiver_reports >= 1);
        // Transport sequence 4 was never seen (packet 5 did not come), so a message reported it missing.
        let _ = receivers.feedback(7, at(400));
        assert_eq!(receivers.tally().feedback_missing, 1);
        let (delta, kbps) = tally.since(&ReceiveTally::default(), Duration::from_secs(1));
        assert_eq!((delta, kbps), (tally, 0));
        let (_, kbps) = ReceiveTally {
            video_bytes: 625_000,
            ..tally
        }
        .since(&tally, Duration::from_secs(1));
        assert_eq!(kbps, 5000);
    }

    #[test]
    fn a_source_frozen_while_packets_arrive_restarts_its_receive_state_and_keeps_asking() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        let mut out = Vec::new();
        // One keyframe, then the chain breaks (a picture the decoder refused, say) and only delta pictures follow.
        receivers.push(rtp(101, 100, 1, true, &[0x65, 1]), at(0));
        receivers.drain(at(0), &mut out);
        assert!(receivers.accept(5, true));
        receivers.require_keyframe(5);
        let mut plis = 0;
        for step in 1..=70u16 {
            let now = at(u64::from(step) * 100);
            receivers.push(rtp(101, 100, 1 + step, true, &[0x41, 1]), now);
            receivers.drain(now, &mut out);
            plis += receivers
                .feedback(7, now)
                .iter()
                .filter(|(header, _)| header[1] == 206)
                .count();
            if step == 25 {
                let tally = receivers.tally();
                assert_eq!(
                    (tally.freezes, tally.resyncs),
                    (1, 0),
                    "warned at two seconds"
                );
            }
        }
        let tally = receivers.tally();
        assert_eq!(tally.freezes, 1, "one freeze, warned once");
        assert_eq!(tally.resyncs, 2, "restarted at three and at six seconds");
        assert!(plis >= 30, "keyframe requests went on throughout: {plis}");
        // A keyframe ends the freeze; its length is counted.
        assert!(receivers.accept(5, true));
        let _ = receivers.feedback(7, at(7_100));
        let tally = receivers.tally();
        assert_eq!((tally.keyframes, tally.frozen_ms), (2, 7_000));
        // A source that sends nothing is paused, not frozen.
        receivers.require_keyframe(5);
        let _ = receivers.feedback(7, at(9_000));
        let _ = receivers.feedback(7, at(20_000));
        assert_eq!(receivers.tally().resyncs, 2);
    }

    #[test]
    fn a_paused_source_is_not_frozen_and_resumes_with_a_fresh_keyframe_and_watch() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let is_pli = |(header, _): &([u8; 8], Vec<u8>)| header[1] == 206 && header[0] & 31 == 1;
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        let mut out = Vec::new();
        receivers.push(rtp(101, 100, 1, true, &[0x65, 1]), at(0));
        receivers.drain(at(0), &mut out);
        assert!(receivers.accept(5, true));
        let mut sequence = 1u16;
        // Ten seconds paused while the sender keeps sending delta pictures: no freeze, no restart, no request.
        receivers.set_paused(true);
        for step in 1..=100u64 {
            let now = at(step * 100);
            sequence += 1;
            receivers.push(rtp(101, 100, sequence, true, &[0x41, 1]), now);
            receivers.drain(now, &mut out);
            assert!(!receivers.feedback(7, now).iter().any(is_pli));
        }
        let tally = receivers.tally();
        assert_eq!(
            (tally.freezes, tally.resyncs),
            (0, 0),
            "a pause is not a freeze"
        );
        // Resumed with a decoder state that is stale: a keyframe is asked for at once, deltas wait for it.
        receivers.set_paused(false);
        let resumed = at(10_050);
        assert!(
            receivers.feedback(7, resumed).iter().any(is_pli),
            "asked at once"
        );
        assert!(!receivers.accept(5, false));
        // The freeze watch starts from the resume: no keyframe for 2 s after it is a freeze, not before.
        for step in 1..=25u64 {
            let now = resumed + Duration::from_millis(step * 100);
            sequence += 1;
            receivers.push(rtp(101, 100, sequence, true, &[0x41, 1]), now);
            receivers.drain(now, &mut out);
            let _ = receivers.feedback(7, now);
            let warned = receivers.tally().freezes;
            if step < 20 {
                assert_eq!(warned, 0, "not frozen {} ms after the resume", step * 100);
            }
        }
        assert_eq!(receivers.tally().freezes, 1, "frozen 2 s after the resume");
        // The keyframe ends it; only the time since the resume counts as frozen.
        assert!(receivers.accept(5, true));
        let _ = receivers.feedback(7, resumed + Duration::from_millis(2_600));
        let tally = receivers.tally();
        assert!(
            (2_000..=2_600).contains(&tally.frozen_ms),
            "frozen from the resume: {}",
            tally.frozen_ms
        );
        assert!(receivers.accept(5, false));
    }

    #[test]
    fn plis_are_capped_and_rtx_of_strangers_is_ignored() {
        let now = Instant::now();
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        let first = receivers.feedback(7, now);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0[1], 206);
        assert!(
            receivers
                .feedback(7, now + Duration::from_millis(100))
                .is_empty()
        );
        assert_eq!(
            receivers
                .feedback(7, now + Duration::from_millis(500))
                .len(),
            1
        );
        // Unknown RTX SSRC, short RTX, unknown payload type and unknown media SSRC change nothing.
        receivers.push(rtp(102, 555, 1, true, &[0, 1, 2]), now);
        receivers.push(rtp(102, 101, 1, true, &[0, 1]), now);
        receivers.push(rtp(96, 100, 1, true, &[0x41, 1]), now);
        receivers.push(rtp(101, 999, 1, true, &[0x41, 1]), now);
        let mut out = Vec::new();
        receivers.drain(now, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn retransmissions_follow_an_rtx_ssrc_an_announcement_moves_and_the_tally_counts_the_rest() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        receivers.push(rtp(101, 100, 1, false, &[0x7c, 0x85, 1]), at(0));
        receivers.push(rtp(101, 100, 3, true, &[0x7c, 0x45, 3]), at(0));
        assert!(
            !receivers.feedback(7, at(20)).is_empty(),
            "the hole is asked for"
        );
        // A later op 12 names another RTX SSRC for the same video SSRC.
        receivers.announce(5, 100, 105).unwrap();
        assert_eq!(
            receivers.source_of(5).map(|(v, r, ..)| (v, r)),
            Some((100, 105))
        );
        receivers.push(rtp(102, 101, 1, false, &[0, 2, 0x7c, 0x05, 2]), at(40));
        assert_eq!(
            receivers.tally().rtx_unknown_ssrc,
            1,
            "the old RTX SSRC is no longer bound"
        );
        receivers.push(rtp(102, 105, 1, false, &[0, 2, 0x7c, 0x05, 2]), at(50));
        receivers.push(rtp(102, 105, 2, false, &[0, 2, 0x7c, 0x05, 2]), at(60));
        // A payload type the gate refused, one that reached the receiver without a table entry, and media on an SSRC
        // no op 12 named.
        receivers.refuse_payload_type();
        receivers.push(rtp(96, 100, 4, true, &[0x41, 1]), at(60));
        receivers.push(rtp(101, 300, 1, true, &[0x41, 1]), at(60));
        let tally = receivers.tally();
        assert_eq!(
            (
                tally.repaired,
                tally.rtx_received,
                tally.rtx_outside_window,
                tally.unknown_payload_type,
                tally.video_unknown_ssrc,
                tally.rtx_late
            ),
            (1, 2, 1, 2, 1, 0),
            "the repair on the new RTX SSRC fills the hole; its duplicate is outside the window"
        );
        let mut out = Vec::new();
        receivers.drain(at(60), &mut out);
        assert_eq!(out.len(), 1, "the repaired picture is whole");
        // Packet 4 never comes: the window gives up on it, and its retransmission then arrives late.
        receivers.push(rtp(101, 100, 5, true, &[0x41, 5]), at(100));
        receivers.drain(at(700), &mut out);
        receivers.push(rtp(102, 105, 3, false, &[0, 4, 0x41, 4]), at(710));
        let tally = receivers.tally();
        assert_eq!(
            (tally.rtx_received, tally.rtx_outside_window, tally.rtx_late),
            (3, 2, 1),
            "a retransmission of a hole given up on is late"
        );
    }

    #[test]
    fn a_failed_codec_does_not_hold_back_the_decoder_for_the_codec_the_sender_switches_to() {
        use dc_media::synthetic::Generator;
        let hub = VideoHub::new();
        hub.set_sink(Some(Arc::new(|_| {})));
        let mut decoders = Decoders::new(hub, VideoSource::Stream);
        let now = Instant::now();
        // The H.265 decoder could not open; the sender then switches to H.264 within a few hundred milliseconds.
        decoders.failed.insert(1, (VideoCodec::H265, now));
        let mut generator = Generator::new(160, 120, 15, 300_000).unwrap();
        let frame = generator.next(false).unwrap().unwrap();
        assert_eq!(
            decoders.offer(1, VideoCodec::H265, frame.data.clone(), 0, now),
            Offer::Dropped,
            "the failed codec waits out its retry"
        );
        assert_eq!(
            decoders.offer(
                1,
                VideoCodec::H264,
                frame.data,
                0,
                now + Duration::from_millis(150)
            ),
            Offer::Queued,
            "the new codec starts at once"
        );
    }

    #[test]
    fn decoders_drop_without_a_sink_and_decode_with_one() {
        use dc_media::synthetic::Generator;
        let hub = VideoHub::new();
        let mut decoders = Decoders::new(hub.clone(), |_| VideoSource::Camera);
        let mut generator = Generator::new(160, 120, 15, 300_000).unwrap();
        let frame = generator.next(false).unwrap().unwrap();
        let now = Instant::now();
        assert_eq!(
            decoders.offer(1, VideoCodec::H264, frame.data.clone(), 0, now),
            Offer::Dropped
        );

        let (send, receive) = mpsc::channel();
        hub.set_sink(Some(Arc::new(move |f| {
            let _ = send.send(f);
        })));
        assert_eq!(
            decoders.offer(1, VideoCodec::H264, frame.data, 0, now),
            Offer::Queued
        );
        let decoded = receive.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((decoded.user, decoded.source), (1, VideoSource::Camera));
        assert_eq!((decoded.picture.width, decoded.picture.height), (160, 120));

        // A delta picture without a reference asks for a keyframe.
        let mut fresh = Decoders::new(hub, |_| VideoSource::Camera);
        let delta = generator.next(false).unwrap().unwrap();
        assert!(!delta.keyframe);
        assert_eq!(
            fresh.offer(2, VideoCodec::H264, delta.data, 0, now),
            Offer::Queued
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if fresh.take_lost() == [2] {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the decoder never asked for a keyframe");
    }

    #[test]
    fn backward_sequence_restart_resets_stats_and_recovers_without_freeze() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let is_pli = |(header, _): &([u8; 8], Vec<u8>)| header[1] == 206 && header[0] & 31 == 1;
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        let mut out = Vec::new();
        // Establish healthy stream at sequence 25_000..=25_005.
        for offset in 0..=5u16 {
            let nal = if offset == 0 { 0x65 } else { 0x41 };
            let mut pkt = rtp(101, 100, 25_000 + offset, true, &[nal, 1]);
            pkt.timestamp = 90_000 + u32::from(offset) * 3000;
            receivers.push(pkt, at(u64::from(offset) * 33));
        }
        receivers.drain(at(200), &mut out);
        assert_eq!(out.len(), 6);
        assert!(receivers.accept(5, true));
        // Consume the initial receiver report at t = 200 ms.
        let _ = receivers.feedback(7, at(200));
        // Stream restarts backward by 24_905 packets (> 10_000) with a delta packet first.
        out.clear();
        let mut restarted_delta = rtp(101, 100, 100, true, &[0x41, 2]);
        restarted_delta.timestamp = 3000;
        receivers.push(restarted_delta, at(233));
        receivers.drain(at(233), &mut out);
        assert_eq!(
            out.len(),
            1,
            "assembler reset allows restarted packet immediately"
        );
        assert!(!receivers.accept(5, false), "delta refused until keyframe");
        let fb = receivers.feedback(7, at(233));
        assert!(
            fb.iter().any(is_pli),
            "PLI requested immediately on restart"
        );
        // Follow with a fresh keyframe and a couple of deltas.
        out.clear();
        for offset in 1..=3u16 {
            let nal = if offset == 1 { 0x65 } else { 0x41 };
            let mut pkt = rtp(101, 100, 100 + offset, true, &[nal, 3]);
            pkt.timestamp = 3000 + u32::from(offset) * 3000;
            receivers.push(pkt, at(233 + u64::from(offset) * 33));
        }
        receivers.drain(at(400), &mut out);
        assert_eq!(out.len(), 3);
        assert!(receivers.accept(5, true));
        assert!(receivers.accept(5, false));
        // Receiver report past the 1 s interval must show 0 loss and highest = 103.
        let report_fb = receivers.feedback(7, at(1_300));
        let rr = report_fb
            .iter()
            .find(|(header, _)| header[1] == 201)
            .expect("receiver report");
        let video = &rr.1[..24];
        assert_eq!(video[4], 0, "no bogus fraction_lost after seq restart");
        assert_eq!(&video[5..8], &[0, 0, 0], "no bogus cumulative_lost");
        assert_eq!(&video[8..12], &103u32.to_be_bytes());
        let tally = receivers.tally();
        assert_eq!(
            (tally.window_resets, tally.resyncs, tally.freezes),
            (1, 0, 0)
        );
    }

    #[test]
    fn undecryptable_dave_frames_hold_pli_and_freeze_resync_until_ready() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let is_pli = |(header, _): &([u8; 8], Vec<u8>)| header[1] == 206 && header[0] & 31 == 1;
        let hub = VideoHub::new();
        let mut decoders = Decoders::new(hub, |_| VideoSource::Camera);
        let mut receivers = Receivers::default();
        receivers.announce(5, 100, 101).unwrap();
        let mut dave = crate::dave::Dave::new(1, 3).unwrap();

        // Phase 1: user 5 unknown to DAVE for 3 s, then known but failing decryption for another 3 s.
        let mut seq = 1u16;
        let mut plis = 0usize;
        for step in 0..60u64 {
            let now = at(step * 100);
            if step == 30 {
                dave.connect(&[5]).unwrap();
            }
            let mut pkt = rtp(101, 100, seq, true, &[0x41, 0xde, 0xad]);
            pkt.timestamp = u32::from(seq) * 3000;
            seq += 1;
            receivers.push(pkt, now);
            assert_eq!(hand_over(&mut receivers, &mut decoders, &mut dave, now), 0);
            plis += receivers
                .feedback(7, now)
                .iter()
                .filter(|f| is_pli(f))
                .count();
        }
        let tally = receivers.tally();
        assert_eq!(plis, 0, "no 200 ms PLI storm while frames cannot decrypt");
        assert_eq!(tally.dave_unknown, 30);
        assert_eq!(tally.dave_failures, 30);
        assert_eq!(
            (tally.freezes, tally.resyncs),
            (0, 0),
            "reorder window must not be wiped while DAVE keys are missing"
        );

        // Phase 2: DAVE becomes able to pass/decrypt frames; a delta frame decrypts and arms immediate PLI.
        dave.start_unencrypted();
        let mut delta = rtp(101, 100, seq, true, &[0x41, 1, 2]);
        delta.timestamp = u32::from(seq) * 3000;
        seq += 1;
        receivers.push(delta, at(6_050));
        assert_eq!(
            hand_over(&mut receivers, &mut decoders, &mut dave, at(6_050)),
            0,
            "delta still refused until keyframe"
        );
        assert!(
            receivers.feedback(7, at(6_050)).iter().any(is_pli),
            "immediate PLI once DAVE becomes ready"
        );

        // Phase 2b: same-epoch recovery (no protocol/epoch change) releases hold on first decrypted
        // delta and requests a keyframe immediately even within PLI_INTERVAL.
        receivers.hold_keyframe_undecryptable(5, at(6_060));
        assert!(!receivers.feedback(7, at(6_080)).iter().any(is_pli));
        let mut delta2 = rtp(101, 100, seq, true, &[0x41, 3, 4]);
        delta2.timestamp = u32::from(seq) * 3000;
        seq += 1;
        receivers.push(delta2, at(6_090));
        assert_eq!(
            hand_over(&mut receivers, &mut decoders, &mut dave, at(6_090)),
            0
        );
        assert!(
            receivers.feedback(7, at(6_090)).iter().any(is_pli),
            "immediate PLI when a delta frame decrypts after hold"
        );

        // Phase 3: a fresh undecryptable frame followed by 5 s of silence expires the stale hold.
        receivers.hold_keyframe_undecryptable(5, at(6_100));
        assert!(
            !receivers.feedback(7, at(11_099)).iter().any(is_pli),
            "still held just under 5 s staleness"
        );
        assert!(
            receivers.feedback(7, at(11_100)).iter().any(is_pli),
            "stale hold releases at 5 s"
        );
        let _ = seq;
    }

    #[test]
    fn live_hw_decode_kill_switch_and_adapter_luid_hub() {
        use std::ffi::OsStr;
        assert_eq!(live_hw_decode_allowed(None, None), cfg!(windows));
        assert_eq!(
            live_hw_decode_allowed(Some(OsStr::new("1")), None),
            cfg!(windows)
        );
        assert!(!live_hw_decode_allowed(Some(OsStr::new("0")), None));
        assert!(!live_hw_decode_allowed(Some(OsStr::new("false")), None));
        assert!(!live_hw_decode_allowed(Some(OsStr::new("OFF")), None));
        assert!(!live_hw_decode_allowed(None, Some(OsStr::new("1"))));
        assert!(!live_hw_decode_allowed(
            Some(OsStr::new("1")),
            Some(OsStr::new(""))
        ));

        let hub = VideoHub::new();
        assert_eq!(hub.gpu_adapter_luid(), None);
        hub.set_gpu_adapter_luid(Some(0));
        assert_eq!(hub.gpu_adapter_luid(), Some(0));
        hub.set_gpu_adapter_luid(Some(0x0000_0001_0000_F123));
        assert_eq!(hub.gpu_adapter_luid(), Some(0x0000_0001_0000_F123));
        hub.set_gpu_adapter_luid(None);
        assert_eq!(hub.gpu_adapter_luid(), None);
    }

    #[test]
    fn receivers_dispatch_dynamic_codecs_and_switch_mid_stream() {
        let caps = dc_media::VideoCapabilities {
            av1: dc_media::CodecSupport {
                encode: true,
                decode: true,
            },
            hevc: dc_media::CodecSupport {
                encode: true,
                decode: true,
            },
            h264: dc_media::CodecSupport {
                encode: true,
                decode: true,
            },
        };
        let table = CodecTable::build(caps, crate::signal::DisabledCodecs::default(), true);
        let av1 = table.entry_for(VideoCodec::Av1).unwrap();
        let h265 = table.entry_for(VideoCodec::H265).unwrap();
        let h264 = table.entry_for(VideoCodec::H264).unwrap();
        assert_eq!(
            (av1.payload_type, h265.payload_type, h264.payload_type),
            (101, 103, 105)
        );

        let now = Instant::now();
        let mut receivers = Receivers::with_codecs(table);
        receivers.announce(5, 100, 101).unwrap();
        let mut out = Vec::new();

        // Start on H.265 (single IDR_W_RADL NAL type 19 -> header bytes [0x26, 0x01]).
        let mut pkt = rtp(h265.payload_type, 100, 1, true, &[0x26, 0x01, 0xaa, 0xbb]);
        pkt.timestamp = 3000;
        receivers.push(pkt, now);
        receivers.drain(now, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].codec, VideoCodec::H265);
        assert_eq!(out[0].data, [0, 0, 0, 1, 0x26, 0x01, 0xaa, 0xbb]);
        assert!(receivers.accept(5, true));
        assert_eq!(receivers.video_sources_snapshot()[0].codec, VideoCodec::H265);
        assert_eq!(
            receivers.video_sources_snapshot()[0].payload_type,
            h265.payload_type
        );

        // Mid-stream switch to AV1 (PT 101): aggregation header W=1 (0x10) + Sequence Header OBU (0x08, 0x11, 0x22).
        out.clear();
        let mut av1_pkt = rtp(av1.payload_type, 100, 2, true, &[0x18, 0x08, 0x11, 0x22]);
        av1_pkt.timestamp = 6000;
        receivers.push(av1_pkt, now + Duration::from_millis(33));
        receivers.drain(now + Duration::from_millis(33), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].codec, VideoCodec::Av1);
        // Switching codecs resets awaiting to true so deltas wait for a keyframe.
        assert!(!receivers.accept(5, false));
        assert!(receivers.accept(5, true));
        assert_eq!(receivers.video_sources_snapshot()[0].codec, VideoCodec::Av1);
        assert_eq!(
            receivers.video_sources_snapshot()[0].payload_type,
            av1.payload_type
        );

        // Mid-stream switch to H.264 (PT 105).
        out.clear();
        let mut h264_pkt = rtp(h264.payload_type, 100, 3, true, &[0x65, 0x01]);
        h264_pkt.timestamp = 9000;
        receivers.push(h264_pkt, now + Duration::from_millis(66));
        receivers.drain(now + Duration::from_millis(66), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].codec, VideoCodec::H264);
        assert_eq!(out[0].data, [0, 0, 0, 1, 0x65, 0x01]);
        assert!(receivers.accept(5, true));

        // Stragglers of the codec the sender left, an original and a retransmission, do not switch it back.
        receivers.push(
            rtp(av1.payload_type, 100, 2, true, &[0x18, 0x08, 0x11, 0x22]),
            now + Duration::from_millis(70),
        );
        receivers.push(
            rtp(
                av1.rtx_payload_type,
                101,
                1,
                true,
                &[0, 2, 0x18, 0x08, 0x11, 0x22],
            ),
            now + Duration::from_millis(71),
        );
        assert_eq!(
            receivers.video_sources_snapshot()[0].codec,
            VideoCodec::H264
        );
        assert!(
            receivers.accept(5, false),
            "the H.264 chain goes on without waiting for another keyframe"
        );
        assert_eq!(receivers.tally().rtx_outside_window, 1);
    }
}
