//! Display-only speaking activity; never gates or changes transmitted audio.
//!
//! Adapted from Serein `crates/discord-voice/src/activity.rs` (`hold`, `hold_at`),
//! MIT OR Apache-2.0. The input gate and preview meter were dropped.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;
use tokio::time::Instant;

/// Hold window for inbound remote voice packets (matches the 200 ms `hold` window plus one 20 ms frame of jitter).
pub(crate) const REMOTE_PACKET_HOLD: Duration = Duration::from_millis(220);
/// Maximum spacing between consecutive 20 ms `OPUS_SILENCE_PACKET` frames considered a continuous open-gate stream.
const CONTINUOUS_SILENCE_GAP: Duration = Duration::from_millis(60);

/// Parses Voice Gateway op 5 `speaking` payload into whether the `VOICE` flag (bit 0) is set.
/// Accepts both Discord's integer bitmask (`1` voice, `2` soundshare, `4` priority) and legacy booleans.
pub(crate) fn parse_speaking_voice(value: &serde_json::Value) -> Option<bool> {
    if let Some(flag) = value.as_bool() {
        return Some(flag);
    }
    value.as_u64().map(|bits| (bits & 1) != 0)
}

#[derive(Default)]
struct RemotePeer {
    active_until: Option<Instant>,
    last_packet: Option<Instant>,
    consecutive_silence: u8,
}

/// Tracks remote peers whose voice gate is currently open (e.g. holding push-to-talk with quiet background noise
/// or noise-suppressed silence that sits below [`hold`]'s -45 dBFS energy floor).
///
/// Discord senders only stream 20 ms Opus packets while transmitting (PTT held + release delay, or VAD gate open),
/// followed by [`crate::capture::CLOSING_SILENCE`] (5) `[0xF8, 0xFF, 0xFE]` silence frames when closing a spurt.
/// Sparse 1–2 byte Opus DTX TOC-only frames are ignored so idle WebRTC clients never light the ring.
#[derive(Default)]
pub(crate) struct RemoteSpeaking {
    peers: HashMap<u64, RemotePeer>,
}

impl RemoteSpeaking {
    pub(crate) fn on_speaking_op(&mut self, user: u64, voice_speaking: bool, now: Instant) {
        if voice_speaking {
            let peer = self.peers.entry(user).or_default();
            peer.active_until = Some(now + REMOTE_PACKET_HOLD);
            peer.consecutive_silence = 0;
        } else if let Some(peer) = self.peers.get_mut(&user) {
            peer.active_until = None;
            peer.consecutive_silence = 0;
        }
    }

    pub(crate) fn on_audio_packet(&mut self, user: u64, opus: &[u8], now: Instant) {
        if opus.len() <= 2 {
            return;
        }
        let peer = self.peers.entry(user).or_default();
        if opus == davey::OPUS_SILENCE_PACKET {
            if peer
                .last_packet
                .is_some_and(|prev| now.saturating_duration_since(prev) <= CONTINUOUS_SILENCE_GAP)
            {
                peer.consecutive_silence = peer.consecutive_silence.saturating_add(1);
            } else {
                peer.consecutive_silence = 1;
            }
            if peer.consecutive_silence > crate::capture::CLOSING_SILENCE {
                peer.active_until = Some(now + REMOTE_PACKET_HOLD);
            }
        } else {
            peer.consecutive_silence = 0;
            peer.active_until = Some(now + REMOTE_PACKET_HOLD);
        }
        peer.last_packet = Some(now);
    }

    pub(crate) fn collect_active(&self, now: Instant, out: &mut BTreeSet<u64>) {
        for (&user, peer) in &self.peers {
            if peer.active_until.is_some_and(|until| now < until) {
                out.insert(user);
            }
        }
    }

    pub(crate) fn remove(&mut self, user: u64) {
        self.peers.remove(&user);
    }

    pub(crate) fn clear(&mut self) {
        self.peers.clear();
    }
}

/// Remote speakers: about -45 dBFS mean energy over one 960-sample frame.
pub(crate) fn hold(energy: f32, previous: u8) -> u8 {
    if energy.is_finite() && energy > 960.0 * 0.000_031_623 {
        10 // 200 ms at the transport's 20 ms cadence.
    } else {
        previous.saturating_sub(1)
    }
}

/// Hold ticks (at 20 ms cadence) after the voice gate closes in voice-activity mode, absorbing single-tick capture
/// jitter when alone in a call while keeping local ring onset instantaneous.
const LOCAL_GATE_HOLD_TICKS: u8 = 2;

/// This client's own speaking indicator, from the newest frame the voice gate let out this tick.
///
/// Official Discord lights the local speaking ring directly from the voice gate (PTT key + `pttReleaseDelay`, or
/// VAD / manual sensitivity threshold in `gate.rs`), never a second hardcoded energy floor after the gate. Putting a
/// second `-45 dBFS` floor here caused quiet speech, AGC ramp-up, and manual thresholds below `-45 dB` to transmit
/// audio to remote peers while leaving the local green ring dark until the user spoke loudly.
///
/// `bridge_jitter` holds the ring across a tick without frames. Only alone in a call: while sending, the pacer hands
/// back the spurt's last voice frame until it closes, so the ring goes dark with the speaking update the server gets.
pub(crate) fn local_hold(latest: Option<&crate::Frame>, bridge_jitter: bool, previous: u8) -> u8 {
    if !bridge_jitter {
        return u8::from(latest.is_some());
    }
    if latest.is_some() {
        LOCAL_GATE_HOLD_TICKS
    } else {
        previous.saturating_sub(1)
    }
}

