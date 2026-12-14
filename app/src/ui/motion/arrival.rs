//! Not in the pinned client: the arrival of a new message (both local sends and incoming `MESSAGE_CREATE`
//! dispatches in the open channel), taken from Discord's native client ("Phoenix"), a deliberate departure. The
//! pinned build shows new messages at once.
//!
//! Phoenix wraps the row in `MessageArrival` (`discord-desktop-features-ui/src/features_ui/message_arrival.rs`) and
//! gates incoming rows in `discord-desktop/src/chat/arrivals.rs` (RVAs `0x58ba88a`, `0x9f43e0f`):
//! * `grow` and `fade` each run from 0 to 1 over 300 ms with curve 4 (`ease-in-out`, `cubic-bezier(.42, 0, .58, 1)`),
//!   and `height` tracks the row's measured height.
//! * The row is drawn `height * grow` tall with its content at the top and not clipped, at opacity `fade`. In a list
//!   held at its bottom this pushes the rows above up by the new row's height over 300 ms.
//! * Incoming messages animate only while viewing the present, with the window focused, motion not reduced, the
//!   channel already loaded, batches of at most 3 messages, and fewer than 10 arrivals in the preceding 5000 ms.
//! * Switching channels clears active arrivals so loaded history never animates. Under reduced motion the transition
//!   snaps immediately. Rows that are not arriving are drawn plain.

use super::{Css, Ease, key, value_from};
use dc_state::Id;
use gpui::{AnyElement, IntoElement, ParentElement, Styled, canvas, div, px};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

/// `MessageArrival`'s `grow` and `fade`: 300 ms, curve 4 of Phoenix's motion layer (`ease-in-out`).
pub const ARRIVAL: Css = Css::new(300., Ease::EaseInOut).full_motion();

/// Maximum number of incoming messages in one update that animate (`arrivals.rs`, `0x58ba946`: `cmp r14, 3`).
pub const MAX_BATCH: usize = 3;

/// Busy-channel rate limiter (`0x9f43e0f`): suppress arrivals when at least 10 occurred within the last 5000 ms.
pub const RATE_LIMIT_COUNT: usize = 10;
pub const RATE_LIMIT_WINDOW_MS: f64 = 5000.;

/// How long a recorded arrival is kept. A run takes 300 ms; one whose row stopped being drawn (a channel switch) or
/// never was is forgotten after this, so it cannot replay later.
const FORGET_MS: f64 = 2000.;
/// How long confirmed message ids and local send nonces are remembered so late echoes never replay an arrival.
const CONFIRMED_FORGET_MS: f64 = 30_000.;

#[derive(Clone, Copy)]
struct Arrival {
    /// The motion store's key: the first id of the row, kept when the server's id replaces it.
    key: u64,
    /// When the send was recorded, on the motion clock.
    recorded: f64,
}

#[derive(Default)]
struct Arrivals {
    channel: Option<Id>,
    by_message: HashMap<Id, Arrival>,
    /// The natural height of each arriving row, measured on the previous frame.
    heights: HashMap<u64, f32>,
    /// Timestamps of recent incoming arrival events on the motion clock, for the busy-channel limiter.
    recent: VecDeque<f64>,
    /// Message ids whose arrival already started, finished, or replaced a local pending row.
    confirmed: HashMap<Id, f64>,
    /// Nonces of local sends so their confirmation echoes never count as fresh incoming arrivals.
    local_nonces: HashMap<String, f64>,
}

thread_local! {
    static ARRIVALS: RefCell<Arrivals> = RefCell::new(Arrivals::default());
}

fn with<R>(f: impl FnOnce(&mut Arrivals) -> R) -> R {
    ARRIVALS.with(|arrivals| f(&mut arrivals.borrow_mut()))
}

