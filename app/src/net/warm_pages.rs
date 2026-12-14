//! Newest pages of messages asked for before their channel opens: when a channel, a DM or a quick switcher result is
//! pressed (`CHANNEL_PRELOAD` on mouse down, module 616740 `sC` into module 123363 `j`), or when the pointer rests on
//! one. The request is the one an open sends (`GET /channels/{id}/messages?limit=50`, same route, headers and client),
//! only earlier.
//!
//! A page is held here, never put in the stores, until the channel's `LoadMessages` claims it, so a channel that is
//! only hovered costs nothing in the view. One that nobody claims is dropped after [`HELD_FOR`]. A page held longer
//! than [`FRESH_FOR`] is still drawn at once, and the server is asked again behind it, as a cached page is. One an
//! edit, a deletion, a reaction or a new gateway session came for since it was asked for ([`WarmPages::stale`]) is
//! not drawn: it misses that change, and the open asks the server.

use serde_json::Value;
use std::time::{Duration, Instant};

/// Requests ahead of an open on their way at once. A new one past this cancels the oldest unclaimed one: the pointer
/// has moved on from it.
pub(crate) const MAX_IN_FLIGHT: usize = 2;
/// Pages held unclaimed at once (the oldest is dropped first).
pub(crate) const MAX_HELD: usize = 3;
/// How long a held page is drawn alone when its channel opens. Messages created since it was asked for are kept by
/// the stores (`load_messages_since` keeps what arrived after `started_ms`).
pub(crate) const FRESH_FOR: Duration = Duration::from_secs(10);
/// How long an unclaimed page is held at all.
pub(crate) const HELD_FOR: Duration = Duration::from_secs(60);
/// How long nothing is asked ahead after a 429 that named no wait.
const RATE_LIMIT_HOLD: Duration = Duration::from_secs(5);

#[derive(Debug)]
enum State {
    /// On its way. `claimed`: the channel opened and its load waits for this answer.
    InFlight { claimed: bool },
    /// Arrived before the channel opened.
    Held {
        page: Value,
        started_ms: u64,
        at: Instant,
    },
}

#[derive(Debug)]
struct Entry {
    channel: u64,
    seq: u64,
    started: Instant,
    state: State,
    abort: Option<tokio::task::AbortHandle>,
    /// A change of the channel came since the page was asked for: the page may miss it.
    stale: bool,
}

/// What asking ahead for a channel's page does.
#[derive(Debug, PartialEq)]
pub(crate) enum Warm {
    /// Ask the server; the answer is matched to this request by `seq`.
    Start { seq: u64 },
    /// Already asked for, held, or held back by a rate limit or the bound.
    Skip,
}

/// What an open's `LoadMessages` of a channel does with what was asked ahead.
#[derive(Debug, PartialEq)]
pub(crate) enum Claim {
    /// The page is on its way and is delivered when it lands: no second request.
    Wait,
    /// The page is in and current: delivered now, no request.
    Deliver { page: Value, started_ms: u64 },
    /// The page is in but old: delivered now, and the server asked again behind it.
    DeliverThenFetch { page: Value, started_ms: u64 },
    /// Nothing usable was asked ahead: ask the server.
    Fetch,
}

#[derive(Debug, Default)]
pub(crate) struct WarmPages {
    entries: Vec<Entry>,
    seq: u64,
    hold_until: Option<Instant>,
}

