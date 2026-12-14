//! What the clip editor shows of a clip file: its video as access units a decoder takes, and a decoded picture cut
//! down to the size it is drawn at. Playback decodes a clip's whole length, so the colour conversion works on the
//! few pixels that are kept (nearest samples, BT.601 limited range as `dc_media::Picture::to_rgba`) instead of the
//! full picture.
use crate::mp4::{ClipFile, VIDEO_TIMESCALE};
use dc_media::{Layout, Picture};

/// One video sample as the decoder is fed it.
pub struct Unit {
    /// Annex B; the keyframes carry the sequence and picture parameter sets in front.
    pub data: Vec<u8>,
    pub start_ms: u64,
    pub sync: bool,
}

/// The clip's video as access units with their start times, and its length in milliseconds.
pub fn units(file: &ClipFile) -> (Vec<Unit>, u64) {
    let mut out = Vec::with_capacity(file.video.samples.len());
    let mut ticks = 0u64;
    for sample in &file.video.samples {
        out.push(Unit {
            data: annex_b(&file.video.sps, &file.video.pps, sample.sync, &sample.data),
            start_ms: ticks * 1000 / u64::from(VIDEO_TIMESCALE),
            sync: sample.sync,
        });
        ticks += u64::from(sample.duration);
    }
    (out, ticks * 1000 / u64::from(VIDEO_TIMESCALE))
}

/// One sample's length-prefixed NAL units as an Annex B access unit, a keyframe with the SPS and PPS in front. A NAL
/// unit running past the sample's end ends it.
pub fn annex_b(sps: &[u8], pps: &[u8], sync: bool, sample: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(sample.len() + 64);
    if sync {
        for nal in [sps, pps] {
            data.extend_from_slice(&[0, 0, 0, 1]);
            data.extend_from_slice(nal);
        }
    }
    let mut rest = sample;
    while rest.len() >= 4 {
        let length = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let Some(nal) = rest.get(4..4 + length) else {
            break;
        };
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(nal);
        rest = &rest[4 + length..];
    }
    data
}

/// The index of the keyframe a picture at `at_ms` is decoded from: the last one starting at or before it.
pub fn keyframe_for(units: &[Unit], at_ms: u64) -> usize {
    units
        .iter()
        .rposition(|unit| unit.sync && unit.start_ms <= at_ms)
        .or_else(|| units.iter().position(|unit| unit.sync))
        .unwrap_or(0)
}

/// The index of the last unit starting at or before `at_ms`.
pub fn unit_at(units: &[Unit], at_ms: u64) -> usize {
    units
        .iter()
        .rposition(|unit| unit.start_ms <= at_ms)
        .unwrap_or(0)
}

