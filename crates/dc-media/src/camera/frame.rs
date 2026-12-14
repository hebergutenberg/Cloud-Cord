//! Camera frame decoding, colour conversion and aspect-preserving scaling to RGBA.
//!
//! Shared by both the Media Foundation and DirectShow backends so any camera format (NV12, I420, YUY2, RGB32, RGB24
//! and MJPEG) at any valid size (including 4K, portrait and odd dimensions) converts safely to the pipeline's target
//! RGBA frame size without unsafe code.

use super::format::{MAX_DIMENSION, MAX_PIXELS, PixelFormat, valid_dimensions};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// Hard upper bound on a single captured sample buffer (8K RGB32 plus row padding headroom).
pub(crate) const MAX_SAMPLE_BYTES: usize = MAX_PIXELS * 4 + 4096 * 64;

/// Maximum row padding beyond the packed pixel row accepted on any uncompressed buffer.
pub(crate) const MAX_ROW_PADDING: usize = 16 * 1024;

/// Negotiated format of captured samples coming from a Windows camera backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CaptureFormat {
    pub pixel: PixelFormat,
    pub width: usize,
    pub height: usize,
    /// Row stride in bytes (negative for bottom-up RGB; 0 means tightly packed default stride or compressed MJPEG).
    pub stride: i32,
}

impl CaptureFormat {
    /// Tightly packed row width in bytes for uncompressed formats.
    pub(crate) fn packed_row_bytes(self) -> Option<usize> {
        match self.pixel {
            PixelFormat::Rgb32 => self.width.checked_mul(4),
            PixelFormat::Rgb24 => self
                .width
                .checked_mul(3)
                .map(|bytes| bytes.next_multiple_of(4)),
            PixelFormat::Nv12 | PixelFormat::I420 => Some(self.width),
            PixelFormat::Yuy2 => self.width.checked_mul(2),
            PixelFormat::Mjpeg | PixelFormat::Other => None,
        }
    }

    /// Minimum valid byte width of one row for uncompressed formats.
    pub(crate) fn min_row_bytes(self) -> Option<usize> {
        match self.pixel {
            PixelFormat::Rgb32 => self.width.checked_mul(4),
            PixelFormat::Rgb24 => self.width.checked_mul(3),
            PixelFormat::Nv12 | PixelFormat::I420 => Some(self.width),
            PixelFormat::Yuy2 => self.width.checked_mul(2),
            PixelFormat::Mjpeg | PixelFormat::Other => None,
        }
    }

    /// Effective signed stride in bytes for uncompressed formats.
    pub(crate) fn effective_stride(self) -> Option<i32> {
        if self.stride != 0 {
            return Some(self.stride);
        }
        let packed = self.packed_row_bytes()?;
        i32::try_from(packed).ok()
    }

    /// Minimum byte length of one complete uncompressed frame, or `None` for variable-length MJPEG.
    pub(crate) fn expected_bytes(self) -> Option<usize> {
        if !valid_dimensions(self.width, self.height) {
            return None;
        }
        let pitch = self.effective_stride()?.unsigned_abs() as usize;
        match self.pixel {
            PixelFormat::Rgb32 | PixelFormat::Rgb24 | PixelFormat::Yuy2 => {
                pitch.checked_mul(self.height)
            }
            PixelFormat::Nv12 => {
                let total_rows = self.height.checked_add(self.height.div_ceil(2))?;
                pitch.checked_mul(total_rows)
            }
            PixelFormat::I420 => {
                let y_bytes = pitch.checked_mul(self.height)?;
                let uv_pitch = pitch.div_ceil(2);
                let uv_bytes = uv_pitch
                    .checked_mul(self.height.div_ceil(2))?
                    .checked_mul(2)?;
                y_bytes.checked_add(uv_bytes)
            }
            PixelFormat::Mjpeg | PixelFormat::Other => None,
        }
    }

    /// Upper bound on sample buffer capacity accepted from the capture driver.
    pub(crate) fn max_sample_bytes(self) -> usize {
        let estimated = match self.pixel {
            PixelFormat::Mjpeg => self
                .width
                .saturating_mul(self.height)
                .saturating_mul(2)
                .max(512 * 1024),
            _ => self
                .expected_bytes()
                .unwrap_or_else(|| self.width.saturating_mul(self.height).saturating_mul(4))
                .saturating_add(4 * 1024 * 1024),
        };
        estimated.min(MAX_SAMPLE_BYTES)
    }
}

