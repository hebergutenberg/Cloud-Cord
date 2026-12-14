//! Not in the pinned client: reaction bar open, pill width/stage enter & leave, self-react emoji pop, new-pill count
//! rise, and per-digit spring odometer, matching Discord's native desktop client (`reaction_motion.rs` RVAs
//! `0x203cf12`, `0x2051296`, `0x2051d65`, and `features_ui/reaction.rs` RVA `0x5eeae60`).
//!
//! * Bar open (`open`): spring `{tension: 1000, friction: 63, mass: 1}` (`@0x135adbe0`); instant on reduced motion or
//!   unfocused window.
//! * Pill width (`width`): spring `{tension: 600, friction: 40, mass: 1}` (`@0x135adbf4`); reduced motion runs a
//!   `150 ms linear` fade (`@0x135ae218`). Leaving pills stay mounted until settled, scaling `0.5 + 0.5 * w.max(0)`
//!   and fading with `w.clamp(0, 1)`.
//! * New pill entrance (`stage`): spring `{tension: 650, friction: 31, mass: 1, delay: 60 ms}` (`0x203d97f`), scaling
//!   `0.6 + 0.4 * s` and fading with `s.clamp(0, 1)`.
//! * Self-react emoji pop (`PopState`, `0x2051296`): spring `{tension: 700, friction: 21, mass: 1}` (`0x2051652`)
//!   scaling `0.6 -> 1.0`, delayed `190 ms` with a `60 ms linear` fade (`0 -> 1`, delayed `190 ms`) when the pill was
//!   newly added; reduced motion fades `0.4 -> 1.0` over `150 ms ease-out` (`@0x135ae7d0`).
//! * New pill count rise (`count-rise`, `0x2051d65`): `140 ms ease-out` delayed `240 ms` (`@0x135ae838`), rising
//!   from `0.4` line heights below while fading `0 -> 1`; reduced motion fades `150 ms linear`.
//! * Count odometer (`0x5eeae60`): per changed digit right-to-left with `35 ms` stagger on spring
//!   `{tension: 420, friction: 28, mass: 1}` (`0x5eeb349`); reduced motion cross-fades over `150 ms ease-out`
//!   (`@0x15b7f0a8`).

use super::{Css, Ease, Spring, SpringConfig, key};
use dc_state::{Id, Reaction};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Reaction bar open spring (`@0x135adbe0`).
pub const BAR_OPEN: SpringConfig = SpringConfig::new(1000., 63.);
/// Pill width enter/leave spring (`@0x135adbf4`).
pub const PILL_WIDTH: SpringConfig = SpringConfig::new(600., 40.);
/// New pill stage spring (`0x203d97f`: tension 650, friction 31, delay 60 ms).
pub const PILL_STAGE: SpringConfig = SpringConfig::new(650., 31.).delay(60.);
/// Self-react emoji pop spring (`0x2051652`: tension 700, friction 21).
pub const EMOJI_POP: SpringConfig = SpringConfig::new(700., 21.);
/// Extra delay for the first pop on a newly added pill (`0x205160e`: 190 ms).
pub const EMOJI_POP_NEW_DELAY_MS: f64 = 190.;
/// Fade-in of a newly added pill's emoji (`0x20517f5`: 60 ms linear, delayed 190 ms).
pub const EMOJI_POP_NEW_FADE: Css = Css::new(60., Ease::Linear).delay(190.);
/// Reduced-motion emoji pop fade (`@0x135ae7d0`: 150 ms ease-out).
pub const EMOJI_POP_REDUCED: Css = Css::new(150., Ease::EaseOut);
/// Reduced-motion pill & count fade (`@0x135ae218`: 150 ms linear).
pub const REDUCED_FADE: Css = Css::new(150., Ease::Linear);
/// New pill count rise (`@0x135ae838`, `@0x135ae848`: 140 ms ease-out, delayed 240 ms).
pub const COUNT_RISE: Css = Css::new(140., Ease::EaseOut).delay(240.);
/// Odometer changed-digit spring (`0x5eeb349`: tension 420, friction 28) and right-to-left stagger (`0x23` = 35 ms).
pub const ODOMETER_SPRING: SpringConfig = SpringConfig::new(420., 28.);
pub const ODOMETER_STAGGER_MS: f64 = 35.;
/// Reduced-motion odometer cross-fade (`@0x15b7f0a8`: 150 ms ease-out).
pub const ODOMETER_REDUCED: Css = Css::new(150., Ease::EaseOut);