fn clamp8(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

#[inline]
fn write_yuv_pixel<const SWAP_RB: bool>(out: &mut [u8], luma: i32, cb: i32, cr: i32) {
    // BT.601 limited range in 8.8 fixed point.
    let c = (luma - 16) * 298;
    let d = cb - 128;
    let e = cr - 128;
    let r = clamp8((c + 409 * e + 128) >> 8);
    let g = clamp8((c - 100 * d - 208 * e + 128) >> 8);
    let b = clamp8((c + 516 * d + 128) >> 8);
    if SWAP_RB {
        out[0] = b;
        out[1] = g;
        out[2] = r;
    } else {
        out[0] = r;
        out[1] = g;
        out[2] = b;
    }
    out[3] = 255;
}

fn scaled_nearest<const SWAP_RB: bool>(
    picture: &Picture,
    max_width: u32,
    max_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    if picture.width == 0 || picture.height == 0 {
        return None;
    }
    let expected = picture.layout.len(picture.width, picture.height)?;
    let data = picture.materialize()?;
    if data.len() != expected {
        return None;
    }
    let scale = (f64::from(max_width) / f64::from(picture.width))
        .min(f64::from(max_height) / f64::from(picture.height))
        .min(1.0);
    let out_width = ((f64::from(picture.width) * scale) as u32).max(1) as usize;
    let out_height = ((f64::from(picture.height) * scale) as u32).max(1) as usize;
    let (width, height) = (picture.width as usize, picture.height as usize);
    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    let plane = width * height;
    let mut out = vec![0u8; out_width * out_height * 4];
    let columns: Vec<usize> = (0..out_width)
        .map(|x| ((x * width) / out_width).min(width - 1))
        .collect();
    match picture.layout {
        Layout::Rgba => {
            for y in 0..out_height {
                let source_y = ((y * height) / out_height).min(height - 1);
                let src_row = source_y * width;
                let dst_row = &mut out[y * out_width * 4..(y + 1) * out_width * 4];
                for (x, &source_x) in columns.iter().enumerate() {
                    let from = (src_row + source_x) * 4;
                    let dst = &mut dst_row[x * 4..x * 4 + 4];
                    if SWAP_RB {
                        dst[0] = data[from + 2];
                        dst[1] = data[from + 1];
                        dst[2] = data[from];
                        dst[3] = data[from + 3];
                    } else {
                        dst.copy_from_slice(&data[from..from + 4]);
                    }
                }
            }
        }
        Layout::Nv12 => {
            for y in 0..out_height {
                let source_y = ((y * height) / out_height).min(height - 1);
                let y_row = &data[source_y * width..source_y * width + width];
                let uv_start = plane + (source_y >> 1) * chroma_width * 2;
                let uv_row = &data[uv_start..uv_start + chroma_width * 2];
                let dst_row = &mut out[y * out_width * 4..(y + 1) * out_width * 4];
                for (x, &source_x) in columns.iter().enumerate() {
                    let luma = i32::from(y_row[source_x]);
                    let pair = (source_x >> 1) * 2;
                    write_yuv_pixel::<SWAP_RB>(
                        &mut dst_row[x * 4..x * 4 + 4],
                        luma,
                        i32::from(uv_row[pair]),
                        i32::from(uv_row[pair + 1]),
                    );
                }
            }
        }
        Layout::I420 => {
            let v_plane = plane + chroma_width * chroma_height;
            for y in 0..out_height {
                let source_y = ((y * height) / out_height).min(height - 1);
                let y_row = &data[source_y * width..source_y * width + width];
                let cy = source_y >> 1;
                let u_row = &data[plane + cy * chroma_width..plane + (cy + 1) * chroma_width];
                let v_row = &data[v_plane + cy * chroma_width..v_plane + (cy + 1) * chroma_width];
                let dst_row = &mut out[y * out_width * 4..(y + 1) * out_width * 4];
                for (x, &source_x) in columns.iter().enumerate() {
                    let cx = source_x >> 1;
                    write_yuv_pixel::<SWAP_RB>(
                        &mut dst_row[x * 4..x * 4 + 4],
                        i32::from(y_row[source_x]),
                        i32::from(u_row[cx]),
                        i32::from(v_row[cx]),
                    );
                }
            }
        }
    }
    Some((out_width as u32, out_height as u32, out))
}

/// `(width, height, RGBA)` of `picture` scaled down (never up) to fit `max_width` x `max_height`. `None` for a
/// malformed picture.
pub fn scaled_rgba(
    picture: &Picture,
    max_width: u32,
    max_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    scaled_nearest::<false>(picture, max_width, max_height)
}

/// Like [`scaled_rgba`], emitting BGRA directly for the renderer without a second swap pass.
pub fn scaled_bgra(
    picture: &Picture,
    max_width: u32,
    max_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    scaled_nearest::<true>(picture, max_width, max_height)
}

fn scaled_area<const SWAP_RB: bool>(
    picture: &Picture,
    max_width: u32,
    max_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    if picture.layout == Layout::Rgba {
        return scaled_nearest::<SWAP_RB>(picture, max_width, max_height);
    }
    if picture.width == 0 || picture.height == 0 {
        return None;
    }
    let expected = picture.layout.len(picture.width, picture.height)?;
    let data = picture.materialize()?;
    if data.len() != expected {
        return None;
    }
    let scale = (f64::from(max_width) / f64::from(picture.width))
        .min(f64::from(max_height) / f64::from(picture.height))
        .min(1.0);
    let out_width = ((f64::from(picture.width) * scale) as u32).max(1) as usize;
    let out_height = ((f64::from(picture.height) * scale) as u32).max(1) as usize;
    let (width, height) = (picture.width as usize, picture.height as usize);
    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    let plane = width * height;
    let edges = |count: usize, source: usize| -> Vec<(usize, usize)> {
        (0..count)
            .map(|index| {
                let from = index * source / count;
                let to = ((index + 1) * source / count).max(from + 1).min(source);
                (from, to)
            })
            .collect()
    };
    let columns = edges(out_width, width);
    let rows = edges(out_height, height);
    let mut out = vec![0u8; out_width * out_height * 4];
    let is_nv12 = picture.layout == Layout::Nv12;
    let v_plane = plane + chroma_width * chroma_height;
    for (y, &(y0, y1)) in rows.iter().enumerate() {
        let row_count = y1 - y0;
        let (cy0, cy1) = (y0 / 2, y1.div_ceil(2).min(chroma_height).max(y0 / 2 + 1));
        let chroma_rows = cy1 - cy0;
        let dst_row = &mut out[y * out_width * 4..(y + 1) * out_width * 4];
        if is_nv12 {
            for (x, &(x0, x1)) in columns.iter().enumerate() {
                let mut luma_sum = 0u32;
                for row in y0..y1 {
                    let start = row * width;
                    for &value in &data[start + x0..start + x1] {
                        luma_sum += u32::from(value);
                    }
                }
                let luma = (luma_sum / (row_count * (x1 - x0)) as u32) as i32;
                let (cx0, cx1) = (x0 / 2, x1.div_ceil(2).min(chroma_width).max(x0 / 2 + 1));
                let (mut cb_sum, mut cr_sum) = (0u32, 0u32);
                for cy in cy0..cy1 {
                    let base = plane + cy * chroma_width * 2;
                    for pair in data[base + cx0 * 2..base + cx1 * 2].as_chunks::<2>().0 {
                        cb_sum += u32::from(pair[0]);
                        cr_sum += u32::from(pair[1]);
                    }
                }
                let count = (chroma_rows * (cx1 - cx0)) as u32;
                write_yuv_pixel::<SWAP_RB>(
                    &mut dst_row[x * 4..x * 4 + 4],
                    luma,
                    (cb_sum / count) as i32,
                    (cr_sum / count) as i32,
                );
            }
        } else {
            for (x, &(x0, x1)) in columns.iter().enumerate() {
                let mut luma_sum = 0u32;
                for row in y0..y1 {
                    let start = row * width;
                    for &value in &data[start + x0..start + x1] {
                        luma_sum += u32::from(value);
                    }
                }
                let luma = (luma_sum / (row_count * (x1 - x0)) as u32) as i32;
                let (cx0, cx1) = (x0 / 2, x1.div_ceil(2).min(chroma_width).max(x0 / 2 + 1));
                let (mut cb_sum, mut cr_sum) = (0u32, 0u32);
                for cy in cy0..cy1 {
                    let u_base = plane + cy * chroma_width;
                    let v_base = v_plane + cy * chroma_width;
                    for &value in &data[u_base + cx0..u_base + cx1] {
                        cb_sum += u32::from(value);
                    }
                    for &value in &data[v_base + cx0..v_base + cx1] {
                        cr_sum += u32::from(value);
                    }
                }
                let count = (chroma_rows * (cx1 - cx0)) as u32;
                write_yuv_pixel::<SWAP_RB>(
                    &mut dst_row[x * 4..x * 4 + 4],
                    luma,
                    (cb_sum / count) as i32,
                    (cr_sum / count) as i32,
                );
            }
        }
    }
    Some((out_width as u32, out_height as u32, out))
}

/// Like [`scaled_rgba`], but every output pixel averages the source pixels it covers (area sampling), so a 1080p
/// picture shown at a third of its size keeps thin lines and text instead of dropping to nearest samples. Luma is
/// averaged over its box and each chroma plane over the matching box of the half-size plane; the colour conversion is
/// the same BT.601 limited range. RGBA sources fall back to [`scaled_rgba`].
pub fn scaled_rgba_area(
    picture: &Picture,
    max_width: u32,
    max_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    scaled_area::<false>(picture, max_width, max_height)
}

/// Like [`scaled_rgba_area`], emitting BGRA directly for the renderer without a second swap pass.
pub fn scaled_bgra_area(
    picture: &Picture,
    max_width: u32,
    max_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    scaled_area::<true>(picture, max_width, max_height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(layout: Layout, width: u32, height: u32, y: u8, cb: u8, cr: u8) -> Picture {
        let luma = (width * height) as usize;
        let chroma = (width.div_ceil(2) * height.div_ceil(2)) as usize;
        let mut data = vec![y; luma];
        match layout {
            Layout::Nv12 => data.extend((0..chroma).flat_map(|_| [cb, cr])),
            _ => {
                data.extend(vec![cb; chroma]);
                data.extend(vec![cr; chroma]);
            }
        }
        Picture::from_bytes(width, height, layout, data)
    }

    #[test]
    fn grey_stays_grey_and_black_and_white_are_the_limits() {
        // Limited range: luma 16 is black, 235 is white, chroma 128 is none.
        let black = scaled_rgba(&flat(Layout::I420, 8, 4, 16, 128, 128), 8, 4).unwrap();
        assert_eq!(&black.2[..4], &[0, 0, 0, 255]);
        let white = scaled_rgba(&flat(Layout::Nv12, 8, 4, 235, 128, 128), 8, 4).unwrap();
        assert_eq!(&white.2[..4], &[255, 255, 255, 255]);
    }

    #[test]
    fn it_agrees_with_the_full_conversion_within_rounding() {
        // A saturated red-ish picture: the fast path is within a few levels of `Picture::to_rgba`.
        let picture = flat(Layout::I420, 16, 8, 81, 90, 240);
        let full = picture.to_rgba().unwrap();
        let fast = scaled_rgba(&picture, 16, 8).unwrap().2;
        for (a, b) in full.chunks(4).zip(fast.chunks(4)) {
            for channel in 0..3 {
                assert!(a[channel].abs_diff(b[channel]) <= 3, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn a_big_picture_is_scaled_down_to_fit_and_a_small_one_is_kept() {
        let big = scaled_rgba(&flat(Layout::I420, 1920, 1080, 100, 128, 128), 960, 960).unwrap();
        assert_eq!((big.0, big.1), (960, 540));
        assert_eq!(big.2.len(), 960 * 540 * 4);
        let small = scaled_rgba(&flat(Layout::I420, 64, 36, 100, 128, 128), 960, 540).unwrap();
        assert_eq!((small.0, small.1), (64, 36));
    }

    #[test]
    fn area_sampling_averages_the_pixels_it_covers() {
        // Alternating black and white rows of luma: area sampling gives the mean, nearest sampling gives an extreme.
        let (width, height) = (8u32, 8u32);
        let mut raw = flat(Layout::I420, width, height, 16, 128, 128)
            .cpu_bytes()
            .unwrap()
            .to_vec();
        for row in 0..height as usize {
            let value = if row % 2 == 0 { 16 } else { 235 };
            for column in 0..width as usize {
                raw[row * width as usize + column] = value;
            }
        }
        let picture = Picture::from_bytes(width, height, Layout::I420, raw);
        let area = scaled_rgba_area(&picture, 4, 4).unwrap();
        assert_eq!((area.0, area.1), (4, 4));
        let mid = i32::from(area.2[0]);
        assert!((mid - 128).abs() <= 3, "{mid}");
        let nearest = scaled_rgba(&picture, 4, 4).unwrap();
        assert!(i32::from(nearest.2[0]) < 20 || i32::from(nearest.2[0]) > 230);
        // A flat picture stays flat and agrees with the nearest path; a bigger limit keeps the size.
        let flat_grey = flat(Layout::Nv12, 64, 36, 126, 128, 128);
        let a = scaled_rgba_area(&flat_grey, 64, 36).unwrap();
        let b = scaled_rgba(&flat_grey, 64, 36).unwrap();
        assert_eq!(a, b);
        assert!(
            scaled_rgba_area(&flat(Layout::I420, 1920, 1080, 100, 128, 128), 960, 540).is_some()
        );
    }

    #[test]
    fn a_malformed_picture_gives_nothing() {
        let mut raw = flat(Layout::I420, 8, 4, 16, 128, 128)
            .cpu_bytes()
            .unwrap()
            .to_vec();
        raw.pop();
        let picture = Picture::from_bytes(8, 4, Layout::I420, raw);
        assert!(scaled_rgba(&picture, 8, 4).is_none());
    }

    #[test]
    fn keyframes_and_positions_are_found_by_time() {
        let unit = |start_ms, sync| Unit {
            data: Vec::new(),
            start_ms,
            sync,
        };
        let all = vec![
            unit(0, true),
            unit(100, false),
            unit(200, true),
            unit(300, false),
        ];
        assert_eq!(keyframe_for(&all, 0), 0);
        assert_eq!(keyframe_for(&all, 199), 0);
        assert_eq!(keyframe_for(&all, 250), 2);
        assert_eq!(unit_at(&all, 250), 2);
        assert_eq!(unit_at(&all, 99), 0);
        assert_eq!(unit_at(&all, 10_000), 3);
    }

    #[test]
    fn bgra_variants_swap_red_and_blue_channels_identically() {
        for layout in [Layout::I420, Layout::Nv12] {
            let picture = flat(layout, 16, 8, 81, 90, 240);
            let (w1, h1, rgba) = scaled_rgba(&picture, 8, 4).unwrap();
            let (w2, h2, bgra) = scaled_bgra(&picture, 8, 4).unwrap();
            assert_eq!((w1, h1), (w2, h2));
            for (r, b) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(bgra.as_chunks::<4>().0.iter())
            {
                assert_eq!([r[2], r[1], r[0], r[3]], *b);
            }
            let (wa, ha, rgba_area) = scaled_rgba_area(&picture, 8, 4).unwrap();
            let (wb, hb, bgra_area) = scaled_bgra_area(&picture, 8, 4).unwrap();
            assert_eq!((wa, ha), (wb, hb));
            for (r, b) in rgba_area
                .as_chunks::<4>()
                .0
                .iter()
                .zip(bgra_area.as_chunks::<4>().0.iter())
            {
                assert_eq!([r[2], r[1], r[0], r[3]], *b);
            }
        }
        let rgba_pic = Picture::from_bytes(2, 2, Layout::Rgba, [10, 20, 30, 200].repeat(4));
        let bgra = scaled_bgra(&rgba_pic, 2, 2).unwrap().2;
        assert_eq!(&bgra[..4], &[30, 20, 10, 200]);
    }
}
