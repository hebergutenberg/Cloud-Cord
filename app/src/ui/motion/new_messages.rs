//! Not in the pinned client: the blue new-messages bar at the top of chat slides in and out on springs, matching
//! Discord's native desktop client (`discord-desktop/src/chat/new_messages_motion.rs`, `NewMessagesBarView`).
//!
//! * Enter (`target > 0`): spring `{tension: 700, friction: 53, mass: 1}` (RVA `0x147a6a28`, `0x45a32b5`).
//! * Exit (`target <= 0`): spring `{tension: 600, friction: 50, mass: 1}` (RVA `0x147a6998`, `0x45a32be`).
//! * Under reduced motion or when the window is unfocused, the bar snaps immediately without animating.
//! * The bar sits inside an `overflow_hidden` clip container at the top of the message pane and slides vertically
//!   from `-height` (hidden) to `0` (shown). While exiting, the last bar's content stays mounted until the exit
//!   spring settles. Switching channels resets the spring to `0`, so entering an unread channel slides the bar in
//!   and leaving a channel never ghosts its bar into the next one.

use super::{Spring, SpringConfig};
use dc_state::Id;
use std::cell::RefCell;

/// Enter spring: `{tension: 700, friction: 53, mass: 1}`.
pub const ENTER: SpringConfig = SpringConfig::new(700., 53.);

/// Exit spring: `{tension: 600, friction: 50, mass: 1}`.
pub const EXIT: SpringConfig = SpringConfig::new(600., 50.);

/// Rendered height of cloudcord's new-messages bar (32px content + 1px top/bottom border).
pub const BAR_HEIGHT: f32 = 34.;

/// The content of the bar held across its exit animation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    pub label: String,
    pub first_id: Id,
}

/// One rendered frame of the bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub bar: Bar,
    /// Clamped spring progress in `0..=1` (0 hidden above the clip edge, 1 fully visible).
    pub progress: f32,
    /// Top inset in px inside the clipped bar box (`-(1 - progress) * BAR_HEIGHT`).
    pub top_px: f32,
}

struct State {
    channel: Option<Id>,
    spring: Spring,
    held: Option<Bar>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            channel: None,
            spring: Spring::new(ENTER, 0., 0.),
            held: None,
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Drops any tracked bar state (called when leaving chat view, e.g. when no channel is selected).
pub fn clear() {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.channel = None;
        state.held = None;
        state.spring.snap(0., super::now());
    });
}

/// Vertical top inset in px for slide progress `progress`.
pub fn top_offset(progress: f32) -> f32 {
    -(1. - progress.clamp(0., 1.)) * BAR_HEIGHT
}

