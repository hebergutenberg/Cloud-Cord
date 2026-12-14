//! `perf stream <ms> <fps> <label>`: what a watched stream's pictures do for `ms` while the script waits (nothing is
//! forced, so the pointer stays where the script left it): pictures decoded per second, pictures handed to the views,
//! pictures first drawn by the renderer, the gaps between drawn pictures against the source's frame interval
//! (`<fps>`), and how old each picture was when it was drawn. Also the process's CPU, the UI thread's CPU, draws per
//! second, whether the window is active, and its memory. Capture only (`ui/stream_probe.rs`).

use crate::ui::stream_probe;
use gpui::AsyncApp;
use std::time::{Duration, Instant};

/// The `p`th percentile of sorted `values`.
fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.;
    }
    let at = ((values.len() - 1) as f64 * p).round() as usize;
    values[at.min(values.len() - 1)]
}

/// The numbers of one measurement, from the first draws it saw.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Pace {
    pub drawn: usize,
    pub gap_p50_ms: f64,
    pub gap_p90_ms: f64,
    pub gap_p99_ms: f64,
    pub gap_max_ms: f64,
    /// Gaps longer than one and a half frame intervals: a picture was shown twice or more.
    pub hitches: usize,
    /// Gaps of 100 ms or more: the picture visibly stood still.
    pub freezes: usize,
    pub age_p50_ms: f64,
    pub age_p95_ms: f64,
    pub age_max_ms: f64,
    /// Pictures skipped between two drawn ones (sequence numbers that were never drawn).
    pub skipped: u64,
}

/// Reads first draws against a source of `fps` frames a second.
pub(crate) fn pace(drawn: &[stream_probe::Drawn], fps: f64) -> Pace {
    let interval_ms = 1000. / fps.max(1.);
    let mut gaps: Vec<f64> = drawn
        .windows(2)
        .map(|pair| pair[1].drawn.duration_since(pair[0].drawn).as_secs_f64() * 1000.)
        .collect();
    let hitches = gaps.iter().filter(|gap| **gap > interval_ms * 1.5).count();
    let freezes = gaps.iter().filter(|gap| **gap >= 100.).count();
    gaps.sort_by(f64::total_cmp);
    let mut ages: Vec<f64> = drawn
        .iter()
        .filter_map(|picture| {
            Some(
                picture
                    .drawn
                    .saturating_duration_since(picture.stored?)
                    .as_secs_f64()
                    * 1000.,
            )
        })
        .collect();
    ages.sort_by(f64::total_cmp);
    let skipped = drawn
        .windows(2)
        .map(|pair| pair[1].seq.saturating_sub(pair[0].seq).saturating_sub(1))
        .sum();
    Pace {
        drawn: drawn.len(),
        gap_p50_ms: percentile(&gaps, 0.5),
        gap_p90_ms: percentile(&gaps, 0.9),
        gap_p99_ms: percentile(&gaps, 0.99),
        gap_max_ms: gaps.last().copied().unwrap_or(0.),
        hitches,
        freezes,
        age_p50_ms: percentile(&ages, 0.5),
        age_p95_ms: percentile(&ages, 0.95),
        age_max_ms: ages.last().copied().unwrap_or(0.),
        skipped,
    }
}

pub(super) async fn run(ms: u64, fps: f64, label: &str, cx: &mut AsyncApp) -> String {
    let (decoded0, taken0) = stream_probe::counts();
    let (cpu0, ui_cpu0, frames0) = (
        crate::perf::cpu_ms(),
        crate::perf::thread_cpu_ms(),
        gpui::draw_phase_totals().3,
    );
    stream_probe::begin();
    let begun = Instant::now();
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
    let drawn = stream_probe::end();
    let wall = begun.elapsed().as_secs_f64();
    let (decoded1, taken1) = stream_probe::counts();
    let (cpu1, ui_cpu1, frames1) = (
        crate::perf::cpu_ms(),
        crate::perf::thread_cpu_ms(),
        gpui::draw_phase_totals().3,
    );
    let active = cx.update(|cx| cx.active_window().is_some());
    #[cfg(windows)]
    let (working_set, private, _) = crate::perf::memory();
    #[cfg(not(windows))]
    let (working_set, private) = (0u64, 0u64);
    let pace = pace(&drawn, fps);
    format!(
        "perf stream {label}: wall_s={wall:.1} source_fps={fps:.0} decoded_fps={:.1} taken_fps={:.1} drawn_fps={:.1} \
         gap_p50_ms={:.1} gap_p90_ms={:.1} gap_p99_ms={:.1} gap_max_ms={:.1} hitches={} freezes={} skipped={} \
         age_p50_ms={:.1} age_p95_ms={:.1} age_max_ms={:.1} draws_per_s={:.1} cpu_pct={:.1} ui_cpu_pct={:.1} \
         active={active} working_set_mb={:.1} private_mb={:.1}",
        (decoded1 - decoded0) as f64 / wall,
        (taken1 - taken0) as f64 / wall,
        pace.drawn as f64 / wall,
        pace.gap_p50_ms,
        pace.gap_p90_ms,
        pace.gap_p99_ms,
        pace.gap_max_ms,
        pace.hitches,
        pace.freezes,
        pace.skipped,
        pace.age_p50_ms,
        pace.age_p95_ms,
        pace.age_max_ms,
        (frames1 - frames0) as f64 / wall,
        (cpu1 - cpu0) as f64 * 100. / (wall * 1000.),
        (ui_cpu1 - ui_cpu0) as f64 * 100. / (wall * 1000.),
        working_set as f64 / 1048576.,
        private as f64 / 1048576.,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn an_even_stream_has_no_hitches_and_a_frozen_one_does() {
        let start = Instant::now();
        let even: Vec<stream_probe::Drawn> = (0..60u64)
            .map(|i| stream_probe::Drawn {
                seq: i + 1,
                stored: Some(at(start, i * 33)),
                drawn: at(start, i * 33 + 5),
            })
            .collect();
        let pace_even = pace(&even, 30.);
        assert_eq!(pace_even.hitches, 0);
        assert_eq!(pace_even.freezes, 0);
        assert_eq!(pace_even.skipped, 0);
        assert!((pace_even.age_p50_ms - 5.).abs() < 0.5);
        let mut frozen = even.clone();
        frozen.retain(|picture| !(10..40).contains(&picture.seq));
        let pace_frozen = pace(&frozen, 30.);
        assert_eq!(pace_frozen.hitches, 1);
        assert_eq!(pace_frozen.freezes, 1);
        assert_eq!(pace_frozen.skipped, 30);
        assert!(pace_frozen.gap_max_ms > 900.);
    }
}
