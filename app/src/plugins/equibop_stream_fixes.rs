//! EquibopStreamFixes (Equicord `src/equicordplugins/equibopStreamFixes.equibop`, GPL-3.0-or-later):
//! pure stream quality, resolution/FPS override, bitrate calculation, and encoder setting decisions.

use dc_media::screen::{
    BITRATE_OVERRIDE_MAX, BITRATE_OVERRIDE_MIN, MAX_HEIGHT, MAX_WIDTH, Overrides, Resolution,
    Settings as ScreenSettings, Source, max_bitrate, preset_box,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub unlock_quality_options: bool,
    pub remove_resolution_cap: bool,
    pub force_encoder_settings: bool,
    pub prevent_downscale: bool,
    pub keyframe_interval: u64,
    pub min_bitrate_kbps: u32,
    pub raise_bitrate_caps: bool,
    pub prevent_framerate_reduction: bool,
    pub bits_per_pixel_pct: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            unlock_quality_options: true,
            remove_resolution_cap: true,
            force_encoder_settings: true,
            prevent_downscale: true,
            keyframe_interval: 5000,
            min_bitrate_kbps: 500,
            raise_bitrate_caps: true,
            prevent_framerate_reduction: true,
            bits_per_pixel_pct: 8.0,
        }
    }
}

/// Equicord target bitrate floor/ceiling and max cap.
const TARGET_MIN_BPS: f64 = 1_500_000.0;
const TARGET_MAX_BPS: f64 = 20_000_000.0;
const RAISED_MIN_MAX_BPS: u32 = 8_000_000;

impl Settings {
    /// Returns `Some(true)` when EquibopStreamFixes unlocks a `(resolution, fps)` picker option,
    /// or `None` when the account/preset table should decide on its own.
    pub(crate) fn can_stream_override(self, resolution: Resolution, fps: u32) -> Option<bool> {
        let above_720p_60 =
            fps >= 60 && (resolution == Resolution::Source || resolution.height() > 720);
        if above_720p_60 {
            return (self.unlock_quality_options && self.remove_resolution_cap).then_some(true);
        }
        self.unlock_quality_options.then_some(true)
    }

    /// Computes `(min_bps, start_bps, max_bps)` for `(width, height, fps)` following Equicord's bpp formula.
    pub(crate) fn bitrates(
        self,
        width: u32,
        height: u32,
        fps: u32,
        default_max_bps: u32,
    ) -> (u32, u32, u32) {
        let pixel_rate = f64::from(width) * f64::from(height) * f64::from(fps);
        let bpp = self.bits_per_pixel_pct.clamp(1.0, 50.0) / 100.0;
        let target = (pixel_rate * bpp)
            .round()
            .clamp(TARGET_MIN_BPS, TARGET_MAX_BPS) as u32;
        let min_bps = self
            .min_bitrate_kbps
            .saturating_mul(1000)
            .clamp(BITRATE_OVERRIDE_MIN, BITRATE_OVERRIDE_MAX);
        let max_bps = if self.raise_bitrate_caps {
            target
                .saturating_mul(2)
                .clamp(RAISED_MIN_MAX_BPS, BITRATE_OVERRIDE_MAX)
                .max(min_bps)
        } else {
            default_max_bps.max(min_bps)
        };
        let start_bps = target.clamp(min_bps, max_bps);
        (min_bps, start_bps, max_bps)
    }

    /// Builds capture and encoder settings for `source`, overriding bitrates, keyframe interval, and downscaling.
    pub(crate) fn screen_settings(
        self,
        source: &Source,
        resolution: Resolution,
        fps: u32,
        audio: bool,
    ) -> Option<ScreenSettings> {
        let mut settings = if self.force_encoder_settings || self.prevent_downscale {
            ScreenSettings::unlocked(source, resolution, fps, true, audio)?
        } else {
            ScreenSettings::new(source, resolution, fps, true, audio)?
        };
        if self.force_encoder_settings
            && let Some((box_w, box_h)) = forced_box_size(resolution)
        {
            settings.width = box_w;
            settings.height = box_h;
            settings.max_resolution = Some((box_w, box_h));
        }
        let default_max = max_bitrate(resolution, fps);
        let (min_bps, start_bps, max_bps) =
            self.bitrates(settings.width, settings.height, settings.fps, default_max);
        settings.bitrate = max_bps;
        settings.overrides = Overrides {
            min_bitrate: Some(min_bps),
            max_bitrate: self.raise_bitrate_caps.then_some(max_bps),
            start_bitrate: Some(start_bps),
            keyframe_interval_ms: Some(self.keyframe_interval),
            prevent_frame_drop: self.prevent_framerate_reduction,
            ..Overrides::default()
        };
        settings.validate().ok()?;
        Some(settings)
    }
}

