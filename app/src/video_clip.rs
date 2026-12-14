//! Bounded, silent video clips for GIFV and first-frame thumbnails. Audio tracks are never opened.
use crate::video_container::VideoTrack;
use dc_media::{
    Picture,
    decode::{VodConfig, VodDecoder},
};
use image::RgbaImage;
use std::time::Duration;

pub const MAX_ENCODED: usize = 16 * 1024 * 1024;
/// The inline cache reserves this much for each pending clip.
pub const MAX_DECODED: usize = 16 * 1024 * 1024;
const MAX_FRAMES: usize = 600;

pub struct Clip {
    pub frames: Vec<(Duration, RgbaImage)>,
    pub bytes: usize,
}

fn fitted(width: u32, height: u32, count: usize, maximum: (u32, u32)) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || count == 0 || maximum.0 == 0 || maximum.1 == 0 {
        return None;
    }
    let memory_scale =
        (MAX_DECODED as f64 / count as f64 / 4. / f64::from(width) / f64::from(height)).sqrt();
    let scale = (f64::from(maximum.0) / f64::from(width))
        .min(f64::from(maximum.1) / f64::from(height))
        .min(memory_scale)
        .min(1.);
    Some((
        (f64::from(width) * scale).floor().max(1.) as u32,
        (f64::from(height) * scale).floor().max(1.) as u32,
    ))
}

fn picture_to_rgba(picture: &Picture) -> Option<RgbaImage> {
    let pixels = (picture.width as usize).checked_mul(picture.height as usize)?;
    if pixels == 0 || pixels > 4096 * 4096 {
        return None;
    }
    let rgba = picture.to_rgba()?;
    RgbaImage::from_raw(picture.width, picture.height, rgba)
}

pub fn decode(bytes: &[u8], maximum: (u32, u32)) -> Result<Clip, String> {
    if bytes.len() > MAX_ENCODED {
        return Err("encoded clip exceeds budget".into());
    }
    let track = VideoTrack::read(bytes).map_err(|e| e.to_string())?;
    if track.len() == 0 || track.len() > MAX_FRAMES {
        return Err("clip exceeds frame budget".into());
    }
    let durations = track.durations().ok_or("invalid clip timing")?;
    let dims = track.dimensions();
    let transform = track.transform();
    let mut decoder = VodDecoder::new(VodConfig {
        codec: track.codec(),
        width: dims.map(|(w, _)| w),
        height: dims.map(|(_, h)| h),
        extra_data: track.extra_data(),
    })
    .map_err(|error| error.to_string())?;
    let (samples, _, reorder_depth) = track.vod_timing();
    decoder.set_reorder(reorder_depth);

    let mut frames = Vec::new();
    let mut total = 0usize;
    let mut keep = |picture: &Picture| -> Result<(), String> {
        let pixels = (picture.width as usize)
            .checked_mul(picture.height as usize)
            .ok_or("frame size overflow")?;
        if pixels > 4096 * 4096 {
            return Err("decoded frame exceeds canvas budget".into());
        }
        let frame = picture_to_rgba(picture).ok_or("invalid frame")?;
        let frame = transform.apply_rgba(frame);
        let (out_width, out_height) =
            fitted(frame.width(), frame.height(), track.len(), maximum).ok_or("empty frame")?;
        let frame = if (out_width, out_height) == (frame.width(), frame.height()) {
            frame
        } else {
            image::imageops::resize(
                &frame,
                out_width,
                out_height,
                image::imageops::FilterType::Triangle,
            )
        };
        total = total
            .checked_add(frame.as_raw().len())
            .ok_or("clip size overflow")?;
        if total > MAX_DECODED {
            return Err("decoded clip exceeds budget".into());
        }
        frames.push(frame);
        Ok(())
    };

    for sample in samples {
        let unit = track.vod_sample(sample.index)?;
        let decoded = decoder
            .decode(&unit, sample.pts_100ns, sample.is_sync)
            .map_err(|error| error.to_string())?;
        for (_, picture) in decoded {
            keep(&picture)?;
        }
    }
    for (_, picture) in decoder.finish().map_err(|error| error.to_string())? {
        keep(&picture)?;
    }
    if frames.len() != durations.len() {
        return Err("decoded frame count differs from timing table".into());
    }
    Ok(Clip {
        frames: durations.into_iter().zip(frames).collect(),
        bytes: total,
    })
}

