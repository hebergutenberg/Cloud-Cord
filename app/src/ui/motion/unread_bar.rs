//! Not in the pinned client: floating unread and mention indicator pills at the top and bottom of the channel list
//! slide in and out on springs, matching Discord's native desktop client (`features_ui/unread_bar.rs`, RVA
//! `0x9dfb8af`).
//!
//! * Pill variant (`sidebar-unread-top`, `sidebar-unread-bottom`, `variant == 2`):
//!   - Enter (`visible == true`): spring `{tension: 1171.4, friction: 31, mass: 1, delay: 100 ms}`
//!     (`0x9dfb939..0x9dfb94d`, delay `0x64`).
//!   - Exit (`visible == false`): spring `{tension: 1171.4, friction: 31, mass: 1, delay: 0 ms}` (`@0x16715ae0`).
//! * Slide progress runs `1.0` (hidden outside the edge) <-> `0.0` (rest position).
//! * Vertical offset: `sign * slide * 1.8 * 24 px` (`±43.2 px`), clipped by the sidebar list container.
//! * Hidden once `!visible && slide >= 0.999` (`@0x135b9d9c`).
//! * Under reduced motion or unfocused window, snaps immediately.

use super::{Spring, SpringConfig};
use dc_state::Id;
use std::cell::RefCell;
use std::collections::HashMap;

/// Pill enter spring (`0x9dfb939`: tension 1171.4, friction 31, delay 100 ms).
pub const PILL_ENTER: SpringConfig = SpringConfig::new(1171.4, 31.).delay(100.);
/// Pill exit spring (`@0x16715ae0`: tension 1171.4, friction 31, delay 0 ms).
pub const PILL_EXIT: SpringConfig = SpringConfig::new(1171.4, 31.);
/// Standard non-pill banner spring (`@0x16715b78`: tension 300, friction 30).
pub const BANNER: SpringConfig = SpringConfig::new(300., 30.);
/// Slide distance in px: `1.8 * 24.0` (`@0x132e0468`, `@0x132cdd5c`, `0x9dfbc7b`).
pub const SLIDE_PX: f32 = 1.8 * 24.;
/// Threshold above which a hidden pill unmounts (`@0x135b9d9c`).
pub const HIDE_THRESHOLD: f32 = 0.999;

/// The pill's payload retained while it slides out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillData {
    pub mentions: bool,
    pub target: f32,
}

/// One rendered frame of a floating unread/mention indicator pill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillFrame {
    pub data: PillData,
    /// `0.0` at rest, `1.0` completely slid out.
    pub slide: f32,
    /// Signed Y offset in px (`<= 0` for top pill, `>= 0` for bottom pill).
    pub offset_y: f32,
}

struct PillState {
    scope: Id,
    spring: Spring,
    held: Option<PillData>,
}

thread_local! {
    static PILLS: RefCell<HashMap<&'static str, PillState>> = RefCell::new(HashMap::new());
}

/// Signed Y offset in px for `slide` (`0` shown, `1` hidden).
pub fn offset_y(slide: f32, top: bool) -> f32 {
    let sign = if top { -1. } else { 1. };
    sign * slide * SLIDE_PX
}

