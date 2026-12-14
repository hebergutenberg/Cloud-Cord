//! The header search's suggestions: seven of 26 search words picked when the shop opens (`u` of module 502493, `D` of
//! the pinned module 685491), shown one at a time as "Shop for {option}" in place of the placeholder, each for 7s
//! (`setInterval(..., 7e3)`), and listed under "Popular Searches" when the empty field has focus. The pinned build
//! shows them under `2026-10-collectibles-upgraded-search` variation 1 with the 256px bar (`hE.WIDE` of module 758836);
//! the live build shows them to everyone at 256px. With reduced motion the field keeps "Search the Shop".
use crate::ui::motion::Ease;
use gpui::Rgba;
use rand::seq::IndexedRandom as _;

/// The words, in the order of the array (`k.default.bKvkzB`, ...).
pub const SUGGESTION_KEYS: [&str; 26] = [
    "bKvkzB", "U+7iha", "fwKulM", "KqfZhk", "amuakh", "5txfu7", "SxlobC", "bnJVgJ", "Z4b7dI",
    "M6igKM", "qozQ5X", "tu6vgS", "w/OnRT", "+EMTB/", "Ib3xUj", "7DZ2Fj", "cChmCO", "H0zY/q",
    "+Bo7fD", "o/+isu", "MzFZoP", "NKZY+Z", "SM4C+M", "rsvVIs", "kmA+p3", "S+ZC67",
];
/// `sampleSize(c, 7)`.
pub const SAMPLE: usize = 7;
/// The pinned build's experiment and its variation with the upgraded search.
pub const EXPERIMENT: &str = "2026-10-collectibles-upgraded-search";
/// `--custom-search-bar-width`: `hE.WIDE` with the upgraded search, `hE.DEFAULT` without.
pub const WIDE: f32 = 256.;
pub const DEFAULT: f32 = 182.;

/// Whether the upgraded search shows: variation 1 of the experiment in the pinned build. The live build dropped the
/// experiment and always shows it, so only capture builds, which follow the pinned build, keep the gate.
pub fn upgraded(variant: Option<i64>) -> bool {
    variant == Some(1) || !cfg!(feature = "capture")
}
/// The interval between options and the length of `placeholderOptionFade_AV6l5m`.
pub const CYCLE_MS: f64 = 7_000.;
/// The fade in and the fade out: 5% of the 7s animation each, under `cubic-bezier(.4,0,.2,1)`.
const FADE_MS: f64 = CYCLE_MS * 0.05;
const FADE: Ease = Ease::Bezier(0.4, 0., 0.2, 1.);
/// `placeholderOptionShine_AV6l5m 2.2s ease-in-out 4s both`.
const SHINE_DELAY_MS: f64 = 4_000.;
const SHINE_MS: f64 = 2_200.;

/// Seven distinct words in random order.
pub fn sample(rng: &mut impl rand::Rng) -> Vec<&'static str> {
    SUGGESTION_KEYS
        .choose_multiple(rng, SAMPLE)
        .copied()
        .collect()
}

/// The option's opacity `t` ms after it appeared. A fresh option fades in (`placeholderOptionFade_AV6l5m`); one that
/// was on screen when the field took focus starts again at full opacity (`placeholderOptionFadeOut_AV6l5m`). Both fade
/// out over the last 5% and stay out (`both`).
pub fn option_opacity(t: f64, resumed: bool) -> f32 {
    let out_at = CYCLE_MS - FADE_MS;
    let value = if t >= CYCLE_MS {
        0.
    } else if t >= out_at {
        1. - FADE.apply((t - out_at) / FADE_MS)
    } else if !resumed && t < FADE_MS {
        FADE.apply(t.max(0.) / FADE_MS)
    } else {
        1.
    };
    value as f32
}

/// The shine's `background-position` (1 is `100% 0`, 0 is `0 0`) while it runs, `None` before and after: at either
/// end the visible third of the 300%-wide gradient is the placeholder colour alone.
pub fn shine_position(t: f64) -> Option<f32> {
    let run = t - SHINE_DELAY_MS;
    if !(0. ..SHINE_MS).contains(&run) {
        return None;
    }
    Some(1. - Ease::EaseInOut.apply(run / SHINE_MS) as f32)
}

/// Whether the option is mid-animation `t` ms after it appeared, and otherwise how long until it next is.
pub fn next_motion(t: f64, resumed: bool) -> Option<f64> {
    let fade_in_end = if resumed { 0. } else { FADE_MS };
    let phases = [
        (0., fade_in_end),
        (SHINE_DELAY_MS, SHINE_DELAY_MS + SHINE_MS),
        (CYCLE_MS - FADE_MS, CYCLE_MS),
    ];
    for (start, end) in phases {
        if t < start {
            return Some(start - t);
        }
        if t < end {
            return None;
        }
    }
    Some(0.)
}

/// The stops of the shine's `linear-gradient(90deg, ...)`: 0 is the placeholder colour, 1 the highlight, 2 the peak.
const STOPS: [(f32, usize); 7] = [
    (0., 0),
    (0.38, 0),
    (0.45, 1),
    (0.5, 2),
    (0.55, 1),
    (0.62, 0),
    (1., 0),
];

