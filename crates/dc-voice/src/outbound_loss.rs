//! Live outbound packet-loss tracking from both Transport-CC feedback (`PT=205, FMT=15`) and RTCP
//! reception reports (`PT=200 | 201`), shared by voice calls (`session`) and Go Live streams (`stream_conn`).

use crate::bwe::PacketResult;
use crate::rtc_stats::ReceiverReportStats;
use crate::rtp::OutboundReportBlock;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;
use tokio::time::Instant;

/// Sliding window for TWCC packet acknowledgements and losses.
const TWCC_WINDOW: Duration = Duration::from_secs(3);
/// Grace period before a TWCC-missing packet is counted as lost, matching late-packet reordering.
const TWCC_REORDER_GRACE: Duration = Duration::from_millis(250);
/// How long an RTCP SR/RR loss sample stays fresh once reports arrive.
const RR_FRESHNESS: Duration = Duration::from_secs(5);
/// Cadence for periodic `OutboundLoss` event emissions while measuring over TWCC.
const EMIT_INTERVAL: Duration = Duration::from_secs(1);
/// Hard cap on tracked per-packet TWCC entries to bound memory even under extreme packet rates.
const MAX_TRACKED_PACKETS: usize = 8192;
/// Recent RTCP Sender Report NTP timestamps retained per session for RTT calculation.
const MAX_SR_TIMESTAMPS: usize = 16;

#[derive(Clone, Copy)]
struct TwccPacket {
    ssrc: u32,
    observed_at: Instant,
    acked: bool,
    first_missing: Option<Instant>,
    counted_lost: bool,
}

#[derive(Clone, Copy)]
struct RrSourceState {
    last_cumulative_lost: i32,
    last_highest_seq: u32,
    cumulative_lost_u64: u64,
    last_percent: f32,
    last_at: Instant,
    last_rtt: Option<(Duration, Instant)>,
}

/// Tracks outbound packet delivery outcomes per session and per SSRC.
#[derive(Default)]
pub(crate) struct OutboundLossTracker {
    ever_measured: bool,
    twcc_packets: BTreeMap<u64, TwccPacket>,
    twcc_cumulative_lost: HashMap<u32, u64>,
    rr_by_ssrc: HashMap<u32, RrSourceState>,
    sent_sr_times: VecDeque<(u32, u32, Instant)>,
    last_emitted_at: Option<Instant>,
}

impl OutboundLossTracker {
    /// Records the NTP middle bits of an outgoing RTCP Sender Report for RTT computation when echoed in RR `LSR`.
    pub fn record_sender_report(&mut self, ssrc: u32, ntp_middle: u32, now: Instant) {
        self.sent_sr_times.push_back((ssrc, ntp_middle, now));
        while self.sent_sr_times.len() > MAX_SR_TIMESTAMPS {
            self.sent_sr_times.pop_front();
        }
    }

    /// Feeds resolved Transport-CC feedback outcomes (`SentHistory::feedback`) into the sliding window.
    pub fn observe_transport(&mut self, packets: &[PacketResult], now: Instant) {
        if packets.is_empty() {
            return;
        }
        self.ever_measured = true;
        for packet in packets {
            match packet.received {
                Some(_) => {
                    if let Some(entry) = self.twcc_packets.get_mut(&packet.seq_id) {
                        if entry.counted_lost {
                            let total = self.twcc_cumulative_lost.entry(entry.ssrc).or_insert(0);
                            *total = total.saturating_sub(1);
                        }
                        entry.acked = true;
                        entry.first_missing = None;
                        entry.counted_lost = false;
                        entry.observed_at = now;
                    } else {
                        self.twcc_packets.insert(
                            packet.seq_id,
                            TwccPacket {
                                ssrc: packet.ssrc,
                                observed_at: now,
                                acked: true,
                                first_missing: None,
                                counted_lost: false,
                            },
                        );
                    }
                }
                None => {
                    if let Some(entry) = self.twcc_packets.get_mut(&packet.seq_id) {
                        // Already acknowledged or already awaiting/counted as missing: keep original `first_missing`.
                        if !entry.acked && entry.first_missing.is_none() {
                            entry.first_missing = Some(now);
                        }
                    } else {
                        self.twcc_packets.insert(
                            packet.seq_id,
                            TwccPacket {
                                ssrc: packet.ssrc,
                                observed_at: now,
                                acked: false,
                                first_missing: Some(now),
                                counted_lost: false,
                            },
                        );
                    }
                }
            }
            while self.twcc_packets.len() > MAX_TRACKED_PACKETS {
                if let Some((_, oldest)) = self.twcc_packets.pop_first()
                    && !oldest.acked
                    && !oldest.counted_lost
                    && oldest
                        .first_missing
                        .is_some_and(|at| now.saturating_duration_since(at) >= TWCC_REORDER_GRACE)
                {
                    *self.twcc_cumulative_lost.entry(oldest.ssrc).or_insert(0) += 1;
                }
            }
        }
    }

