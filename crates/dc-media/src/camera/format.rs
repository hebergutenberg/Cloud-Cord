//! Native capture mode selection: ranks every valid mode the camera offers against the requested capture target,
//! preferring modes that meet or are closest to the requested size, then frame rate, then pixel format.
//!
//! No resolution ceiling below 8K is imposed: 1080p, 1440p, 4K, portrait and odd-sized cameras are all accepted and
//! scaled down in software when needed.

use super::{FPS, HEIGHT, WIDTH};

/// Safety ceiling on a single capture dimension (covers landscape and portrait up to 8K).
pub(crate) const MAX_DIMENSION: usize = 8192;
/// Safety ceiling on total pixels in a single captured frame (8K UHD: 7680x4320).
pub(crate) const MAX_PIXELS: usize = 7680 * 4320;

/// Pixel format of a native camera mode or negotiated capture stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// Planar 4:2:0 luma followed by interleaved UV (`NV12`).
    Nv12,
    /// Planar 4:2:0 luma followed by separate U and V planes (`I420` / `IYUV`).
    I420,
    /// Packed 4:2:2 `Y0 U Y1 V` (`YUY2`).
    Yuy2,
    /// Uncompressed 32-bit `BGRX` / `BGRA` (`RGB32`).
    Rgb32,
    /// Uncompressed 24-bit `BGR` (`RGB24`).
    Rgb24,
    /// Motion JPEG (`MJPG`).
    Mjpeg,
    /// Another camera subtype that Windows may still decode or convert.
    Other,
}

impl PixelFormat {
    /// Preference when resolution and frame rate tie (lower is better): uncompressed YUV first, then uncompressed RGB,
    /// then MJPEG, then unknown subtypes that rely on OS transforms.
    pub(crate) const fn preference(self) -> u8 {
        match self {
            Self::Nv12 => 0,
            Self::I420 => 1,
            Self::Yuy2 => 2,
            Self::Rgb32 => 3,
            Self::Rgb24 => 4,
            Self::Mjpeg => 5,
            Self::Other => 6,
        }
    }
}

/// Requested camera capture quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
}

impl Target {
    /// Default voice-channel camera capture target (`eQ.videoCapture` in `design/snapshot/modules/731854.js`:
    /// 1280x720 at 30 fps).
    pub const DEFAULT: Self = Self {
        width: WIDTH,
        height: HEIGHT,
        fps: FPS,
    };

    /// Validates that the target dimensions are even, non-zero and within capture bounds.
    pub(crate) fn is_valid(self) -> bool {
        valid_dimensions(self.width, self.height)
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
            && self.fps > 0
            && self.fps <= 240
    }
}

impl Default for Target {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One native mode reported by a camera device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: usize,
    pub height: usize,
    /// Frame rate in frames per second, or `None` when the driver omits timing metadata.
    pub fps: Option<f64>,
    pub format: PixelFormat,
}

/// Comparison key produced by [`rank_mode`]. Lower is better.
pub(crate) type Rank = (bool, u64, u64, u8, usize);

/// Whether `(width, height)` is a usable, bounded frame size.
pub(crate) fn valid_dimensions(width: usize, height: usize) -> bool {
    (1..=MAX_DIMENSION).contains(&width)
        && (1..=MAX_DIMENSION).contains(&height)
        && width
            .checked_mul(height)
            .is_some_and(|pixels| pixels <= MAX_PIXELS)
}

/// The capture rate to ask for from a device that supports `min..=max` frames per second: `target_fps`, held inside
/// what the device can do. `None` for a nonsense range.
pub(crate) fn nearest_fps_for(min: f64, max: f64, target_fps: u32) -> Option<f64> {
    (min.is_finite() && max.is_finite() && min > 0.0 && min <= max)
        .then(|| f64::from(target_fps.max(1)).clamp(min, max))
}

/// The capture rate for the default stream rate.
#[cfg(test)]
pub(crate) fn nearest_fps(min: f64, max: f64) -> Option<f64> {
    nearest_fps_for(min, max, FPS)
}

