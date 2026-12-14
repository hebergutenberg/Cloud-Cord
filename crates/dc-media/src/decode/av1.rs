//! Software AV1 decoder backed by `rav1d` (the Rust port of `dav1d`, BSD-2-Clause).
//!
//! Used as the fallback whenever a hardware AV1 decoder (Media Foundation / D3D11) is unavailable or rejects a
//! stream. Accepts raw AV1 OBU temporal units (as stored in MP4 `av01` and WebM/MKV `V_AV1` samples) and outputs
//! tightly packed 8-bit `Layout::I420` pictures, converting 10-bit/12-bit and 4:2:2/4:4:4/4:0:0 pictures cleanly.
#![allow(unsafe_code)]

use crate::{Error, Layout, Picture, Result, picture::pack_plane};
use rav1d::include::dav1d::{
    data::Dav1dData,
    dav1d::{Dav1dContext, Dav1dSettings},
    headers::{
        DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422,
        DAV1D_PIXEL_LAYOUT_I444,
    },
    picture::Dav1dPicture,
};
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_flush,
    dav1d_get_picture, dav1d_open, dav1d_picture_unref, dav1d_send_data,
};
use std::mem::MaybeUninit;
use std::ptr::NonNull;

/// Negative errno for `EAGAIN` returned by `dav1d_send_data` / `dav1d_get_picture`.
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
const DAV1D_EAGAIN: i32 = -35;
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
)))]
const DAV1D_EAGAIN: i32 = -11;

pub(super) struct Av1SoftwareDecoder {
    ctx: Option<Dav1dContext>,
}

struct PictureGuard(Dav1dPicture);

