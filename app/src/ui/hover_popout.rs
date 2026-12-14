//! Hover-opened floating content the pointer can reach.
//!
//! Module 421773 (`A(openDelay, closeDelay)`) is the hook every hover popout of the pinned client runs: the trigger and
//! the popout's own content both call its `onMouseEnter` (cancel both waits, open after `openDelay`) and
//! `onMouseLeave` (cancel both waits, close after `closeDelay`), so the pointer can cross the gap between them while
//! the close waits. Module 502572 does the same for a tooltip whose text can be clicked: the trigger and the tooltip
//! (with its pointer events on) keep it open, and leaving both closes it `mouseLeaveDelay` (100ms) later. A plain
//! tooltip (modules 664343 and 402883) is not one of these: it closes on the trigger's `mouseleave` and lets the
//! pointer through, which `tooltip::with_tip` keeps.
//!
//! [`HoverPopout`] is that state machine without a clock: each event answers the wait it starts, and [`HoverPopout::fire`]
//! applies a wait that has run out unless a later event has replaced it. One hover popout is open at a time.

use super::Root;
use gpui::{Context, ElementId, InteractiveElement, IntoElement, SharedString, Stateful, div};
use gpui::{ParentElement, StatefulInteractiveElement, Styled};
use std::time::Duration;

/// How long the pointer rests before the popout opens, and how long it may be away from both the trigger and the
/// popout before it closes, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Timing {
    pub open: u64,
    pub close: u64,
}

/// Module 502572: opens at once (its `Tooltip` has no `delay`), `mouseLeaveDelay = 100`.
pub(super) const INTERACTIVE_TOOLTIP: Timing = Timing {
    open: 0,
    close: 100,
};

/// A wait the caller runs: after `millis`, [`HoverPopout::fire`] with `generation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Wait {
    pub generation: u64,
    pub millis: u64,
}

/// The parts of a popout that count as over it: its body, the caret that points at the trigger (either side),
/// or an expanded submenu spawned from inside the body (such as "Store options" under "Play").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Region {
    Body,
    Caret,
    FlippedCaret,
    Submenu,
}

impl Region {
    fn bit(self) -> u8 {
        match self {
            Region::Body => 1,
            Region::Caret => 2,
            Region::FlippedCaret => 4,
            Region::Submenu => 8,
        }
    }
}

#[derive(Default, Debug)]
pub(super) struct HoverPopout {
    /// The trigger the popout belongs to, open or waiting to open.
    key: Option<SharedString>,
    timing: Option<Timing>,
    shown: bool,
    over_trigger: bool,
    /// The regions of the popout under the pointer, one bit each, so leaving one for another in the same move does
    /// not read as leaving the popout.
    over_popout: u8,
    /// Held open while a clicked nested popover (e.g. Play -> Store options) belongs to this hover popout.
    pinned: bool,
    /// Bumped by every event: a wait that was started before the latest event is stale.
    generation: u64,
}

