//! The idle state of the call view (module 461782 `Ay`, mounted by module 540462 with `timeout: 2e3`).
//!
//! `idle` turns on once the timer runs out. `onActive` (a move or press in the call, module 156652) turns it off and
//! starts the timer again unless something holds it off. `onPreventIdle(reason)` turns it off, adds the reason and
//! stops the timer; `onAllowIdle(reason)` removes the reason and, once none is left, starts the full timer again.
//! `onForceIdle` (the pointer leaving the call) makes it idle at once when nothing holds it off.
//!
//! The state lives in cells so that holds read from the view while it is drawn (a menu open, a popout up) can be
//! kept in step without a mutable borrow.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// `IDLE_TIMEOUT` of module 540462 (`timeout: 2e3` of its `el.Ay`).
pub(super) const IDLE_TIMEOUT: Duration = Duration::from_millis(2000);

pub(super) struct CallIdle {
    timeout: Duration,
    idle: Cell<bool>,
    /// When the running timer makes the view idle; `None` while it is stopped.
    deadline: Cell<Option<Instant>>,
    holds: RefCell<BTreeSet<&'static str>>,
}

impl CallIdle {
    /// A mounted idle state: shown, with the timer running (`d.current.delay()` on mount).
    pub(super) fn new(timeout: Duration, now: Instant) -> Self {
        Self {
            timeout,
            idle: Cell::new(false),
            deadline: Cell::new(Some(now + timeout)),
            holds: RefCell::new(BTreeSet::new()),
        }
    }

    /// The view mounts again: no holds, shown, the timer running from now.
    pub(super) fn mount(&self, now: Instant) {
        self.holds.borrow_mut().clear();
        self.idle.set(false);
        self.deadline.set(Some(now + self.timeout));
    }

    /// `onActive`: shown, and the timer starts again unless something holds it off. True when it was idle.
    pub(super) fn active(&self, now: Instant) -> bool {
        let was = self.idle.replace(false);
        if self.holds.borrow().is_empty() {
            self.deadline.set(Some(now + self.timeout));
        }
        was
    }

    /// `onPreventIdle(reason)`: shown, held by `reason`, the timer stopped.
    pub(super) fn prevent(&self, reason: &'static str) {
        self.idle.set(false);
        self.holds.borrow_mut().insert(reason);
        self.deadline.set(None);
    }

    /// `onAllowIdle(reason)`: the hold goes; with none left the full timer starts again.
    pub(super) fn allow(&self, reason: &'static str, now: Instant) {
        let mut holds = self.holds.borrow_mut();
        holds.remove(reason);
        if holds.is_empty() {
            self.deadline.set(Some(now + self.timeout));
        }
    }

    /// `onForceIdle`: idle at once, unless something holds it off.
    pub(super) fn force_idle(&self) {
        if self.holds.borrow().is_empty() {
            self.deadline.set(None);
            self.idle.set(true);
        }
    }

    /// The controls were drawn somewhere else: the holds of those that were under the pointer go, and the press
    /// that moved them counts as activity.
    pub(super) fn controls_moved(
        &self,
        hovered: impl IntoIterator<Item = &'static str>,
        now: Instant,
    ) {
        for reason in hovered {
            self.allow(reason, now);
        }
        self.active(now);
    }

    /// Keeps a hold that follows a condition (a menu or popout open) in step with it: it is prevented when the
    /// condition starts and allowed when it ends.
    pub(super) fn hold(&self, reason: &'static str, on: bool, now: Instant) {
        let held = self.holds.borrow().contains(reason);
        if on && !held {
            self.prevent(reason);
        } else if !on && held {
            self.allow(reason, now);
        }
    }

    /// Whether the view is idle at `now`; a timer that ran out makes it so.
    pub(super) fn idle(&self, now: Instant) -> bool {
        if let Some(deadline) = self.deadline.get()
            && now >= deadline
        {
            self.deadline.set(None);
            self.idle.set(true);
        }
        self.idle.get()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline.get()
    }

    #[cfg(test)]
    pub(super) fn held(&self, reason: &'static str) -> bool {
        self.holds.borrow().contains(reason)
    }

    #[cfg(any(test, feature = "capture"))]
    pub(super) fn holds(&self) -> Vec<&'static str> {
        self.holds.borrow().iter().copied().collect()
    }
}

/// Whether the idle call may hide the pointer: the top-level window under it (`under_root`, of process `under_pid`)
/// is one of this process's and is the foreground window. Anywhere else (a game in front, another application, a
/// window of ours that is not focused, such as the overlay over a game) the pointer is left alone.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn may_hide_pointer(
    own_pid: u32,
    under_pid: u32,
    under_root: isize,
    foreground: isize,
) -> bool {
    under_pid == own_pid && under_root != 0 && under_root == foreground
}

/// `cursor: none` of `.root_rTsZa_.idle_rTsZa_` (stylesheet 770583): the pointer resting over the idle call goes
/// until it moves. Only over a focused window of this process ([`may_hide_pointer`]); the next move brings it back
/// (`WM_SETCURSOR`).
#[cfg(windows)]
pub(super) fn hide_pointer_until_move() {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
        SetCursor, WindowFromPoint,
    };
    let mut point = POINT::default();
    // SAFETY: `point` is a valid out pointer.
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        return;
    }
    // SAFETY: plain queries; a stale handle only makes them fail.
    let (root, foreground) = unsafe {
        let hwnd = WindowFromPoint(point);
        if hwnd.is_invalid() {
            return;
        }
        (GetAncestor(hwnd, GA_ROOT), GetForegroundWindow())
    };
    let mut process = 0;
    // SAFETY: `process` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(root, Some(&mut process)) };
    if !may_hide_pointer(
        std::process::id(),
        process,
        root.0 as isize,
        foreground.0 as isize,
    ) {
        return;
    }
    // SAFETY: changes only this thread's cursor, which shows while the pointer is over its focused window.
    unsafe { SetCursor(None) };
}

