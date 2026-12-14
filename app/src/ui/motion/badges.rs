//! Not in the pinned client: mention and notification number badges spring in, bump when their count grows, and
//! shrink out when cleared, matching Discord's native desktop client (RVAs `0x8bf56a0`, `0x8c1dcf0`).
//!
//! * Enter (`presence -> 1`): spring `{tension: 700, friction: 26, mass: 1}` (`@0x164f29f8`).
//! * Exit (`presence -> 0`): spring `{tension: 900, friction: 45, mass: 1, clamp: true}` (`@0x164f29e4`, `0x8c1df73`).
//! * Count-increase bump (`bump -> 0`): spring `{tension: 700, friction: 26, mass: 1}` with velocity impulse
//!   `+0.0096 / ms` capped at `0.0144 / ms` (`@0x164ed100`, `@0x164ed104`) whenever `count > prev && prev > 0`.
//! * Full-motion pose: `scale = (presence + bump).max(0)`, `opacity = (2.5 * presence).clamp(0, 1)`.
//! * The last non-zero count stays displayed while `presence > 0.001` so the badge shrinks out smoothly.
//! * Reduced motion: `120 ms linear` fade (`@0x164f2a10`), `scale = 1`, no bump.
//! * Unfocused window: snaps immediately.

use super::{Ease, Spring, SpringConfig};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Presence enter spring and bump spring (`@0x164f29f8`).
pub const ENTER: SpringConfig = SpringConfig::new(700., 26.);
/// Presence exit spring, clamped so it never bounces below zero (`@0x164f29e4`, clamp at `0x8c1df73`).
pub const EXIT: SpringConfig = SpringConfig::new(900., 45.).clamp(true);
/// Bump velocity impulse in units/ms (`@0x164ed100`) and cap (`@0x164ed104`).
pub const BUMP_IMPULSE: f64 = 0.0096;
pub const BUMP_MAX_VELOCITY: f64 = 0.0144;
/// Reduced-motion fade duration (`@0x164f2a10`: `SPEC(linear, 120.0ms)`).
pub const REDUCED_MS: f64 = 120.;
/// Opacity ramp multiplier on presence (`2.5 * presence` clamped to `0..=1`).
pub const OPACITY_GAIN: f32 = 2.5;
/// Presence threshold below which an exiting badge unmounts.
pub const HIDE_EPSILON: f32 = 0.001;

/// One rendered frame of an animated mention badge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BadgeFrame {
    pub count: u64,
    pub low_importance: bool,
    pub scale: f32,
    pub opacity: f32,
}

struct ReducedFade {
    from: f64,
    to: f64,
    start: f64,
    done: bool,
}

impl ReducedFade {
    fn done_at(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            start: 0.,
            done: true,
        }
    }

    fn retarget(&mut self, to: f64, now: f64) {
        if to == self.to {
            return;
        }
        let cur = self.sample(now);
        self.from = cur;
        self.to = to;
        self.start = now;
        self.done = (to - cur).abs() <= 1e-6;
    }

    fn sample(&mut self, now: f64) -> f64 {
        if self.done {
            return self.to;
        }
        let t = ((now - self.start) / REDUCED_MS).clamp(0., 1.);
        if t >= 1. {
            self.done = true;
            return self.to;
        }
        self.from + (self.to - self.from) * Ease::Linear.apply(t)
    }
}

struct BadgeState {
    count: u64,
    shown_count: u64,
    shown_low_importance: bool,
    presence: Spring,
    bump: Spring,
    reduced_fade: ReducedFade,
}

