//! Smooth mouse-wheel scrolling for every scroller in the window.
//!
//! Discrete mouse-wheel detents arrive from Windows as `ScrollDelta::Lines` (typically 3 lines per notch from
//! `SPI_GETWHEELSCROLLLINES`). Rather than jumping the scroller in one frame, this layer intercepts `Lines` events in
//! the capture phase, scales them by Chromium's Windows line step (`100 / 3` CSS px per line, i.e. 100 px per standard
//! 3-line notch), and eases the scroll across monitor-paced frames (`window.on_next_frame`) by dispatching
//! `ScrollDelta::Pixels` steps. Precision touchpads and scripted pixel scrolls (`ScrollDelta::Pixels`), Ctrl+wheel
//! zoom gestures, and discrete wheel controls registered via `note_bypass` pass straight through untouched.

use super::motion;
use gpui::{
    Bounds, DispatchPhase, IntoElement, Modifiers, MouseDownEvent, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, ScrollSource, Styled, TouchPhase, Window, point, px,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// Chromium's Windows wheel step (`kScrollbarPixelsPerLine = 100.0 / 3.0`): 100 CSS px for a default 3-line notch.
pub(crate) const PIXELS_PER_LINE: f32 = 100.0 / 3.0;

/// Exponential ease-out time constant (ms): fast initial movement (~27% on a 60 Hz first frame) settling in ~180 ms.
const TAU_MS: f64 = 52.0;

/// Step duration used on the first frame after idle so the opening frame moves crisply without a dead tick.
const FIRST_STEP_MS: f64 = 16.0;

/// Bounds on per-frame elapsed time so wake jitter or a stalled frame never explodes or stalls the glide.
const MIN_STEP_MS: f64 = 1.0;
const MAX_STEP_MS: f64 = 34.0;

/// Remaining distance at or under which the final step snaps exactly to the target with zero drift.
const SNAP_EPSILON: f64 = 0.5;

#[derive(Default)]
struct WheelGlide {
    rem_x: f64,
    rem_y: f64,
    position: Point<Pixels>,
    modifiers: Modifiers,
    active: bool,
    last_tick: Option<Instant>,
    sending: bool,
    scheduled: bool,
}

impl WheelGlide {
    fn cancel(&mut self) {
        self.rem_x = 0.0;
        self.rem_y = 0.0;
        self.active = false;
        self.last_tick = None;
    }

    fn add_wheel(&mut self, position: Point<Pixels>, lines: Point<f32>, modifiers: Modifiers) {
        let dx = f64::from(lines.x) * f64::from(PIXELS_PER_LINE);
        let dy = f64::from(lines.y) * f64::from(PIXELS_PER_LINE);
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        // Reversing direction cancels any remaining glide on that axis immediately.
        if (dx > 0.0 && self.rem_x < 0.0) || (dx < 0.0 && self.rem_x > 0.0) {
            self.rem_x = 0.0;
        }
        if (dy > 0.0 && self.rem_y < 0.0) || (dy < 0.0 && self.rem_y > 0.0) {
            self.rem_y = 0.0;
        }
        self.rem_x += dx;
        self.rem_y += dy;
        self.position = position;
        self.modifiers = modifiers;
        self.active = true;
    }

    fn step(
        &mut self,
        now: Instant,
        reduced: bool,
    ) -> Option<(Point<Pixels>, Point<Pixels>, Modifiers)> {
        if !self.active {
            return None;
        }
        let dt_ms = match self.last_tick {
            Some(prev) => (now.saturating_duration_since(prev).as_secs_f64() * 1000.0)
                .clamp(MIN_STEP_MS, MAX_STEP_MS),
            None => FIRST_STEP_MS,
        };
        self.last_tick = Some(now);
        let fraction = if reduced {
            1.0
        } else {
            1.0 - (-dt_ms / TAU_MS).exp()
        };
        let take_x = take_axis(&mut self.rem_x, fraction, reduced);
        let take_y = take_axis(&mut self.rem_y, fraction, reduced);
        if self.rem_x == 0.0 && self.rem_y == 0.0 {
            self.active = false;
            self.last_tick = None;
        }
        if take_x == 0.0 && take_y == 0.0 {
            return None;
        }
        Some((
            self.position,
            point(px(take_x as f32), px(take_y as f32)),
            self.modifiers,
        ))
    }
}

fn take_axis(rem: &mut f64, fraction: f64, reduced: bool) -> f64 {
    if *rem == 0.0 {
        return 0.0;
    }
    if reduced || rem.abs() <= SNAP_EPSILON {
        let take = *rem;
        *rem = 0.0;
        take
    } else {
        let take = *rem * fraction;
        *rem -= take;
        if rem.abs() <= SNAP_EPSILON * 0.25 {
            let total = take + *rem;
            *rem = 0.0;
            total
        } else {
            take
        }
    }
}

/// Shared wheel-glide state kept on `Root`.
#[derive(Clone, Default)]
pub(super) struct Shared(Rc<RefCell<WheelGlide>>);

thread_local! {
    /// Active window's wheel glide so scrollbar drags and programmatic springs can cancel it directly.
    static CURRENT: RefCell<Option<Shared>> = const { RefCell::new(None) };
    /// Screen bounds of discrete non-scroller wheel widgets drawn in the current frame.
    static BYPASS: RefCell<Vec<Bounds<Pixels>>> = const { RefCell::new(Vec::new()) };
}

/// Clears per-frame discrete wheel bypass bounds at the start of `Root::render`.
pub(super) fn begin_frame() {
    BYPASS.with(|list| list.borrow_mut().clear());
}

/// Registers screen bounds of a widget that expects raw discrete wheel ticks (such as stream zoom or a reaction grid).
pub(super) fn note_bypass(bounds: Bounds<Pixels>) {
    BYPASS.with(|list| list.borrow_mut().push(bounds));
}

fn is_bypassed(position: Point<Pixels>) -> bool {
    BYPASS.with(|list| {
        list.borrow()
            .iter()
            .any(|bounds| bounds.contains(&position))
    })
}

/// Cancels any active wheel-scroll glide (called when a scrollbar drag or programmatic spring takes over).
pub(super) fn cancel() {
    CURRENT.with(|slot| {
        if let Some(shared) = slot.borrow().as_ref() {
            shared.0.borrow_mut().cancel();
        }
    });
}

fn schedule_tick(shared: Shared, window: &Window) {
    {
        let mut state = shared.0.borrow_mut();
        if state.scheduled || !state.active {
            return;
        }
        state.scheduled = true;
    }
    window.on_next_frame(move |window, cx| {
        let step = {
            let mut state = shared.0.borrow_mut();
            state.scheduled = false;
            let step = state.step(Instant::now(), motion::reduced());
            if step.is_some() {
                state.sending = true;
            }
            step
        };
        if let Some((_origin_pos, delta, modifiers)) = step {
            // Use the live pointer position rather than the stale wheel-start coordinate so moving
            // the cursor mid-glide never overwrites `window.mouse_position()` and freezes hover.
            let live_pos = window.mouse_position();
            // `Window::dispatch_event` divides `position` by `ui_zoom` (but leaves `delta` in CSS pixels).
            let zoom = window.ui_zoom();
            let dispatch_pos = if (zoom - 1.0).abs() < f32::EPSILON {
                live_pos
            } else {
                point(live_pos.x * zoom, live_pos.y * zoom)
            };
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: dispatch_pos,
                    delta: ScrollDelta::Pixels(delta),
                    modifiers,
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Pointer,
                }),
                cx,
            );
            let keep_going = {
                let mut state = shared.0.borrow_mut();
                state.sending = false;
                state.active
            };
            if keep_going {
                schedule_tick(shared, window);
            }
        }
    });
}