impl HoverPopout {
    fn bump(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn reset(&mut self) {
        let generation = self.generation;
        *self = Self {
            generation,
            ..Self::default()
        };
    }

    /// Whether the popout of `key` is open.
    pub fn shown(&self, key: &str) -> bool {
        self.shown && self.key.as_deref() == Some(key)
    }

    /// Whether any hover popout is currently shown.
    pub fn any_shown(&self) -> bool {
        self.shown
    }

    /// Whether a DM-list BetterActivities hover popout (`dm-{user}-*` or `dm-peek-{user}-*`) is currently shown.
    /// Keeps the owning DM row in its hovered layout while the pointer visits the occluding caret, card, or submenu
    /// so the close button does not unmount and shift the truncated status icon horizontally under the cursor.
    pub fn shown_for_dm_user(&self, user: dc_state::Id) -> bool {
        if !self.shown {
            return false;
        }
        let Some(key) = self.key.as_deref() else {
            return false;
        };
        let Some(rest) = key
            .strip_prefix("dm-peek-")
            .or_else(|| key.strip_prefix("dm-"))
        else {
            return false;
        };
        let Some((id_part, _)) = rest.split_once('-') else {
            return false;
        };
        id_part.parse::<dc_state::Id>().ok() == Some(user)
    }

    /// Pins or unpins the open popout of `key` (for example while a clicked dropdown inside it is expanded).
    /// Unpinning clears any stale submenu hover bit and schedules closing if the pointer is already outside.
    pub fn set_pinned(&mut self, key: &str, pinned: bool) -> Option<Wait> {
        if !self.shown || self.key.as_deref() != Some(key) {
            return None;
        }
        if self.pinned == pinned {
            return None;
        }
        self.pinned = pinned;
        if pinned {
            self.bump();
            None
        } else {
            self.over_popout &= !Region::Submenu.bit();
            self.leave()
        }
    }

    fn hovered(&self) -> bool {
        self.pinned || self.over_trigger || self.over_popout != 0
    }

    /// The pointer entered the trigger `key`. Another trigger's popout gives way to it.
    pub fn enter_trigger(&mut self, key: SharedString, timing: Timing) -> Option<Wait> {
        if self.key.as_ref() != Some(&key) {
            self.reset();
            self.key = Some(key);
        }
        self.timing = Some(timing);
        self.over_trigger = true;
        let generation = self.bump();
        if self.shown {
            return None;
        }
        if timing.open == 0 {
            self.shown = true;
            return None;
        }
        Some(Wait {
            generation,
            millis: timing.open,
        })
    }

    /// The pointer entered the trigger `key` whose popout is still on screen while another trigger had taken over
    /// (A, then B, then back to A within A's close delay): each trigger keeps its own waits in the official hook, so
    /// A's enter only cancels A's pending close and its popout stays. Otherwise this is [`Self::enter_trigger`].
    pub fn enter_trigger_on_screen(
        &mut self,
        key: SharedString,
        timing: Timing,
        on_screen: bool,
    ) -> Option<Wait> {
        if !on_screen || self.shown(&key) {
            return self.enter_trigger(key, timing);
        }
        self.reset();
        self.key = Some(key);
        self.timing = Some(timing);
        self.shown = true;
        self.over_trigger = true;
        self.bump();
        None
    }

    /// The pointer left the trigger `key`: an open popout closes after the close delay unless the pointer reaches it
    /// first; one still waiting to open never opens.
    pub fn leave_trigger(&mut self, key: &str) -> Option<Wait> {
        if self.key.as_deref() != Some(key) {
            return None;
        }
        self.over_trigger = false;
        self.leave()
    }

    /// The pointer entered a region of the open popout: a pending close stops.
    pub fn enter_popout(&mut self, key: &str, region: Region) {
        if !self.shown || self.key.as_deref() != Some(key) {
            return;
        }
        self.over_popout |= region.bit();
        self.bump();
    }

    /// The pointer left a region of the popout.
    pub fn leave_popout(&mut self, key: &str, region: Region) -> Option<Wait> {
        if self.key.as_deref() != Some(key) || self.over_popout & region.bit() == 0 {
            return None;
        }
        self.over_popout &= !region.bit();
        self.leave()
    }

    fn leave(&mut self) -> Option<Wait> {
        if self.hovered() {
            return None;
        }
        let generation = self.bump();
        if !self.shown {
            self.reset();
            return None;
        }
        let millis = self.timing.map_or(0, |timing| timing.close);
        if millis == 0 {
            self.reset();
            return None;
        }
        Some(Wait { generation, millis })
    }

    /// A wait ran out. Answers whether anything changed.
    pub fn fire(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        if !self.shown {
            if self.over_trigger {
                self.shown = true;
                return true;
            }
            return false;
        }
        if self.hovered() {
            return false;
        }
        self.reset();
        true
    }

    /// Closes at once (a press elsewhere, navigation, a menu opening).
    pub fn dismiss(&mut self) -> bool {
        let was = self.key.is_some();
        self.reset();
        self.bump();
        was
    }
}

/// Where a view keeps its [`HoverPopout`].
#[cfg(all(test, feature = "capture"))]
pub(super) type Slot<V> = fn(&mut V) -> &mut HoverPopout;

/// Runs `wait`, then applies it.
#[cfg(all(test, feature = "capture"))]
fn schedule<V: 'static>(wait: Option<Wait>, slot: Slot<V>, cx: &mut Context<V>) {
    let Some(wait) = wait else {
        return;
    };
    cx.spawn(async move |this, cx| {
        cx.background_executor()
            .timer(Duration::from_millis(wait.millis))
            .await;
        let _ = this.update(cx, |this, cx| {
            if slot(this).fire(wait.generation) {
                cx.notify();
            }
        });
    })
    .detach();
}

