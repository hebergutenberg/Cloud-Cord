//! A media path whose outbound half stopped: the server keeps sending its receiver reports and REMB on the socket, but
//! no transport-wide feedback describes what we send any more. Every packet we send carries a transport-wide number and
//! the server answers each with feedback about every 100 ms, so a path that carried feedback and then goes silent while
//! media still leaves is one the server no longer hears. A stream in that state stays frozen for its viewers until the
//! share is started again: the encoder, the pacer and the socket's receive side all look healthy.
//!
//! The recovery follows the official client's two steps for a media path it no longer trusts. First a fast UDP
//! reconnect (`fastUdpReconnect` in modules 31595 and 921747, `discord::voice::Connection::FastUdpReconnect` in the
//! native module): a fresh local socket to the same server address, which also gets a fresh NAT mapping. When that
//! does not bring the path back, NO_ROUTE: the connection ends and is connected again with backoff
//! (`_scheduleReconnect` of module 921747).

use std::time::Duration;

use tokio::time::Instant;

/// How long media may leave without any transport-wide feedback before the path counts as stalled: one UDP keepalive
/// interval, fifty times the feedback cadence.
pub(crate) const STALL: Duration = crate::session::UDP_KEEPALIVE;
/// Fresh sockets tried before the connection gives up on the path. The second waits twice as long as the first.
const REBINDS: u32 = 2;

/// What the path needs now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Fine,
    /// Bind a fresh local socket.
    Reconnect,
    /// Fresh sockets did not help: end the connection so it is connected again.
    GiveUp,
}

#[derive(Default)]
pub(crate) struct OutboundWatch {
    /// Transport-wide feedback arrived at least once; a server that never sends it never trips the watch.
    armed: bool,
    /// Packets sent (the sender's running total) when feedback last arrived.
    sent_at_feedback: u64,
    /// The running total at the last poll, and when it last grew.
    sent_seen: u64,
    last_send: Option<Instant>,
    /// When the oldest packet that no feedback has answered yet left.
    unanswered_since: Option<Instant>,
    /// Fresh sockets since feedback last arrived.
    attempts: u32,
    /// No reconnect before this.
    next_attempt: Option<Instant>,
    /// Reconnects over the whole stream, for the tally.
    pub reconnects: u64,
}

impl OutboundWatch {
    /// Transport-wide feedback arrived; `sent` is the sender's running packet total.
    pub fn feedback(&mut self, sent: u64) {
        self.armed = true;
        self.sent_at_feedback = sent;
        self.unanswered_since = None;
        self.attempts = 0;
        self.next_attempt = None;
    }

    /// How long the oldest unanswered packet has waited for feedback, if one does.
    pub fn silent_for(&self, now: Instant) -> Option<Duration> {
        self.unanswered_since
            .filter(|_| self.armed)
            .map(|since| now.saturating_duration_since(since))
    }

