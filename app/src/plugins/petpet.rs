//! PetPet (`src/plugins/petpet/index.ts`, GPL-3.0-or-later):
//! pure 10-frame squish animation compositor emitting animated `petpet.gif` files via `image`.

use image::codecs::gif::{GifEncoder, Repeat};
use image::imageops::FilterType;
use image::{Delay, DynamicImage, Frame, Rgba, RgbaImage};
use std::io::Cursor;

pub(crate) const FRAMES: usize = 10;
pub(crate) const DEFAULT_DELAY_MS: u16 = 20;
pub(crate) const MIN_DELAY_MS: u16 = 20;
pub(crate) const DEFAULT_RESOLUTION: u32 = 128;
pub(crate) const MAX_RESOLUTION: u32 = 512;

pub(crate) fn frame_url(index: usize) -> String {
    format!("https://raw.githubusercontent.com/VenPlugs/petpet/main/frames/pet{index}.gif")
}

/// Decodes `base_bytes`, squishes it across 10 keyframes matching upstream `petpet`, composites either
/// the fetched hand overlays (`pet0..9`) or a clean fallback hand silhouette, and encodes an animated GIF.
pub(crate) fn compose_gif(
    base_bytes: &[u8],
    hand_overlays: &[Option<Vec<u8>>],
    delay_ms: u16,
    resolution: u32,
) -> Result<Vec<u8>, String> {
    let base = image::load_from_memory(base_bytes)
        .map_err(|e| format!("Failed to decode input image: {e}"))?;
    let res = resolution.clamp(32, MAX_RESOLUTION);
    let frame_delay = Delay::from_numer_denom_ms(u32::from(delay_ms.max(MIN_DELAY_MS)), 1);

    let decoded_hands: Vec<Option<RgbaImage>> = (0..FRAMES)
        .map(|i| {
            hand_overlays
                .get(i)
                .and_then(|opt| opt.as_deref())
                .and_then(|bytes| image::load_from_memory(bytes).ok())
                .map(|img| img.resize_exact(res, res, FilterType::Triangle).to_rgba8())
        })
        .collect();

    let mut gif_bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new_with_speed(&mut gif_bytes, 10);
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|e| format!("Failed to set GIF repeat: {e}"))?;

        for (i, overlay) in decoded_hands.iter().enumerate() {
            let canvas = render_frame(&base, overlay.as_ref(), i, res);
            let frame = Frame::from_parts(canvas, 0, 0, frame_delay);
            encoder
                .encode_frame(frame)
                .map_err(|e| format!("Failed to encode GIF frame {i}: {e}"))?;
        }
    }
    Ok(gif_bytes)
}

fn render_frame(
    base: &DynamicImage,
    hand_overlay: Option<&RgbaImage>,
    i: usize,
    res: u32,
) -> RgbaImage {
    // Matches upstream squish geometry in `petpet/index.ts`.
    let j = if i < FRAMES / 2 {
        i as f32
    } else {
        (FRAMES - i) as f32
    };
    let width = 0.8 + j * 0.02;
    let height = 0.8 - j * 0.05;
    let offset_x = (1.0 - width) * 0.5 + 0.1;
    let offset_y = 1.0 - height - 0.08;

    let target_w = ((res as f32 * width).round() as u32).max(1);
    let target_h = ((res as f32 * height).round() as u32).max(1);
    let x0 = (res as f32 * offset_x).round() as i64;
    let y0 = (res as f32 * offset_y).round() as i64;

    let resized = base
        .resize_exact(target_w, target_h, FilterType::Triangle)
        .to_rgba8();
    let mut canvas = RgbaImage::new(res, res);
    image::imageops::overlay(&mut canvas, &resized, x0, y0);

    if let Some(hand) = hand_overlay {
        image::imageops::overlay(&mut canvas, hand, 0, 0);
    } else {
        draw_fallback_hand(&mut canvas, i, res);
    }
    canvas
}

fn draw_fallback_hand(canvas: &mut RgbaImage, frame_idx: usize, res: u32) {
    let phase = (frame_idx as f32 / FRAMES as f32) * std::f32::consts::TAU;
    let cx = res as f32 * (0.48 + 0.05 * phase.cos());
    let cy = res as f32 * (0.20 + 0.06 * phase.sin());
    let rx = res as f32 * 0.24;
    let ry = res as f32 * 0.13;
    let fill = Rgba([255, 224, 189, 255]);
    let edge = Rgba([40, 28, 20, 255]);

    for y in 0..res {
        for x in 0..res {
            let dx = (x as f32 - cx) / rx;
            let dy = (y as f32 - cy) / ry;
            let d = dx * dx + dy * dy;
            if d <= 1.0 {
                let px = if d >= 0.72 { edge } else { fill };
                canvas.put_pixel(x, y, px);
            }
        }
    }
}

#[allow(dead_code)]
fn _is_gif_header(bytes: &[u8]) -> bool {
    Cursor::new(bytes).into_inner().starts_with(b"GIF8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifDecoder;
    use image::{AnimationDecoder as _, ImageFormat};

    #[test]
    fn encodes_valid_ten_frame_animated_gif() {
        let src =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, Rgba([90, 120, 240, 255])));
        let mut png = Vec::new();
        src.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();

        let gif = compose_gif(&png, &[], DEFAULT_DELAY_MS, 64).unwrap();
        assert!(gif.starts_with(b"GIF8"));
        let dec = GifDecoder::new(Cursor::new(gif)).unwrap();
        let frames: Vec<_> = dec.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), FRAMES);
        assert_eq!(frames[0].buffer().dimensions(), (64, 64));
    }
}