/// For a trigger's `on_hover`: the pointer entered or left the trigger `key`.
#[cfg(all(test, feature = "capture"))]
pub(super) fn trigger<V: 'static>(
    view: &mut V,
    slot: Slot<V>,
    key: SharedString,
    timing: Timing,
    inside: bool,
    cx: &mut Context<V>,
) {
    let wait = if inside {
        slot(view).enter_trigger(key, timing)
    } else {
        slot(view).leave_trigger(&key)
    };
    schedule(wait, slot, cx);
    cx.notify();
}

/// Wraps a region of the popout of `key`: it takes the pointer (nothing under it reacts) and keeps the popout open
/// while the pointer is over it.
#[cfg(all(test, feature = "capture"))]
pub(super) fn region<V: 'static>(
    slot: Slot<V>,
    key: SharedString,
    region: Region,
    child: impl IntoElement,
    cx: &mut Context<V>,
) -> Stateful<gpui::Div> {
    div()
        .id(ElementId::Name(format!("hover-popout-{region:?}").into()))
        .flex()
        .flex_none()
        .occlude()
        .on_hover(cx.listener(move |view, inside: &bool, _, cx| {
            if *inside {
                slot(view).enter_popout(&key, region);
            } else {
                let wait = slot(view).leave_popout(&key, region);
                schedule(wait, slot, cx);
            }
        }))
        .child(child)
}

impl Root {
    pub(super) fn schedule_root_hover_popout(&mut self, wait: Option<Wait>, cx: &mut Context<Self>) {
        let Some(wait) = wait else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(wait.millis))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.hover_popout.fire(wait.generation) {
                    this.sync_distributor_menu_to_hover_popout();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Clears any nested menu owned by a hover popout that is no longer shown.
    pub(super) fn sync_distributor_menu_to_hover_popout(&mut self) {
        if let Some(owner) = self.distributor_menu_hover_owner.as_deref()
            && !self.hover_popout.shown(owner)
        {
            self.distributor_menu = None;
            self.distributor_menu_hover_owner = None;
        }
        if let Some(owner) = self
            .context
            .open
            .as_ref()
            .and_then(|open| open.hover_owner.as_deref())
            && !self.hover_popout.shown(owner)
        {
            self.context.open = None;
        }
    }

    /// Dismisses the active hover popout immediately and clears any nested distributor menu it owned.
    pub(super) fn dismiss_hover_popout(&mut self) {
        self.hover_popout.dismiss();
        self.sync_distributor_menu_to_hover_popout();
    }

    /// Opens a Play-on-Distributor "Store options" menu, pinning its owning hover popout when opened inside one.
    pub(super) fn open_distributor_menu(
        &mut self,
        menu_key: String,
        hover_owner: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev_menu) = self.context.open.take()
            && let Some(prev_owner) = prev_menu.hover_owner
            && hover_owner.as_ref() != Some(&prev_owner)
        {
            let wait = self.hover_popout.set_pinned(&prev_owner, false);
            self.schedule_root_hover_popout(wait, cx);
        }
        if let Some(prev_owner) = self.distributor_menu_hover_owner.take()
            && hover_owner.as_ref() != Some(&prev_owner)
        {
            let wait = self.hover_popout.set_pinned(&prev_owner, false);
            self.schedule_root_hover_popout(wait, cx);
        }
        if let Some(owner) = hover_owner.as_ref() {
            let _ = self.hover_popout.set_pinned(owner, true);
        }
        self.distributor_menu = Some(menu_key);
        self.distributor_menu_hover_owner = hover_owner;
        cx.notify();
    }