/// Stable identity of one reaction pill on a message (independent of list order).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PillId {
    pub emoji_id: Option<Id>,
    pub name: String,
    pub burst: bool,
}

impl PillId {
    pub fn of(reaction: &Reaction, burst: bool) -> Self {
        Self {
            emoji_id: reaction.emoji_id,
            name: reaction.name.clone(),
            burst,
        }
    }

    pub fn hash_key(&self, message: Id) -> u64 {
        key(&(
            "reaction-pill",
            message,
            self.emoji_id,
            &self.name,
            self.burst,
        ))
    }
}

/// One pill to render in a message's reaction bar this frame.
#[derive(Clone, Debug)]
pub struct PillFrame {
    pub reaction: Reaction,
    pub burst: bool,
    pub leaving: bool,
    pub pill_key: u64,
    /// Horizontal width factor in `0..=1` (`1` at rest; `< 1` while entering or leaving in full motion).
    pub width: f32,
    /// Measured natural width in px from the previous paint, if known.
    pub measured_width: Option<f32>,
    /// Overall pill card scale (`1` at rest).
    pub pill_scale: f32,
    /// Overall pill card opacity (`1` at rest).
    pub pill_opacity: f32,
    /// Emoji icon scale (`1` at rest; pops `0.6 -> 1.0` on self-react).
    pub emoji_scale: f32,
    /// Emoji icon opacity (`1` at rest).
    pub emoji_opacity: f32,
    /// Count rise vertical offset in fractions of line height (`0` at rest; `0.4 -> 0` for newly added pills).
    pub count_rise_y: f32,
    /// Count rise opacity (`1` at rest).
    pub count_rise_opacity: f32,
}

/// One frame of a message's reaction bar.
#[derive(Clone, Debug)]
pub struct BarFrame {
    /// Bar vertical open factor in `0..=1` (`1` at rest).
    pub open: f32,
    pub pills: Vec<PillFrame>,
}

/// One character column of a reaction pill's count odometer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DigitSlot {
    pub current: Option<char>,
    pub current_y: f32,
    pub current_opacity: f32,
    pub previous: Option<(char, f32, f32)>,
}

/// Simple scalar tween stored inline inside pill / odometer state (so we control reset & delay directly).
#[derive(Clone, Copy, Debug)]
struct ScalarTween {
    from: f64,
    to: f64,
    start: f64,
    duration: f64,
    ease: Ease,
    done: bool,
}

impl ScalarTween {
    fn done_at(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            start: 0.,
            duration: 0.,
            ease: Ease::Linear,
            done: true,
        }
    }

    fn start(from: f64, to: f64, spec: Css, now: f64) -> Self {
        Self {
            from,
            to,
            start: now + spec.delay_ms.max(0.),
            duration: spec.duration_ms.max(0.),
            ease: spec.ease,
            done: from == to || spec.duration_ms <= 0.,
        }
    }

    fn sample(&mut self, now: f64) -> f64 {
        if self.done {
            return self.to;
        }
        if now < self.start {
            return self.from;
        }
        let t = if self.duration <= 0. {
            1.
        } else {
            ((now - self.start) / self.duration).clamp(0., 1.)
        };
        if t >= 1. {
            self.done = true;
            return self.to;
        }
        self.from + (self.to - self.from) * self.ease.apply(t)
    }

    fn is_done(&self) -> bool {
        self.done
    }
}

struct PillState {
    reaction: Reaction,
    leaving: bool,
    newly_added: bool,
    width: Spring,
    reduced_fade: ScalarTween,
    stage: Spring,
    // Self-react pop (`PopState`)
    prev_mine: bool,
    pop_gen: u32,
    pop_new_pill: bool,
    pop_scale: Spring,
    pop_fade: ScalarTween,
    // New pill count-rise (`count-rise`)
    count_rise: ScalarTween,
    count_rise_reduced: bool,
}

struct MessageState {
    open: Spring,
    order: Vec<PillId>,
    pills: HashMap<PillId, PillState>,
}

struct OdometerDigit {
    index_from_right: usize,
    spring: Spring,
    reduced: ScalarTween,
}