/// Converts and aspect-preserving scales one captured frame into a tightly packed `out_w x out_h` RGBA buffer.
///
/// `first` is the byte offset of the top row inside `bytes` (non-zero for bottom-up RGB or offset 2D surfaces).
pub(crate) fn convert_to_rgba(
    bytes: &[u8],
    first: usize,
    format: CaptureFormat,
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    if !valid_dimensions(out_w, out_h) {
        return Err("Camera output dimensions are out of bounds");
    }
    if !valid_dimensions(format.width, format.height) {
        return Err("Camera frame dimensions are out of bounds");
    }
    if bytes.is_empty() || bytes.len() > MAX_SAMPLE_BYTES {
        return Err("Camera sample buffer is empty or exceeds the byte budget");
    }
    match format.pixel {
        PixelFormat::Rgb32 => convert_rgb32(bytes, first, format, out_w, out_h),
        PixelFormat::Rgb24 => convert_rgb24(bytes, first, format, out_w, out_h),
        PixelFormat::Nv12 => convert_nv12(bytes, first, format, out_w, out_h),
        PixelFormat::Yuy2 => convert_yuy2(bytes, first, format, out_w, out_h),
        PixelFormat::I420 => convert_i420(bytes, first, format, out_w, out_h),
        PixelFormat::Mjpeg => convert_mjpeg(bytes, out_w, out_h),
        PixelFormat::Other => Err("Camera pixel format is not supported"),
    }
}

fn validate_strided_plane(
    bytes: &[u8],
    first: usize,
    stride: i32,
    row_bytes: usize,
    rows: usize,
) -> std::result::Result<(), &'static str> {
    if stride == i32::MIN {
        return Err("Camera row stride overflows");
    }
    let pitch = stride.unsigned_abs() as usize;
    if pitch < row_bytes || pitch > row_bytes.saturating_add(MAX_ROW_PADDING) {
        return Err("Camera row stride is outside the bounded row size");
    }
    let last = first
        .checked_add_signed(stride as isize * (rows - 1) as isize)
        .ok_or("Camera row offset overflows")?;
    if first
        .max(last)
        .checked_add(row_bytes)
        .is_none_or(|end| end > bytes.len())
    {
        return Err("Camera frame does not fit its sample buffer");
    }
    Ok(())
}

/// Aspect-preserving scaling of a `src_w x src_h` source into `out_w x out_h` RGBA, letterboxing or pillarboxing with
/// opaque black where aspect ratios differ.
fn letterbox_rgba(
    src_w: usize,
    src_h: usize,
    out_w: usize,
    out_h: usize,
    mut pixel: impl FnMut(usize, usize) -> [u8; 3],
) -> Vec<u8> {
    let mut rgba = vec![0u8; out_w * out_h * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[3] = 255;
    }
    let (draw_w, draw_h) = if src_w.saturating_mul(out_h) > src_h.saturating_mul(out_w) {
        (out_w, (src_h.saturating_mul(out_w) / src_w).max(1))
    } else {
        ((src_w.saturating_mul(out_h) / src_h).max(1), out_h)
    };
    let left = (out_w - draw_w) / 2;
    let top = (out_h - draw_h) / 2;
    let x_map: Vec<usize> = (0..draw_w).map(|x| x * src_w / draw_w).collect();
    for y in 0..draw_h {
        let sy = y * src_h / draw_h;
        let row_base = ((top + y) * out_w + left) * 4;
        let dest_row = &mut rgba[row_base..row_base + draw_w * 4];
        for (&sx, dest) in x_map.iter().zip(dest_row.chunks_exact_mut(4)) {
            let rgb = pixel(sx, sy);
            dest[0] = rgb[0];
            dest[1] = rgb[1];
            dest[2] = rgb[2];
        }
    }
    rgba
}