    /// Closes the open Play-on-Distributor "Store options" menu and unpins its owning hover popout (if any).
    pub(super) fn close_distributor_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let had = self.distributor_menu.take().is_some();
        if let Some(owner) = self.distributor_menu_hover_owner.take() {
            let wait = self.hover_popout.set_pinned(&owner, false);
            self.schedule_root_hover_popout(wait, cx);
        }
        if had {
            cx.notify();
        }
        had
    }

    /// For a trigger's `on_hover`: the pointer entered or left the trigger `key`.
    pub(super) fn hover_popout_trigger(
        &mut self,
        key: SharedString,
        timing: Timing,
        inside: bool,
        cx: &mut Context<Self>,
    ) {
        let wait = if inside {
            self.hover_popout.enter_trigger(key, timing)
        } else {
            self.hover_popout.leave_trigger(&key)
        };
        self.sync_distributor_menu_to_hover_popout();
        self.schedule_root_hover_popout(wait, cx);
        cx.notify();
    }

    /// A region of the popout of `key` (see [`region`]).
    pub(super) fn hover_popout_region(
        &self,
        key: SharedString,
        part: Region,
        child: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        div()
            .id(ElementId::Name(format!("hover-popout-{part:?}").into()))
            .flex()
            .flex_none()
            .occlude()
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside {
                    this.hover_popout.enter_popout(&key, part);
                } else {
                    let wait = this.hover_popout.leave_popout(&key, part);
                    this.schedule_root_hover_popout(wait, cx);
                }
            }))
            .child(child)
    }

    /// Whether the popout of the trigger `key` is open.
    pub(super) fn hover_popout_shown(&self, key: &str) -> bool {
        self.hover_popout.shown(key)
    }
}

#[cfg(test)]
mod tests {
    use super::{HoverPopout, Region, Timing, Wait};

    const DELAYED: Timing = Timing {
        open: 200,
        close: 300,
    };

    fn key() -> gpui::SharedString {
        "icon".into()
    }

    /// Opens `key` with `DELAYED` and lets the open wait run out.
    fn opened() -> HoverPopout {
        let mut hover = HoverPopout::default();
        let wait = hover.enter_trigger(key(), DELAYED).expect("an open wait");
        assert_eq!(wait.millis, 200);
        assert!(!hover.shown("icon"));
        assert!(hover.fire(wait.generation));
        assert!(hover.shown("icon"));
        hover
    }

    #[test]
    fn entering_the_trigger_opens_after_the_delay() {
        opened();
    }

    #[test]
    fn a_zero_open_delay_opens_at_once() {
        let mut hover = HoverPopout::default();
        assert_eq!(hover.enter_trigger(key(), super::INTERACTIVE_TOOLTIP), None);
        assert!(hover.shown("icon"));
        assert!(!hover.shown("other"));
    }

    #[test]
    fn a_fast_pass_over_never_opens() {
        let mut hover = HoverPopout::default();
        let wait = hover.enter_trigger(key(), DELAYED).unwrap();
        assert_eq!(hover.leave_trigger("icon"), None);
        assert!(!hover.fire(wait.generation));
        assert!(!hover.shown("icon"));
    }

    #[test]
    fn crossing_the_gap_within_the_grace_keeps_it_open() {
        let mut hover = opened();
        let close = hover.leave_trigger("icon").expect("a close wait");
        assert_eq!(close.millis, 300);
        // Still open while the pointer is in the gap.
        assert!(hover.shown("icon"));
        hover.enter_popout("icon", Region::Caret);
        hover.enter_popout("icon", Region::Body);
        assert_eq!(hover.leave_popout("icon", Region::Caret), None);
        assert!(!hover.fire(close.generation));
        assert!(hover.shown("icon"));
    }

    #[test]
    fn staying_on_the_popout_keeps_it_open() {
        let mut hover = opened();
        let close = hover.leave_trigger("icon").unwrap();
        hover.enter_popout("icon", Region::Body);
        assert!(!hover.fire(close.generation));
        assert!(hover.shown("icon"));
    }

    #[test]
    fn leaving_both_closes_after_the_delay() {
        let mut hover = opened();
        let first = hover.leave_trigger("icon").unwrap();
        hover.enter_popout("icon", Region::Body);
        let close = hover
            .leave_popout("icon", Region::Body)
            .expect("a close wait");
        assert_eq!(close.millis, 300);
        assert!(!hover.fire(first.generation));
        assert!(hover.shown("icon"));
        assert!(hover.fire(close.generation));
        assert!(!hover.shown("icon"));
    }