impl WarmPages {
    fn position(&self, channel: u64) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.channel == channel)
    }

    fn remove(&mut self, index: usize) -> Entry {
        self.entries.remove(index)
    }

    /// Drops held pages nobody claimed in time.
    pub(crate) fn drop_expired(&mut self, now: Instant) {
        self.entries.retain(|entry| match entry.state {
            State::Held { at, .. } => now.saturating_duration_since(at) <= HELD_FOR,
            State::InFlight { .. } => true,
        });
    }

    /// Asks ahead for `channel`'s newest page, unless it is on its way or held and current. Past
    /// [`MAX_IN_FLIGHT`] the oldest request no open waits for is cancelled; when every one is waited for, nothing is
    /// asked.
    pub(crate) fn warm(&mut self, channel: u64, now: Instant) -> Warm {
        self.drop_expired(now);
        if self.hold_until.is_some_and(|until| now < until) {
            return Warm::Skip;
        }
        if let Some(index) = self.position(channel) {
            let entry = &self.entries[index];
            match &entry.state {
                State::InFlight { .. } if !entry.stale => return Warm::Skip,
                State::Held { at, .. }
                    if !entry.stale && now.saturating_duration_since(*at) <= FRESH_FOR =>
                {
                    return Warm::Skip;
                }
                State::InFlight { claimed: true } => return Warm::Skip,
                _ => {
                    if let Some(abort) = self.remove(index).abort {
                        abort.abort();
                    }
                }
            }
        }
        let in_flight = self
            .entries
            .iter()
            .filter(|entry| matches!(entry.state, State::InFlight { .. }))
            .count();
        if in_flight >= MAX_IN_FLIGHT {
            let oldest = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| matches!(entry.state, State::InFlight { claimed: false }))
                .min_by_key(|(_, entry)| entry.started)
                .map(|(index, _)| index);
            let Some(index) = oldest else {
                return Warm::Skip;
            };
            if let Some(abort) = self.remove(index).abort {
                abort.abort();
            }
        }
        self.seq += 1;
        self.entries.push(Entry {
            channel,
            seq: self.seq,
            started: now,
            state: State::InFlight { claimed: false },
            abort: None,
            stale: false,
        });
        Warm::Start { seq: self.seq }
    }

    /// The task of request `seq`, so a later request past the bound can cancel it.
    pub(crate) fn started(&mut self, seq: u64, abort: tokio::task::AbortHandle) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.seq == seq) {
            entry.abort = Some(abort);
        }
    }

    /// The channel opened (its `LoadMessages`).
    pub(crate) fn claim(&mut self, channel: u64, now: Instant) -> Claim {
        self.drop_expired(now);
        let Some(index) = self.position(channel) else {
            return Claim::Fetch;
        };
        if let State::InFlight { claimed } = &mut self.entries[index].state {
            *claimed = true;
            return Claim::Wait;
        }
        let entry = self.remove(index);
        match entry.state {
            State::Held { .. } if entry.stale => Claim::Fetch,
            State::Held {
                page,
                started_ms,
                at,
            } => {
                if now.saturating_duration_since(at) <= FRESH_FOR {
                    Claim::Deliver { page, started_ms }
                } else {
                    Claim::DeliverThenFetch { page, started_ms }
                }
            }
            State::InFlight { .. } => Claim::Fetch,
        }
    }

    /// The answer of request `seq` came in: the page to deliver now when an open waits for it; otherwise it is held.
    /// The answer of a request cancelled or cleared meanwhile is dropped.
    pub(crate) fn arrived(
        &mut self,
        seq: u64,
        page: Value,
        started_ms: u64,
        now: Instant,
    ) -> Option<Value> {
        let index = self.entries.iter().position(|entry| entry.seq == seq)?;
        if matches!(self.entries[index].state, State::InFlight { claimed: true }) {
            self.remove(index);
            return Some(page);
        }
        self.entries[index].state = State::Held {
            page,
            started_ms,
            at: now,
        };
        self.entries[index].abort = None;
        let held: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, State::Held { .. }))
            .map(|(index, _)| index)
            .collect();
        if held.len() > MAX_HELD {
            // Entries are in the order they were asked for: the first held is the oldest.
            self.remove(held[0]);
        }
        None
    }

    /// Request `seq` failed: whether an open waits for it (it must then ask the server itself). A 429 holds every
    /// request ahead back for the wait it named.
    pub(crate) fn failed(
        &mut self,
        seq: u64,
        rate_limited: Option<Duration>,
        now: Instant,
    ) -> bool {
        if let Some(wait) = rate_limited {
            self.hold_until = Some(now + wait.max(RATE_LIMIT_HOLD));
        }
        let Some(index) = self.entries.iter().position(|entry| entry.seq == seq) else {
            return false;
        };
        matches!(self.remove(index).state, State::InFlight { claimed: true })
    }

    /// Something changed in `channel` that a page of it asked for before may not show (an edit, a deletion, a
    /// reaction).
    pub(crate) fn stale(&mut self, channel: u64) {
        for entry in &mut self.entries {
            if entry.channel == channel {
                entry.stale = true;
            }
        }
    }

    /// The gateway dropped or started a new session: every page asked for may miss changes.
    pub(crate) fn all_stale(&mut self) {
        for entry in &mut self.entries {
            entry.stale = true;
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Gateway events that change a message already on a page: a held page of their channel is no longer current.
/// `MESSAGE_CREATE` is not one: the stores keep messages created after the page was asked for.
pub(crate) fn makes_page_stale(name: &str) -> bool {
    name.starts_with("MESSAGE_") && !matches!(name, "MESSAGE_CREATE" | "MESSAGE_ACK")
}

/// The wait a failed request ahead asks for: a 429's `retry_after`.
pub(crate) fn rate_limit_wait(error: &dc_http::Error) -> Option<Duration> {
    match error {
        dc_http::Error::RateLimited { retry_after, .. } => Some(Duration::from_secs_f64(
            retry_after.unwrap_or(0.).clamp(0., 60.),
        )),
        dc_http::Error::Status { status, .. } if status.as_u16() == 429 => Some(Duration::ZERO),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(id: &str) -> Value {
        json!([{ "id": id }])
    }

    #[test]
    fn a_second_ask_for_the_same_channel_is_deduped() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        assert_eq!(warm.warm(7, now), Warm::Start { seq: 1 });
        assert_eq!(warm.warm(7, now), Warm::Skip);
        // The open waits for the request on its way instead of sending a second one.
        assert_eq!(warm.claim(7, now), Claim::Wait);
        assert_eq!(warm.claim(7, now), Claim::Wait);
        assert_eq!(warm.arrived(1, page("1"), 5, now), Some(page("1")));
        assert_eq!(warm.len(), 0);
        // Delivered once: the next open asks the server.
        assert_eq!(warm.claim(7, now), Claim::Fetch);
    }

    #[test]
    fn an_unclaimed_page_is_held_then_delivered_once() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        let Warm::Start { seq } = warm.warm(3, now) else {
            panic!("asked");
        };
        assert_eq!(warm.arrived(seq, page("9"), 42, now), None);
        // Held and current: asking again sends nothing.
        assert_eq!(warm.warm(3, now + Duration::from_secs(1)), Warm::Skip);
        assert_eq!(
            warm.claim(3, now + Duration::from_secs(2)),
            Claim::Deliver {
                page: page("9"),
                started_ms: 42
            }
        );
        assert_eq!(warm.claim(3, now + Duration::from_secs(2)), Claim::Fetch);
    }

    #[test]
    fn past_the_bound_the_oldest_unclaimed_request_is_cancelled() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        assert_eq!(warm.warm(1, now), Warm::Start { seq: 1 });
        assert_eq!(
            warm.warm(2, now + Duration::from_millis(1)),
            Warm::Start { seq: 2 }
        );
        // The pointer moved on: channel 1's request is the one given up.
        assert_eq!(
            warm.warm(3, now + Duration::from_millis(2)),
            Warm::Start { seq: 3 }
        );
        assert_eq!(warm.len(), MAX_IN_FLIGHT);
        // Its answer, if it still lands, is ignored, and its channel's open asks the server.
        assert_eq!(warm.arrived(1, page("1"), 0, now), None);
        assert_eq!(warm.claim(1, now), Claim::Fetch);
    }

    #[test]
    fn a_request_an_open_waits_for_is_never_cancelled() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        assert!(matches!(warm.warm(1, now), Warm::Start { .. }));
        assert!(matches!(warm.warm(2, now), Warm::Start { .. }));
        assert_eq!(warm.claim(1, now), Claim::Wait);
        assert_eq!(warm.claim(2, now), Claim::Wait);
        // Both are waited for: nothing more is asked ahead.
        assert_eq!(warm.warm(3, now), Warm::Skip);
        assert_eq!(warm.len(), 2);
    }

    #[test]
    fn the_cancelled_request_task_is_aborted() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let now = Instant::now();
            let mut warm = WarmPages::default();
            let mut tasks = Vec::new();
            for channel in 1..=MAX_IN_FLIGHT as u64 {
                let Warm::Start { seq } = warm.warm(channel, now + Duration::from_millis(channel))
                else {
                    panic!("asked");
                };
                let task = tokio::spawn(tokio::time::sleep(Duration::from_secs(60)));
                warm.started(seq, task.abort_handle());
                tasks.push(task);
            }
            assert!(matches!(
                warm.warm(99, now + Duration::from_millis(50)),
                Warm::Start { .. }
            ));
            let first = tasks.remove(0);
            assert!(first.await.unwrap_err().is_cancelled());
            for task in tasks {
                task.abort();
            }
        });
    }

    #[test]
    fn an_old_page_is_drawn_and_asked_for_again_and_a_changed_one_is_not_drawn() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        let Warm::Start { seq } = warm.warm(5, now) else {
            panic!("asked");
        };
        warm.arrived(seq, page("1"), 0, now);
        let later = now + FRESH_FOR + Duration::from_secs(1);
        assert_eq!(
            warm.claim(5, later),
            Claim::DeliverThenFetch {
                page: page("1"),
                started_ms: 0
            }
        );
        let Warm::Start { seq } = warm.warm(6, now) else {
            panic!("asked");
        };
        warm.arrived(seq, page("2"), 0, now);
        warm.stale(6);
        assert_eq!(warm.claim(6, now), Claim::Fetch);
        // A change while the page is on its way: the answer may predate it.
        let Warm::Start { seq } = warm.warm(7, now) else {
            panic!("asked");
        };
        warm.stale(7);
        warm.arrived(seq, page("4"), 0, now);
        assert_eq!(warm.claim(7, now), Claim::Fetch);
        // A new gateway session: every page asked for may miss changes, and is asked for again on the next press.
        let Warm::Start { seq } = warm.warm(9, now) else {
            panic!("asked");
        };
        warm.arrived(seq, page("5"), 0, now);
        warm.all_stale();
        assert!(matches!(warm.warm(9, now), Warm::Start { .. }));
        // A page held past `HELD_FOR` is dropped.
        let Warm::Start { seq } = warm.warm(8, now) else {
            panic!("asked");
        };
        warm.arrived(seq, page("3"), 0, now);
        assert_eq!(
            warm.claim(8, now + HELD_FOR + Duration::from_secs(1)),
            Claim::Fetch
        );
    }

    #[test]
    fn a_held_page_nobody_claims_is_dropped_on_its_own() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        let Warm::Start { seq } = warm.warm(9, now) else {
            panic!("asked");
        };
        assert!(warm.arrived(seq, page("9"), 0, now).is_none());
        warm.drop_expired(now + HELD_FOR);
        assert_eq!(warm.entries.len(), 1);
        warm.drop_expired(now + HELD_FOR + Duration::from_secs(1));
        assert!(warm.entries.is_empty());
    }

    #[test]
    fn held_pages_are_bounded() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        for channel in 1..=(MAX_HELD as u64 + 2) {
            let Warm::Start { seq } = warm.warm(channel, now) else {
                panic!("asked");
            };
            warm.arrived(seq, page("1"), 0, now);
        }
        assert_eq!(warm.len(), MAX_HELD);
        assert_eq!(warm.claim(1, now), Claim::Fetch);
        assert!(matches!(
            warm.claim(MAX_HELD as u64 + 2, now),
            Claim::Deliver { .. }
        ));
    }

    #[test]
    fn a_failure_hands_a_waiting_open_back_and_a_429_holds_requests() {
        let now = Instant::now();
        let mut warm = WarmPages::default();
        let Warm::Start { seq } = warm.warm(1, now) else {
            panic!("asked");
        };
        assert_eq!(warm.claim(1, now), Claim::Wait);
        assert!(warm.failed(seq, None, now));
        let Warm::Start { seq } = warm.warm(2, now) else {
            panic!("asked");
        };
        assert!(!warm.failed(seq, Some(Duration::from_secs(2)), now));
        assert_eq!(warm.warm(3, now + Duration::from_secs(1)), Warm::Skip);
        assert!(matches!(
            warm.warm(3, now + RATE_LIMIT_HOLD + Duration::from_millis(1)),
            Warm::Start { .. }
        ));
    }

    #[test]
    fn edits_deletions_and_reactions_make_a_page_stale() {
        assert!(makes_page_stale("MESSAGE_UPDATE"));
        assert!(makes_page_stale("MESSAGE_DELETE_BULK"));
        assert!(makes_page_stale("MESSAGE_REACTION_ADD"));
        assert!(!makes_page_stale("MESSAGE_CREATE"));
        assert!(!makes_page_stale("MESSAGE_ACK"));
        assert!(!makes_page_stale("TYPING_START"));
    }
}