/// Advances the new-messages bar for `channel` toward `current` (`Some` to show, `None` to dismiss).
/// Returns `None` when the bar is completely hidden and settled.
pub fn frame(channel: Id, current: Option<Bar>) -> Option<Frame> {
    let now = super::now();
    let instant = super::reduced() || !super::window_active();
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if state.channel != Some(channel) {
            state.channel = Some(channel);
            state.held = None;
            state.spring = Spring::new(ENTER, 0., now);
        }
        match current {
            Some(bar) => {
                state.held = Some(bar);
                if instant {
                    state.spring.snap(1., now);
                } else {
                    state.spring.config = ENTER;
                    state.spring.retarget(1., now);
                    state.spring.step_to(now);
                }
            }
            None => {
                state.held.as_ref()?;
                if instant {
                    state.spring.snap(0., now);
                    state.held = None;
                    return None;
                }
                state.spring.config = EXIT;
                state.spring.retarget(0., now);
                state.spring.step_to(now);
                if state.spring.is_done() && state.spring.target() <= 0. {
                    state.held = None;
                    return None;
                }
            }
        }
        if !state.spring.is_done() {
            super::keep_animating();
        }
        let bar = state.held.clone()?;
        let progress = (state.spring.position() as f32).clamp(0., 1.);
        Some(Frame {
            bar,
            progress,
            top_px: top_offset(progress),
        })
    })
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    STATE.with(|state| *state.borrow_mut() = State::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::motion::{
        begin_frame, freeze, is_active, reset_for_tests as reset_motion, set_window_active,
    };

    fn bar(label: &str, first_id: Id) -> Bar {
        Bar {
            label: label.to_owned(),
            first_id,
        }
    }

    fn at(ms: f64, reduced: bool) {
        freeze(Some(ms));
        begin_frame(reduced);
    }

    #[test]
    fn switching_to_an_unread_channel_slides_in_on_the_enter_spring() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        assert_eq!(frame(1, None), None);
        assert!(!is_active());

        // Switch to channel 2, which has unread messages.
        at(100., false);
        let start = frame(2, Some(bar("3 new messages", 42))).expect("entering");
        assert_eq!(start.progress, 0.);
        assert_eq!(start.top_px, -BAR_HEIGHT);
        assert!(is_active());

        // Mid-flight on the (700, 53) spring (~50 ms in).
        at(150., false);
        let mid = frame(2, Some(bar("3 new messages", 42))).expect("moving");
        assert!(mid.progress > 0.3 && mid.progress < 0.9, "{mid:?}");
        assert!(mid.top_px < 0. && mid.top_px > -BAR_HEIGHT, "{mid:?}");
        assert!(is_active());

        // Settled: rests at 1.0, top_px = 0, and stops requesting frames.
        at(1000., false);
        let end = frame(2, Some(bar("3 new messages", 42))).expect("shown");
        assert_eq!(end.progress, 1.);
        assert_eq!(end.top_px, 0.);
        assert!(!is_active());
    }

    #[test]
    fn dismissing_keeps_the_last_bar_while_the_exit_spring_runs() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        let _ = frame(10, Some(bar("5 new messages", 99)));
        at(1000., false);
        assert_eq!(
            frame(10, Some(bar("5 new messages", 99))).unwrap().progress,
            1.
        );

        // Mark As Read dismisses the bar: stays mounted and slides back up on (600, 50).
        at(1016., false);
        let leave_start = frame(10, None).expect("leaving");
        assert_eq!(leave_start.bar.label, "5 new messages");
        assert_eq!(leave_start.bar.first_id, 99);
        assert_eq!(leave_start.progress, 1.);
        assert!(is_active());

        at(1066., false);
        let leave_mid = frame(10, None).expect("mid-exit");
        assert!(
            leave_mid.progress > 0.05 && leave_mid.progress < 0.8,
            "{leave_mid:?}"
        );
        assert!(leave_mid.top_px < 0. && leave_mid.top_px > -BAR_HEIGHT);
        assert!(is_active());

        // Settled exit: unmounts and requests no more frames.
        at(2000., false);
        assert_eq!(frame(10, None), None);
        assert!(!is_active());
    }

    #[test]
    fn switching_between_two_unread_channels_restarts_the_slide_in() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., false);
        let _ = frame(1, Some(bar("A", 1)));
        at(1000., false);
        assert_eq!(frame(1, Some(bar("A", 1))).unwrap().progress, 1.);

        // Switch to another unread channel: animates in fresh from 0.
        at(1016., false);
        let switched = frame(2, Some(bar("B", 2))).expect("entering B");
        assert_eq!(switched.bar.label, "B");
        assert_eq!(switched.progress, 0.);
        assert!(is_active());

        // Switching to a read channel drops the previous bar immediately without ghosting.
        at(1032., false);
        assert_eq!(frame(3, None), None);
        assert!(!is_active());
    }

    #[test]
    fn reduced_motion_and_unfocused_window_snap_immediately() {
        reset_motion();
        reset_for_tests();
        set_window_active(true);
        at(0., true);
        let shown = frame(1, Some(bar("2 new", 7))).expect("snapped in");
        assert_eq!(shown.progress, 1.);
        assert_eq!(shown.top_px, 0.);
        assert!(!is_active());
        at(16., true);
        assert_eq!(frame(1, None), None);
        assert!(!is_active());

        // Unfocused window also snaps.
        reset_motion();
        reset_for_tests();
        set_window_active(false);
        at(0., false);
        let shown = frame(2, Some(bar("4 new", 8))).expect("unfocused snap");
        assert_eq!(shown.progress, 1.);
        assert!(!is_active());
        at(16., false);
        assert_eq!(frame(2, None), None);
        assert!(!is_active());
        set_window_active(true);
    }
}