pub(crate) fn energy(frame: &crate::Frame) -> f32 {
    frame.iter().filter(|s| s.is_finite()).map(|s| s * s).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_holds_for_ten_frames() {
        let loud = energy(&[0.1; 960]);
        let quiet = energy(&[0.001; 960]);
        assert_eq!(hold(loud, 0), 10);
        assert_eq!(hold(quiet, 10), 9);
        assert_eq!(hold(f32::NAN, 1), 0);
    }

    #[test]
    fn local_speaking_follows_voice_gate_for_both_ptt_and_vad() {
        let quiet_speech = [0.002; 960]; // ~-54 dBFS: below old -45 dBFS floor, but voice gate opened and sent it
        let loud = [0.1; 960];
        // Sending (or push to talk): lit while the pacer hands back a frame, dark the tick it stops.
        assert!(local_hold(Some(&quiet_speech), false, 0) > 0);
        assert!(local_hold(Some(&loud), false, 0) > 0);
        assert_eq!(local_hold(None, false, 10), 0);
        // Alone in a call with voice activity: lights immediately on the very first open-gate frame (even quiet
        // speech below -45 dBFS), holds briefly across single-tick jitter, and clears cleanly once the gate closes.
        assert_eq!(local_hold(Some(&quiet_speech), true, 0), LOCAL_GATE_HOLD_TICKS);
        assert_eq!(local_hold(Some(&loud), true, 0), LOCAL_GATE_HOLD_TICKS);
        assert_eq!(local_hold(None, true, LOCAL_GATE_HOLD_TICKS), LOCAL_GATE_HOLD_TICKS - 1);
        assert_eq!(local_hold(None, true, 1), 0);
    }

    #[test]
    fn remote_ptt_quiet_packets_light_speaking_and_clear_after_release() {
        let mut tracker = RemoteSpeaking::default();
        let t0 = Instant::now();
        let mut active = BTreeSet::new();

        // Background noise Opus packet (not DTX, not closing silence): lights immediately even if quiet.
        let noise_pkt = [0x78u8, 0x01, 0x02, 0x03, 0x04, 0x05];
        tracker.on_audio_packet(42, &noise_pkt, t0);
        tracker.collect_active(t0 + Duration::from_millis(100), &mut active);
        assert!(active.contains(&42));

        // 5 closing OPUS_SILENCE_PACKET frames at 20 ms cadence must NOT extend past the original hold.
        for i in 1..=5u64 {
            tracker.on_audio_packet(42, &davey::OPUS_SILENCE_PACKET, t0 + Duration::from_millis(i * 20));
        }
        active.clear();
        tracker.collect_active(t0 + REMOTE_PACKET_HOLD, &mut active);
        assert!(!active.contains(&42));
    }

    #[test]
    fn remote_ptt_continuous_silence_stream_stays_lit_until_release_or_op5_stop() {
        let mut tracker = RemoteSpeaking::default();
        let t0 = Instant::now();
        let mut active = BTreeSet::new();

        // Explicit op 5 speaking=1 lights the ring immediately; continuous 20 ms silence (>5 frames, e.g. Krisp on PTT) keeps it lit.
        tracker.on_speaking_op(99, true, t0);
        for i in 0..12u64 {
            tracker.on_audio_packet(99, &davey::OPUS_SILENCE_PACKET, t0 + Duration::from_millis(i * 20));
        }
        tracker.collect_active(t0 + Duration::from_millis(240), &mut active);
        assert!(active.contains(&99));

        // Explicit op 5 speaking=0 clears immediately, and trailing silence frames do not re-light it.
        tracker.on_speaking_op(99, false, t0 + Duration::from_millis(240));
        tracker.on_audio_packet(99, &davey::OPUS_SILENCE_PACKET, t0 + Duration::from_millis(260));
        active.clear();
        tracker.collect_active(t0 + Duration::from_millis(260), &mut active);
        assert!(!active.contains(&99));

        // Sparse 1–2 byte Opus DTX TOC-only packets never light speaking.
        tracker.on_audio_packet(77, &[0xF8], t0);
        tracker.on_audio_packet(77, &[0xF8, 0x00], t0 + Duration::from_millis(20));
        active.clear();
        tracker.collect_active(t0 + Duration::from_millis(20), &mut active);
        assert!(!active.contains(&77));

        assert_eq!(parse_speaking_voice(&serde_json::json!(1)), Some(true));
        assert_eq!(parse_speaking_voice(&serde_json::json!(5)), Some(true));
        assert_eq!(parse_speaking_voice(&serde_json::json!(2)), Some(false));
        assert_eq!(parse_speaking_voice(&serde_json::json!(0)), Some(false));
        assert_eq!(parse_speaking_voice(&serde_json::json!(true)), Some(true));
        assert_eq!(parse_speaking_voice(&serde_json::json!(false)), Some(false));
        assert_eq!(parse_speaking_voice(&serde_json::Value::Null), None);
    }
}