#[cfg(not(windows))]
pub(super) fn hide_pointer_until_move() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn the_pointer_hides_only_over_a_focused_window_of_this_process() {
        let own = 100;
        let call = 0x1000;
        assert!(may_hide_pointer(own, own, call, call));
        // A game (another process) under the pointer, whether or not it is in front.
        assert!(!may_hide_pointer(own, 200, 0x2000, 0x2000));
        assert!(!may_hide_pointer(own, 200, 0x2000, call));
        // A window of ours under the pointer while a game has the focus (the overlay over the game, or the main
        // window on another monitor).
        assert!(!may_hide_pointer(own, own, call, 0x2000));
        // Nothing in front, or no window under the pointer.
        assert!(!may_hide_pointer(own, own, call, 0));
        assert!(!may_hide_pointer(own, own, 0, 0));
    }

    #[test]
    fn the_view_goes_idle_two_seconds_after_mounting() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        assert!(!idle.idle(t0 + ms(1999)));
        assert!(idle.idle(t0 + ms(2000)));
        assert_eq!(idle.deadline(), None);
    }

    #[test]
    fn a_move_shows_the_view_and_starts_the_full_timer_again() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        assert!(idle.idle(t0 + ms(2500)));
        assert!(idle.active(t0 + ms(3000)));
        assert!(!idle.idle(t0 + ms(4999)));
        assert!(idle.idle(t0 + ms(5000)));
        assert!(idle.active(t0 + ms(6000)));
        // A move while shown only pushes the timer on.
        assert!(!idle.active(t0 + ms(7000)));
        assert!(!idle.idle(t0 + ms(8999)));
        assert!(idle.idle(t0 + ms(9000)));
    }

    #[test]
    fn a_hold_keeps_the_view_shown_and_its_release_restarts_the_whole_timer() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.prevent("interact-hover");
        assert!(!idle.idle(t0 + ms(60_000)));
        // Moves while held do not start the timer.
        idle.active(t0 + ms(61_000));
        assert_eq!(idle.deadline(), None);
        idle.allow("interact-hover", t0 + ms(70_000));
        assert!(!idle.idle(t0 + ms(71_999)));
        assert!(idle.idle(t0 + ms(72_000)));
    }

    #[test]
    fn the_timer_waits_for_the_last_of_several_holds() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.prevent("menu");
        idle.prevent("interact-hover");
        idle.allow("menu", t0 + ms(100));
        assert_eq!(idle.deadline(), None);
        assert!(!idle.idle(t0 + ms(10_000)));
        idle.allow("interact-hover", t0 + ms(10_000));
        assert_eq!(idle.deadline(), Some(t0 + ms(12_000)));
    }

    #[test]
    fn a_prevent_shows_an_idle_view_at_once() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        assert!(idle.idle(t0 + ms(2000)));
        idle.prevent("menu");
        assert!(!idle.idle(t0 + ms(2001)));
    }

    #[test]
    fn leaving_the_call_makes_it_idle_at_once_unless_held() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.force_idle();
        assert!(idle.idle(t0 + ms(1)));
        assert_eq!(idle.deadline(), None);
        // Back in: shown again.
        assert!(idle.active(t0 + ms(10)));
        idle.prevent("menu");
        idle.force_idle();
        assert!(!idle.idle(t0 + ms(20)));
    }

    #[test]
    fn a_condition_hold_follows_its_condition() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.hold("menu", true, t0 + ms(500));
        assert!(idle.held("menu"));
        // Unchanged: nothing restarts.
        idle.hold("menu", true, t0 + ms(900));
        assert!(!idle.idle(t0 + ms(5000)));
        idle.hold("menu", false, t0 + ms(5000));
        assert!(!idle.held("menu"));
        assert!(!idle.idle(t0 + ms(6999)));
        assert!(idle.idle(t0 + ms(7000)));
        // A condition that was never on leaves the timer alone.
        let t1 = t0 + ms(8000);
        idle.active(t1);
        idle.hold("popup", false, t1 + ms(1500));
        assert!(idle.idle(t1 + ms(2000)));
    }

    #[test]
    fn full_screen_from_the_bar_button_fades_two_seconds_later() {
        // The pointer rests on the bar's right group and presses Full Screen there; the bar is then drawn elsewhere
        // and nothing tells its old place that the pointer left.
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.prevent("call-bar-right");
        assert!(!idle.idle(t0 + ms(60_000)));
        let pressed = t0 + ms(61_000);
        idle.controls_moved(["call-bar-right"], pressed);
        assert!(!idle.idle(pressed + ms(1999)));
        assert!(idle.idle(pressed + ms(2000)));
    }

    #[test]
    fn moved_controls_keep_other_holds() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.prevent("menu");
        idle.prevent("call-bar-right");
        idle.controls_moved(["call-bar-right"], t0 + ms(10));
        assert!(!idle.idle(t0 + ms(10_000)));
        assert_eq!(idle.holds(), vec!["menu"]);
    }

    #[test]
    fn mounting_again_drops_old_holds() {
        let t0 = Instant::now();
        let idle = CallIdle::new(IDLE_TIMEOUT, t0);
        idle.prevent("call-bar-right");
        idle.mount(t0 + ms(100));
        assert!(idle.holds().is_empty());
        assert!(idle.idle(t0 + ms(2100)));
    }
}