/// The colour of the shining text at `x` (0 to 1 across the option) with the gradient at `position`: the option shows
/// the third of the gradient that starts at `2 * position / 3` (`background-size: 300%`).
pub fn shine_color(x: f32, position: f32, colors: [Rgba; 3]) -> Rgba {
    let g = ((x + 2. * position) / 3.).clamp(0., 1.);
    let mut index = 1;
    while index < STOPS.len() - 1 && STOPS[index].0 < g {
        index += 1;
    }
    let (from_at, from) = STOPS[index - 1];
    let (to_at, to) = STOPS[index];
    let t = if to_at > from_at {
        (g - from_at) / (to_at - from_at)
    } else {
        1.
    };
    mix(colors[from], colors[to], t.clamp(0., 1.))
}

/// Gradient interpolation in premultiplied sRGB.
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let alpha = a.a + (b.a - a.a) * t;
    if alpha <= 0. {
        return Rgba {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 0.,
        };
    }
    let channel = |x: f32, y: f32| (x * a.a + (y * b.a - x * a.a) * t) / alpha;
    Rgba {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: alpha,
    }
}

/// The selection after an arrow key in the open list (`el` of module 513513): down from none is the first row, up from
/// none the last, and both wrap.
pub fn step_selection(selected: Option<usize>, down: bool, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let current = selected.map_or(-1, |at| at as i64);
    let next = current + if down { 1 } else { -1 };
    Some(if next < 0 {
        count - 1
    } else if next as usize >= count {
        0
    } else {
        next as usize
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;

    #[test]
    fn samples_seven_distinct_words() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(3);
        let words = sample(&mut rng);
        assert_eq!(words.len(), SAMPLE);
        let mut unique = words.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), SAMPLE);
        assert!(words.iter().all(|word| SUGGESTION_KEYS.contains(word)));
        for key in SUGGESTION_KEYS {
            assert!(dc_intl::has_key(key), "{key}");
        }
        assert_eq!(dc_intl::t("qozQ5X"), "Star Wars");
        assert_eq!(
            dc_intl::format(
                "bRwRwX",
                &[("option", dc_intl::Arg::Str("Star Wars".into()))]
            ),
            "Shop for Star Wars"
        );
    }

    #[test]
    fn option_fades_in_holds_and_fades_out() {
        assert_eq!(option_opacity(0., false), 0.);
        assert!(option_opacity(175., false) > 0.5);
        assert_eq!(option_opacity(350., false), 1.);
        assert_eq!(option_opacity(3_000., false), 1.);
        assert_eq!(option_opacity(6_650., false), 1.);
        assert!(option_opacity(6_900., false) < 0.2);
        assert_eq!(option_opacity(7_000., false), 0.);
        // Back from focus it starts visible.
        assert_eq!(option_opacity(0., true), 1.);
        assert!(option_opacity(6_900., true) < 0.2);
    }

    #[test]
    fn shine_runs_from_four_seconds_for_two_point_two() {
        assert_eq!(shine_position(3_999.), None);
        assert_eq!(shine_position(4_000.), Some(1.));
        assert!((shine_position(5_100.).unwrap() - 0.5).abs() < 1e-4);
        assert_eq!(shine_position(6_200.), None);
    }

    #[test]
    fn shine_colour_peaks_at_the_middle_stop() {
        let base = Rgba {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            a: 1.,
        };
        let high = Rgba {
            r: 0.8,
            g: 0.8,
            b: 0.8,
            a: 1.,
        };
        let peak = Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        };
        let colors = [base, high, peak];
        // At the start the option shows the gradient's last third: plain.
        assert_eq!(shine_color(0., 1., colors), base);
        assert_eq!(shine_color(1., 0., colors), base);
        // Halfway, x = 0.5 sits on g = 0.5, the peak.
        assert_eq!(shine_color(0.5, 0.5, colors), peak);
        // x = 0.245 sits on g = 0.415, between the plain stop (0.38) and the highlight (0.45).
        let rising = shine_color(0.245, 0.5, colors);
        assert!(rising.r > 0.5 && rising.r < 0.8, "{rising:?}");
        // x = 0.425 sits on g = 0.475, between the highlight and the peak.
        let near = shine_color(0.425, 0.5, colors);
        assert!(near.r > 0.8 && near.r < 1., "{near:?}");
    }

    #[test]
    fn wakes_only_for_the_moving_parts() {
        assert_eq!(next_motion(0., false), None);
        assert_eq!(next_motion(1_000., false), Some(3_000.));
        assert_eq!(next_motion(1_000., true), Some(3_000.));
        assert_eq!(next_motion(5_000., false), None);
        assert_eq!(next_motion(6_300., false), Some(350.));
        assert_eq!(next_motion(6_800., false), None);
        assert_eq!(next_motion(7_000., false), Some(0.));
    }

    #[test]
    fn arrows_wrap_around_the_list() {
        assert_eq!(step_selection(None, true, 7), Some(0));
        assert_eq!(step_selection(None, false, 7), Some(6));
        assert_eq!(step_selection(Some(6), true, 7), Some(0));
        assert_eq!(step_selection(Some(0), false, 7), Some(6));
        assert_eq!(step_selection(Some(2), true, 7), Some(3));
        assert_eq!(step_selection(None, true, 0), None);
    }
}
