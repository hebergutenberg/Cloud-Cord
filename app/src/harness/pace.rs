//! `perf pace <ms> <view> <label>`: the window paces itself for `ms` as an animation does (a next-frame callback that
//! redraws one view and asks for the next frame), and the line says how many frames it presented per second against
//! the refresh rate of its monitor, the gaps between frames, and what a frame cost. `<view>` is a region
//! (`messages`, `members`, ...) or `root` for the whole window. Unlike `frames` and `hitch`, which draw on a timer of
//! their own, the frames come from the platform's vsync, as they do while the user scrolls. Capture only.

use crate::ui::regions;
use gpui::{AnyWindowHandle, App, AsyncApp, EntityId, Window};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

type Stamps = Rc<RefCell<Vec<Instant>>>;

fn schedule(window: &mut Window, view: EntityId, until: Instant, stamps: Stamps) {
    window.on_next_frame(move |window, cx: &mut App| {
        let now = Instant::now();
        stamps.borrow_mut().push(now);
        cx.notify(view);
        if now < until {
            schedule(window, view, until, stamps);
        }
    });
}

/// The `p`th percentile of sorted `values`.
fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.;
    }
    let at = ((values.len() - 1) as f64 * p).round() as usize;
    values[at.min(values.len() - 1)]
}

/// Gaps between frame stamps in milliseconds, sorted.
fn gaps_ms(stamps: &[Instant]) -> Vec<f64> {
    let mut gaps: Vec<f64> = stamps
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]).as_secs_f64() * 1000.)
        .collect();
    gaps.sort_by(f64::total_cmp);
    gaps
}

pub(super) async fn run(
    ms: u64,
    view: &str,
    label: &str,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> String {
    let Some(target) = regions::view_named(view) else {
        return format!("perf pace {label}: no view {view}");
    };
    let stamps: Stamps = Rc::default();
    let (frames0, phases0) = (gpui::frame_totals(), gpui::draw_phase_totals());
    let begun = Instant::now();
    let until = begun + Duration::from_millis(ms);
    let interval = cx.update(|cx| {
        window
            .update(cx, |_, window, cx| {
                schedule(window, target, until, stamps.clone());
                window.refresh_interval(cx)
            })
            .ok()
            .flatten()
    });
    cx.background_executor()
        .timer(Duration::from_millis(ms + 100))
        .await;
    let (frames1, phases1) = (gpui::frame_totals(), gpui::draw_phase_totals());
    let wall = begun.elapsed().as_secs_f64();
    let stamps = stamps.borrow();
    let gaps = gaps_ms(&stamps);
    let presented = frames1.2 - frames0.2;
    let per_frame = |now: u64, then: u64| (now - then) as f64 / 1e6 / presented.max(1) as f64;
    format!(
        "perf pace {label}: view={view} wall_s={wall:.2} display_hz={:.1} callbacks_per_s={:.1} \
         presented_per_s={:.1} gap_ms_p50={:.2} gap_ms_p90={:.2} gap_ms_p99={:.2} gap_ms_max={:.2} \
         draw_ms_per_frame={:.3} present_ms_per_frame={:.3} draws={}",
        interval.map_or(0., |interval| 1. / interval.as_secs_f64()),
        stamps.len() as f64 / wall,
        presented as f64 / wall,
        percentile(&gaps, 0.5),
        percentile(&gaps, 0.9),
        percentile(&gaps, 0.99),
        gaps.last().copied().unwrap_or(0.),
        per_frame(frames1.0, frames0.0),
        per_frame(frames1.1, frames0.1),
        phases1.3 - phases0.3,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_and_percentiles_of_a_steady_144_hz_run() {
        let start = Instant::now();
        let period = Duration::from_nanos(1_000_000_000 / 144);
        let stamps: Vec<Instant> = (0..145).map(|n| start + period * n).collect();
        let gaps = gaps_ms(&stamps);
        assert_eq!(gaps.len(), 144);
        assert!((percentile(&gaps, 0.5) - 6.944).abs() < 0.01);
        assert!((percentile(&gaps, 0.99) - 6.944).abs() < 0.01);
        assert_eq!(percentile(&[], 0.5), 0.);
    }
}