/// Decodes the first video frame from an MP4, WebM, or MKV payload into RGBA pixels.
pub(crate) fn mp4_first_frame_rgba(bytes: &[u8]) -> Option<RgbaImage> {
    let track = VideoTrack::read(bytes).ok()?;
    let (samples, _, reorder_depth) = track.vod_timing();
    let limit = samples.len().min(16);
    if limit == 0 {
        return None;
    }
    let dims = track.dimensions();
    let transform = track.transform();
    let mut decoder = VodDecoder::new_cpu(VodConfig {
        codec: track.codec(),
        width: dims.map(|(w, _)| w),
        height: dims.map(|(_, h)| h),
        extra_data: track.extra_data(),
    })
    .ok()?;
    decoder.set_reorder(reorder_depth);
    for sample in &samples[..limit] {
        let unit = track.vod_sample(sample.index).ok()?;
        if let Ok(decoded) = decoder.decode(&unit, sample.pts_100ns, sample.is_sync)
            && let Some((_, picture)) = decoded.into_iter().next()
            && let Some(frame) = picture_to_rgba(&picture)
        {
            return Some(transform.apply_rgba(frame));
        }
    }
    if let Ok(remaining) = decoder.finish()
        && let Some((_, picture)) = remaining.into_iter().next()
    {
        return picture_to_rgba(&picture).map(|frame| transform.apply_rgba(frame));
    }
    None
}

/// Decodes the first video frame from an MP4, WebM, or MKV payload as a bounded PNG thumbnail.
pub(crate) fn mp4_first_frame_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let rgba = mp4_first_frame_rgba(bytes)?;
    let image = image::DynamicImage::ImageRgba8(rgba);
    let thumb = if image.width() > 480 || image.height() > 480 {
        image.thumbnail(480, 480)
    } else {
        image
    };
    let mut png = Vec::new();
    thumb
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_fit_preserves_aspect_and_caps_total_decoded_memory() {
        assert_eq!(fitted(498, 498, 45, (400, 300)), Some((300, 300)));
        assert_eq!(fitted(640, 210, 72, (400, 300)), Some((400, 131)));
        let (width, height) = fitted(3840, 2160, 600, (3840, 2160)).unwrap();
        assert!((width as usize * height as usize * 4 * 600) <= MAX_DECODED);
        assert!(decode(b"not an MP4", (400, 300)).is_err());
    }

    /// A High-profile clip with B-frames (Klipy's, Tenor's and Giphy's GIFVs are encoded so): every picture comes
    /// out with the track's frame times.
    #[test]
    fn a_high_profile_clip_with_b_frames_decodes() {
        let bytes = include_bytes!("../../tests/fixtures/gifv_high_bframes.mp4");
        let clip = decode(bytes, (64, 48)).unwrap();
        assert_eq!(clip.frames.len(), 20);
        assert!(
            clip.frames
                .iter()
                .all(|(duration, _)| *duration == Duration::from_millis(100))
        );
        assert_eq!(mp4_first_frame_rgba(bytes).unwrap().dimensions(), (64, 48));
    }

    #[test]
    fn av1_mp4_and_webm_clips_and_thumbnails_decode() {
        for bytes in [
            include_bytes!("../../tests/fixtures/av1_clip.mp4").as_slice(),
            include_bytes!("../../tests/fixtures/av1_clip.webm").as_slice(),
            include_bytes!("../../tests/fixtures/av1_10bit.mp4").as_slice(),
        ] {
            let clip = decode(bytes, (64, 48)).unwrap();
            assert_eq!(clip.frames.len(), 6);
            assert_eq!(mp4_first_frame_rgba(bytes).unwrap().dimensions(), (64, 48));
        }
    }

    #[test]
    #[ignore = "requires a local H.264 clip in CLOUDCORD_GIFV_TEST_FILE"]
    fn local_clip_decodes_colored_timed_frames() {
        let path = std::env::var("CLOUDCORD_GIFV_TEST_FILE").unwrap();
        let clip = decode(&std::fs::read(path).unwrap(), (400, 300)).unwrap();
        assert!(clip.frames.len() > 1);
        assert!(clip.frames.windows(2).any(|pair| pair[0].1 != pair[1].1));
        let duration: Duration = clip.frames.iter().map(|(duration, _)| *duration).sum();
        assert!(!duration.is_zero());
        eprintln!(
            "decoded {} frames, {:.3}s, {} bytes",
            clip.frames.len(),
            duration.as_secs_f64(),
            clip.bytes
        );
    }
}