fn prune_stale(arrivals: &mut Arrivals, now: f64) {
    arrivals
        .by_message
        .retain(|_, arrival| now - arrival.recorded < FORGET_MS);
    let live: Vec<u64> = arrivals.by_message.values().map(|a| a.key).collect();
    arrivals.heights.retain(|key, _| live.contains(key));
    arrivals
        .confirmed
        .retain(|_, &mut recorded| now - recorded < CONFIRMED_FORGET_MS);
    arrivals
        .local_nonces
        .retain(|_, &mut recorded| now - recorded < CONFIRMED_FORGET_MS);
}

/// Clears all in-flight arrivals and rate-limiter history (called on channel switches).
pub fn clear() {
    with(|arrivals| *arrivals = Arrivals::default());
}

/// Remembers the nonce of a local send so its server confirmation echo never replays an arrival.
pub fn remember_nonce(nonce: &str) {
    let now = super::now();
    with(|arrivals| {
        prune_stale(arrivals, now);
        arrivals.local_nonces.insert(nonce.to_owned(), now);
    });
}

/// Whether `nonce` belongs to a recent local send in the open channel.
pub fn is_local_nonce(nonce: &str) -> bool {
    with(|arrivals| arrivals.local_nonces.contains_key(nonce))
}

/// Whether `message` already finished or replaced a local pending row and must not start a new arrival.
pub fn is_confirmed(message: Id) -> bool {
    with(|arrivals| arrivals.confirmed.contains_key(&message))
}

/// Records that the row of `message` (a local send) arrives now.
pub fn begin(message: Id) {
    let now = super::now();
    with(|arrivals| {
        prune_stale(arrivals, now);
        arrivals.by_message.insert(
            message,
            Arrival {
                key: key(&("message-arrival", message)),
                recorded: now,
            },
        );
    });
}

/// Records incoming messages in `channel` under Phoenix's gating rules (`arrivals.rs`, `0x58ba88a`).
/// Returns `true` when at least one new arrival run was started.
pub fn begin_incoming(channel: Id, ids: &[Id], at_present: bool, channel_ready: bool) -> bool {
    let now = super::now();
    let focused = super::window_active();
    let reduced = super::reduced();
    with(|arrivals| {
        if arrivals.channel.is_some_and(|prev| prev != channel) {
            arrivals.by_message.clear();
            arrivals.heights.clear();
            arrivals.recent.clear();
            arrivals.confirmed.clear();
            arrivals.local_nonces.clear();
        }
        arrivals.channel = Some(channel);
        while arrivals
            .recent
            .front()
            .is_some_and(|&ts| now - ts >= RATE_LIMIT_WINDOW_MS)
        {
            arrivals.recent.pop_front();
        }
        let fresh_count = ids
            .iter()
            .filter(|id| {
                !arrivals.by_message.contains_key(id) && !arrivals.confirmed.contains_key(id)
            })
            .count();
        if fresh_count == 0 {
            return false;
        }
        let busy = arrivals.recent.len() >= RATE_LIMIT_COUNT;
        arrivals.recent.push_back(now);
        if busy || !at_present || !focused || reduced || !channel_ready || ids.len() > MAX_BATCH {
            return false;
        }
        prune_stale(arrivals, now);
        let mut started = false;
        for &message in ids {
            if arrivals.by_message.contains_key(&message)
                || arrivals.confirmed.contains_key(&message)
            {
                continue;
            }
            arrivals.by_message.insert(
                message,
                Arrival {
                    key: key(&("message-arrival", message)),
                    recorded: now,
                },
            );
            started = true;
        }
        started
    })
}

/// The server's message `to` took the place of the local row `from`: an in-flight run goes on under the new id, and
/// `to` is marked confirmed so a late echo after the local animation finished never replays it.
pub fn replaced(from: Id, to: Id) {
    let now = super::now();
    with(|arrivals| {
        prune_stale(arrivals, now);
        if let Some(arrival) = arrivals.by_message.remove(&from) {
            arrivals.by_message.insert(to, arrival);
        }
        arrivals.confirmed.insert(to, now);
    });
}

/// Whether `message` has a run going (or recorded and not drawn yet).
pub fn is_arriving(message: Id) -> bool {
    with(|arrivals| arrivals.by_message.contains_key(&message))
}

