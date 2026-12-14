//! Side-panel open and close animation (`SidePanels` in Discord's native desktop client: `0x4ddbe02` ->
//! `0x4f4f250`, spring `@0x149eb020`, peak normalization `0x9f40c23` / `0x4fef049`).
//!
//! * Spring: `{tension: 300, friction: 27, mass: 1}` (`clamp: false`, `delay: 0`).
//! * Peak normalization: on every target change, the spring is pre-simulated in 1 ms steps up to its first
//!   velocity reversal to find the first extremum `peak`, scaling displacement by `(to - from) / (peak - from)`
//!   and snapping to rest as soon as the live velocity crosses zero after moving toward the target. The result
//!   reaches the target smoothly at ~290 ms with zero overshoot and zero trailing frames.
//! * Layout: while animating (`0 < progress < 1`), the panel sits inside an `overflow_hidden` flex-none box
//!   whose width is `full_width * progress`, while its inner content stays full-width and left-anchored so the
//!   chat column and composer resize in lockstep. At rest (`progress == 1`), the inner element is returned
//!   unwrapped.
//! * Closing retains live panel content until the width settles to `0`.
//! * Switching channels or servers snaps every slot to its destination state instead of sliding across routes.
//! * Reduced motion or an unfocused window snaps immediately.

use super::{FRAME_CAP_MS, SpringConfig};
use dc_state::Id;
use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use std::cell::RefCell;
use std::collections::HashMap;

/// Side-panel spring (`@0x149eb020`: tension 300, friction 27, mass 1).
pub const SPRING: SpringConfig = SpringConfig::new(300., 27.);

/// Threshold below which a closing panel unmounts.
const HIDE_EPSILON: f32 = 0.001;

/// Independent right-edge side-panel slots that can animate concurrently (e.g., member list closing while
/// search opens).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Members,
    DmProfile,
    Search,
    GroupMembers,
    NewThread,
    ThreadSide,
    ModView,
    ForumMembers,
}

/// One rendered frame of an animated side panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Progress from `0.0` (closed) to `1.0` (open).
    pub progress: f32,
    /// Animated width in logical px (`full_width * progress`).
    pub width: f32,
    /// Full resting width in logical px (used to keep inner content fixed-width while clipping).
    pub full_width: f32,
    /// Whether the spring is still in flight this frame.
    pub animating: bool,
}

/// Peak-normalized spring matching the native desktop client's tag-8 spring (`0x9f40c23` / `0x4fef049`).
#[derive(Clone, Copy, Debug)]
pub struct PeakSpring {
    from: f64,
    to: f64,
    position: f64,
    /// Units per millisecond.
    velocity: f64,
    scale: f64,
    done: bool,
    moved_toward_target: bool,
    stepped_to: f64,
}

impl PeakSpring {
    pub fn new(at: f64, now: f64) -> Self {
        Self {
            from: at,
            to: at,
            position: at,
            velocity: 0.,
            scale: 1.,
            done: true,
            moved_toward_target: false,
            stepped_to: now,
        }
    }

    pub fn value(&self) -> f64 {
        if self.done {
            self.position
        } else {
            self.from + (self.position - self.from) * self.scale
        }
    }