struct OdometerState {
    from: u64,
    to: u64,
    active: bool,
    reduced: bool,
    digits: Vec<OdometerDigit>,
}

#[derive(Default)]
struct Store {
    /// Messages previously rendered with zero reactions so adding their first reaction plays `BAR_OPEN`.
    seen_empty: HashSet<Id>,
    messages: HashMap<Id, MessageState>,
    widths: HashMap<u64, f32>,
    odometers: HashMap<u64, OdometerState>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

/// Clears all reaction motion state (called on channel switches so loaded history never animates).
pub fn clear() {
    STORE.with(|store| *store.borrow_mut() = Store::default());
}

/// Records the natural rendered width (px) of a reaction pill from its paint bounds.
pub fn record_pill_width(pill_key: u64, width: f32) {
    if width > 0. {
        STORE.with(|store| {
            store.borrow_mut().widths.insert(pill_key, width);
        });
    }
}

fn new_settled_pill(burst: bool, reaction: Reaction, now: f64) -> PillState {
    let mine = if burst {
        reaction.me_burst
    } else {
        reaction.me
    };
    PillState {
        reaction,
        leaving: false,
        newly_added: false,
        width: Spring::new(PILL_WIDTH, 1., now),
        reduced_fade: ScalarTween::done_at(1.),
        stage: Spring::new(PILL_STAGE, 1., now),
        prev_mine: mine,
        pop_gen: 0,
        pop_new_pill: false,
        pop_scale: Spring::new(EMOJI_POP, 1., now),
        pop_fade: ScalarTween::done_at(1.),
        count_rise: ScalarTween::done_at(1.),
        count_rise_reduced: false,
    }
}

fn new_entering_pill(
    burst: bool,
    reaction: Reaction,
    now: f64,
    reduced: bool,
    focused: bool,
) -> PillState {
    if !focused {
        return new_settled_pill(burst, reaction, now);
    }
    let mine = if burst {
        reaction.me_burst
    } else {
        reaction.me
    };
    let mut width = Spring::new(PILL_WIDTH, if reduced { 1. } else { 0. }, now);
    if !reduced {
        width.retarget(1., now);
    }
    let reduced_fade = if reduced {
        ScalarTween::start(0., 1., REDUCED_FADE, now)
    } else {
        ScalarTween::done_at(1.)
    };
    let mut stage = Spring::new(PILL_STAGE, if reduced { 1. } else { 0. }, now);
    if !reduced {
        stage.retarget(1., now);
    }
    let (pop_gen, pop_new_pill, pop_scale, pop_fade) = if mine {
        if reduced {
            (
                1,
                true,
                Spring::new(EMOJI_POP, 1., now),
                ScalarTween::start(0.4, 1., EMOJI_POP_REDUCED, now),
            )
        } else {
            let mut s = Spring::new(EMOJI_POP.delay(EMOJI_POP_NEW_DELAY_MS), 0.6, now);
            s.retarget(1., now);
            (
                1,
                true,
                s,
                ScalarTween::start(0., 1., EMOJI_POP_NEW_FADE, now),
            )
        }
    } else {
        (
            0,
            false,
            Spring::new(EMOJI_POP, 1., now),
            ScalarTween::done_at(1.),
        )
    };
    let count_rise = if reduced {
        ScalarTween::start(0., 1., REDUCED_FADE, now)
    } else {
        ScalarTween::start(0., 1., COUNT_RISE, now)
    };
    PillState {
        reaction,
        leaving: false,
        newly_added: true,
        width,
        reduced_fade,
        stage,
        prev_mine: mine,
        pop_gen,
        pop_new_pill,
        pop_scale,
        pop_fade,
        count_rise,
        count_rise_reduced: reduced,
    }
}

/// Steps the reaction bar of `message` given the current live pills `(reaction, burst)`.
/// Returns `None` when the bar is empty and all leaving pills have settled.
pub fn step_bar(message: Id, current: &[(&Reaction, bool)]) -> Option<BarFrame> {
    let now = super::now();
    let reduced = super::reduced();
    let focused = super::window_active();

    STORE.with(|store| {
        let mut store_ref = store.borrow_mut();
        let store = &mut *store_ref;

        if current.is_empty() && !store.messages.contains_key(&message) {
            // Track that this message was rendered empty so adding its first reaction animates `BAR_OPEN`.
            if store.seen_empty.len() > 2048 {
                store.seen_empty.clear();
            }
            store.seen_empty.insert(message);
            return None;
        }

        let was_empty = store.seen_empty.remove(&message);
        let first_bar = !store.messages.contains_key(&message);
        let entry = store.messages.entry(message).or_insert_with(|| {
            let mut open = Spring::new(
                BAR_OPEN,
                if was_empty && !reduced && focused {
                    0.
                } else {
                    1.
                },
                now,
            );
            if was_empty && !reduced && focused {
                open.retarget(1., now);
            }
            MessageState {
                open,
                order: Vec::new(),
                pills: HashMap::new(),
            }
        });

        // Build set of live pill ids in current display order.
        let mut live_ids: Vec<PillId> = Vec::with_capacity(current.len());
        let mut live_map: HashMap<PillId, Reaction> = HashMap::with_capacity(current.len());
        for &(reaction, burst) in current {
            let pid = PillId::of(reaction, burst);
            live_ids.push(pid.clone());
            live_map.insert(pid, reaction.clone());
        }

        // Handle transitions on existing pills and add new ones.
        let prev_order = entry.order.clone();
        for pid in &live_ids {
            let reaction = live_map[pid].clone();
            let mine = if pid.burst {
                reaction.me_burst
            } else {
                reaction.me
            };
            if let Some(pill) = entry.pills.get_mut(pid) {
                pill.reaction = reaction;
                if pill.leaving {
                    // Re-added while leaving: smoothly return to full width/opacity.
                    pill.leaving = false;
                    if !focused {
                        pill.width.snap(1., now);
                        pill.reduced_fade = ScalarTween::done_at(1.);
                    } else if reduced {
                        let cur = pill.reduced_fade.sample(now);
                        pill.reduced_fade = ScalarTween::start(cur, 1., REDUCED_FADE, now);
                    } else {
                        pill.width.config = PILL_WIDTH;
                        pill.width.retarget(1., now);
                    }
                }
                // Self-react toggle: false -> true triggers PopState (`0x20513f6`).
                if mine != pill.prev_mine {
                    pill.prev_mine = mine;
                    if mine && focused {
                        pill.pop_gen = pill.pop_gen.saturating_add(1);
                        pill.pop_new_pill = false;
                        if reduced {
                            pill.pop_scale.snap(1., now);
                            pill.pop_fade = ScalarTween::start(0.4, 1., EMOJI_POP_REDUCED, now);
                        } else {
                            pill.pop_scale = Spring::new(EMOJI_POP, 0.6, now);
                            pill.pop_scale.retarget(1., now);
                            pill.pop_fade = ScalarTween::done_at(1.);
                        }
                    }
                }
            } else {
                let pill = if first_bar && !was_empty {
                    // First render of a message that already had reactions: start settled.
                    new_settled_pill(pid.burst, reaction, now)
                } else {
                    new_entering_pill(pid.burst, reaction, now, reduced, focused)
                };
                entry.pills.insert(pid.clone(), pill);
            }
        }

        // Mark pills no longer in `current` as leaving.
        for pid in &prev_order {
            if !live_map.contains_key(pid)
                && let Some(pill) = entry.pills.get_mut(pid)
                && !pill.leaving
            {
                pill.leaving = true;
                pill.newly_added = false;
                if !focused {
                    pill.width.snap(0., now);
                    pill.reduced_fade = ScalarTween::done_at(0.);
                } else if reduced {
                    let cur = pill.reduced_fade.sample(now);
                    pill.reduced_fade = ScalarTween::start(cur, 0., REDUCED_FADE, now);
                } else {
                    pill.width.config = PILL_WIDTH;
                    pill.width.retarget(0., now);
                }
            }
        }

        // Merge display order: keep leaving pills in their old relative positions.
        let mut display: Vec<PillId> = live_ids;
        for (index, pid) in prev_order.iter().enumerate() {
            if !display.contains(pid) && entry.pills.get(pid).is_some_and(|p| p.leaving) {
                display.insert(index.min(display.len()), pid.clone());
            }
        }

        // Step bar-open spring.
        if reduced || !focused {
            entry.open.snap(1., now);
        } else {
            entry.open.step_to(now);
        }
        let open_pos = (entry.open.position() as f32).clamp(0., 1.);
        let mut any_moving = !entry.open.is_done();

        let mut finished_leaving = Vec::new();
        let mut out_pills = Vec::with_capacity(display.len());

        for pid in &display {
            let Some(pill) = entry.pills.get_mut(pid) else {
                continue;
            };
            let pill_key = pid.hash_key(message);
            let (width, pill_scale, pill_opacity, width_moving) = if reduced {
                let fade = pill.reduced_fade.sample(now) as f32;
                let moving = !pill.reduced_fade.is_done();
                if pill.leaving && !moving && fade <= 0.001 {
                    finished_leaving.push(pid.clone());
                    continue;
                }
                (1., 1., fade.clamp(0., 1.), moving)
            } else {
                if !focused {
                    pill.width.snap(if pill.leaving { 0. } else { 1. }, now);
                    pill.stage.snap(1., now);
                } else {
                    pill.width.step_to(now);
                    if pill.newly_added {
                        pill.stage.step_to(now);
                    }
                }
                let w = pill.width.position() as f32;
                let w_moving = !pill.width.is_done();
                if pill.leaving {
                    if !w_moving && w <= 0.001 {
                        finished_leaving.push(pid.clone());
                        continue;
                    }
                    // Leaving pill (`0x203db1b`): scale = 0.5 + 0.5 * w.max(0), opacity = w.clamp(0, 1).
                    let clamped = w.clamp(0., 1.);
                    (clamped, 0.5 + 0.5 * w.max(0.), clamped, w_moving)
                } else if pill.newly_added {
                    let s = pill.stage.position() as f32;
                    let s_moving = !pill.stage.is_done();
                    if !w_moving && !s_moving {
                        pill.newly_added = false;
                    }
                    // Entering stage (`0x203da28`): scale = 0.6 + 0.4 * s, opacity = s.clamp(0, 1).
                    (
                        w.clamp(0., 1.),
                        0.6 + 0.4 * s,
                        s.clamp(0., 1.),
                        w_moving || s_moving,
                    )
                } else {
                    (w.clamp(0., 1.), 1., 1., w_moving)
                }
            };

            // Step emoji pop (`PopState`).
            let (emoji_scale, emoji_opacity, pop_moving) = if pill.pop_gen == 0 || !focused {
                pill.pop_scale.snap(1., now);
                pill.pop_fade = ScalarTween::done_at(1.);
                (1., 1., false)
            } else if reduced {
                let op = pill.pop_fade.sample(now) as f32;
                (1., op.clamp(0., 1.), !pill.pop_fade.is_done())
            } else {
                pill.pop_scale.step_to(now);
                let sc = pill.pop_scale.position() as f32;
                let op = if pill.pop_new_pill {
                    pill.pop_fade.sample(now) as f32
                } else {
                    1.
                };
                let moving = !pill.pop_scale.is_done() || !pill.pop_fade.is_done();
                (sc.max(0.), op.clamp(0., 1.), moving)
            };

            // Step new-pill count rise (`count-rise`).
            let (count_rise_y, count_rise_opacity, rise_moving) = if !focused {
                pill.count_rise = ScalarTween::done_at(1.);
                (0., 1., false)
            } else {
                let t = pill.count_rise.sample(now) as f32;
                let moving = !pill.count_rise.is_done();
                let y = if pill.count_rise_reduced || reduced {
                    0.
                } else {
                    (1. - t.clamp(0., 1.)) * 0.4
                };
                (y, t.clamp(0., 1.), moving)
            };

            if width_moving || pop_moving || rise_moving {
                any_moving = true;
            }

            let measured_width = store.widths.get(&pill_key).copied();
            out_pills.push(PillFrame {
                reaction: pill.reaction.clone(),
                burst: pid.burst,
                leaving: pill.leaving,
                pill_key,
                width,
                measured_width,
                pill_scale,
                pill_opacity,
                emoji_scale,
                emoji_opacity,
                count_rise_y,
                count_rise_opacity,
            });
        }

        // Remove settled leaving pills from state.
        for pid in &finished_leaving {
            let pill_key = pid.hash_key(message);
            if let Some(entry) = store.messages.get_mut(&message) {
                entry.pills.remove(pid);
            }
            store.widths.remove(&pill_key);
            store.odometers.remove(&pill_key);
        }

        if let Some(entry) = store.messages.get_mut(&message) {
            entry.order = out_pills
                .iter()
                .map(|p| PillId::of(&p.reaction, p.burst))
                .collect();
        }

        if out_pills.is_empty() {
            store.messages.remove(&message);
            store.seen_empty.insert(message);
            return None;
        }

        if any_moving {
            super::keep_animating();
        }

        Some(BarFrame {
            open: open_pos,
            pills: out_pills,
        })
    })
}

fn padded_digits(value: u64, width: usize) -> Vec<Option<char>> {
    let text = value.to_string();
    let pad = width.saturating_sub(text.len());
    let mut out = Vec::with_capacity(width);
    for _ in 0..pad {
        out.push(None);
    }
    for ch in text.chars() {
        out.push(Some(ch));
    }
    out
}

/// Steps Phoenix's per-digit count odometer (`0x5eeae60`) for `pill_key` toward `count`.
/// Returns `None` when settled (caller draws the plain count string without wrappers).
pub fn odometer_digits(pill_key: u64, count: u64) -> Option<Vec<DigitSlot>> {
    let now = super::now();
    let reduced = super::reduced();
    let focused = super::window_active();

    STORE.with(|store| {
        let mut store_ref = store.borrow_mut();
        let store = &mut *store_ref;
        let state = store
            .odometers
            .entry(pill_key)
            .or_insert_with(|| OdometerState {
                from: count,
                to: count,
                active: false,
                reduced,
                digits: Vec::new(),
            });

        if count != state.to {
            if !focused {
                state.from = count;
                state.to = count;
                state.active = false;
                state.digits.clear();
            } else {
                let prev = state.to;
                state.from = prev;
                state.to = count;
                state.active = true;
                state.reduced = reduced;
                let width = prev.to_string().len().max(count.to_string().len());
                let old_d = padded_digits(prev, width);
                let new_d = padded_digits(count, width);
                state.digits.clear();
                let mut changed_idx = 0usize;
                for pos in (0..width).rev() {
                    if old_d[pos] != new_d[pos] {
                        let delay = (changed_idx as f64) * ODOMETER_STAGGER_MS;
                        let mut spring = Spring::new(ODOMETER_SPRING.delay(delay), 0., now);
                        spring.retarget(1., now);
                        state.digits.push(OdometerDigit {
                            index_from_right: width - 1 - pos,
                            spring,
                            reduced: ScalarTween::start(0., 1., ODOMETER_REDUCED, now),
                        });
                        changed_idx += 1;
                    }
                }
            }
        }

        if !state.active {
            return None;
        }
        if !focused {
            state.from = state.to;
            state.active = false;
            state.digits.clear();
            return None;
        }

        let width = state.from.to_string().len().max(state.to.to_string().len());
        let old_d = padded_digits(state.from, width);
        let new_d = padded_digits(state.to, width);
        // `@0x13654780`: increment enters from below (+1) and exits upward (-1); decrement is opposite.
        let dir = if state.to > state.from {
            1.0_f32
        } else {
            -1.0_f32
        };

        let mut any_moving = false;
        let mut progress_by_right: HashMap<usize, f32> = HashMap::with_capacity(state.digits.len());
        for digit in &mut state.digits {
            let p = if state.reduced || reduced {
                let v = digit.reduced.sample(now) as f32;
                if !digit.reduced.is_done() {
                    any_moving = true;
                }
                v
            } else {
                digit.spring.step_to(now);
                if !digit.spring.is_done() {
                    any_moving = true;
                }
                digit.spring.position() as f32
            };
            progress_by_right.insert(digit.index_from_right, p);
        }

        if !any_moving {
            state.from = state.to;
            state.active = false;
            state.digits.clear();
            return None;
        }

        super::keep_animating();

        let mut slots = Vec::with_capacity(width);
        for pos in 0..width {
            let from_right = width - 1 - pos;
            if let Some(&p) = progress_by_right.get(&from_right) {
                if state.reduced || reduced {
                    let t = p.clamp(0., 1.);
                    slots.push(DigitSlot {
                        current: new_d[pos],
                        current_y: 0.,
                        current_opacity: t,
                        previous: old_d[pos].map(|ch| (ch, 0., 1. - t)),
                    });
                } else {
                    slots.push(DigitSlot {
                        current: new_d[pos],
                        current_y: (1. - p) * dir,
                        current_opacity: 1.,
                        previous: old_d[pos].map(|ch| (ch, p * -dir, 1.)),
                    });
                }
            } else {
                slots.push(DigitSlot {
                    current: new_d[pos],
                    current_y: 0.,
                    current_opacity: 1.,
                    previous: None,
                });
            }
        }
        Some(slots)
    })
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::motion::{
        begin_frame, freeze, is_active, reset_for_tests as reset_motion, set_window_active,
    };

    fn reaction(name: &str, count: u64, me: bool) -> Reaction {
        Reaction {
            name: name.to_owned(),
            emoji_id: None,
            animated: false,
            count,
            me,
            burst_count: 0,
            me_burst: false,
            burst_colors: Vec::new(),
        }
    }

    fn at(ms: f64, reduced: bool) {
        freeze(Some(ms));
        begin_frame(reduced);
    }

    #[test]
    fn existing_reactions_on_first_render_start_settled_with_no_motion() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        let r = reaction("👍", 3, true);
        let bar = step_bar(1, &[(&r, false)]).expect("shown");
        assert_eq!(bar.open, 1.);
        assert_eq!(bar.pills.len(), 1);
        assert_eq!(bar.pills[0].width, 1.);
        assert_eq!(bar.pills[0].pill_scale, 1.);
        assert_eq!(bar.pills[0].emoji_scale, 1.);
        assert_eq!(bar.pills[0].count_rise_opacity, 1.);
        assert!(!is_active());
    }