    /// Called on every tick while the stream sends, with the sender's running packet total.
    pub fn poll(&mut self, now: Instant, sent: u64) -> Verdict {
        if sent != self.sent_seen {
            // A send after a pause of a stall window or more starts a new wait: a still share that sent nothing has
            // not been waiting for feedback, even when the last packet before the pause went unanswered.
            let resumed = self
                .last_send
                .is_none_or(|at| now.saturating_duration_since(at) >= STALL);
            if sent > self.sent_at_feedback && (self.unanswered_since.is_none() || resumed) {
                self.unanswered_since = Some(now);
            }
            self.sent_seen = sent;
            self.last_send = Some(now);
        }
        let Some(silent) = self.silent_for(now) else {
            return Verdict::Fine;
        };
        // Media must still be leaving: a share that went still waits for its next packet.
        let sending = self
            .last_send
            .is_some_and(|at| now.saturating_duration_since(at) < STALL);
        if silent < STALL || !sending || self.next_attempt.is_some_and(|at| now < at) {
            return Verdict::Fine;
        }
        if self.attempts >= REBINDS {
            return Verdict::GiveUp;
        }
        self.next_attempt = Some(now + STALL * (1 << self.attempts));
        self.attempts += 1;
        self.reconnects += 1;
        Verdict::Reconnect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(20);

    /// A sender at 600 packets a second while `sending(t)` holds and a server that answers every 100 ms for what it
    /// received while `heard(t, reconnects)` holds, stepped in 20 ms ticks of simulated time. Returns every verdict
    /// other than [`Verdict::Fine`] with its moment; the run stops at [`Verdict::GiveUp`].
    fn run(
        hours: f64,
        sending: impl Fn(Duration) -> bool,
        heard: impl Fn(Duration, u64) -> bool,
    ) -> Vec<(Duration, Verdict)> {
        let start = Instant::now();
        let mut watch = OutboundWatch::default();
        let mut sent = 0u64;
        let mut answered = 0u64;
        let mut verdicts = Vec::new();
        let steps = (hours * 3600.0 / TICK.as_secs_f64()) as u64;
        for step in 1..=steps {
            let at = TICK * step as u32;
            if sending(at) {
                sent += 12;
            }
            if step % 5 == 0 && sent > answered && heard(at, watch.reconnects) {
                answered = sent;
                watch.feedback(sent);
            }
            match watch.poll(start + at, sent) {
                Verdict::Fine => {}
                verdict => {
                    verdicts.push((at, verdict));
                    if verdict == Verdict::GiveUp {
                        break;
                    }
                }
            }
        }
        verdicts
    }

    #[test]
    fn a_healthy_path_runs_for_hours_without_a_reconnect() {
        // Four hours at 600 packets a second: some 8.6 million packets, past every 16-bit wrap many times over.
        let verdicts = run(4.0, |_| true, |_, _| true);
        assert!(verdicts.is_empty(), "{verdicts:?}");
    }

    #[test]
    fn short_feedback_gaps_do_not_reconnect() {
        // A loss burst or a late report: feedback misses for up to 4.9 s now and then.
        let verdicts = run(2.0, |_| true, |at, _| at.as_millis() % 60_000 >= 4_900);
        assert!(verdicts.is_empty(), "{verdicts:?}");
    }

    #[test]
    fn a_share_that_goes_still_and_comes_back_does_not_reconnect() {
        // Half a minute without a packet every ten minutes (a held share), for two hours.
        let verdicts = run(2.0, |at| at.as_secs() % 600 >= 30, |_, _| true);
        assert!(verdicts.is_empty(), "{verdicts:?}");
    }

    #[test]
    fn an_outbound_path_that_goes_silent_after_an_hour_reconnects_and_recovers() {
        // The server stops hearing us at 63 min 30 s; a fresh socket brings feedback back.
        let dead = Duration::from_secs(63 * 60 + 30);
        let verdicts = run(3.0, |_| true, |at, reconnects| at < dead || reconnects > 0);
        assert_eq!(verdicts.len(), 1, "{verdicts:?}");
        assert_eq!(verdicts[0].1, Verdict::Reconnect);
        // The last report came 100 ms before the outage and the oldest unanswered packet left one tick after it.
        let after = verdicts[0].0 - dead;
        assert_eq!(after, STALL - Duration::from_millis(100) + TICK);
    }

    #[test]
    fn a_path_that_fresh_sockets_do_not_bring_back_gives_up() {
        let dead = Duration::from_secs(600);
        let verdicts = run(1.0, |_| true, |at, _| at < dead);
        let kinds: Vec<Verdict> = verdicts.iter().map(|(_, verdict)| *verdict).collect();
        assert_eq!(
            kinds,
            [Verdict::Reconnect, Verdict::Reconnect, Verdict::GiveUp],
            "{verdicts:?}"
        );
        let gaps: Vec<Duration> = verdicts.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert_eq!(gaps, [STALL, STALL * 2], "{verdicts:?}");
    }

    #[test]
    fn an_unanswered_last_packet_before_a_pause_does_not_reconnect() {
        let start = Instant::now();
        let mut watch = OutboundWatch::default();
        assert_eq!(watch.poll(start, 100), Verdict::Fine);
        watch.feedback(100);
        // One more packet, lost, then the share holds for a minute.
        assert_eq!(watch.poll(start + TICK, 101), Verdict::Fine);
        for second in 1..=60 {
            assert_eq!(watch.poll(start + Duration::from_secs(second), 101), Verdict::Fine);
        }
        // It sends again and the server answers within 100 ms.
        let back = start + Duration::from_secs(61);
        assert_eq!(watch.poll(back, 113), Verdict::Fine);
        watch.feedback(113);
        assert_eq!(watch.poll(back + STALL * 2, 125), Verdict::Fine);
        // Sending again into a dead path: one stall window after the share resumed, not after the lost packet.
        let resumed = back + STALL * 4;
        for tick in 0..=250u32 {
            let verdict = watch.poll(resumed + TICK * tick, 200 + u64::from(tick));
            let expected = if TICK * tick == STALL { Verdict::Reconnect } else { Verdict::Fine };
            assert_eq!(verdict, expected, "tick {tick}");
        }
    }

    #[test]
    fn without_any_feedback_ever_the_watch_stays_quiet() {
        // The server never sent transport-wide feedback: the estimator runs without it, and so does the path.
        let verdicts = run(1.0, |_| true, |_, _| false);
        assert!(verdicts.is_empty(), "{verdicts:?}");
    }
}