    #[test]
    fn missing_the_popout_closes_it() {
        let mut hover = HoverPopout::default();
        hover.enter_trigger(key(), super::INTERACTIVE_TOOLTIP);
        let Wait { generation, millis } = hover.leave_trigger("icon").unwrap();
        assert_eq!(millis, 100);
        assert!(hover.fire(generation));
        assert!(!hover.shown("icon"));
    }

    #[test]
    fn returning_to_the_trigger_keeps_it_open() {
        let mut hover = opened();
        let close = hover.leave_trigger("icon").unwrap();
        assert_eq!(hover.enter_trigger(key(), DELAYED), None);
        assert!(!hover.fire(close.generation));
        assert!(hover.shown("icon"));
    }

    #[test]
    fn another_trigger_takes_over() {
        let mut hover = opened();
        let wait = hover.enter_trigger("next".into(), DELAYED).unwrap();
        assert!(!hover.shown("icon"));
        // The old trigger's late leave changes nothing.
        assert_eq!(hover.leave_trigger("icon"), None);
        assert!(hover.fire(wait.generation));
        assert!(hover.shown("next"));
    }

    #[test]
    fn coming_back_to_a_trigger_whose_popout_is_on_screen_keeps_it() {
        let mut hover = opened();
        let close = hover.leave_trigger("icon").expect("a close wait");
        // B takes over; its open wait is pending when the pointer leaves it again.
        let open = hover
            .enter_trigger("next".into(), DELAYED)
            .expect("an open wait");
        assert_eq!(hover.leave_trigger("next"), None);
        // Back on A while its popout is still drawn: open at once, no wait.
        assert_eq!(hover.enter_trigger_on_screen(key(), DELAYED, true), None);
        assert!(hover.shown("icon"));
        // Neither A's old close nor B's open applies any more.
        assert!(!hover.fire(close.generation));
        assert!(!hover.fire(open.generation));
        assert!(hover.shown("icon"));
        // A popout that is gone waits as usual.
        let mut hover = HoverPopout::default();
        assert!(
            hover
                .enter_trigger_on_screen(key(), DELAYED, false)
                .is_some()
        );
        assert!(!hover.shown("icon"));
    }

    #[test]
    fn a_popout_that_is_not_open_ignores_the_pointer() {
        let mut hover = HoverPopout::default();
        hover.enter_trigger(key(), DELAYED);
        hover.enter_popout("icon", Region::Body);
        assert_eq!(hover.leave_popout("icon", Region::Body), None);
        hover.leave_trigger("icon");
        assert!(!hover.shown("icon"));
    }

    #[test]
    fn dismiss_closes_and_drops_pending_waits() {
        let mut hover = opened();
        let close = hover.leave_trigger("icon").unwrap();
        assert!(hover.dismiss());
        assert!(!hover.shown("icon"));
        assert!(!hover.fire(close.generation));
        assert!(!hover.dismiss());
    }

    #[test]
    fn dm_user_prefix_matches_dm_and_dm_peek_keys_only() {
        let mut hover = HoverPopout::default();
        assert!(!hover.shown_for_dm_user(42));
        hover.enter_trigger("dm-peek-42-0".into(), super::INTERACTIVE_TOOLTIP);
        assert!(hover.shown_for_dm_user(42));
        assert!(!hover.shown_for_dm_user(4));
        assert!(!hover.shown_for_dm_user(420));
        hover.enter_trigger("dm-99-1".into(), super::INTERACTIVE_TOOLTIP);
        assert!(hover.shown_for_dm_user(99));
        assert!(!hover.shown_for_dm_user(42));
        hover.enter_trigger("member-99-0".into(), super::INTERACTIVE_TOOLTIP);
        assert!(!hover.shown_for_dm_user(99));
    }