#[derive(Default)]
struct Store {
    /// Keys previously observed at count 0 so transitioning `0 -> N` plays the enter spring, while badges already
    /// non-zero on first render start settled without popping in.
    seen_zero: HashSet<u64>,
    active: HashMap<u64, BadgeState>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

/// Steps the mention badge under `badge_key` toward `count`.
/// Returns `None` once the badge is at `0` and its exit animation has settled.
pub fn frame(badge_key: u64, count: u64) -> Option<BadgeFrame> {
    frame_with_tone(badge_key, count, false)
}

/// Steps the mention badge under `badge_key` toward `count` while retaining its last non-zero `low_importance`
/// styling across the exit animation.
pub fn frame_with_tone(badge_key: u64, count: u64, low_importance: bool) -> Option<BadgeFrame> {
    let now = super::now();
    let reduced = super::reduced();
    let focused = super::window_active();

    STORE.with(|store| {
        let mut store_ref = store.borrow_mut();
        let store = &mut *store_ref;

        if count == 0 && !store.active.contains_key(&badge_key) {
            if store.seen_zero.len() > 4096 {
                store.seen_zero.clear();
            }
            store.seen_zero.insert(badge_key);
            return None;
        }

        let was_zero = store.seen_zero.remove(&badge_key);
        let state = store.active.entry(badge_key).or_insert_with(|| {
            if was_zero && focused {
                let mut presence = Spring::new(ENTER, 0., now);
                if !reduced {
                    presence.retarget(1., now);
                } else {
                    presence.snap(1., now);
                }
                let mut reduced_fade = ReducedFade::done_at(if reduced { 0. } else { 1. });
                if reduced {
                    reduced_fade.retarget(1., now);
                }
                BadgeState {
                    count,
                    shown_count: count,
                    shown_low_importance: low_importance,
                    presence,
                    bump: Spring::new(ENTER, 0., now),
                    reduced_fade,
                }
            } else {
                // First render with a non-zero count (or unfocused): start settled at 1.
                BadgeState {
                    count,
                    shown_count: count,
                    shown_low_importance: low_importance,
                    presence: Spring::new(ENTER, 1., now),
                    bump: Spring::new(ENTER, 0., now),
                    reduced_fade: ReducedFade::done_at(1.),
                }
            }
        });

        if count > 0 {
            state.shown_low_importance = low_importance;
        }

        let prev = state.count;
        if count != prev {
            state.count = count;
            if count > 0 {
                state.shown_count = count;
                if focused && !reduced && count > prev && prev > 0 {
                    state.bump.config = ENTER;
                    state.bump.impulse(BUMP_IMPULSE, BUMP_MAX_VELOCITY, now);
                }
                if !focused {
                    state.presence.snap(1., now);
                    state.bump.snap(0., now);
                    state.reduced_fade = ReducedFade::done_at(1.);
                } else if reduced {
                    state.presence.snap(1., now);
                    state.bump.snap(0., now);
                    state.reduced_fade.retarget(1., now);
                } else {
                    state.presence.config = ENTER;
                    state.presence.retarget(1., now);
                    state.reduced_fade = ReducedFade::done_at(1.);
                }
            } else if !focused {
                state.presence.snap(0., now);
                state.bump.snap(0., now);
                state.reduced_fade = ReducedFade::done_at(0.);
            } else if reduced {
                state.presence.snap(0., now);
                state.bump.snap(0., now);
                state.reduced_fade.retarget(0., now);
            } else {
                state.presence.config = EXIT;
                state.presence.retarget(0., now);
            }
        }

        if !focused {
            if state.count == 0 {
                store.active.remove(&badge_key);
                store.seen_zero.insert(badge_key);
                return None;
            }
            return Some(BadgeFrame {
                count: state.shown_count,
                low_importance: state.shown_low_importance,
                scale: 1.,
                opacity: 1.,
            });
        }

        if reduced {
            let op = state.reduced_fade.sample(now) as f32;
            let moving = !state.reduced_fade.done;
            if state.count == 0 && !moving && op <= HIDE_EPSILON {
                store.active.remove(&badge_key);
                store.seen_zero.insert(badge_key);
                return None;
            }
            if moving {
                super::keep_animating();
            }
            return Some(BadgeFrame {
                count: state.shown_count,
                low_importance: state.shown_low_importance,
                scale: 1.,
                opacity: op.clamp(0., 1.),
            });
        }

        state.presence.step_to(now);
        state.bump.step_to(now);
        let p = state.presence.position() as f32;
        let b = state.bump.position() as f32;
        let moving = !state.presence.is_done() || !state.bump.is_done();

        if state.count == 0 && (!moving || p <= HIDE_EPSILON) {
            store.active.remove(&badge_key);
            store.seen_zero.insert(badge_key);
            return None;
        }

        if moving {
            super::keep_animating();
        }

        Some(BadgeFrame {
            count: state.shown_count,
            low_importance: state.shown_low_importance,
            scale: (p + b).max(0.),
            opacity: (OPACITY_GAIN * p).clamp(0., 1.),
        })
    })
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    STORE.with(|store| *store.borrow_mut() = Store::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::motion::{
        begin_frame, freeze, is_active, key, reset_for_tests as reset_motion, set_window_active,
    };

    fn at(ms: f64, reduced: bool) {
        freeze(Some(ms));
        begin_frame(reduced);
    }

    #[test]
    fn existing_badge_starts_settled_and_zero_to_one_springs_in() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);

        // Badge already non-zero on first render starts settled at 1.
        let existing = frame(key("existing"), 5).expect("shown");
        assert_eq!(
            existing,
            BadgeFrame {
                count: 5,
                low_importance: false,
                scale: 1.,
                opacity: 1.
            }
        );
        assert!(!is_active());

        // Badge observed at 0, then receives a mention -> springs in on (700, 26).
        let k = key("fresh");
        assert_eq!(frame(k, 0), None);
        assert!(!is_active());

        at(100., false);
        let start = frame(k, 1).expect("entering");
        assert_eq!(start.count, 1);
        assert_eq!(start.scale, 0.);
        assert_eq!(start.opacity, 0.);
        assert!(is_active());

        at(140., false);
        let mid = frame(k, 1).expect("moving");
        assert!(mid.scale > 0.3, "{mid:?}");
        assert!(mid.opacity > 0.7, "{mid:?}");

        at(2000., false);
        let done = frame(k, 1).expect("settled");
        assert_eq!(
            done,
            BadgeFrame {
                count: 1,
                low_importance: false,
                scale: 1.,
                opacity: 1.
            }
        );
        assert!(!is_active());
    }