/// Steps the floating unread/mention pill `id` for `scope` (e.g. current guild) toward `current`.
/// Returns `None` once hidden and settled.
pub fn frame(
    id: &'static str,
    scope: Id,
    top: bool,
    current: Option<PillData>,
) -> Option<PillFrame> {
    let now = super::now();
    let instant = super::reduced() || !super::window_active();

    PILLS.with(|pills| {
        let mut pills = pills.borrow_mut();
        let state = pills.entry(id).or_insert_with(|| PillState {
            scope,
            spring: Spring::new(PILL_EXIT, if current.is_some() { 0. } else { 1. }, now),
            held: current,
        });

        // Switching servers snaps to the new server's initial visibility instead of ghosting the old server's pill.
        if state.scope != scope {
            state.scope = scope;
            state.held = current;
            state.spring = Spring::new(PILL_EXIT, if current.is_some() { 0. } else { 1. }, now);
            return current.map(|data| PillFrame {
                data,
                slide: 0.,
                offset_y: 0.,
            });
        }

        match current {
            Some(data) => {
                state.held = Some(data);
                if instant {
                    state.spring.snap(0., now);
                } else {
                    state.spring.config = PILL_ENTER;
                    state.spring.retarget(0., now);
                    state.spring.step_to(now);
                }
            }
            None => {
                state.held?;
                if instant {
                    state.spring.snap(1., now);
                    state.held = None;
                    return None;
                }
                state.spring.config = PILL_EXIT;
                state.spring.retarget(1., now);
                state.spring.step_to(now);
                let slide = state.spring.position() as f32;
                if state.spring.is_done() && slide >= HIDE_THRESHOLD {
                    state.held = None;
                    return None;
                }
            }
        }

        let slide = state.spring.position() as f32;
        if current.is_none() && slide >= HIDE_THRESHOLD && state.spring.is_done() {
            state.held = None;
            return None;
        }
        if !state.spring.is_done() {
            super::keep_animating();
        }
        let data = state.held?;
        Some(PillFrame {
            data,
            slide,
            offset_y: offset_y(slide, top),
        })
    })
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    PILLS.with(|pills| pills.borrow_mut().clear());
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
    fn pill_waits_100ms_on_enter_slides_in_and_exits_with_zero_delay() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let data = PillData {
            mentions: true,
            target: 120.,
        };
        at(0., false);
        assert_eq!(frame("top", 1, true, None), None);
        assert!(!is_active());

        // Enter starts with 100ms delay.
        at(100., false);
        let start = frame("top", 1, true, Some(data)).expect("entering");
        assert_eq!(start.slide, 1.);
        assert!((start.offset_y - -SLIDE_PX).abs() < 1e-4);
        assert!(is_active());

        // 60ms in: still held outside during 100ms delay.
        at(160., false);
        let waiting = frame("top", 1, true, Some(data)).expect("waiting");
        assert_eq!(waiting.slide, 1.);
        assert!(is_active());

        // 135ms in (35ms after delay): sliding down into place.
        at(235., false);
        let mid = frame("top", 1, true, Some(data)).expect("moving");
        assert!(mid.slide < 0.7, "{mid:?}");

        // Settled at rest.
        at(1500., false);
        let done = frame("top", 1, true, Some(data)).expect("shown");
        assert_eq!(done.slide, 0.);
        assert_eq!(done.offset_y, 0.);
        assert!(!is_active());

        // Exit begins immediately (0ms delay) and retains label until hidden.
        at(1516., false);
        let leave0 = frame("top", 1, true, None).expect("leaving");
        assert_eq!(leave0.data, data);
        assert!(is_active());
        at(1546., false);
        let leave_mid = frame("top", 1, true, None).expect("mid-leave");
        assert!(leave_mid.slide > 0.2, "{leave_mid:?}");
        at(2500., false);
        assert_eq!(frame("top", 1, true, None), None);
        assert!(!is_active());
    }

    #[test]
    fn reduced_motion_and_guild_switch_snap_immediately() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        let data = PillData {
            mentions: false,
            target: 40.,
        };
        at(0., true);
        assert_eq!(frame("bot", 1, false, None), None);
        at(16., true);
        let shown = frame("bot", 1, false, Some(data)).expect("snapped");
        assert_eq!(shown.offset_y, 0.);
        assert!(!is_active());
        at(32., true);
        assert_eq!(frame("bot", 1, false, None), None);

        // Switching scope drops the old server's pill without ghosting.
        at(100., false);
        let _ = frame("bot", 1, false, Some(data));
        at(116., false);
        assert_eq!(frame("bot", 2, false, None), None);
        assert!(!is_active());
    }
}
