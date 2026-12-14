//! Equissant (`src/equicordplugins/equissant/index.ts`, GPL-3.0-or-later):
//! plays the croissant sound every N clicks anywhere in the window.

use super::super::Root;
use crate::plugins::State;
use std::cell::Cell;

const ID: &str = "Equissant";
const CROISSANT_URL: &str =
    "https://github.com/Equicord/Equibored/raw/main/sounds/equissant/croissant.mp3";

thread_local! {
    static CLICKS: Cell<u32> = const { Cell::new(0) };
}

fn read_threshold(state: &State) -> Option<u32> {
    if !state.is_on(ID) {
        return None;
    }
    Some(
        state
            .value(ID, "amount")
            .as_f64()
            .unwrap_or(10.0)
            .clamp(1.0, 1000.0) as u32,
    )
}

pub(crate) fn step_clicks(clicks: u32, threshold: u32) -> (u32, bool) {
    let next = clicks.saturating_add(1);
    if threshold > 0 && next.is_multiple_of(threshold) {
        (0, true)
    } else {
        (next, false)
    }
}

impl Root {
    pub(in crate::ui) fn equissant_on_click(&self) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(threshold) = crate::plugins::with(read_threshold) else {
            return;
        };
        let play = CLICKS.with(|c| {
            let (next, fire) = step_clicks(c.get(), threshold);
            c.set(next);
            fire
        });
        if play {
            crate::sounds::play_external_cached("equissant-croissant.mp3", CROISSANT_URL, 0.8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fires_every_threshold_clicks() {
        let mut clicks = 0;
        for _ in 0..9 {
            let (n, fire) = step_clicks(clicks, 10);
            assert!(!fire);
            clicks = n;
        }
        let (n, fire) = step_clicks(clicks, 10);
        assert!(fire);
        assert_eq!(n, 0);
    }

    #[test]
    fn off_by_default_and_reads_amount() {
        let mut state = State::default();
        assert!(read_threshold(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_threshold(&state), Some(10));
    }
}