/// Invisible capture layer mounted on `Root` that turns discrete wheel ticks into smooth monitor-paced pixel steps.
pub(super) fn layer(shared: Shared, bypass_all: bool) -> impl IntoElement {
    CURRENT.with(|slot| *slot.borrow_mut() = Some(shared.clone()));
    gpui::canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let wheel_state = shared.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if wheel_state.0.borrow().sending {
                    return;
                }
                match event.delta {
                    ScrollDelta::Pixels(_) => {
                        // Touchpad, middle-click autoscroll, or scripted pixel scroll takes over immediately.
                        wheel_state.0.borrow_mut().cancel();
                    }
                    ScrollDelta::Lines(lines) => {
                        if event.modifiers.control || bypass_all || is_bypassed(event.position) {
                            return;
                        }
                        if lines.x == 0.0 && lines.y == 0.0 {
                            return;
                        }
                        cx.stop_propagation();
                        wheel_state.0.borrow_mut().add_wheel(
                            event.position,
                            lines,
                            event.modifiers,
                        );
                        schedule_tick(wheel_state.clone(), window);
                    }
                }
            });
            let press_state = shared.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    press_state.0.borrow_mut().cancel();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn one_windows_notch_glides_exactly_100_pixels_monotonically() {
        let mut glide = WheelGlide::default();
        glide.add_wheel(
            point(px(400.), px(300.)),
            Point { x: 0.0, y: -3.0 },
            Modifiers::default(),
        );
        let mut now = Instant::now();
        let mut steps = Vec::new();
        while glide.active && steps.len() < 120 {
            if let Some((_, delta, _)) = glide.step(now, false) {
                steps.push(f32::from(delta.y));
            }
            now += Duration::from_micros(16_667);
        }
        assert!(!glide.active, "glide should finish within 120 frames");
        assert!(
            (8..=20).contains(&steps.len()),
            "expected ~10-16 frames at 60 Hz, got {}",
            steps.len()
        );
        assert!(
            steps.iter().all(|&d| d < 0.0),
            "every step must move downward without overshoot"
        );
        // First frame moves crisply (20..35 px of 100 px).
        assert!(
            steps[0] < -20.0 && steps[0] > -35.0,
            "first step was {}",
            steps[0]
        );
        let total: f32 = steps.iter().sum();
        assert!(
            (total + 100.0).abs() < 0.01,
            "sum of steps must equal -100 px, got {total}"
        );
    }

    #[test]
    fn high_refresh_rate_converges_to_same_distance_with_more_frames() {
        let mut glide = WheelGlide::default();
        glide.add_wheel(
            point(px(400.), px(300.)),
            Point { x: 0.0, y: -3.0 },
            Modifiers::default(),
        );
        let mut now = Instant::now();
        let mut steps = Vec::new();
        while glide.active && steps.len() < 200 {
            if let Some((_, delta, _)) = glide.step(now, false) {
                steps.push(f32::from(delta.y));
            }
            now += Duration::from_micros(6_944); // 144 Hz
        }
        assert!(!glide.active);
        assert!(steps.len() >= 20, "144 Hz should produce 20+ smooth frames");
        let total: f32 = steps.iter().sum();
        assert!((total + 100.0).abs() < 0.02, "total={total}");
    }

    #[test]
    fn reversing_direction_cancels_opposing_momentum_immediately() {
        let mut glide = WheelGlide::default();
        let pos = point(px(100.), px(100.));
        glide.add_wheel(pos, Point { x: 0.0, y: -6.0 }, Modifiers::default());
        let now = Instant::now();
        let first = glide.step(now, false).unwrap().1;
        assert!(f32::from(first.y) < 0.0);
        // Reverse immediately: old negative remainder is dropped and positive delta starts fresh.
        glide.add_wheel(pos, Point { x: 0.0, y: 3.0 }, Modifiers::default());
        let next = glide
            .step(now + Duration::from_millis(16), false)
            .unwrap()
            .1;
        assert!(f32::from(next.y) > 0.0);
        let mut total = f32::from(next.y);
        let mut t = now + Duration::from_millis(32);
        while glide.active {
            if let Some((_, d, _)) = glide.step(t, false) {
                total += f32::from(d.y);
            }
            t += Duration::from_millis(16);
        }
        assert!((total - 100.0).abs() < 0.01, "reversed total={total}");
    }

    #[test]
    fn reduced_motion_delivers_full_step_in_one_frame() {
        let mut glide = WheelGlide::default();
        glide.add_wheel(
            point(px(100.), px(100.)),
            Point { x: 0.0, y: -3.0 },
            Modifiers::default(),
        );
        let (_, delta, _) = glide.step(Instant::now(), true).unwrap();
        assert!((f32::from(delta.y) + 100.0).abs() < 0.01);
        assert!(!glide.active);
    }

    #[test]
    fn continuous_notches_accumulate_exact_distance() {
        let mut glide = WheelGlide::default();
        let pos = point(px(100.), px(100.));
        let mut now = Instant::now();
        let mut total = 0.0f32;
        for _ in 0..4 {
            glide.add_wheel(pos, Point { x: 0.0, y: -3.0 }, Modifiers::default());
            for _ in 0..3 {
                if let Some((_, d, _)) = glide.step(now, false) {
                    total += f32::from(d.y);
                }
                now += Duration::from_millis(16);
            }
        }
        while glide.active {
            if let Some((_, d, _)) = glide.step(now, false) {
                total += f32::from(d.y);
            }
            now += Duration::from_millis(16);
        }
        assert!((total + 400.0).abs() < 0.05, "total={total}");
    }
}
