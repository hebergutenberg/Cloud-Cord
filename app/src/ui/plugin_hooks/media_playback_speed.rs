//! MediaPlaybackSpeed (`src/equicordplugins/mediaPlaybackSpeed`, GPL-3.0-or-later):
//! configures default playback speeds for voice messages, videos, and audio attachments and cycles through 0.25x..3.5x.

use crate::plugins::State;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const ID: &str = "MediaPlaybackSpeed";

/// Speed stops from Equicord: `0.25, 0.5, ..., 3.5`.
pub(in crate::ui) const SPEEDS: [f32; 14] = [
    0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 2.75, 3.0, 3.25, 3.5,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Settings {
    pub voice: f32,
    pub video: f32,
    pub audio: f32,
}

static OVERRIDES: OnceLock<Mutex<HashMap<String, f32>>> = OnceLock::new();

fn overrides() -> &'static Mutex<HashMap<String, f32>> {
    OVERRIDES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn clamp_speed(v: f64) -> f32 {
    (v as f32).clamp(0.25, 3.5)
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let voice = state
        .value(ID, "defaultVoiceMessageSpeed")
        .as_f64()
        .map_or(1.0, clamp_speed);
    let video = state
        .value(ID, "defaultVideoSpeed")
        .as_f64()
        .map_or(1.0, clamp_speed);
    let audio = state
        .value(ID, "defaultAudioSpeed")
        .as_f64()
        .map_or(1.0, clamp_speed);
    Some(Settings {
        voice,
        video,
        audio,
    })
}

pub(in crate::ui) fn settings() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn next_speed(current: f32) -> f32 {
    let idx = SPEEDS
        .iter()
        .position(|&s| (s - current).abs() < 0.01)
        .map_or(3, |i| (i + 1) % SPEEDS.len());
    SPEEDS[idx]
}

pub(in crate::ui) fn speed_for(key: &str, default_rate: f32) -> f32 {
    if settings().is_none() {
        return 1.0;
    }
    overrides()
        .lock()
        .ok()
        .and_then(|map| map.get(key).copied())
        .unwrap_or(default_rate)
}

pub(in crate::ui) fn cycle_for(key: &str, default_rate: f32) -> f32 {
    let cur = speed_for(key, default_rate);
    let next = next_speed(cur);
    if let Ok(mut map) = overrides().lock() {
        map.insert(key.to_owned(), next);
    }
    next
}

pub(in crate::ui) fn format_rate(rate: f32) -> String {
    if (rate - rate.round()).abs() < 0.01 {
        format!("{}x", rate.round() as i32)
    } else if ((rate * 10.0) - (rate * 10.0).round()).abs() < 0.01 {
        format!("{rate:.1}x")
    } else {
        format!("{rate:.2}x")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_default_speeds_and_step_cycling() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);

        state.set_enabled(ID, true);
        state.set_value(ID, "defaultVoiceMessageSpeed", &json!(1.25));
        state.set_value(ID, "defaultVideoSpeed", &json!(2.0));
        state.set_value(ID, "defaultAudioSpeed", &json!(0.75));
        let cfg = read_in(&state).unwrap();
        assert!((cfg.voice - 1.25).abs() < 1e-4);
        assert!((cfg.video - 2.0).abs() < 1e-4);
        assert!((cfg.audio - 0.75).abs() < 1e-4);

        assert!((next_speed(3.5) - 0.25).abs() < 1e-4);
        assert_eq!(format_rate(1.5), "1.5x");
        assert_eq!(format_rate(1.25), "1.25x");
    }
}