/// Ranks a candidate native `mode` against `target`. Lower is better; `None` when the mode has invalid dimensions or
/// an invalid frame rate.
///
/// Ordering (most significant first):
/// 1. Usable frame rate: modes below 60% of `min(target.fps, 15)` (e.g. 5 fps USB-bandwidth-limited YUY2) rank behind
///    smooth modes, while still remaining selectable when no faster mode exists.
/// 2. Weighted resolution distance to `target`: exact match is 0; shortfalls below `target` are weighted twice as
///    heavily as excesses so downscaling 1080p to 720p beats upscaling 480p, without rejecting 4K-only or odd sizes.
/// 3. Frame rate closeness to `target.fps`, with unknown timing (`None`) kept as a bounded fallback.
/// 4. Pixel format preference (uncompressed YUV/RGB before MJPEG before unknown subtypes).
/// 5. Smaller input pixel count on exact ties.
pub(crate) fn rank_mode(mode: Mode, target: Target) -> Option<Rank> {
    if !valid_dimensions(mode.width, mode.height) || target.width == 0 || target.height == 0 {
        return None;
    }
    if let Some(fps) = mode.fps {
        nearest_fps_for(fps, fps, target.fps)?;
    }
    let min_smooth = f64::from(target.fps.clamp(1, 15)) * 0.6;
    let low_fps = mode.fps.is_some_and(|fps| fps < min_smooth);
    let dw = if mode.width < target.width {
        (target.width - mode.width).saturating_mul(2)
    } else {
        mode.width - target.width
    } as u64;
    let dh = if mode.height < target.height {
        (target.height - mode.height).saturating_mul(2)
    } else {
        mode.height - target.height
    } as u64;
    let dim_cost = dw.saturating_mul(dw).saturating_add(dh.saturating_mul(dh));
    let fps_cost = match mode.fps {
        Some(fps) => {
            let diff = (fps - f64::from(target.fps)).abs();
            let below = u64::from(fps < f64::from(target.fps));
            ((diff * 1_000_000.0) as u64)
                .saturating_mul(2)
                .saturating_add(below)
        }
        None => u64::MAX,
    };
    Some((
        low_fps,
        dim_cost,
        fps_cost,
        mode.format.preference(),
        mode.width.saturating_mul(mode.height),
    ))
}

/// Returns the indices of all valid modes in `modes`, ordered from best match to worst match for `target`.
pub(crate) fn order_modes(modes: &[Mode], target: Target) -> Vec<usize> {
    let mut ranked: Vec<(Rank, usize)> = modes
        .iter()
        .enumerate()
        .filter_map(|(index, &mode)| rank_mode(mode, target).map(|rank| (rank, index)))
        .collect();
    ranked.sort_by_key(|(rank, index)| (*rank, *index));
    ranked.into_iter().map(|(_, index)| index).collect()
}

