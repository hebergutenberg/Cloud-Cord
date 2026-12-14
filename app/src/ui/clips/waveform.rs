//! The waveform row of the editor's timeline: module 423699 `eO` draws, from the clip's voice tracks, what the worker
//! of chunk 33197 computes, in a 32px row (`waveform_wUYaqe`) between the ruler and the strip.
use gpui::{AnyElement, Bounds, canvas, div, fill, point, prelude::*, px, size};
use std::sync::Arc;

/// `.waveform_wUYaqe{height:32px}`.
pub(super) const HEIGHT: f32 = 32.;
/// `waveformBlockWidth` of module 335416: the CSS pixels each bar's slot takes.
const BLOCK: f32 = 2.;
/// `waveformBarWidth` of module 335416: the bar's share of its slot, at the slot's right.
const BAR: f32 = 0.5;

/// Whether a track is one the waveform shows (`trackName.includes(":voice")`; our files name it `voice`).
pub(super) fn is_voice(name: &str) -> bool {
    name.contains("voice")
}

/// The bars for a row `width` CSS pixels wide, each 0 to 1 (the worker's `a`): the tracks are summed and scaled down
/// when they pass full scale, split into `floor(width / 2)` equal parts, and each part's mean magnitude is divided by
/// the largest of them (`.001` at least).
pub(super) fn bars(tracks: &[&[f32]], width: f32) -> Vec<f32> {
    let count = (width / BLOCK).floor().max(0.) as usize;
    let length = tracks.iter().map(|track| track.len()).max().unwrap_or(0);
    let per = length.checked_div(count).unwrap_or(0);
    if per == 0 {
        return Vec::new();
    }
    let mut sum = vec![0f32; length];
    for track in tracks {
        for (total, sample) in sum.iter_mut().zip(track.iter()) {
            *total += sample;
        }
    }
    let peak = sum.iter().fold(0f32, |peak, sample| peak.max(sample.abs()));
    if peak > 1. {
        for sample in &mut sum {
            *sample /= peak;
        }
    }
    let means: Vec<f32> = (0..count)
        .map(|bar| {
            let start = per * bar;
            let end = (start + per).min(length);
            let total: f32 = sum[start..end].iter().map(|sample| sample.abs()).sum();
            total / per as f32
        })
        .collect();
    let largest = means.iter().copied().fold(0.001, f32::max);
    means.into_iter().map(|mean| mean / largest).collect()
}

/// The row at `width`: the bars from the bottom in `--background-mod-strong`, the corners cut at 8px.
pub(super) fn row(bars: Option<Arc<Vec<f32>>>, width: f32) -> AnyElement {
    let fillcolor = super::super::color("--background-mod-strong");
    div()
        .flex_none()
        .w(px(width))
        .h(px(HEIGHT))
        .rounded(px(8.))
        .overflow_hidden()
        .children(bars.map(|bars| {
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let slot = bounds.size.width / bars.len().max(1) as f32;
                    for (index, bar) in bars.iter().enumerate() {
                        let high = bounds.size.height * *bar;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    bounds.origin.x + slot * (index as f32 + 1. - BAR),
                                    bounds.origin.y + bounds.size.height - high,
                                ),
                                size(slot * BAR, high),
                            ),
                            fillcolor,
                        ));
                    }
                },
            )
            .size_full()
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_gets_one_bar_per_two_pixels() {
        let samples = vec![0.5f32; 1000];
        assert_eq!(bars(&[&samples], 100.).len(), 50);
        assert_eq!(bars(&[&samples], 101.9).len(), 50);
        assert!(bars(&[&samples], 1.).is_empty());
        assert!(bars(&[], 100.).is_empty());
    }

    #[test]
    fn the_loudest_part_is_full_height() {
        let mut samples = vec![0.1f32; 400];
        for sample in &mut samples[100..200] {
            *sample = -0.4;
        }
        let found = bars(&[&samples], 8.);
        assert_eq!(found.len(), 4);
        assert_eq!(found[1], 1.);
        assert!((found[0] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn tracks_are_summed_and_scaled_only_past_full_scale() {
        let loud = vec![1f32; 40];
        let alone = bars(&[&loud], 4.);
        let together = bars(&[&loud, &loud], 4.);
        assert_eq!(alone, together);
        assert!(bars(&[&[0f32; 40]], 4.).iter().all(|bar| *bar == 0.));
    }

    #[test]
    fn only_voice_tracks_count() {
        assert!(is_voice("voice"));
        assert!(is_voice("main:voice"));
        assert!(!is_voice("application"));
    }
}