fn convert_rgb32(
    bytes: &[u8],
    first: usize,
    format: CaptureFormat,
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    let stride = format
        .effective_stride()
        .ok_or("Camera RGB32 stride overflows")?;
    let row_bytes = format
        .min_row_bytes()
        .ok_or("Camera RGB32 row size overflows")?;
    validate_strided_plane(bytes, first, stride, row_bytes, format.height)?;
    if format.width == out_w && format.height == out_h {
        let mut rgba = vec![0u8; out_w * out_h * 4];
        for (y, dest_row) in rgba.chunks_exact_mut(out_w * 4).enumerate() {
            let start = first
                .checked_add_signed(stride as isize * y as isize)
                .ok_or("Camera row offset overflows")?;
            for (src, dest) in bytes[start..start + out_w * 4]
                .chunks_exact(4)
                .zip(dest_row.chunks_exact_mut(4))
            {
                dest.copy_from_slice(&[src[2], src[1], src[0], 255]);
            }
        }
        return Ok(rgba);
    }
    let stride_isize = stride as isize;
    Ok(letterbox_rgba(
        format.width,
        format.height,
        out_w,
        out_h,
        |sx, sy| {
            let row = (first as isize + stride_isize * sy as isize) as usize;
            let at = row + sx * 4;
            [bytes[at + 2], bytes[at + 1], bytes[at]]
        },
    ))
}

fn convert_rgb24(
    bytes: &[u8],
    first: usize,
    format: CaptureFormat,
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    let stride = format
        .effective_stride()
        .ok_or("Camera RGB24 stride overflows")?;
    let row_bytes = format
        .min_row_bytes()
        .ok_or("Camera RGB24 row size overflows")?;
    validate_strided_plane(bytes, first, stride, row_bytes, format.height)?;
    let stride_isize = stride as isize;
    Ok(letterbox_rgba(
        format.width,
        format.height,
        out_w,
        out_h,
        |sx, sy| {
            let row = (first as isize + stride_isize * sy as isize) as usize;
            let at = row + sx * 3;
            [bytes[at + 2], bytes[at + 1], bytes[at]]
        },
    ))
}

/// Limited-range YCbCr to RGB: BT.709 for HD frames (`height >= 720`), BT.601 below.
#[inline]
pub(crate) fn yuv_rgb(y: u8, u: u8, v: u8, hd: bool) -> [u8; 3] {
    let c = (i32::from(y) - 16) * 1192;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    let (r, g, b) = if hd {
        (
            (c + 1836 * e + 512) >> 10,
            (c - 218 * d - 546 * e + 512) >> 10,
            (c + 2163 * d + 512) >> 10,
        )
    } else {
        (
            (c + 1634 * e + 512) >> 10,
            (c - 401 * d - 833 * e + 512) >> 10,
            (c + 2065 * d + 512) >> 10,
        )
    };
    [
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    ]
}

fn convert_nv12(
    bytes: &[u8],
    first: usize,
    format: CaptureFormat,
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    let stride = format
        .effective_stride()
        .ok_or("Camera NV12 stride overflows")?;
    if stride <= 0 {
        return Err("Camera NV12 stride must be positive");
    }
    let pitch = stride as usize;
    let (w, h) = (format.width, format.height);
    if pitch < w || pitch > w.saturating_add(MAX_ROW_PADDING) {
        return Err("Camera NV12 stride is outside the bounded row size");
    }
    let uv_rows = h.div_ceil(2);
    let y_bytes = pitch
        .checked_mul(h)
        .ok_or("Camera NV12 plane size overflows")?;
    let uv_base = first
        .checked_add(y_bytes)
        .ok_or("Camera NV12 chroma offset overflows")?;
    let uv_row_bytes = w.next_multiple_of(2).min(pitch);
    let uv_needed = pitch
        .checked_mul(uv_rows - 1)
        .and_then(|lead| lead.checked_add(uv_row_bytes))
        .and_then(|tail| uv_base.checked_add(tail))
        .ok_or("Camera NV12 chroma size overflows")?;
    if uv_needed > bytes.len() {
        return Err("Camera NV12 frame does not fit its sample buffer");
    }
    let hd = h >= 720;
    let max_uv_pair = uv_row_bytes.saturating_sub(2);
    Ok(letterbox_rgba(w, h, out_w, out_h, |sx, sy| {
        let y = bytes[first + sy * pitch + sx];
        if uv_row_bytes < 2 {
            return yuv_rgb(y, 128, 128, hd);
        }
        let uv_at = uv_base + (sy / 2) * pitch + (sx & !1).min(max_uv_pair);
        yuv_rgb(y, bytes[uv_at], bytes[uv_at + 1], hd)
    }))
}