/// Picks the single best mode index from `modes` for `target`.
#[cfg(test)]
pub(crate) fn select_mode(modes: &[Mode], target: Target) -> Option<usize> {
    order_modes(modes, target).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: usize, height: usize, fps: f64, format: PixelFormat) -> Mode {
        Mode {
            width,
            height,
            fps: Some(fps),
            format,
        }
    }

    #[test]
    fn a_usb2_webcam_takes_720p_mjpeg_over_slow_raw_modes_and_small_raw_ones() {
        // What a typical USB 2 webcam reports: raw YUY2 is fast only at small sizes, MJPEG at every size.
        let modes = [
            mode(640, 480, 30.0, PixelFormat::Yuy2),
            mode(1280, 720, 10.0, PixelFormat::Yuy2),
            mode(1920, 1080, 5.0, PixelFormat::Yuy2),
            mode(640, 480, 30.0, PixelFormat::Mjpeg),
            mode(1280, 720, 30.0, PixelFormat::Mjpeg),
            mode(1920, 1080, 30.0, PixelFormat::Mjpeg),
        ];
        let order = order_modes(&modes, Target::DEFAULT);
        assert_eq!(modes[order[0]], mode(1280, 720, 30.0, PixelFormat::Mjpeg));
        // Every mode stays a candidate, so a mode the driver refuses falls through to the next one.
        assert_eq!(order.len(), modes.len());
        // The 5 fps raw 1080p mode is the last resort.
        assert_eq!(
            modes[*order.last().unwrap()],
            mode(1920, 1080, 5.0, PixelFormat::Yuy2)
        );
    }

    #[test]
    fn a_virtual_camera_with_nv12_only_at_its_canvas_size_is_used_as_it_is() {
        // A virtual camera offers its output canvas only, in NV12 (and maybe the RGB it converts to).
        let modes = [
            mode(1920, 1080, 30.0, PixelFormat::Nv12),
            mode(1920, 1080, 30.0, PixelFormat::Rgb32),
        ];
        assert_eq!(select_mode(&modes, Target::DEFAULT), Some(0));
        // At an equal size and rate, uncompressed formats go first in the order NV12, I420, YUY2, RGB32, RGB24.
        let formats = [
            PixelFormat::Mjpeg,
            PixelFormat::Rgb24,
            PixelFormat::Rgb32,
            PixelFormat::Yuy2,
            PixelFormat::I420,
            PixelFormat::Nv12,
            PixelFormat::Other,
        ];
        let modes: Vec<Mode> = formats.iter().map(|&f| mode(1280, 720, 30.0, f)).collect();
        let order: Vec<PixelFormat> = order_modes(&modes, Target::DEFAULT)
            .into_iter()
            .map(|index| modes[index].format)
            .collect();
        assert_eq!(
            order,
            [
                PixelFormat::Nv12,
                PixelFormat::I420,
                PixelFormat::Yuy2,
                PixelFormat::Rgb32,
                PixelFormat::Rgb24,
                PixelFormat::Mjpeg,
                PixelFormat::Other,
            ]
        );
    }

    #[test]
    fn four_k_only_camera_is_accepted_and_picks_nearest_fps() {
        let modes = [
            mode(3840, 2160, 60.0, PixelFormat::Mjpeg),
            mode(3840, 2160, 30.0, PixelFormat::Nv12),
            mode(3840, 2160, 30.0, PixelFormat::Mjpeg),
        ];
        let picked = select_mode(&modes, Target::DEFAULT).expect("4K-only camera must be usable");
        assert_eq!(modes[picked], mode(3840, 2160, 30.0, PixelFormat::Nv12));

        // 4K MJPEG-only camera with no uncompressed modes still works.
        let mjpeg_4k = [mode(3840, 2160, 30.0, PixelFormat::Mjpeg)];
        assert_eq!(select_mode(&mjpeg_4k, Target::DEFAULT), Some(0));
    }

    #[test]
    fn mjpeg_only_1080p_camera_is_accepted() {
        let modes = [
            mode(1920, 1080, 60.0, PixelFormat::Mjpeg),
            mode(1920, 1080, 30.0, PixelFormat::Mjpeg),
        ];
        let picked =
            select_mode(&modes, Target::DEFAULT).expect("1080p MJPEG-only camera must be usable");
        assert_eq!(modes[picked], mode(1920, 1080, 30.0, PixelFormat::Mjpeg));

        // When 1080p YUY2 is capped at 5 fps over USB 2.0, 1080p30 MJPEG beats it.
        let mixed = [
            mode(1920, 1080, 5.0, PixelFormat::Yuy2),
            mode(1920, 1080, 30.0, PixelFormat::Mjpeg),
        ];
        assert_eq!(select_mode(&mixed, Target::DEFAULT), Some(1));
    }

    #[test]
    fn standard_720p_yuy2_camera_prefers_exact_uncompressed_match() {
        let modes = [
            mode(3840, 2160, 30.0, PixelFormat::Mjpeg),
            mode(1920, 1080, 30.0, PixelFormat::Mjpeg),
            mode(1280, 720, 30.0, PixelFormat::Mjpeg),
            mode(1280, 720, 30.0, PixelFormat::Yuy2),
            mode(640, 480, 30.0, PixelFormat::Yuy2),
        ];
        let picked = select_mode(&modes, Target::DEFAULT).unwrap();
        assert_eq!(modes[picked], mode(1280, 720, 30.0, PixelFormat::Yuy2));

        // If 720p YUY2 is only 10 fps while 720p MJPEG is 30 fps, 720p30 MJPEG wins.
        let throttled = [
            mode(1280, 720, 10.0, PixelFormat::Yuy2),
            mode(1280, 720, 30.0, PixelFormat::Mjpeg),
        ];
        assert_eq!(select_mode(&throttled, Target::DEFAULT), Some(1));
    }

    #[test]
    fn odd_sizes_are_accepted_and_ranked_by_distance() {
        let modes = [
            mode(853, 481, 30.0, PixelFormat::Rgb32),
            mode(1279, 719, 30.0, PixelFormat::Rgb24),
            mode(1921, 1081, 30.0, PixelFormat::Mjpeg),
        ];
        let order = order_modes(&modes, Target::DEFAULT);
        assert_eq!(order, vec![1, 2, 0]);

        // A device offering only a single odd size still succeeds.
        let single_odd = [mode(641, 481, 25.0, PixelFormat::Yuy2)];
        assert_eq!(select_mode(&single_odd, Target::DEFAULT), Some(0));
    }

    #[test]
    fn higher_target_picks_higher_native_mode_when_available() {
        let modes = [
            mode(1280, 720, 30.0, PixelFormat::Yuy2),
            mode(1920, 1080, 30.0, PixelFormat::Nv12),
            mode(1920, 1080, 60.0, PixelFormat::Mjpeg),
            mode(3840, 2160, 30.0, PixelFormat::Nv12),
        ];
        let hd60 = Target {
            width: 1920,
            height: 1080,
            fps: 60,
        };
        assert_eq!(select_mode(&modes, hd60), Some(2));

        let uhd30 = Target {
            width: 3840,
            height: 2160,
            fps: 30,
        };
        assert_eq!(select_mode(&modes, uhd30), Some(3));
    }

    #[test]
    fn downscaling_1080p_beats_upscaling_480p_for_720p_target() {
        let modes = [
            mode(640, 480, 30.0, PixelFormat::Yuy2),
            mode(1920, 1080, 30.0, PixelFormat::Nv12),
        ];
        assert_eq!(select_mode(&modes, Target::DEFAULT), Some(1));
    }

    #[test]
    fn portrait_unknown_fps_and_invalid_modes_behave_sensibly() {
        // Portrait 1080x1920 camera is not rejected by a landscape ceiling.
        let portrait = [mode(1080, 1920, 30.0, PixelFormat::Nv12)];
        assert_eq!(select_mode(&portrait, Target::DEFAULT), Some(0));

        // Unknown fps ranks behind measured fps at the same size, but is still accepted.
        let unknown_fps = [
            Mode {
                width: 1280,
                height: 720,
                fps: None,
                format: PixelFormat::Nv12,
            },
            mode(1280, 720, 30.0, PixelFormat::Yuy2),
        ];
        assert_eq!(order_modes(&unknown_fps, Target::DEFAULT), vec![1, 0]);

        // Slow camera with only 5 fps modes is still usable.
        let slow = [
            mode(640, 480, 5.0, PixelFormat::Yuy2),
            mode(1280, 720, 5.0, PixelFormat::Yuy2),
        ];
        assert_eq!(select_mode(&slow, Target::DEFAULT), Some(1));

        // Invalid dimensions and nonsense fps ranges are rejected.
        for bad in [
            mode(0, 720, 30.0, PixelFormat::Nv12),
            mode(1280, 0, 30.0, PixelFormat::Nv12),
            mode(MAX_DIMENSION + 1, 720, 30.0, PixelFormat::Nv12),
            mode(8192, 8192, 30.0, PixelFormat::Nv12),
            mode(1280, 720, 0.0, PixelFormat::Nv12),
            mode(1280, 720, f64::NAN, PixelFormat::Nv12),
            mode(1280, 720, f64::INFINITY, PixelFormat::Nv12),
        ] {
            assert!(rank_mode(bad, Target::DEFAULT).is_none(), "{bad:?}");
        }
        assert_eq!(nearest_fps(5.0, 60.0), Some(f64::from(FPS)));
        assert_eq!(nearest_fps(60.0, 120.0), Some(60.0));
        assert_eq!(nearest_fps(1.0, 15.0), Some(15.0));
        for (min, max) in [
            (0.0, 30.0),
            (30.0, 15.0),
            (f64::NAN, 30.0),
            (15.0, f64::INFINITY),
        ] {
            assert!(nearest_fps(min, max).is_none());
        }
    }
}