    #[test]
    fn adding_first_reaction_opens_bar_and_stages_pill_pop_and_count_rise() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        // Rendered empty first.
        assert!(step_bar(10, &[]).is_none());
        assert!(!is_active());

        // First self-reaction added at t=100ms.
        let r = reaction("🔥", 1, true);
        at(100., false);
        let start = step_bar(10, &[(&r, false)]).expect("entering");
        assert_eq!(start.open, 0.);
        assert_eq!(start.pills[0].width, 0.);
        // Stage is delayed 60ms -> still at 0.6 scale / 0 opacity.
        assert!((start.pills[0].pill_scale - 0.6).abs() < 1e-4);
        assert_eq!(start.pills[0].pill_opacity, 0.);
        // Emoji pop delayed 190ms -> still at 0.6 scale / 0 opacity.
        assert!((start.pills[0].emoji_scale - 0.6).abs() < 1e-4);
        assert_eq!(start.pills[0].emoji_opacity, 0.);
        // Count rise delayed 240ms -> still at 0.4 y / 0 opacity.
        assert!((start.pills[0].count_rise_y - 0.4).abs() < 1e-4);
        assert_eq!(start.pills[0].count_rise_opacity, 0.);
        assert!(is_active());

        // At t=140ms (40ms in): bar & width moving, stage still waiting on 60ms delay.
        at(140., false);
        let t40 = step_bar(10, &[(&r, false)]).expect("moving");
        assert!(t40.open > 0.2 && t40.open < 1., "{}", t40.open);
        assert!(
            t40.pills[0].width > 0.2 && t40.pills[0].width < 1.,
            "{}",
            t40.pills[0].width
        );
        assert_eq!(t40.pills[0].pill_opacity, 0.);