fn convert_i420(
    bytes: &[u8],
    first: usize,
    format: CaptureFormat,
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    let stride = format
        .effective_stride()
        .ok_or("Camera I420 stride overflows")?;
    if stride <= 0 {
        return Err("Camera I420 stride must be positive");
    }
    let pitch = stride as usize;
    let (w, h) = (format.width, format.height);
    if pitch < w || pitch > w.saturating_add(MAX_ROW_PADDING) {
        return Err("Camera I420 stride is outside the bounded row size");
    }
    let uv_pitch = pitch.div_ceil(2);
    let uv_w = w.div_ceil(2);
    let uv_rows = h.div_ceil(2);
    let y_bytes = pitch
        .checked_mul(h)
        .ok_or("Camera I420 luma plane overflows")?;
    let u_plane = uv_pitch
        .checked_mul(uv_rows)
        .ok_or("Camera I420 chroma plane overflows")?;
    let u_base = first
        .checked_add(y_bytes)
        .ok_or("Camera I420 U offset overflows")?;
    let v_base = u_base
        .checked_add(u_plane)
        .ok_or("Camera I420 V offset overflows")?;
    let v_needed = uv_pitch
        .checked_mul(uv_rows - 1)
        .and_then(|lead| lead.checked_add(uv_w))
        .and_then(|tail| v_base.checked_add(tail))
        .ok_or("Camera I420 V size overflows")?;
    if v_needed > bytes.len() {
        return Err("Camera I420 frame does not fit its sample buffer");
    }
    let hd = h >= 720;
    Ok(letterbox_rgba(w, h, out_w, out_h, |sx, sy| {
        let y = bytes[first + sy * pitch + sx];
        let uv_idx = (sy / 2) * uv_pitch + (sx / 2);
        yuv_rgb(y, bytes[u_base + uv_idx], bytes[v_base + uv_idx], hd)
    }))
}

fn convert_yuy2(
    bytes: &[u8],
    first: usize,
    format: CaptureFormat,
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    let stride = format
        .effective_stride()
        .ok_or("Camera YUY2 stride overflows")?;
    if stride <= 0 {
        return Err("Camera YUY2 stride must be positive");
    }
    let pitch = stride as usize;
    let (w, h) = (format.width, format.height);
    let min_row = w.checked_mul(2).ok_or("Camera YUY2 row size overflows")?;
    if pitch < min_row || pitch > min_row.saturating_add(MAX_ROW_PADDING) {
        return Err("Camera YUY2 stride is outside the bounded row size");
    }
    let needed = pitch
        .checked_mul(h - 1)
        .and_then(|lead| lead.checked_add(min_row))
        .and_then(|tail| first.checked_add(tail))
        .ok_or("Camera YUY2 frame size overflows")?;
    if needed > bytes.len() {
        return Err("Camera YUY2 frame does not fit its sample buffer");
    }
    let hd = h >= 720;
    let max_quad = min_row.saturating_sub(4);
    Ok(letterbox_rgba(w, h, out_w, out_h, |sx, sy| {
        let row = first + sy * pitch;
        let y = bytes[row + sx * 2];
        if min_row < 4 {
            return yuv_rgb(y, 128, 128, hd);
        }
        let quad = row + ((sx & !1) * 2).min(max_quad);
        yuv_rgb(y, bytes[quad + 1], bytes[quad + 3], hd)
    }))
}

/// Minimal `APP0` segment carrying `"AVI1\0"` so `zune-jpeg` installs the standard OpenDML MJPEG Huffman tables when a
/// UVC webcam emits MJPEG frames without an explicit `DHT` segment.
const AVI1_APP0: [u8; 10] = [0xFF, 0xE0, 0x00, 0x08, b'A', b'V', b'I', b'1', 0x00, 0x00];

fn decode_jpeg_rgba(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(MAX_DIMENSION)
        .set_max_height(MAX_DIMENSION);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let decoded = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (w, h) = (usize::from(info.width), usize::from(info.height));
    if !valid_dimensions(w, h) || decoded.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    Some((w, h, decoded))
}