    /// Feeds one parsed RTCP SR/RR reception report block matching one of our SSRCs.
    pub fn observe_report_block(&mut self, block: OutboundReportBlock, now: Instant) {
        self.ever_measured = true;
        let fraction_pct = f32::from(block.fraction_lost) * 100.0 / 256.0;
        let cum_u64 = u64::try_from(block.cumulative_lost).unwrap_or(0);
        let rtt = (block.last_sender_report != 0)
            .then(|| {
                self.sent_sr_times
                    .iter()
                    .rev()
                    .find(|(ssrc, mid, _)| *ssrc == block.ssrc && *mid == block.last_sender_report)
                    .map(|(_, _, sent_at)| {
                        let elapsed = now.saturating_duration_since(*sent_at);
                        let delay = Duration::from_secs_f64(f64::from(block.delay) / 65_536.0);
                        elapsed.saturating_sub(delay)
                    })
            })
            .flatten()
            .filter(|rtt| !rtt.is_zero());

        let (prev_cum, prev_rtt, delta_pct) = if let Some(prev) = self.rr_by_ssrc.get(&block.ssrc) {
            let expected_delta = block.highest_seq.wrapping_sub(prev.last_highest_seq);
            let delta_pct = if expected_delta > 0 && expected_delta < 0x8000_0000 {
                let lost_delta =
                    i64::from(block.cumulative_lost) - i64::from(prev.last_cumulative_lost);
                if lost_delta > 0 {
                    ((lost_delta as f32) / (expected_delta as f32)).clamp(0.0, 1.0) * 100.0
                } else {
                    0.0
                }
            } else {
                0.0
            };
            (prev.cumulative_lost_u64, prev.last_rtt, delta_pct)
        } else {
            (0, None, 0.0)
        };

        let percent = fraction_pct.max(delta_pct).clamp(0.0, 100.0);
        self.rr_by_ssrc.insert(
            block.ssrc,
            RrSourceState {
                last_cumulative_lost: block.cumulative_lost,
                last_highest_seq: block.highest_seq,
                cumulative_lost_u64: prev_cum.max(cum_u64),
                last_percent: percent,
                last_at: now,
                last_rtt: rtt.map(|sample| (sample, now)).or(prev_rtt),
            },
        );
    }

    /// A fresh RTT measured from an echo of our sender report for this media source.
    pub fn receiver_rtt(&self, ssrc: u32, now: Instant) -> Option<Duration> {
        let (rtt, at) = self.rr_by_ssrc.get(&ssrc)?.last_rtt?;
        (now.saturating_duration_since(at) <= RR_FRESHNESS).then_some(rtt)
    }

    fn settle_and_prune(&mut self, now: Instant) {
        for pkt in self.twcc_packets.values_mut() {
            if !pkt.acked
                && !pkt.counted_lost
                && pkt
                    .first_missing
                    .is_some_and(|at| now.saturating_duration_since(at) >= TWCC_REORDER_GRACE)
            {
                pkt.counted_lost = true;
                *self.twcc_cumulative_lost.entry(pkt.ssrc).or_insert(0) += 1;
            }
        }
        self.twcc_packets
            .retain(|_, pkt| now.saturating_duration_since(pkt.observed_at) <= TWCC_WINDOW);
    }