        // At t=220ms (120ms in): stage is running, emoji pop still waiting on 190ms delay.
        at(220., false);
        let t120 = step_bar(10, &[(&r, false)]).expect("staging");
        assert!(
            t120.pills[0].pill_scale > 0.7,
            "{}",
            t120.pills[0].pill_scale
        );
        assert_eq!(t120.pills[0].emoji_opacity, 0.);

        // At t=350ms (250ms in): emoji pop active, count rise started (240ms delay passed).
        at(350., false);
        let t250 = step_bar(10, &[(&r, false)]).expect("popping");
        assert!(
            t250.pills[0].emoji_scale > 0.7,
            "{}",
            t250.pills[0].emoji_scale
        );
        assert!(
            t250.pills[0].emoji_opacity > 0.9,
            "{}",
            t250.pills[0].emoji_opacity
        );
        assert!(
            t250.pills[0].count_rise_opacity > 0.,
            "{}",
            t250.pills[0].count_rise_opacity
        );

        // At t=2000ms: everything settled, idle.
        at(2000., false);
        let done = step_bar(10, &[(&r, false)]).expect("settled");
        assert_eq!(done.open, 1.);
        assert_eq!(done.pills[0].width, 1.);
        assert_eq!(done.pills[0].pill_scale, 1.);
        assert_eq!(done.pills[0].emoji_scale, 1.);
        assert_eq!(done.pills[0].count_rise_opacity, 1.);
        assert!(!is_active());
    }

    #[test]
    fn removing_a_pill_keeps_it_mounted_while_shrinking_then_unmounts_idle() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let r = reaction("🎉", 1, false);
        at(0., false);
        let _ = step_bar(20, &[(&r, false)]);
        at(100., false);
        let leave = step_bar(20, &[]).expect("leaving pill kept");
        assert_eq!(leave.pills.len(), 1);
        assert!(leave.pills[0].leaving);
        assert!(is_active());

        at(160., false);
        let mid = step_bar(20, &[]).expect("mid-leave");
        assert!(
            mid.pills[0].width > 0.05 && mid.pills[0].width < 0.9,
            "{}",
            mid.pills[0].width
        );
        assert!(
            mid.pills[0].pill_scale > 0.5 && mid.pills[0].pill_scale < 1.,
            "{}",
            mid.pills[0].pill_scale
        );

        at(2000., false);
        assert!(step_bar(20, &[]).is_none());
        assert!(!is_active());
    }

    #[test]
    fn self_react_on_existing_pill_pops_immediately_with_zero_delay() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let r0 = reaction("❤️", 2, false);
        let r1 = reaction("❤️", 3, true);
        at(0., false);
        let _ = step_bar(30, &[(&r0, false)]);
        at(100., false);
        let pop = step_bar(30, &[(&r1, false)]).expect("popping");
        assert!((pop.pills[0].emoji_scale - 0.6).abs() < 1e-4);
        assert_eq!(pop.pills[0].emoji_opacity, 1.);
        assert!(is_active());

        at(150., false);
        let mid = step_bar(30, &[(&r1, false)]).expect("mid-pop");
        assert!(
            mid.pills[0].emoji_scale > 0.75,
            "{}",
            mid.pills[0].emoji_scale
        );

        at(2000., false);
        let done = step_bar(30, &[(&r1, false)]).expect("done");
        assert_eq!(done.pills[0].emoji_scale, 1.);
        assert!(!is_active());
    }

    #[test]
    fn odometer_staggers_changed_digits_by_35ms_and_cross_fades_under_reduced_motion() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let k = key("odo-1");
        at(0., false);
        assert!(odometer_digits(k, 9).is_none());
        assert!(!is_active());

        // 9 -> 10 changes both digits (ones at delay 0ms, tens at delay 35ms).
        at(100., false);
        let start = odometer_digits(k, 10).expect("rolling");
        assert_eq!(start.len(), 2);
        assert_eq!(start[0].current, Some('1'));
        assert_eq!(start[1].current, Some('0'));
        assert_eq!(start[1].previous.unwrap().0, '9');
        assert!(is_active());

        // 25ms later: ones digit has moved, tens digit still waiting on its 35ms stagger.
        at(125., false);
        let mid = odometer_digits(k, 10).expect("staggered");
        assert_eq!(mid[0].current_y, 1.0);
        assert!(mid[1].current_y < 0.98, "ones moved: {}", mid[1].current_y);

        // 75ms later: tens digit is moving too.
        at(175., false);
        let both = odometer_digits(k, 10).expect("both moving");
        assert!(
            both[0].current_y < 0.98,
            "tens moved: {}",
            both[0].current_y
        );

        // Settled: returns None and stops requesting frames.
        at(2000., false);
        assert!(odometer_digits(k, 10).is_none());
        assert!(!is_active());

        // Reduced motion: 150ms ease-out cross-fade with zero Y translation.
        let rk = key("odo-reduced");
        at(2000., true);
        assert!(odometer_digits(rk, 1).is_none());
        at(2016., true);
        let _ = odometer_digits(rk, 2).expect("reduced start");
        at(2091., true);
        let rmid = odometer_digits(rk, 2).expect("reduced mid");
        assert_eq!(rmid[0].current_y, 0.);
        assert!(rmid[0].current_opacity > 0.4 && rmid[0].current_opacity < 0.95);
        assert_eq!(rmid[0].previous.unwrap().1, 0.);
        at(2200., true);
        assert!(odometer_digits(rk, 2).is_none());
        assert!(!is_active());
    }
}