/// The progress of the row of `message` this frame, from 0 to 1 and eased, or `None` when the row is not arriving.
/// A finished run is forgotten, so the row is drawn plain from then on.
pub fn progress(message: Id) -> Option<f32> {
    let arrival = with(|arrivals| arrivals.by_message.get(&message).copied())?;
    let t = value_from(arrival.key, 0., 1., ARRIVAL);
    if t >= 1. {
        let now = super::now();
        with(|arrivals| {
            arrivals.by_message.remove(&message);
            arrivals.heights.remove(&arrival.key);
            arrivals.confirmed.insert(message, now);
        });
        return None;
    }
    Some(t)
}

/// `MessageArrival`'s pose at progress `t`: the share of the row's height that is laid out, and its opacity.
pub fn pose(t: f32) -> (f32, f32) {
    let t = t.clamp(0., 1.);
    (t, t)
}

/// The height the row of `message` takes in the list at progress `t`, from its natural height (unknown before its
/// first frame, when `t` is 0 anyway).
pub fn laid_out_height(natural: Option<f32>, t: f32) -> f32 {
    natural.unwrap_or(0.) * pose(t).0
}

/// Draws `row` (the row of `message`) at progress `t`: its box `height * t` tall, the content at the top of it and
/// not clipped, at opacity `t`. The content is measured on every frame for the next one.
pub fn wrap(message: Id, t: f32, row: AnyElement) -> AnyElement {
    let Some(arrival_key) = with(|arrivals| arrivals.by_message.get(&message).map(|a| a.key))
    else {
        return row;
    };
    let natural = with(|arrivals| arrivals.heights.get(&arrival_key).copied());
    let (_, opacity) = pose(t);
    div()
        .w_full()
        .flex()
        .flex_col()
        .h(px(laid_out_height(natural, t)))
        .child(
            div()
                .relative()
                .w_full()
                .flex_none()
                .opacity(opacity)
                .child(row)
                .child(
                    canvas(
                        move |bounds, _, _| {
                            let height = f32::from(bounds.size.height);
                            with(|arrivals| arrivals.heights.insert(arrival_key, height));
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    with(|arrivals| *arrivals = Arrivals::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::motion::{begin_frame, freeze, reset_for_tests as reset_motion};

    fn frame(at: f64, reduced: bool) {
        freeze(Some(at));
        begin_frame(reduced);
    }

    #[test]
    fn the_curve_is_ease_in_out_over_300ms() {
        // Phoenix's curve 4: cubic-bezier(.42, 0, .58, 1), symmetric about its middle.
        let ease = |x: f64| ARRIVAL.ease.apply(x);
        assert_eq!(ARRIVAL.duration_ms, 300.);
        assert_eq!(ease(0.), 0.);
        assert_eq!(ease(1.), 1.);
        assert!((ease(0.5) - 0.5).abs() < 1e-6);
        for x in [0.1, 0.25, 0.4] {
            assert!((ease(x) + ease(1. - x) - 1.).abs() < 1e-6, "{x}");
        }
        // Slow at both ends: below the line before the middle.
        assert!(ease(0.1) < 0.1 && ease(0.25) < 0.25);
        assert!((ease(0.25) - 0.129).abs() < 0.002, "{}", ease(0.25));
    }

    #[test]
    fn the_pose_grows_the_height_and_fades_in_together() {
        assert_eq!(pose(0.), (0., 0.));
        assert_eq!(pose(0.5), (0.5, 0.5));
        assert_eq!(pose(1.), (1., 1.));
        assert_eq!(pose(2.), (1., 1.));
        assert_eq!(laid_out_height(None, 0.3), 0.);
        assert_eq!(laid_out_height(Some(26.), 0.5), 13.);
    }

    /// The video of Phoenix (30 fps) put the rows above the new 26px row at these offsets, in px still to travel, on
    /// consecutive frames: 26, 24, 20, 15, 10, then 4, 1, 0 after a repeated frame. The run is placed 35 ms before the
    /// first of them, the best fit of the start.
    #[test]
    fn the_timeline_matches_the_recorded_send_within_a_pixel_and_a_half() {
        reset_motion();
        reset_for_tests();
        frame(0., false);
        begin(7);
        assert_eq!(progress(7), Some(0.));
        let measured = [
            (0, 26.),
            (1, 24.),
            (2, 20.),
            (3, 15.),
            (4, 10.),
            (6, 4.),
            (7, 1.),
            (8, 0.),
        ];
        for (frame_ix, left) in measured {
            let at = 35. + frame_ix as f64 * 1000. / 30.;
            frame(at, false);
            let t = progress(7).unwrap_or(1.);
            let travelled = 26. * (1. - pose(t).0);
            assert!(
                (travelled - left).abs() <= 1.5,
                "frame {frame_ix}: {travelled} vs {left}"
            );
        }
    }

    #[test]
    fn the_run_ends_after_300ms_and_the_row_is_plain_again() {
        reset_motion();
        reset_for_tests();
        frame(0., false);
        begin(1);
        assert_eq!(progress(1), Some(0.));
        frame(150., false);
        let middle = progress(1).expect("running");
        assert!((middle - 0.5).abs() < 0.01, "{middle}");
        frame(300., false);
        assert_eq!(progress(1), None);
        assert!(!is_arriving(1));
        frame(316., false);
        assert_eq!(progress(1), None);
    }

    #[test]
    fn the_confirmed_message_keeps_the_run_of_the_local_row() {
        reset_motion();
        reset_for_tests();
        frame(0., false);
        begin(10);
        let _ = progress(10);
        frame(100., false);
        let before = progress(10).expect("running");
        replaced(10, 99);
        assert!(!is_arriving(10));
        let after = progress(99).expect("still running");
        assert_eq!(before, after);
        frame(200., false);
        assert!(progress(99).expect("running") > after);
    }

    #[test]
    fn reduced_motion_shows_the_row_at_once() {
        reset_motion();
        reset_for_tests();
        frame(0., true);
        begin(5);
        assert_eq!(progress(5), None);
        assert!(!is_arriving(5));
    }

    #[test]
    fn rows_that_never_arrived_are_not_touched() {
        reset_motion();
        reset_for_tests();
        frame(0., false);
        assert_eq!(progress(3), None);
        assert!(!is_arriving(3));
    }

    #[test]
    fn a_send_whose_row_never_shows_is_forgotten() {
        reset_motion();
        reset_for_tests();
        frame(0., false);
        begin(1);
        frame(FORGET_MS + 1., false);
        begin(2);
        assert!(!is_arriving(1));
        assert!(is_arriving(2));
    }

    #[test]
    fn a_run_left_halfway_is_forgotten_and_does_not_replay() {
        reset_motion();
        reset_for_tests();
        frame(0., false);
        begin(1);
        let _ = progress(1);
        frame(100., false);
        assert!(progress(1).is_some_and(|t| t > 0. && t < 1.));
        // The channel changes: the row is not drawn again until much later.
        frame(FORGET_MS + 200., false);
        begin(2);
        assert!(!is_arriving(1));
        assert_eq!(progress(1), None);
    }

    #[test]
    fn incoming_message_animates_with_the_same_300ms_ease_in_out_curve() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        frame(0., false);
        assert!(begin_incoming(100, &[55], true, true));
        assert_eq!(progress(55), Some(0.));
        frame(150., false);
        let mid = progress(55).expect("running");
        assert!((mid - 0.5).abs() < 0.01, "{mid}");
        frame(300., false);
        assert_eq!(progress(55), None);
        assert!(!is_arriving(55));
    }

    #[test]
    fn incoming_gating_respects_batch_cap_focus_present_ready_and_reduced_motion() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        frame(0., false);
        // Batch of 4 exceeds MAX_BATCH (3).
        assert!(!begin_incoming(100, &[1, 2, 3, 4], true, true));
        assert!(!is_arriving(1));
        // Scrolled away from present.
        assert!(!begin_incoming(100, &[5], false, true));
        // Channel still loading / not ready.
        assert!(!begin_incoming(100, &[6], true, false));
        // Reduced motion.
        frame(16., true);
        assert!(!begin_incoming(100, &[7], true, true));
        // Unfocused window.
        crate::ui::motion::set_window_active(false);
        frame(32., false);
        assert!(!begin_incoming(100, &[8], true, true));
        crate::ui::motion::set_window_active(true);
        // Batch of 3 passes.
        frame(48., false);
        assert!(begin_incoming(100, &[9, 10, 11], true, true));
        assert!(is_arriving(9) && is_arriving(10) && is_arriving(11));
    }

    #[test]
    fn busy_channel_rate_limiter_suppresses_after_10_arrivals_in_5_seconds() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        for i in 0..RATE_LIMIT_COUNT {
            frame((i as f64) * 100., false);
            assert!(
                begin_incoming(200, &[1000 + i as Id], true, true),
                "arrival {i}"
            );
        }
        // 11th arrival within 5000 ms is suppressed.
        frame(1500., false);
        assert!(!begin_incoming(200, &[2000], true, true));
        assert!(!is_arriving(2000));
        // After the 5000 ms window passes for earlier entries, arrivals animate again.
        frame(5100., false);
        assert!(begin_incoming(200, &[2001], true, true));
        assert!(is_arriving(2001));
    }

    #[test]
    fn channel_switch_clear_cancels_arrivals_and_echo_keeps_existing_run() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        frame(0., false);
        begin(10);
        let _ = progress(10);
        frame(100., false);
        let before = progress(10).expect("running");
        replaced(10, 99);
        // Incoming hook seeing the echoed server id does not restart its run.
        assert!(!begin_incoming(300, &[99], true, true));
        assert_eq!(progress(99), Some(before));

        clear();
        assert!(!is_arriving(99));
        assert_eq!(progress(99), None);
    }

    #[test]
    fn confirmed_swap_after_local_arrival_finished_does_not_replay() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        frame(0., false);
        remember_nonce("nonce-1");
        begin(10);
        assert_eq!(progress(10), Some(0.));
        frame(150., false);
        assert!(progress(10).is_some_and(|t| (t - 0.5).abs() < 0.01));
        // Local pending animation finishes at 300 ms and is removed from active arrivals.
        frame(300., false);
        assert_eq!(progress(10), None);
        assert!(!is_arriving(10));
        // Server confirms the send at 350 ms with its real snowflake id.
        frame(350., false);
        replaced(10, 99);
        assert!(is_confirmed(99));
        assert!(is_local_nonce("nonce-1"));
        assert!(!begin_incoming(300, &[99], true, true));
        assert!(!is_arriving(99));
        assert_eq!(progress(99), None);
        // A later duplicate confirmation does not replay either.
        frame(500., false);
        assert!(!begin_incoming(300, &[99], true, true));
        assert_eq!(progress(99), None);
    }

    #[test]
    fn confirmed_swap_when_local_row_did_not_animate_still_suppresses_echo() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        frame(0., false);
        remember_nonce("nonce-2");
        // Local send made while scrolled away from present: begin() was not called.
        frame(100., false);
        replaced(20, 200);
        assert!(is_confirmed(200));
        assert!(!begin_incoming(300, &[200], true, true));
        assert!(!is_arriving(200));
    }

    #[test]
    fn finished_incoming_arrival_does_not_replay_for_same_message_id() {
        reset_motion();
        reset_for_tests();
        crate::ui::motion::set_window_active(true);
        frame(0., false);
        assert!(begin_incoming(300, &[77], true, true));
        assert_eq!(progress(77), Some(0.));
        frame(300., false);
        assert_eq!(progress(77), None);
        assert!(is_confirmed(77));
        frame(350., false);
        assert!(!begin_incoming(300, &[77], true, true));
        assert!(!is_arriving(77));
    }
}