    /// Current outbound packet loss rate across the call or stream connection in percent (`0.0..=100.0`).
    /// Returns `None` until at least one RTCP feedback or reception report has been observed.
    pub fn current_percent(&mut self, now: Instant) -> Option<f32> {
        if !self.ever_measured {
            return None;
        }
        self.settle_and_prune(now);

        let mut acked = 0u64;
        let mut lost = 0u64;
        for pkt in self.twcc_packets.values() {
            if pkt.acked {
                acked += 1;
            } else if pkt.counted_lost {
                lost += 1;
            }
        }
        let twcc_pct =
            (acked + lost > 0).then(|| (lost as f32 * 100.0 / (acked + lost) as f32).clamp(0.0, 100.0));

        let rr_pct = self
            .rr_by_ssrc
            .values()
            .filter(|rr| now.saturating_duration_since(rr.last_at) <= RR_FRESHNESS)
            .map(|rr| rr.last_percent)
            .reduce(f32::max);

        Some(match (twcc_pct, rr_pct) {
            (Some(t), Some(r)) => t.max(r),
            (Some(t), None) => t,
            (None, Some(r)) => r,
            (None, None) => 0.0,
        })
    }

    /// Emits an updated loss percentage if forced (e.g. RR received) or at least [`EMIT_INTERVAL`] has elapsed.
    pub fn poll_emit(&mut self, now: Instant, force: bool) -> Option<f32> {
        if !force
            && self
                .last_emitted_at
                .is_some_and(|at| now.saturating_duration_since(at) < EMIT_INTERVAL)
        {
            return None;
        }
        let percent = self.current_percent(now)?;
        self.last_emitted_at = Some(now);
        Some(percent)
    }

    /// Cumulative packets lost for `ssrc` (the larger of RR cumulative lost and settled TWCC losses).
    pub fn packets_lost(&mut self, ssrc: u32, now: Instant) -> u64 {
        self.settle_and_prune(now);
        let rr_lost = self
            .rr_by_ssrc
            .get(&ssrc)
            .map_or(0, |rr| rr.cumulative_lost_u64);
        let twcc_lost = self.twcc_cumulative_lost.get(&ssrc).copied().unwrap_or(0);
        rr_lost.max(twcc_lost)
    }