    #[test]
    fn incrementing_count_bumps_scale_above_one_and_clearing_shrinks_out() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let k = key("bump");
        at(0., false);
        let _ = frame(k, 2);
        assert!(!is_active());

        // Increment 2 -> 3 imparts a positive velocity impulse on bump spring.
        at(100., false);
        let _ = frame(k, 3).expect("bumped");
        assert!(is_active());
        at(135., false);
        let peak = frame(k, 3).expect("bumping");
        assert!(
            peak.scale > 1.05,
            "expected scale overshoot > 1.05, got {peak:?}"
        );

        at(2000., false);
        assert_eq!(frame(k, 3).unwrap().scale, 1.);
        assert!(!is_active());

        // Clearing 3 -> 0 keeps "3" mounted while shrinking on clamped exit spring (900, 45).
        at(2016., false);
        let leave_start = frame(k, 0).expect("leaving");
        assert_eq!(leave_start.count, 3);
        assert!(is_active());

        at(2046., false);
        let leave_mid = frame(k, 0).expect("mid-leave");
        assert_eq!(leave_mid.count, 3);
        assert!(
            leave_mid.scale > 0.1 && leave_mid.scale < 0.9,
            "{leave_mid:?}"
        );

        at(3000., false);
        assert_eq!(frame(k, 0), None);
        assert!(!is_active());
    }

    #[test]
    fn reduced_motion_fades_over_120ms_without_scaling_and_unfocused_snaps() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let k = key("red");
        at(0., true);
        assert_eq!(frame(k, 0), None);
        at(100., true);
        let start = frame(k, 1).expect("reduced enter");
        assert_eq!(start.scale, 1.);
        assert_eq!(start.opacity, 0.);
        at(160., true);
        let mid = frame(k, 1).expect("reduced mid");
        assert_eq!(mid.scale, 1.);
        assert!((mid.opacity - 0.5).abs() < 0.02, "{mid:?}");
        at(230., true);
        let done = frame(k, 1).expect("reduced done");
        assert_eq!(done.opacity, 1.);
        assert!(!is_active());

        // Unfocused snaps.
        let uk = key("unfocused");
        set_window_active(false);
        at(300., false);
        assert_eq!(frame(uk, 0), None);
        at(316., false);
        assert_eq!(
            frame(uk, 4),
            Some(BadgeFrame {
                count: 4,
                low_importance: false,
                scale: 1.,
                opacity: 1.
            })
        );
        assert!(!is_active());
        at(332., false);
        assert_eq!(frame(uk, 0), None);
        set_window_active(true);
    }

    #[test]
    fn exiting_badge_retains_last_non_zero_importance_tone() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let k = key("rail-tone");
        at(0., false);
        let settled = frame_with_tone(k, 2, false).expect("shown");
        assert!(!settled.low_importance);

        // Clearing mentions makes the caller pass `low_importance = true` (`high_mentions == 0`); the exiting badge
        // must keep its red high-importance color while shrinking out.
        at(100., false);
        let leave_start = frame_with_tone(k, 0, true).expect("leaving");
        assert_eq!(leave_start.count, 2);
        assert!(!leave_start.low_importance);

        at(135., false);
        let leave_mid = frame_with_tone(k, 0, true).expect("mid-leave");
        assert_eq!(leave_mid.count, 2);
        assert!(!leave_mid.low_importance);
        assert!(leave_mid.scale < 0.9);

        at(1000., false);
        assert_eq!(frame_with_tone(k, 0, true), None);
    }
}