/// Exact even `(width, height)` of the chosen preset clamped to 4K when `forceEncoderSettings` is on.
fn forced_box_size(resolution: Resolution) -> Option<(u32, u32)> {
    let (w, h) = preset_box(resolution)?;
    let w = (w.clamp(2, MAX_WIDTH)) & !1;
    let h = (h.clamp(2, MAX_HEIGHT)) & !1;
    (w >= 2 && h >= 2).then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_media::screen::{BITRATE_HIGH, BITRATE_STANDARD, SourceId};

    fn window(width: u32, height: u32) -> Source {
        Source {
            id: SourceId::Window(7),
            name: "Window".into(),
            width,
            height,
            refresh_hz: 60,
            icon: None,
        }
    }

    #[test]
    fn unlock_and_resolution_cap_switches_control_720p_vs_higher_60fps() {
        let mut settings = Settings::default();
        assert_eq!(
            settings.can_stream_override(Resolution::P1440, 60),
            Some(true)
        );
        assert_eq!(
            settings.can_stream_override(Resolution::Source, 60),
            Some(true)
        );

        settings.remove_resolution_cap = false;
        assert_eq!(settings.can_stream_override(Resolution::P1440, 60), None);
        assert_eq!(
            settings.can_stream_override(Resolution::P720, 60),
            Some(true)
        );
        assert_eq!(
            settings.can_stream_override(Resolution::P1080, 30),
            Some(true)
        );

        settings.unlock_quality_options = false;
        settings.remove_resolution_cap = true;
        assert_eq!(settings.can_stream_override(Resolution::P1440, 60), None);
    }

    #[test]
    fn bitrates_follow_bpp_and_raise_caps_only_when_enabled() {
        let settings = Settings::default();
        // 1920 * 1080 * 60 * 0.08 = 9_953_280; max = min(40M, max(19_906_560, 8M)) = 19_906_560.
        let (min, start, max) = settings.bitrates(1920, 1080, 60, BITRATE_HIGH);
        assert_eq!(min, 500_000);
        assert_eq!(start, 9_953_280);
        assert_eq!(max, 19_906_560);

        // 720p30 * 0.08 = 2_211_840; max floor is 8M when raised, or 3.5M when not raised.
        let (_, s_low, m_low) = settings.bitrates(1280, 720, 30, BITRATE_STANDARD);
        assert_eq!((s_low, m_low), (2_211_840, 8_000_000));

        let unraised = Settings {
            raise_bitrate_caps: false,
            min_bitrate_kbps: 750,
            ..settings
        };
        let (min_u, s_u, m_u) = unraised.bitrates(1280, 720, 30, BITRATE_STANDARD);
        assert_eq!((min_u, s_u, m_u), (750_000, 2_211_840, BITRATE_STANDARD));
    }

    #[test]
    fn screen_settings_force_preset_box_and_validate_raised_bitrate() {
        let settings = Settings::default();
        let small = window(1280, 720);
        let built = settings
            .screen_settings(&small, Resolution::P1080, 60, true)
            .expect("forced 1080p60");
        assert_eq!((built.width, built.height, built.fps), (1920, 1080, 60));
        assert_eq!(built.bitrate, 19_906_560);
        assert_eq!(built.overrides.keyframe_interval_ms, Some(5000));
        assert_eq!(built.overrides.min_bitrate, Some(500_000));
        assert!(built.overrides.prevent_frame_drop);
    }
}