impl Drop for PictureGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` was initialized by `Dav1dPicture::default()` or populated by `dav1d_get_picture`.
        unsafe {
            dav1d_picture_unref(NonNull::new(&mut self.0));
        }
    }
}

struct DataGuard(Dav1dData);

impl Drop for DataGuard {
    fn drop(&mut self) {
        if self.0.data.is_some() || self.0.r#ref.is_some() {
            // SAFETY: `self.0` holds a live `dav1d_data_create` buffer that was not consumed by `dav1d_send_data`.
            unsafe {
                dav1d_data_unref(NonNull::new(&mut self.0));
            }
        }
    }
}

impl Av1SoftwareDecoder {
    pub(super) fn new() -> Result<Self> {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 8) as i32)
            .unwrap_or(4);
        // SAFETY: `dav1d_default_settings` initializes every field of `Dav1dSettings`, and `dav1d_open` writes
        // the created context into `ctx`.
        unsafe {
            let mut settings = MaybeUninit::<Dav1dSettings>::zeroed();
            dav1d_default_settings(NonNull::new_unchecked(settings.as_mut_ptr()));
            let mut settings = settings.assume_init();
            settings.n_threads = threads;
            settings.max_frame_delay = 1;
            settings.apply_grain = 1;
            settings.frame_size_limit = super::MAX_PICTURE_PIXELS as u32;
            let mut ctx: Option<Dav1dContext> = None;
            let res = dav1d_open(NonNull::new(&mut ctx), NonNull::new(&mut settings));
            if res.0 != 0 || ctx.is_none() {
                return Err(Error::unavailable(format!(
                    "rav1d AV1 decoder could not start (code {})",
                    res.0
                )));
            }
            Ok(Self { ctx })
        }
    }

    pub(super) fn decode(
        &mut self,
        obu_packet: &[u8],
        pts_100ns: i64,
    ) -> Result<Vec<(i64, Picture)>> {
        if obu_packet.is_empty() {
            return Ok(Vec::new());
        }
        let mut guard = DataGuard(Dav1dData::default());
        // SAFETY: `dav1d_data_create` allocates `obu_packet.len()` writable bytes owned by `guard.0`.
        unsafe {
            let ptr = dav1d_data_create(NonNull::new(&mut guard.0), obu_packet.len());
            if ptr.is_null() {
                return Err(Error::failed("rav1d: failed to allocate input packet"));
            }
            std::ptr::copy_nonoverlapping(obu_packet.as_ptr(), ptr, obu_packet.len());
            guard.0.m.timestamp = pts_100ns;
        }

        let mut out = Vec::new();
        loop {
            // SAFETY: `self.ctx` is a valid open context and `guard.0` is a valid `Dav1dData`.
            let send_res = unsafe { dav1d_send_data(self.ctx, NonNull::new(&mut guard.0)) };
            if send_res.0 == 0 {
                self.drain_available(&mut out)?;
                break;
            }
            if send_res.0 == DAV1D_EAGAIN {
                // Output queue is full: drain pictures first, then retry sending the same unconsumed packet.
                self.drain_available(&mut out)?;
                continue;
            }
            return Err(Error::failed(format!(
                "rav1d: send_data failed (code {})",
                send_res.0
            )));
        }
        Ok(out)
    }

    pub(super) fn drain(&mut self) -> Result<Vec<(i64, Picture)>> {
        let mut out = Vec::new();
        self.drain_available(&mut out)?;
        Ok(out)
    }

    pub(super) fn flush(&mut self) {
        if let Some(ctx) = self.ctx {
            // SAFETY: `ctx` is an open context owned by this decoder.
            unsafe {
                dav1d_flush(ctx);
            }
        }
    }

    fn drain_available(&mut self, out: &mut Vec<(i64, Picture)>) -> Result<()> {
        loop {
            let mut pic = PictureGuard(Dav1dPicture::default());
            // SAFETY: `self.ctx` is valid and `pic.0` is zero-initialized.
            let res = unsafe { dav1d_get_picture(self.ctx, NonNull::new(&mut pic.0)) };
            if res.0 == DAV1D_EAGAIN {
                return Ok(());
            }
            if res.0 != 0 {
                return Err(Error::failed(format!(
                    "rav1d: get_picture failed (code {})",
                    res.0
                )));
            }
            let pts = pic.0.m.timestamp;
            let picture = convert_picture(&pic.0)?;
            out.push((pts, picture));
        }
    }
}

impl Drop for Av1SoftwareDecoder {
    fn drop(&mut self) {
        if self.ctx.is_some() {
            // SAFETY: `self.ctx` is closed once on drop.
            unsafe {
                dav1d_close(NonNull::new(&mut self.ctx));
            }
        }
    }
}

fn convert_picture(pic: &Dav1dPicture) -> Result<Picture> {
    let width = usize::try_from(pic.p.w).map_err(|_| Error::failed("rav1d: invalid width"))?;
    let height = usize::try_from(pic.p.h).map_err(|_| Error::failed("rav1d: invalid height"))?;
    if width == 0 || height == 0 || width.saturating_mul(height) > super::MAX_PICTURE_PIXELS {
        return Err(Error::failed("rav1d: picture size out of range"));
    }
    let bpc = pic.p.bpc;
    if !matches!(bpc, 8 | 10 | 12) {
        return Err(Error::failed(format!("rav1d: unsupported bit depth {bpc}")));
    }
    let y_ptr = pic.data[0]
        .ok_or_else(|| Error::failed("rav1d: missing luma plane"))?
        .as_ptr()
        .cast::<u8>();
    let y_stride =
        usize::try_from(pic.stride[0]).map_err(|_| Error::failed("rav1d: negative luma stride"))?;

    let (width32, height32) = (width as u32, height as u32);
    let chroma_w = width.div_ceil(2);
    let chroma_h = height.div_ceil(2);
    let total_len = Layout::I420
        .len(width32, height32)
        .ok_or_else(|| Error::failed("rav1d: picture size overflow"))?;
    let mut data = Vec::with_capacity(total_len);

    if bpc == 8 {
        // SAFETY: `rav1d` guarantees each plane has at least `stride * plane_height` readable bytes.
        let y_slice = unsafe { plane_slice(y_ptr, y_stride, width, height)? };
        pack_plane(&mut data, y_slice, y_stride, width, height)
            .ok_or_else(|| Error::failed("rav1d: short luma plane"))?;

        match pic.p.layout {
            DAV1D_PIXEL_LAYOUT_I400 => {
                data.resize(total_len, 128);
            }
            DAV1D_PIXEL_LAYOUT_I420 => {
                let uv_stride = usize::try_from(pic.stride[1])
                    .map_err(|_| Error::failed("rav1d: negative chroma stride"))?;
                let u_ptr = pic.data[1]
                    .ok_or_else(|| Error::failed("rav1d: missing U plane"))?
                    .as_ptr()
                    .cast::<u8>();
                let v_ptr = pic.data[2]
                    .ok_or_else(|| Error::failed("rav1d: missing V plane"))?
                    .as_ptr()
                    .cast::<u8>();
                // SAFETY: valid `rav1d` I420 chroma planes.
                let u_slice = unsafe { plane_slice(u_ptr, uv_stride, chroma_w, chroma_h)? };
                let v_slice = unsafe { plane_slice(v_ptr, uv_stride, chroma_w, chroma_h)? };
                pack_plane(&mut data, u_slice, uv_stride, chroma_w, chroma_h)
                    .and_then(|()| pack_plane(&mut data, v_slice, uv_stride, chroma_w, chroma_h))
                    .ok_or_else(|| Error::failed("rav1d: short chroma plane"))?;
            }
            DAV1D_PIXEL_LAYOUT_I422 | DAV1D_PIXEL_LAYOUT_I444 => {
                let (src_cw, src_ch) = if pic.p.layout == DAV1D_PIXEL_LAYOUT_I422 {
                    (chroma_w, height)
                } else {
                    (width, height)
                };
                let uv_stride = usize::try_from(pic.stride[1])
                    .map_err(|_| Error::failed("rav1d: negative chroma stride"))?;
                let u_ptr = pic.data[1]
                    .ok_or_else(|| Error::failed("rav1d: missing U plane"))?
                    .as_ptr()
                    .cast::<u8>();
                let v_ptr = pic.data[2]
                    .ok_or_else(|| Error::failed("rav1d: missing V plane"))?
                    .as_ptr()
                    .cast::<u8>();
                // SAFETY: valid `rav1d` 4:2:2 / 4:4:4 chroma planes.
                let u_slice = unsafe { plane_slice(u_ptr, uv_stride, src_cw, src_ch)? };
                let v_slice = unsafe { plane_slice(v_ptr, uv_stride, src_cw, src_ch)? };
                downsample_chroma_8(
                    &mut data, u_slice, uv_stride, src_cw, src_ch, chroma_w, chroma_h,
                );
                downsample_chroma_8(
                    &mut data, v_slice, uv_stride, src_cw, src_ch, chroma_w, chroma_h,
                );
            }
            other => {
                return Err(Error::failed(format!(
                    "rav1d: unsupported pixel layout {other}"
                )));
            }
        }
    } else {
        let shift = (bpc - 8) as u32;
        let round = 1u16 << (shift - 1);
        // SAFETY: `rav1d` stores 10/12-bit planes as native-endian `u16` rows with byte stride `stride[0]`.
        let y_bytes = unsafe { plane_slice(y_ptr, y_stride, width * 2, height)? };
        pack_plane_hbd(&mut data, y_bytes, y_stride, width, height, shift, round);

        match pic.p.layout {
            DAV1D_PIXEL_LAYOUT_I400 => {
                data.resize(total_len, 128);
            }
            DAV1D_PIXEL_LAYOUT_I420 => {
                let uv_stride = usize::try_from(pic.stride[1])
                    .map_err(|_| Error::failed("rav1d: negative chroma stride"))?;
                let u_ptr = pic.data[1]
                    .ok_or_else(|| Error::failed("rav1d: missing U plane"))?
                    .as_ptr()
                    .cast::<u8>();
                let v_ptr = pic.data[2]
                    .ok_or_else(|| Error::failed("rav1d: missing V plane"))?
                    .as_ptr()
                    .cast::<u8>();
                // SAFETY: valid 10/12-bit I420 chroma planes.
                let u_bytes = unsafe { plane_slice(u_ptr, uv_stride, chroma_w * 2, chroma_h)? };
                let v_bytes = unsafe { plane_slice(v_ptr, uv_stride, chroma_w * 2, chroma_h)? };
                pack_plane_hbd(
                    &mut data, u_bytes, uv_stride, chroma_w, chroma_h, shift, round,
                );
                pack_plane_hbd(
                    &mut data, v_bytes, uv_stride, chroma_w, chroma_h, shift, round,
                );
            }
            DAV1D_PIXEL_LAYOUT_I422 | DAV1D_PIXEL_LAYOUT_I444 => {
                let (src_cw, src_ch) = if pic.p.layout == DAV1D_PIXEL_LAYOUT_I422 {
                    (chroma_w, height)
                } else {
                    (width, height)
                };
                let uv_stride = usize::try_from(pic.stride[1])
                    .map_err(|_| Error::failed("rav1d: negative chroma stride"))?;
                let u_ptr = pic.data[1]
                    .ok_or_else(|| Error::failed("rav1d: missing U plane"))?
                    .as_ptr()
                    .cast::<u8>();
                let v_ptr = pic.data[2]
                    .ok_or_else(|| Error::failed("rav1d: missing V plane"))?
                    .as_ptr()
                    .cast::<u8>();
                // SAFETY: valid 10/12-bit 4:2:2 / 4:4:4 chroma planes.
                let u_bytes = unsafe { plane_slice(u_ptr, uv_stride, src_cw * 2, src_ch)? };
                let v_bytes = unsafe { plane_slice(v_ptr, uv_stride, src_cw * 2, src_ch)? };
                downsample_chroma_hbd(
                    &mut data, u_bytes, uv_stride, src_cw, src_ch, chroma_w, chroma_h, shift, round,
                );
                downsample_chroma_hbd(
                    &mut data, v_bytes, uv_stride, src_cw, src_ch, chroma_w, chroma_h, shift, round,
                );
            }
            other => {
                return Err(Error::failed(format!(
                    "rav1d: unsupported pixel layout {other}"
                )));
            }
        }
    }

    Picture::i420(width32, height32, data)
        .ok_or_else(|| Error::failed("rav1d: invalid output picture"))
}

/// # Safety
/// `ptr` must point to an initialized buffer of at least `(rows - 1) * stride + row_bytes` bytes.
unsafe fn plane_slice<'a>(
    ptr: *const u8,
    stride: usize,
    row_bytes: usize,
    rows: usize,
) -> Result<&'a [u8]> {
    if rows == 0 {
        return Ok(&[]);
    }
    if stride < row_bytes {
        return Err(Error::failed("rav1d: plane stride smaller than row"));
    }
    let len = stride
        .checked_mul(rows - 1)
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| Error::failed("rav1d: plane size overflow"))?;
    // SAFETY: caller guarantees `ptr` is valid for `len` bytes.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

fn pack_plane_hbd(
    out: &mut Vec<u8>,
    bytes: &[u8],
    stride: usize,
    width: usize,
    height: usize,
    shift: u32,
    round: u16,
) {
    for row in 0..height {
        let line = &bytes[row * stride..row * stride + width * 2];
        for pair in line.chunks_exact(2) {
            let sample = u16::from_ne_bytes([pair[0], pair[1]]);
            out.push(((sample.saturating_add(round)) >> shift).min(255) as u8);
        }
    }
}

fn downsample_chroma_8(
    out: &mut Vec<u8>,
    src: &[u8],
    stride: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) {
    let x_step = if src_w > dst_w { 2 } else { 1 };
    let y_step = if src_h > dst_h { 2 } else { 1 };
    for dy in 0..dst_h {
        let sy0 = (dy * y_step).min(src_h - 1);
        let sy1 = (sy0 + y_step - 1).min(src_h - 1);
        let row0 = &src[sy0 * stride..];
        let row1 = &src[sy1 * stride..];
        for dx in 0..dst_w {
            let sx0 = (dx * x_step).min(src_w - 1);
            let sx1 = (sx0 + x_step - 1).min(src_w - 1);
            let sum = u32::from(row0[sx0])
                + u32::from(row0[sx1])
                + u32::from(row1[sx0])
                + u32::from(row1[sx1]);
            out.push(((sum + 2) >> 2) as u8);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn downsample_chroma_hbd(
    out: &mut Vec<u8>,
    src: &[u8],
    stride: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    shift: u32,
    round: u16,
) {
    let x_step = if src_w > dst_w { 2 } else { 1 };
    let y_step = if src_h > dst_h { 2 } else { 1 };
    let read = |row: &[u8], x: usize| -> u32 {
        let at = x * 2;
        let sample = u16::from_ne_bytes([row[at], row[at + 1]]);
        u32::from(((sample.saturating_add(round)) >> shift).min(255))
    };
    for dy in 0..dst_h {
        let sy0 = (dy * y_step).min(src_h - 1);
        let sy1 = (sy0 + y_step - 1).min(src_h - 1);
        let row0 = &src[sy0 * stride..];
        let row1 = &src[sy1 * stride..];
        for dx in 0..dst_w {
            let sx0 = (dx * x_step).min(src_w - 1);
            let sx1 = (sx0 + x_step - 1).min(src_w - 1);
            let sum = read(row0, sx0) + read(row0, sx1) + read(row1, sx0) + read(row1, sx1);
            out.push(((sum + 2) >> 2) as u8);
        }
    }
}
