//! EquibopStreamFixes (Equicord `src/equicordplugins/equibopStreamFixes.equibop`, GPL-3.0-or-later):
//! Go Live quality unlock, bitrate target/cap overrides, forced encoder dimensions, and keyframe interval.

use crate::plugins::State;
use crate::plugins::equibop_stream_fixes::Settings;
use dc_media::screen::{Resolution, Settings as ScreenSettings, Source};
use serde_json::Value;

const ID: &str = "EquibopStreamFixes";

fn read(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key: &str| state.value(ID, key) == Value::Bool(true);
    let def = Settings::default();
    let keyframe = state
        .value(ID, "keyframeInterval")
        .as_f64()
        .unwrap_or(def.keyframe_interval as f64)
        .max(0.0)
        .round() as u64;
    let min_kbps = state
        .value(ID, "minBitrate")
        .as_f64()
        .unwrap_or(f64::from(def.min_bitrate_kbps))
        .max(10.0)
        .round() as u32;
    let bpp = state
        .value(ID, "bitsPerPixelPct")
        .as_f64()
        .unwrap_or(def.bits_per_pixel_pct);
    Some(Settings {
        unlock_quality_options: flag("unlockQualityOptions"),
        remove_resolution_cap: flag("removeResolutionCap"),
        force_encoder_settings: flag("forceEncoderSettings"),
        prevent_downscale: flag("preventDownscale"),
        keyframe_interval: keyframe,
        min_bitrate_kbps: min_kbps,
        raise_bitrate_caps: flag("raiseBitrateCaps"),
        prevent_framerate_reduction: flag("preventFramerateReduction"),
        bits_per_pixel_pct: bpp,
    })
}

/// Returns `Some(true)` when EquibopStreamFixes unlocks `(resolution, fps)` regardless of Nitro/boost tier.
pub(in crate::ui) fn equibop_can_stream(resolution: Resolution, fps: u32) -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| equibop_can_stream_in(state, resolution, fps))
}

/// Builds Go Live screen settings with EquibopStreamFixes overrides, or `None` when disabled.
pub(in crate::ui) fn equibop_screen_settings(
    source: &Source,
    resolution: Resolution,
    fps: u32,
    audio: bool,
) -> Option<ScreenSettings> {
    if crate::plugins::bypassed() {
        return None;
    }
    let settings =
        crate::plugins::with(|state| equibop_settings_in(state, source, resolution, fps, audio))?;
    crate::plugins::note(ID);
    Some(settings)
}

pub(super) fn equibop_can_stream_in(
    state: &State,
    resolution: Resolution,
    fps: u32,
) -> Option<bool> {
    read(state).and_then(|s| s.can_stream_override(resolution, fps))
}

pub(super) fn equibop_settings_in(
    state: &State,
    source: &Source,
    resolution: Resolution,
    fps: u32,
    audio: bool,
) -> Option<ScreenSettings> {
    read(state)?.screen_settings(source, resolution, fps, audio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_media::screen::SourceId;
    use serde_json::json;

    fn sample_source() -> Source {
        Source {
            id: SourceId::Window(9),
            name: "Game".into(),
            width: 1280,
            height: 720,
            refresh_hz: 60,
            icon: None,
        }
    }

    #[test]
    fn off_state_leaves_stream_unchanged_and_on_applies_overrides() {
        let off = State::default();
        assert_eq!(equibop_can_stream_in(&off, Resolution::P1440, 60), None);
        assert_eq!(
            equibop_settings_in(&off, &sample_source(), Resolution::P1080, 60, true),
            None
        );

        let mut on = State::default();
        on.set_enabled(ID, true);
        assert_eq!(
            equibop_can_stream_in(&on, Resolution::P1440, 60),
            Some(true)
        );
        let applied = equibop_settings_in(&on, &sample_source(), Resolution::P1080, 60, true)
            .expect("enabled settings");
        assert_eq!(
            (applied.width, applied.height, applied.fps),
            (1920, 1080, 60)
        );
        assert_eq!(applied.overrides.keyframe_interval_ms, Some(5000));
        assert_eq!(applied.overrides.min_bitrate, Some(500_000));
        assert!(applied.overrides.prevent_frame_drop);

        on.set_value(ID, "removeResolutionCap", &json!(false));
        assert_eq!(equibop_can_stream_in(&on, Resolution::P1440, 60), None);
        assert_eq!(equibop_can_stream_in(&on, Resolution::P720, 60), Some(true));
    }
}