    /// Per-SSRC outbound loss fraction in `0.0..=1.0` for RTC telemetry snapshots.
    pub fn fraction_lost(&mut self, ssrc: u32, now: Instant) -> f32 {
        self.settle_and_prune(now);

        let mut acked = 0u64;
        let mut lost = 0u64;
        for pkt in self.twcc_packets.values() {
            if pkt.ssrc == ssrc {
                if pkt.acked {
                    acked += 1;
                } else if pkt.counted_lost {
                    lost += 1;
                }
            }
        }
        let twcc_frac = if acked + lost > 0 {
            (lost as f32 / (acked + lost) as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let rr_frac = self
            .rr_by_ssrc
            .get(&ssrc)
            .filter(|rr| now.saturating_duration_since(rr.last_at) <= RR_FRESHNESS)
            .map_or(0.0, |rr| (rr.last_percent / 100.0).clamp(0.0, 1.0));

        twcc_frac.max(rr_frac)
    }

    /// Fresh RTCP receiver report summaries for [`crate::rtc_stats::TransportStats::receiver_reports`].
    pub fn receiver_reports(&self, now: Instant, bitrate_bps: u32) -> Vec<ReceiverReportStats> {
        let mut out: Vec<_> = self
            .rr_by_ssrc
            .iter()
            .filter(|(_, rr)| now.saturating_duration_since(rr.last_at) <= RR_FRESHNESS)
            .map(|(&ssrc, rr)| ReceiverReportStats {
                user_id: 0,
                ssrc,
                bitrate_bps,
                fraction_lost: (rr.last_percent / 100.0).clamp(0.0, 1.0),
                rtt_ms: rr.last_rtt.map(|(rtt, _)| rtt.as_millis() as u64),
            })
            .collect();
        out.sort_by_key(|r| r.ssrc);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bwe::{SentHistory, TransportCc};

    #[test]
    fn twcc_only_measures_outbound_loss_and_ignores_reordered_late_packets() {
        let start = Instant::now();
        let mut history = SentHistory::default();
        let mut tracker = OutboundLossTracker::default();
        let ssrc = 0x1234_5678;

        for n in 0..10u64 {
            history.sent_with_ssrc(ssrc, 200, start + Duration::from_millis(n * 20));
        }

        // Report 1: 8 acked, 2 missing (seqs 2 and 7).
        let report1 = TransportCc {
            base: 0,
            reference: 0,
            count: 0,
            arrivals: vec![
                Some(0),
                Some(20_000),
                None,
                Some(60_000),
                Some(80_000),
                Some(100_000),
                Some(120_000),
                None,
                Some(160_000),
                Some(180_000),
            ],
        };
        let packets1 = history.feedback(&report1);
        tracker.observe_transport(&packets1, start + Duration::from_millis(200));
        // Before grace period elapses, missing packets are not prematurely counted as lost.
        assert_eq!(
            tracker.current_percent(start + Duration::from_millis(300)),
            Some(0.0)
        );

        // Seq 2 arrives late within the grace window (reordering).
        let late_report = TransportCc {
            base: 2,
            reference: 2,
            count: 1,
            arrivals: vec![Some(5_000), None, None, None, None, None],
        };
        let late_packets = history.feedback(&late_report);
        // Overlapping None for seq 7 must not reset its first_missing timestamp.
        tracker.observe_transport(&late_packets, start + Duration::from_millis(350));

        // After TWCC_REORDER_GRACE from seq 7's first_missing (200 ms + 250 ms = 450 ms):
        // 9 acked, 1 lost -> 10.0%.
        let at = start + Duration::from_millis(460);
        let pct = tracker.current_percent(at).unwrap();
        assert!((pct - 10.0).abs() < 0.01, "expected 10.0%, got {pct}");
        assert_eq!(tracker.packets_lost(ssrc, at), 1);
        assert!((tracker.fraction_lost(ssrc, at) - 0.1).abs() < 0.001);

        // Even if seq 7 later arrives after being counted lost, cumulative lost decrements cleanly.
        let late7 = TransportCc {
            base: 7,
            reference: 5,
            count: 2,
            arrivals: vec![Some(10_000)],
        };
        let packets7 = history.feedback(&late7);
        tracker.observe_transport(&packets7, at + Duration::from_millis(20));
        let recovered_at = at + Duration::from_millis(30);
        assert_eq!(tracker.packets_lost(ssrc, recovered_at), 0);
        assert_eq!(tracker.current_percent(recovered_at), Some(0.0));
    }

    #[test]
    fn rr_zero_fraction_does_not_clobber_active_twcc_loss() {
        let start = Instant::now();
        let mut history = SentHistory::default();
        let mut tracker = OutboundLossTracker::default();
        let ssrc = 77;

        for n in 0..4u64 {
            history.sent_with_ssrc(ssrc, 200, start + Duration::from_millis(n * 20));
        }
        let report = TransportCc {
            base: 0,
            reference: 0,
            count: 0,
            arrivals: vec![Some(0), Some(20_000), None, Some(60_000)],
        };
        let packets = history.feedback(&report);
        tracker.observe_transport(&packets, start + Duration::from_millis(100));

        // After grace expires, TWCC measures 25.0% loss.
        let settled = start + Duration::from_millis(400);
        assert!((tracker.current_percent(settled).unwrap() - 25.0).abs() < 0.01);

        // Server sends an RR claiming fraction_lost = 0; TWCC's 25.0% loss must win!
        tracker.observe_report_block(
            OutboundReportBlock {
                sender_ssrc: 1,
                ssrc,
                fraction_lost: 0,
                cumulative_lost: 0,
                highest_seq: 100,
                jitter: 0,
                last_sender_report: 0,
                delay: 0,
            },
            settled + Duration::from_millis(50),
        );
        let pct = tracker
            .poll_emit(settled + Duration::from_millis(50), true)
            .unwrap();
        assert!((pct - 25.0).abs() < 0.01, "expected 25.0%, got {pct}");
    }

    #[test]
    fn rr_cumulative_delta_catches_sub_fraction_loss_and_standalone_rr_emits_immediately() {
        let start = Instant::now();
        let mut tracker = OutboundLossTracker::default();
        let ssrc = 42;

        // First RR: 100 packets, 0 lost -> 0.0%, emits immediately on force=true.
        tracker.observe_report_block(
            OutboundReportBlock {
                sender_ssrc: 1,
                ssrc,
                fraction_lost: 0,
                cumulative_lost: 0,
                highest_seq: 100,
                jitter: 0,
                last_sender_report: 0,
                delay: 0,
            },
            start,
        );
        assert_eq!(tracker.poll_emit(start, true), Some(0.0));

        // Second RR: 1 out of 400 packets lost (~0.25%), fraction_lost rounds to 0/256 (0%),
        // but cumulative_lost delta is 1 / 400 = 0.25%.
        let t1 = start + Duration::from_millis(200);
        tracker.observe_report_block(
            OutboundReportBlock {
                sender_ssrc: 1,
                ssrc,
                fraction_lost: 0,
                cumulative_lost: 1,
                highest_seq: 500,
                jitter: 0,
                last_sender_report: 0,
                delay: 0,
            },
            t1,
        );
        let pct = tracker.poll_emit(t1, true).unwrap();
        assert!((pct - 0.25).abs() < 0.01, "expected ~0.25%, got {pct}");
        assert_eq!(tracker.packets_lost(ssrc, t1), 1);
    }

    #[test]
    fn loss_decays_to_zero_after_window_when_link_recovers_or_sender_goes_silent() {
        let start = Instant::now();
        let mut history = SentHistory::default();
        let mut tracker = OutboundLossTracker::default();
        let ssrc = 99;

        for n in 0..4u64 {
            history.sent_with_ssrc(ssrc, 200, start + Duration::from_millis(n * 20));
        }
        let lossy = TransportCc {
            base: 0,
            reference: 0,
            count: 0,
            arrivals: vec![Some(0), None, Some(40_000), Some(60_000)],
        };
        let packets = history.feedback(&lossy);
        tracker.observe_transport(&packets, start + Duration::from_millis(100));
        assert!((tracker.current_percent(start + Duration::from_millis(400)).unwrap() - 25.0).abs() < 0.01);

        // Advance past TWCC_WINDOW: all old entries expire, reporting 0.0% without discarding cumulative counter.
        let expired = start + Duration::from_millis(3200);
        assert_eq!(tracker.current_percent(expired), Some(0.0));
        assert_eq!(tracker.packets_lost(ssrc, expired), 1);
    }

    #[test]
    fn sender_report_rtt_echo_populates_receiver_report_stats() {
        let start = Instant::now();
        let mut tracker = OutboundLossTracker::default();
        let ssrc = 55;
        let ntp_mid = crate::rtp::ntp_middle(0x1122_3344, 0x5566_7788);
        tracker.record_sender_report(ssrc, ntp_mid, start);

        // RR arrives 120 ms after SR with DLSR = 20 ms (1311 ticks of 1/65536 s) -> ~100 ms RTT.
        let recv_at = start + Duration::from_millis(120);
        tracker.observe_report_block(
            OutboundReportBlock {
                sender_ssrc: 1,
                ssrc,
                fraction_lost: 26, // ~10.16%
                cumulative_lost: 5,
                highest_seq: 250,
                jitter: 4,
                last_sender_report: ntp_mid,
                delay: 1311,
            },
            recv_at,
        );
        let reports = tracker.receiver_reports(recv_at, 64_000);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].ssrc, ssrc);
        assert_eq!(reports[0].bitrate_bps, 64_000);
        assert!((reports[0].fraction_lost - (26.0 / 256.0)).abs() < 0.001);
        let rtt = reports[0]
            .rtt_ms
            .expect("RTT must be computed from SR echo");
        assert!((98..=101).contains(&rtt), "expected ~100ms RTT, got {rtt}");
        assert_eq!(
            tracker.receiver_rtt(ssrc, recv_at).unwrap().as_millis(),
            u128::from(rtt)
        );
        assert_eq!(tracker.receiver_rtt(ssrc + 1, recv_at), None);
        assert_eq!(
            tracker.receiver_rtt(ssrc, recv_at + RR_FRESHNESS + Duration::from_millis(1)),
            None
        );
    }
}
