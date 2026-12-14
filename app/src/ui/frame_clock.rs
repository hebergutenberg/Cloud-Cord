//! Which frame of an animated picture a text run draws now. Pictures inside text are painted by the text element
//! itself (not by an `img` element), so they pick their own frame from one shared clock.
//!
//! The view a picture is drawn in is drawn again when the picture's frame changes, not at every display frame: a GIF
//! of 50 ms frames costs 20 draws a second whatever the monitor's rate, as Chromium only repaints an animated image
//! when its frame changes.
use gpui::{App, EntityId, RenderImage, Window};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::OnceLock,
    time::{Duration, Instant},
};

thread_local! {
    /// Per view, when the wake already asked for will come.
    static PENDING: RefCell<HashMap<EntityId, Instant>> = RefCell::new(HashMap::new());
}

/// The frame of `data` to draw, looping; asks for the view to be drawn again when the frame changes, when the picture
/// has more than one. Without `AlwaysAnimate`, nothing plays in a window that is not focused (module 565645: the
/// animated file is asked for only while the window is focused); with `AlwaysAnimate`, visible unfocused windows keep
/// advancing and pause only when hidden.
pub(crate) fn frame_index(data: &RenderImage, window: &mut Window, cx: &mut App) -> usize {
    static START: OnceLock<Instant> = OnceLock::new();
    let count = data.frame_count();
    let focused = super::motion::effective_focus(
        window.is_window_active(),
        super::memory_release::window_effectively_visible(window),
        super::plugin_hooks::always_animate_enabled() && !super::voice_video::is_fake_unfocused(),
    );
    if count <= 1 || !focused {
        return 0;
    }
    let delays: Vec<Duration> = (0..count)
        .map(|index| super::gif_tiles::browser_delay(Duration::from(data.delay(index))))
        .collect();
    let total: Duration = delays.iter().sum();
    let elapsed = START.get_or_init(Instant::now).elapsed();
    let (at, left) = frame_at(&delays, total, elapsed);
    if let Some(left) = left {
        wake_view_after(window.current_view(), left, cx);
    }
    at.min(count - 1)
}

/// Draws `view` again in `wait`, unless a wake that comes no later is already on its way.
fn wake_view_after(view: EntityId, wait: Duration, cx: &mut App) {
    let now = Instant::now();
    let due = now + wait;
    let ask = PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        match pending.get(&view) {
            Some(&at) if at > now && at <= due => false,
            _ => {
                pending.insert(view, due);
                true
            }
        }
    });
    if !ask {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        PENDING.with(|pending| {
            let mut pending = pending.borrow_mut();
            if pending.get(&view) == Some(&due) {
                pending.remove(&view);
            }
        });
        cx.update(|cx| cx.notify(view));
    })
    .detach();
}

/// The frame shown `elapsed` into a loop of `delays` (`total` long), and how long until the next one shows (`None`:
/// the picture never changes).
fn frame_at(delays: &[Duration], total: Duration, elapsed: Duration) -> (usize, Option<Duration>) {
    if total.is_zero() {
        return (0, None);
    }
    let mut left = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
    for (index, delay) in delays.iter().enumerate() {
        if left < *delay {
            return (index, Some(*delay - left));
        }
        left -= *delay;
    }
    (0, delays.first().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_loops_over_the_frames() {
        let delays = [Duration::from_millis(40), Duration::from_millis(60)];
        let total = Duration::from_millis(100);
        let frame = |ms| frame_at(&delays, total, Duration::from_millis(ms)).0;
        assert_eq!(frame(0), 0);
        assert_eq!(frame(39), 0);
        assert_eq!(frame(40), 1);
        assert_eq!(frame(99), 1);
        assert_eq!(frame(100), 0);
        assert_eq!(frame(1_040), 1);
    }

    #[test]
    fn the_next_wake_is_when_the_frame_changes() {
        let delays = [Duration::from_millis(40), Duration::from_millis(60)];
        let total = Duration::from_millis(100);
        let left = |ms| frame_at(&delays, total, Duration::from_millis(ms)).1;
        assert_eq!(left(0), Some(Duration::from_millis(40)));
        assert_eq!(left(30), Some(Duration::from_millis(10)));
        assert_eq!(left(40), Some(Duration::from_millis(60)));
        assert_eq!(left(1_090), Some(Duration::from_millis(10)));
        assert_eq!(frame_at(&[], Duration::ZERO, Duration::ZERO), (0, None));
    }
}