fn convert_mjpeg(
    bytes: &[u8],
    out_w: usize,
    out_h: usize,
) -> std::result::Result<Vec<u8>, &'static str> {
    let decoded = decode_jpeg_rgba(bytes).or_else(|| {
        // UVC webcams frequently omit both the DHT segment and the AVI1 APP0 header; retry with AVI1 so the decoder
        // fills the standard Annex K Huffman tables.
        if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
            return None;
        }
        let mut patched = Vec::with_capacity(bytes.len() + AVI1_APP0.len());
        patched.extend_from_slice(&bytes[..2]);
        patched.extend_from_slice(&AVI1_APP0);
        patched.extend_from_slice(&bytes[2..]);
        decode_jpeg_rgba(&patched)
    });
    let (w, h, mut rgba) = decoded.ok_or("Camera MJPEG frame could not be decoded")?;
    if w == out_w && h == out_h {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        return Ok(rgba);
    }
    Ok(letterbox_rgba(w, h, out_w, out_h, |sx, sy| {
        let at = (sy * w + sx) * 4;
        [rgba[at], rgba[at + 1], rgba[at + 2]]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_k_nv12_scales_cleanly_to_720p() {
        let format = CaptureFormat {
            pixel: PixelFormat::Nv12,
            width: 3840,
            height: 2160,
            stride: 3840,
        };
        let mut frame = vec![16u8; format.expected_bytes().unwrap()];
        // Top half white, bottom half black.
        frame[..3840 * 1080].fill(235);
        frame[3840 * 2160..].fill(128);
        let rgba = convert_to_rgba(&frame, 0, format, 1280, 720).unwrap();
        assert_eq!(rgba.len(), 1280 * 720 * 4);
        assert_eq!(&rgba[..4], &[255, 255, 255, 255]);
        assert_eq!(&rgba[1280 * 359 * 4..][..4], &[255, 255, 255, 255]);
        assert_eq!(&rgba[1280 * 360 * 4..][..4], &[0, 0, 0, 255]);
        assert_eq!(&rgba[1280 * 719 * 4..][..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn nv12_yuy2_and_i420_1080p_produce_matching_720p_rgba() {
        assert_eq!(yuv_rgb(16, 128, 128, true), [0, 0, 0]);
        assert_eq!(yuv_rgb(235, 128, 128, true), [255, 255, 255]);
        let red = yuv_rgb(63, 102, 240, true);
        assert!(red[0] > 240 && red[1] < 16 && red[2] < 16, "{red:?}");

        let nv12 = CaptureFormat {
            pixel: PixelFormat::Nv12,
            width: 1920,
            height: 1080,
            stride: 1920,
        };
        let mut nv12_bytes = vec![16u8; nv12.expected_bytes().unwrap()];
        nv12_bytes[..1920 * 540].fill(235);
        nv12_bytes[1920 * 1080..].fill(128);
        let from_nv12 = convert_to_rgba(&nv12_bytes, 0, nv12, 1280, 720).unwrap();

        let yuy2 = CaptureFormat {
            pixel: PixelFormat::Yuy2,
            width: 1920,
            height: 1080,
            stride: 1920 * 2,
        };
        let mut yuy2_bytes = vec![0u8; yuy2.expected_bytes().unwrap()];
        for (row, line) in yuy2_bytes.chunks_exact_mut(1920 * 2).enumerate() {
            let luma = if row < 540 { 235 } else { 16 };
            for quad in line.chunks_exact_mut(4) {
                quad.copy_from_slice(&[luma, 128, luma, 128]);
            }
        }
        let from_yuy2 = convert_to_rgba(&yuy2_bytes, 0, yuy2, 1280, 720).unwrap();

        let i420 = CaptureFormat {
            pixel: PixelFormat::I420,
            width: 1920,
            height: 1080,
            stride: 1920,
        };
        let mut i420_bytes = vec![16u8; i420.expected_bytes().unwrap()];
        i420_bytes[..1920 * 540].fill(235);
        i420_bytes[1920 * 1080..].fill(128);
        let from_i420 = convert_to_rgba(&i420_bytes, 0, i420, 1280, 720).unwrap();

        assert_eq!(from_nv12, from_yuy2);
        assert_eq!(from_nv12, from_i420);
        // 16:9 -> 16:9 has no black bars.
        assert_eq!(&from_nv12[..4], &[255, 255, 255, 255]);
        assert_eq!(&from_nv12[1280 * 719 * 4..][..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn rgb32_and_rgb24_handle_padding_bottom_up_and_aspect_letterboxing() {
        let pitch = 1280 * 4 + 16;
        let mut bgrx = vec![0u8; pitch * 720];
        bgrx[..4].copy_from_slice(&[10, 20, 30, 0]);
        bgrx[719 * pitch..719 * pitch + 4].copy_from_slice(&[40, 50, 60, 0]);
        let top_down = CaptureFormat {
            pixel: PixelFormat::Rgb32,
            width: 1280,
            height: 720,
            stride: pitch as i32,
        };
        assert_eq!(
            &convert_to_rgba(&bgrx, 0, top_down, 1280, 720).unwrap()[..4],
            &[30, 20, 10, 255]
        );
        let bottom_up = CaptureFormat {
            stride: -(pitch as i32),
            ..top_down
        };
        assert_eq!(
            &convert_to_rgba(&bgrx, 719 * pitch, bottom_up, 1280, 720).unwrap()[..4],
            &[60, 50, 40, 255]
        );

        // 4:3 RGB24 into 16:9 produces black pillars on left and right.
        let rgb24_4x3 = CaptureFormat {
            pixel: PixelFormat::Rgb24,
            width: 640,
            height: 480,
            stride: 640 * 3,
        };
        let white_bgr = vec![255u8; 640 * 480 * 3];
        let out = convert_to_rgba(&white_bgr, 0, rgb24_4x3, 1280, 720).unwrap();
        // 4:3 inside 1280x720 is 960x720, with 160-pixel pillars on each side.
        assert_eq!(&out[..4], &[0, 0, 0, 255]);
        assert_eq!(&out[160 * 4..][..4], &[255, 255, 255, 255]);
        assert_eq!(&out[1119 * 4..][..4], &[255, 255, 255, 255]);
        assert_eq!(&out[1120 * 4..][..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn odd_dimensions_convert_safely_for_all_uncompressed_formats() {
        for pixel in [
            PixelFormat::Rgb32,
            PixelFormat::Rgb24,
            PixelFormat::Nv12,
            PixelFormat::I420,
            PixelFormat::Yuy2,
        ] {
            let format = CaptureFormat {
                pixel,
                width: 641,
                height: 481,
                stride: 0,
            };
            let bytes = vec![128u8; format.expected_bytes().unwrap()];
            let rgba = convert_to_rgba(&bytes, 0, format, 1280, 720)
                .unwrap_or_else(|e| panic!("{pixel:?} odd frame failed: {e}"));
            assert_eq!(rgba.len(), 1280 * 720 * 4);
        }
    }

    #[test]
    fn mjpeg_frames_decode_with_and_without_dht() {
        // Minimal valid 8x8 solid-white baseline JPEG (standard Annex K Huffman tables included).
        let jpeg = minimal_white_jpeg_with_dht();
        let format = CaptureFormat {
            pixel: PixelFormat::Mjpeg,
            width: 8,
            height: 8,
            stride: 0,
        };
        let rgba = convert_to_rgba(&jpeg, 0, format, 64, 64).unwrap();
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert!(rgba[0] > 240 && rgba[1] > 240 && rgba[2] > 240 && rgba[3] == 255);

        // Strip every DHT (0xFF 0xC4) segment to simulate a UVC MJPEG webcam that omits Huffman tables.
        let mjpeg_no_dht = strip_dht_segments(&jpeg);
        assert!(mjpeg_no_dht.len() < jpeg.len());
        let rgba_no_dht = convert_to_rgba(&mjpeg_no_dht, 0, format, 64, 64).unwrap();
        assert_eq!(rgba_no_dht, rgba);
    }

    #[test]
    fn invalid_and_truncated_buffers_are_rejected() {
        let format = CaptureFormat {
            pixel: PixelFormat::Nv12,
            width: 640,
            height: 480,
            stride: 640,
        };
        assert!(convert_to_rgba(&[], 0, format, 1280, 720).is_err());
        assert!(convert_to_rgba(&[0u8; 100], 0, format, 1280, 720).is_err());
        assert!(
            convert_to_rgba(
                &[0u8; 16],
                0,
                CaptureFormat {
                    pixel: PixelFormat::Mjpeg,
                    width: 640,
                    height: 480,
                    stride: 0,
                },
                1280,
                720,
            )
            .is_err()
        );
    }

    /// Builds a valid 8x8 white YCbCr 4:4:4 baseline JPEG using the standard ITU-T T.81 Annex K Huffman tables.
    fn minimal_white_jpeg_with_dht() -> Vec<u8> {
        let mut out = Vec::new();
        // SOI
        out.extend_from_slice(&[0xFF, 0xD8]);
        // DQT: table 0, 8-bit, all 1s
        out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
        out.extend_from_slice(&[1u8; 64]);
        // SOF0: 8-bit, 8x8, 3 components (Y=1, Cb=2, Cr=3), 1x1 sampling, quant table 0
        out.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x08, 0x00, 0x08, 0x03, 0x01, 0x11, 0x00, 0x02,
            0x11, 0x00, 0x03, 0x11, 0x00,
        ]);
        // Standard Annex K DHT segments (DC lum 0, DC chrom 1, AC lum 0, AC chrom 1)
        let dc_lum_bits: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
        let dc_lum_vals: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        let dc_chr_bits: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
        let dc_chr_vals: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        let ac_lum_bits: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
        let ac_lum_vals: [u8; 162] = [
            0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51,
            0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1,
            0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18,
            0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
            0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57,
            0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75,
            0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92,
            0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
            0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
            0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8,
            0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2,
            0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
        ];
        let ac_chr_bits: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
        let ac_chr_vals: [u8; 162] = [
            0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07,
            0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09,
            0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25,
            0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38,
            0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56,
            0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74,
            0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
            0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
            0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba,
            0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6,
            0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2,
            0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
        ];
        for (tc_th, bits, vals) in [
            (0x00u8, &dc_lum_bits[..], &dc_lum_vals[..]),
            (0x01u8, &dc_chr_bits[..], &dc_chr_vals[..]),
            (0x10u8, &ac_lum_bits[..], &ac_lum_vals[..]),
            (0x11u8, &ac_chr_bits[..], &ac_chr_vals[..]),
        ] {
            let len = (2 + 1 + bits.len() + vals.len()) as u16;
            out.extend_from_slice(&[0xFF, 0xC4, (len >> 8) as u8, len as u8, tc_th]);
            out.extend_from_slice(bits);
            out.extend_from_slice(vals);
        }
        // SOS: 3 components, Y uses (0,0), Cb/Cr use (1,1)
        out.extend_from_slice(&[
            0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00,
        ]);
        // Entropy-coded MCU for Y=255 (DC coeff = +1016, category 10 -> 11111110 + 1111111000), AC EOB (1010);
        // Cb=128 (DC=0 -> 00), AC EOB (00); Cr=128 (DC=0 -> 00), AC EOB (00).
        // Bits: 11111110 11111110 00 1010 00 00 00 00 -> padded with 1s to byte boundary.
        let bits: &[u8] = &[
            1, 1, 1, 1, 1, 1, 1, 0, // DC lum cat 10 (code 0xFE, 8 bits)
            1, 1, 1, 1, 1, 1, 1, 0, 0, 0, // value 1016 (10 bits)
            1, 0, 1, 0, // AC lum EOB (4 bits)
            0, 0, // DC chrom cat 0 (2 bits)
            0, 0, // AC chrom EOB (2 bits)
            0, 0, // DC chrom cat 0 (2 bits)
            0, 0, // AC chrom EOB (2 bits)
        ];
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &b) in chunk.iter().enumerate() {
                byte |= b << (7 - i);
            }
            out.push(byte);
            if byte == 0xFF {
                out.push(0x00);
            }
        }
        // EOI
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    fn strip_dht_segments(jpeg: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(jpeg.len());
        let mut i = 0;
        while i < jpeg.len() {
            if i + 3 < jpeg.len() && jpeg[i] == 0xFF && jpeg[i + 1] == 0xC4 {
                let seg_len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
                i += 2 + seg_len;
                continue;
            }
            out.push(jpeg[i]);
            i += 1;
        }
        out
    }
}