    pub fn target(&self) -> f64 {
        self.to
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn snap(&mut self, to: f64, now: f64) {
        self.from = to;
        self.to = to;
        self.position = to;
        self.velocity = 0.;
        self.scale = 1.;
        self.done = true;
        self.moved_toward_target = false;
        self.stepped_to = now;
    }

    pub fn retarget(&mut self, to: f64, now: f64) {
        if (to - self.to).abs() < 1e-9 {
            return;
        }
        self.step_to(now);
        let cur_pos = self.value();
        let cur_vel = if self.done {
            0.
        } else {
            self.velocity * self.scale
        };
        self.position = cur_pos;
        self.velocity = cur_vel;
        self.from = cur_pos;
        self.to = to;
        self.done = false;
        self.moved_toward_target = false;
        self.stepped_to = now;
        self.scale = compute_peak_scale(cur_pos, cur_vel, to);
    }

    pub fn step_to(&mut self, now: f64) {
        if self.done {
            self.stepped_to = now;
            return;
        }
        let mut steps = (now - self.stepped_to).floor();
        if steps < 1. {
            return;
        }
        self.stepped_to += steps;
        let delta = self.to - self.from;
        let precision = if delta == 0. {
            0.005
        } else {
            (0.001 * delta.abs()).min(1.)
        };
        let rest_velocity = precision / 10.;
        while steps > 0. && !self.done {
            let chunk = steps.min(FRAME_CAP_MS);
            for _ in 0..chunk as u32 {
                if (self.to - self.position).abs() <= precision
                    && self.velocity.abs() <= rest_velocity
                {
                    self.snap(self.to, self.stepped_to);
                    return;
                }
                let acc = (-(1e-6 * SPRING.tension) * (self.position - self.to)
                    - (0.001 * SPRING.friction) * self.velocity)
                    / SPRING.mass;
                self.velocity += acc;
                self.position += self.velocity;
                if delta * self.velocity > 0. {
                    self.moved_toward_target = true;
                } else if self.moved_toward_target {
                    self.snap(self.to, self.stepped_to);
                    return;
                }
            }
            steps -= chunk;
        }
    }
}

/// Pre-simulates the spring in 1 ms steps until its first velocity reversal (`0x9f40cf5..0x9f40e11`)
/// and returns `(to - from) / (peak - from)` so the first peak lands exactly on `to` without overshoot.
fn compute_peak_scale(from: f64, initial_velocity: f64, to: f64) -> f64 {
    let delta = to - from;
    if delta == 0. {
        return 1.;
    }
    let precision = (0.001 * delta.abs()).min(1.);
    let rest_velocity = precision / 10.;
    let mut pos = from;
    let mut vel = initial_velocity;
    let mut peak = to;
    let mut seen_toward = false;
    for _ in 0..10_000 {
        if (to - pos).abs() <= precision && vel.abs() <= rest_velocity {
            break;
        }
        let acc =
            (-(1e-6 * SPRING.tension) * (pos - to) - (0.001 * SPRING.friction) * vel) / SPRING.mass;
        vel += acc;
        pos += vel;
        let toward = delta * vel > 0.;
        if seen_toward && !toward {
            break;
        }
        if (pos - peak) * delta > 0. {
            peak = pos;
        }
        seen_toward = toward;
    }
    let span = peak - from;
    if span == 0. { 1. } else { delta / span }
}

struct SlotState {
    spring: PeakSpring,
    width: f32,
}

#[derive(Default)]
struct Store {
    context: Option<(Option<Id>, Option<Id>)>,
    slots: HashMap<Slot, SlotState>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

/// Resets side-panel springs when the active `(guild, channel)` changes so navigating between channels,
/// servers, or Home snaps panels cleanly to their destination state.
pub fn sync_context(context: (Option<Id>, Option<Id>)) {
    STORE.with(|store| {
        let mut store = store.borrow_mut();
        if store.context.is_some_and(|prev| prev != context) {
            store.slots.clear();
        }
        store.context = Some(context);
    });
}

/// Immediately snaps `slot` to `shown` at `full_width` (for viewport-threshold hides or collapsed UI).
pub fn snap(slot: Slot, shown: bool, full_width: f32) {
    let now = super::now();
    let target = if shown { 1. } else { 0. };
    STORE.with(|store| {
        let mut store = store.borrow_mut();
        let entry = store.slots.entry(slot).or_insert_with(|| SlotState {
            spring: PeakSpring::new(target, now),
            width: full_width,
        });
        entry.spring.snap(target, now);
        if full_width > 0. {
            entry.width = full_width;
        }
    });
}

/// Steps `slot` toward `shown` (`true` -> `1.0`, `false` -> `0.0`) for a panel whose full width is
/// `full_width`. Returns `None` once hidden and settled.
pub fn step(slot: Slot, shown: bool, full_width: f32) -> Option<Frame> {
    let now = super::now();
    let instant = super::reduced() || !super::window_active();
    let target = if shown { 1. } else { 0. };

    STORE.with(|store| {
        let mut store = store.borrow_mut();
        let entry = store.slots.entry(slot).or_insert_with(|| SlotState {
            spring: PeakSpring::new(target, now),
            width: full_width,
        });
        if shown && full_width > 0. {
            entry.width = full_width;
        }
        if instant {
            entry.spring.snap(target, now);
        } else {
            entry.spring.retarget(target, now);
            entry.spring.step_to(now);
        }
        let animating = !entry.spring.is_done();
        if animating {
            super::keep_animating();
        }
        let progress = (entry.spring.value() as f32).clamp(0., 1.);
        if !shown && !animating && progress <= HIDE_EPSILON {
            return None;
        }
        if entry.width <= 0. {
            return None;
        }
        Some(Frame {
            progress,
            width: entry.width * progress,
            full_width: entry.width,
            animating,
        })
    })
}

/// Whether `slot` is currently playing its close animation (`target == 0` and still visible), so callers
/// can retain panel content until the width settles to `0`.
pub fn is_closing(slot: Slot) -> bool {
    STORE.with(|store| {
        store.borrow().slots.get(&slot).is_some_and(|entry| {
            entry.spring.target() == 0.
                && (!entry.spring.is_done() || entry.spring.value() as f32 > HIDE_EPSILON)
        })
    })
}

/// Wraps a full-width side panel element in an `overflow_hidden` box of `frame.width` while animating,
/// and returns `inner` untouched at rest (`progress == 1` and settled).
pub fn wrap(frame: Frame, inner: AnyElement) -> AnyElement {
    if !frame.animating && frame.progress >= 1. {
        return inner;
    }
    div()
        .flex_none()
        .w(px(frame.width))
        .h_full()
        .overflow_hidden()
        .flex()
        .flex_row()
        .child(inner)
        .into_any_element()
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    STORE.with(|store| *store.borrow_mut() = Store::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::motion::{
        begin_frame, freeze, is_active, reset_for_tests as reset_motion, set_window_active,
    };

    fn at(ms: f64, reduced: bool) {
        freeze(Some(ms));
        begin_frame(reduced);
    }

    #[test]
    fn peak_normalized_spring_reaches_target_without_overshoot_and_settles_around_290ms() {
        let mut spring = PeakSpring::new(0., 0.);
        spring.retarget(1., 0.);
        assert!(
            spring.scale > 0.97 && spring.scale < 0.99,
            "{}",
            spring.scale
        );
        let mut prev = 0.;
        let mut settled_at = None;
        for t in 1..=500 {
            spring.step_to(t as f64);
            let v = spring.value();
            assert!(
                v >= prev - 1e-9,
                "monotonic open failed at {t}ms: {v} < {prev}"
            );
            assert!(v <= 1.0 + 1e-6, "overshoot at {t}ms: {v}");
            prev = v;
            if spring.is_done() && settled_at.is_none() {
                settled_at = Some(t);
            }
        }
        let settled = settled_at.expect("spring must settle");
        assert!(
            (270..=310).contains(&settled),
            "expected first-peak settle near 290ms, got {settled}ms"
        );
        assert_eq!(spring.value(), 1.);
    }

    #[test]
    fn first_mount_starts_at_rest_and_toggle_animates_open_and_close() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        sync_context((Some(1), Some(10)));

        // Already open on initial mount: no animation, full width immediately.
        let rest = step(Slot::Members, true, 265.).expect("visible");
        assert_eq!(rest.width, 265.);
        assert!(!rest.animating);
        assert!(!is_active());

        // Toggle closed: retains width and animates 265 -> 0.
        at(100., false);
        let close0 = step(Slot::Members, false, 0.).expect("still visible on frame 0");
        assert!(close0.animating);
        assert!(is_closing(Slot::Members));
        assert!(is_active());

        at(180., false);
        let mid = step(Slot::Members, false, 0.).expect("mid-close");
        assert!(mid.width > 40. && mid.width < 220., "width={}", mid.width);
        assert_eq!(mid.full_width, 265.);
        assert!(is_closing(Slot::Members));

        at(450., false);
        assert!(step(Slot::Members, false, 0.).is_none());
        assert!(!is_closing(Slot::Members));
        assert!(!is_active());

        // Toggle open: animates 0 -> 265.
        at(500., false);
        let open0 = step(Slot::Members, true, 265.).expect("opening");
        assert!(open0.animating);
        assert_eq!(open0.width, 0.);

        at(580., false);
        let open_mid = step(Slot::Members, true, 265.).expect("mid-open");
        assert!(
            open_mid.width > 40. && open_mid.width < 220.,
            "width={}",
            open_mid.width
        );

        at(850., false);
        let open_done = step(Slot::Members, true, 265.).expect("settled open");
        assert_eq!(open_done.width, 265.);
        assert!(!open_done.animating);
        assert!(!is_active());
    }

    #[test]
    fn mid_flight_reversal_is_continuous_without_jump() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        sync_context((Some(1), Some(10)));
        assert!(step(Slot::Members, false, 265.).is_none());

        // Start opening.
        at(10., false);
        let _ = step(Slot::Members, true, 265.);
        at(90., false);
        let opening = step(Slot::Members, true, 265.).expect("mid-open");
        assert!(opening.width > 50. && opening.width < 220.);

        // Reverse to closing right at t=90ms: position must not jump.
        at(91., false);
        let reversed = step(Slot::Members, false, 0.).expect("reversing");
        assert!(
            (reversed.width - opening.width).abs() < 10.,
            "jump on reverse: {} -> {}",
            opening.width,
            reversed.width
        );

        // Must cleanly settle back to hidden.
        at(500., false);
        assert!(step(Slot::Members, false, 0.).is_none());
        assert!(!is_active());
    }

