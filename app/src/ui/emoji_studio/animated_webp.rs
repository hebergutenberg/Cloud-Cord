//! The image crate writes lossless WebP stills. Mux their VP8L chunks as
//! full-canvas frames so an animated edit uploads what the preview shows.
//! https://developers.google.com/speed/webp/docs/riff_container#animation

use super::{MAX_EMOJI_BYTES, StudioError, Transform, crop_transformed_frame};
use image::codecs::webp::{WebPDecoder, WebPEncoder};
use image::{AnimationDecoder, ExtendedColorType, ImageEncoder, RgbaImage, metadata::LoopCount};
use std::io::Cursor;

pub(super) fn crop(bytes: &[u8], transform: &Transform) -> Result<Vec<u8>, StudioError> {
    let decoder =
        WebPDecoder::new(Cursor::new(bytes)).map_err(|_| StudioError::AnimatedCropping)?;
    let loops = match decoder.loop_count() {
        LoopCount::Infinite => 0,
        LoopCount::Finite(n) => n.get().min(u16::MAX.into()) as u16,
    };
    let mut out = Vec::new();
    for frame in decoder.into_frames() {
        let frame = frame.map_err(|_| StudioError::AnimatedCropping)?;
        let (ms, scale) = frame.delay().numer_denom_ms();
        let cropped = crop_transformed_frame(frame.buffer(), transform);
        push_frame(&mut out, &cropped, ms / scale, loops)?;
        if out.len() > MAX_EMOJI_BYTES {
            return Err(StudioError::TooBig);
        }
    }
    if out.is_empty() {
        return Err(StudioError::AnimatedCropping);
    }
    Ok(out)
}

fn uint24(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes()[..3]);
}

fn push_frame(
    out: &mut Vec<u8>,
    image: &RgbaImage,
    duration: u32,
    loops: u16,
) -> Result<(), StudioError> {
    let (w, h) = image.dimensions();
    let mut encoded = Vec::new();
    WebPEncoder::new_lossless(&mut encoded)
        .write_image(image.as_raw(), w, h, ExtendedColorType::Rgba8)
        .map_err(|_| StudioError::AnimatedCropping)?;
    if !encoded
        .get(12..)
        .is_some_and(|data| data.starts_with(b"VP8L"))
    {
        return Err(StudioError::AnimatedCropping);
    }
    // Strip only the outer RIFF header. The encoder includes the chunk's
    // size and any padding needed to end on a two-byte boundary.
    let data = &encoded[12..];
    if out.is_empty() {
        out.extend_from_slice(b"RIFF\0\0\0\0WEBPVP8X");
        out.extend_from_slice(&10u32.to_le_bytes());
        out.extend_from_slice(&[0x12, 0, 0, 0]); // Alpha and animation
        uint24(out, w - 1);
        uint24(out, h - 1);
        out.extend_from_slice(b"ANIM");
        out.extend_from_slice(&6u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]); // Transparent background
        out.extend_from_slice(&loops.to_le_bytes());
    }
    out.extend_from_slice(b"ANMF");
    out.extend_from_slice(&(data.len() as u32 + 16).to_le_bytes());
    out.extend_from_slice(&[0; 6]); // Origin
    uint24(out, w - 1);
    uint24(out, h - 1);
    uint24(out, duration);
    out.push(2); // Replace the entire previous frame, including transparent pixels.
    out.extend_from_slice(data);
    let size = out.len() as u32 - 8;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_webp_crop_keeps_movement_transparency_and_timing() {
        let mut bytes = Vec::new();
        for (row, delay) in [(0, 80), (1, 140)] {
            let mut frame = RgbaImage::new(8, 8);
            frame.put_pixel(0, row, image::Rgba([255, 0, 0, 255]));
            push_frame(&mut bytes, &frame, delay, 3).unwrap();
        }
        let mut transform = Transform::new(8., 8., true);
        transform.toggle_flip();
        let cropped = crop(&bytes, &transform).unwrap();
        let decoder = WebPDecoder::new(Cursor::new(cropped)).unwrap();
        assert!(matches!(decoder.loop_count(),LoopCount::Finite(n) if n.get() == 3));
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay().numer_denom_ms(), (80, 1));
        assert_eq!(frames[1].delay().numer_denom_ms(), (140, 1));
        assert_eq!(frames[0].buffer().get_pixel(7, 0).0, [255, 0, 0, 255]);
        assert_eq!(frames[1].buffer().get_pixel(7, 0).0[3], 0);
        assert_eq!(frames[1].buffer().get_pixel(7, 1).0, [255, 0, 0, 255]);
    }
}