    #[test]
    fn pinned_submenu_holds_popout_open_and_unpinning_closes_when_outside() {
        let mut hover = opened();
        assert_eq!(hover.set_pinned("icon", true), None);
        // Leaving trigger while Store options is open does NOT schedule a close.
        assert_eq!(hover.leave_trigger("icon"), None);
        hover.enter_popout("icon", Region::Body);
        hover.enter_popout("icon", Region::Submenu);
        assert_eq!(hover.leave_popout("icon", Region::Body), None);
        assert_eq!(hover.leave_popout("icon", Region::Submenu), None);
        assert!(hover.shown("icon"));
        // Unpinning while pointer is outside immediately yields the close wait.
        let wait = hover
            .set_pinned("icon", false)
            .expect("close wait after unpinning outside");
        assert!(hover.fire(wait.generation));
        assert!(!hover.shown("icon"));
    }

    #[test]
    fn switching_triggers_resets_pinned_submenu_state() {
        let mut hover = HoverPopout::default();
        hover.enter_trigger("dm-1-0".into(), super::INTERACTIVE_TOOLTIP);
        hover.set_pinned("dm-1-0", true);
        hover.enter_trigger("dm-2-0".into(), super::INTERACTIVE_TOOLTIP);
        assert!(hover.shown("dm-2-0"));
        let wait = hover
            .leave_trigger("dm-2-0")
            .expect("new trigger must not inherit old pin");
        assert!(hover.fire(wait.generation));
        assert!(!hover.shown("dm-2-0"));
    }
}

#[cfg(all(test, feature = "capture"))]
mod pointer_tests {
    use super::{HoverPopout, INTERACTIVE_TOOLTIP, Region, region, trigger};
    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, Window, anchored, deferred, div,
        point, prelude::*, px,
    };
    use std::time::Duration;

    struct Probe {
        popout: HoverPopout,
        clicks: usize,
    }

    fn slot(probe: &mut Probe) -> &mut HoverPopout {
        &mut probe.popout
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let shown = self.popout.shown("icon");
            // A 16px icon at 100,100 and, while open, a 100x69 card above it with an 11px gap (20..89).
            let card = shown.then(|| {
                let button = div()
                    .id("card-button")
                    .size(px(40.))
                    .on_click(cx.listener(|this, _, _, _| this.clicks += 1));
                deferred(anchored().position(point(px(60.), px(20.))).child(region(
                    slot,
                    "icon".into(),
                    Region::Body,
                    div().w(px(100.)).h(px(69.)).child(button),
                    cx,
                )))
            });
            div().size_full().child(
                div()
                    .id("icon")
                    .absolute()
                    .left(px(100.))
                    .top(px(100.))
                    .size(px(16.))
                    .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                        trigger(this, slot, "icon".into(), INTERACTIVE_TOOLTIP, *inside, cx);
                    }))
                    .children(card),
            )
        }
    }

    #[gpui::test]
    fn the_pointer_reaches_the_card_across_the_gap(cx: &mut TestAppContext) {
        let (probe, cx) = cx.add_window_view(|_, _| Probe {
            popout: HoverPopout::default(),
            clicks: 0,
        });
        let shown =
            |cx: &mut gpui::VisualTestContext| probe.read_with(cx, |p, _| p.popout.shown("icon"));
        let to = |x: f32, y: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::default());
        };
        to(108., 108., cx);
        assert!(shown(cx), "opens on the icon");
        // Into the gap: still open while the close waits.
        to(108., 95., cx);
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert!(shown(cx), "open while crossing the gap");
        // Onto the card: the close is cancelled.
        to(80., 40., cx);
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        assert!(shown(cx), "open while the pointer is on the card");
        cx.simulate_click(point(px(80.), px(40.)), Modifiers::default());
        assert_eq!(
            probe.read_with(cx, |p, _| p.clicks),
            1,
            "the card's button takes the click"
        );
        // Away from both: closes after the delay.
        to(300., 300., cx);
        assert!(shown(cx));
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        assert!(!shown(cx), "closes once the pointer has left both");
    }

    #[gpui::test]
    fn leaving_the_icon_elsewhere_closes(cx: &mut TestAppContext) {
        let (probe, cx) = cx.add_window_view(|_, _| Probe {
            popout: HoverPopout::default(),
            clicks: 0,
        });
        cx.simulate_mouse_move(point(px(108.), px(108.)), None, Modifiers::default());
        cx.simulate_mouse_move(point(px(108.), px(200.)), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        assert!(!probe.read_with(cx, |p, _| p.popout.shown("icon")));
    }
}