    #[test]
    fn channel_switch_snaps_without_sliding() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        sync_context((Some(1), Some(10)));
        let _ = step(Slot::Members, true, 265.);

        // Switch to Home (no member list): snaps closed immediately.
        at(50., false);
        sync_context((None, None));
        assert!(step(Slot::Members, false, 0.).is_none());
        assert!(!is_active());

        // Switch to another guild with member list open: snaps open immediately.
        at(100., false);
        sync_context((Some(2), Some(20)));
        let frame = step(Slot::Members, true, 265.).expect("open immediately");
        assert_eq!(frame.width, 265.);
        assert!(!frame.animating);
        assert!(!is_active());
    }

    #[test]
    fn reduced_motion_and_unfocused_window_snap_immediately() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., true);
        sync_context((Some(1), Some(10)));
        assert!(step(Slot::Search, false, 419.).is_none());

        at(16., true);
        let open = step(Slot::Search, true, 419.).expect("instant open");
        assert_eq!(open.width, 419.);
        assert!(!open.animating);
        assert!(!is_active());

        // Unfocused window snaps too.
        set_window_active(false);
        at(32., false);
        assert!(step(Slot::Search, false, 0.).is_none());
        assert!(!is_active());
        set_window_active(true);
    }

    #[test]
    fn members_and_search_slots_animate_independently_on_swap() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        sync_context((Some(1), Some(10)));
        assert!(step(Slot::Members, true, 265.).is_some());
        assert!(step(Slot::Search, false, 419.).is_none());

        // Open search while member list closes simultaneously.
        at(50., false);
        let _ = step(Slot::Members, false, 0.);
        let _ = step(Slot::Search, true, 419.);

        at(130., false);
        let mem = step(Slot::Members, false, 0.).expect("members closing");
        let srch = step(Slot::Search, true, 419.).expect("search opening");
        assert!(mem.width > 40. && mem.width < 220., "mem={}", mem.width);
        assert!(srch.width > 60. && srch.width < 360., "srch={}", srch.width);
        assert!(mem.animating && srch.animating);

        at(450., false);
        assert!(step(Slot::Members, false, 0.).is_none());
        let srch_done = step(Slot::Search, true, 419.).expect("search settled");
        assert_eq!(srch_done.width, 419.);
        assert!(!srch_done.animating);
        assert!(!is_active());
    }
}
