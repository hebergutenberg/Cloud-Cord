//! One-pass letterboxed scaling with BT.601 limited-range 4:2:0 conversion, plus the plain planar shuffles and the box
//! downscale the thumbnails and previews use.
//!
//! Screen sources rarely match the stream size (a 1440p monitor streamed at 1080p), so scaling, colour conversion and
//! chroma packing happen together in integer arithmetic, split into row bands across a few threads, and written
//! straight into the encoder's input buffer. Adapted from Serein's `crates/discord-voice/src/screen/convert.rs` (MIT OR
//! Apache-2.0); the source may now be BGRA or RGBA, so the camera shares the path. Coefficients match openh264's
//! converter, so both encoders look the same.

use crate::band_pool::{self, Input, Scratch, Task, YuvScratch};
use crate::{Error, Picture, Result};
use std::sync::{Arc, Mutex, OnceLock};

/// Byte order of a packed 4-byte source pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelOrder {
    Bgra,
    Rgba,
}

impl PixelOrder {
    /// Byte offsets of red, green and blue inside a pixel.
    fn offsets(self) -> [usize; 3] {
        match self {
            Self::Bgra => [2, 1, 0],
            Self::Rgba => [0, 1, 2],
        }
    }
}

/// Destination chroma layout after the full-size luma plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chroma {
    /// NV12: one interleaved UV plane (Media Foundation input).
    Interleaved,
    /// I420: separate U then V planes (openh264 input).
    Planar,
}

/// A strided packed 4-byte-per-pixel picture borrowed from a capture API.
#[derive(Clone, Copy)]
pub(crate) struct Raw<'a> {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub order: PixelOrder,
    pub data: &'a [u8],
}

impl Raw<'_> {
    fn validate(&self) -> Result<()> {
        validate_raw(
            SourceMeta {
                width: self.width,
                height: self.height,
                stride: self.stride,
                order: self.order,
            },
            self.data.len(),
        )
    }
}

/// The largest size with `width:height` aspect that fits inside `max_width` x `max_height`, never above the source and
/// never below one pixel. Used for thumbnails and previews.
pub fn fit_size(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 || max_width == 0 || max_height == 0 {
        return (1, 1);
    }
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    let scale =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    (
        ((f64::from(width) * scale).round() as u32).clamp(1, max_width),
        ((f64::from(height) * scale).round() as u32).clamp(1, max_height),
    )
}

/// Source span of one destination sample: byte offsets with 8-bit weights summing to 256.
///
/// Enlarging, the span is the two bilinear neighbours. Shrinking, it is every source pixel the destination pixel
/// covers, weighted by coverage (an area average, libyuv's box filter). Bilinear on a shrink weighs one-pixel strokes
/// unevenly by where they fall between its taps and past 2:1 skips source pixels outright, so small text turns uneven and shimmers as it scrolls.
#[derive(Clone, Copy)]
struct Tap {
    first: usize,
    len: usize,
}

/// Destination axis mapping into a source axis, with letterbox bounds.
struct Axis {
    taps: Vec<Tap>,
    spans: Vec<(usize, u32)>,
    /// Precomputed 2-tap pixel indices + 8-bit weights when `step == 4` and every tap has 1 or 2 spans.
    fast_pairs: Option<Vec<(usize, usize, u16, u16)>>,
    /// Maximum source pixel index referenced by `taps`/`spans` when `step == 4` (for one-shot slice bounds).
    max_src_bytes: usize,
    start: usize,
    end: usize,
}

/// Above this source-to-destination ratio (any shrink) the area average is used.
const AREA_RATIO: f64 = 1.0;

impl Axis {
    fn new(source: usize, scaled: usize, destination: usize, step: usize) -> Self {
        let area = source as f64 / scaled as f64 > AREA_RATIO;
        Self::with_filter(source, scaled, destination, step, area)
    }

    fn with_filter(
        source: usize,
        scaled: usize,
        destination: usize,
        step: usize,
        area: bool,
    ) -> Self {
        let start = (destination - scaled) / 2;
        let ratio = source as f64 / scaled as f64;
        let mut spans = Vec::new();
        let taps: Vec<Tap> = (0..scaled)
            .map(|index| {
                let first = spans.len();
                if area {
                    let (from, to) = (index as f64 * ratio, (index + 1) as f64 * ratio);
                    let mut weights = Vec::new();
                    let mut pixel = from.floor() as usize;
                    while (pixel as f64) < to && pixel < source {
                        let cover = (to.min(pixel as f64 + 1.0) - from.max(pixel as f64)).max(0.0);
                        weights.push((pixel * step, cover / ratio));
                        pixel += 1;
                    }
                    push_weights(&mut spans, &weights);
                } else {
                    let position =
                        ((index as f64 + 0.5) * ratio - 0.5).clamp(0.0, (source - 1) as f64);
                    let near = position as usize;
                    let weight = ((position - near as f64) * 256.0) as u32;
                    spans.push((near * step, 256 - weight));
                    if weight != 0 {
                        spans.push(((near + 1).min(source - 1) * step, weight));
                    }
                }
                Tap {
                    first,
                    len: spans.len() - first,
                }
            })
            .collect();
        let max_src_bytes = spans
            .iter()
            .map(|&(offset, _)| offset + step)
            .max()
            .unwrap_or(0);
        let fast_pairs = (step == 4 && taps.iter().all(|tap| matches!(tap.len, 1 | 2))).then(|| {
            taps.iter()
                .map(|tap| {
                    let slice = &spans[tap.first..tap.first + tap.len];
                    match slice {
                        [(off0, w0)] => (off0 >> 2, off0 >> 2, *w0 as u16, 0),
                        [(off0, w0), (off1, w1)] => (off0 >> 2, off1 >> 2, *w0 as u16, *w1 as u16),
                        _ => unreachable!("verified len is 1 or 2"),
                    }
                })
                .collect()
        });
        Self {
            taps,
            spans,
            fast_pairs,
            max_src_bytes,
            start,
            end: start + scaled,
        }
    }

    fn tap(&self, index: usize) -> Option<&[(usize, u32)]> {
        (self.start..self.end).contains(&index).then(|| {
            let tap = self.taps[index - self.start];
            &self.spans[tap.first..tap.first + tap.len]
        })
    }
}

/// Quantizes coverage fractions to 8-bit weights that sum to exactly 256, dropping zero weights.
fn push_weights(spans: &mut Vec<(usize, u32)>, weights: &[(usize, f64)]) {
    let before = spans.len();
    let mut given = 0u32;
    let mut cumulative = 0.0;
    for &(offset, fraction) in weights {
        cumulative += fraction;
        let upto = ((cumulative * 256.0).round() as u32).min(256);
        let weight = upto.saturating_sub(given);
        given += weight;
        if weight != 0 {
            spans.push((offset, weight));
        }
    }
    if given < 256 {
        // Never the previous sample's span: only a weight this call pushed takes the remainder.
        if spans.len() > before {
            if let Some(last) = spans.last_mut() {
                last.1 += 256 - given;
            }
        } else {
            spans.push((weights[0].0, 256));
        }
    }
}

/// Cached source-to-destination bilinear axes shared across bands and frames of constant geometry.
pub(crate) struct Axes {
    columns: Axis,
    rows: Axis,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AxisKey {
    src_width: usize,
    src_height: usize,
    stride: usize,
    dst_width: usize,
    dst_height: usize,
}

type AxisCacheEntry = (AxisKey, Arc<Axes>);

static AXIS_CACHE: OnceLock<Mutex<Option<AxisCacheEntry>>> = OnceLock::new();

pub(crate) fn clear_axis_cache() {
    if let Some(mutex) = AXIS_CACHE.get() {
        *mutex.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn cached_axes(key: AxisKey) -> Arc<Axes> {
    let mutex = AXIS_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_key, axes)) = guard.as_ref()
            && *cached_key == key
        {
            return Arc::clone(axes);
        }
    }
    let scale = (key.dst_width as f64 / key.src_width as f64)
        .min(key.dst_height as f64 / key.src_height as f64);
    let scaled_width = ((key.src_width as f64 * scale).round() as usize).clamp(1, key.dst_width);
    let scaled_height = ((key.src_height as f64 * scale).round() as usize).clamp(1, key.dst_height);
    let axes = Arc::new(Axes {
        columns: Axis::new(key.src_width, scaled_width, key.dst_width, 4),
        rows: Axis::new(key.src_height, scaled_height, key.dst_height, key.stride),
    });
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((key, Arc::clone(&axes)));
    axes
}

/// Geometry descriptor for one worker row band of 4:2:0 conversion.
pub(crate) struct YuvBand {
    identity: bool,
    offsets: [usize; 3],
    axes: Arc<Axes>,
    width: usize,
    first: usize,
    row_count: usize,
    chroma: Chroma,
}

impl YuvBand {
    pub(crate) fn out_len(&self) -> usize {
        let luma = self.row_count * self.width;
        let chroma = (self.row_count / 2) * self.width;
        luma + chroma
    }
}

pub(crate) fn run_band(source: &[u8], out: &mut [u8], scratch: &mut Scratch, job: &YuvBand) {
    let luma_len = job.row_count * job.width;
    let (luma, chroma_out) = out.split_at_mut(luma_len);
    let chroma = match job.chroma {
        Chroma::Interleaved => Out::Interleaved(chroma_out),
        Chroma::Planar => {
            let plane = chroma_out.len() / 2;
            let (u, v) = chroma_out.split_at_mut(plane);
            Out::Planar(u, v)
        }
    };
    Band {
        source,
        identity: job.identity,
        offsets: job.offsets,
        columns: &job.axes.columns,
        rows: &job.axes.rows,
        width: job.width,
        first: job.first,
        luma,
        chroma,
    }
    .run_into(&mut scratch.yuv);
}

#[derive(Clone, Copy)]
pub(crate) struct SourceMeta {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) stride: usize,
    pub(crate) order: PixelOrder,
}

enum BandTarget<'a> {
    Interleaved {
        luma: &'a mut [u8],
        uv: &'a mut [u8],
    },
    Planar {
        luma: &'a mut [u8],
        u: &'a mut [u8],
        v: &'a mut [u8],
    },
}

impl<'a> BandTarget<'a> {
    fn copy_from_worker(&mut self, bytes: &[u8]) {
        match self {
            Self::Interleaved { luma, uv } => {
                luma.copy_from_slice(&bytes[..luma.len()]);
                uv.copy_from_slice(&bytes[luma.len()..][..uv.len()]);
            }
            Self::Planar { luma, u, v } => {
                luma.copy_from_slice(&bytes[..luma.len()]);
                let rest = &bytes[luma.len()..];
                u.copy_from_slice(&rest[..u.len()]);
                v.copy_from_slice(&rest[u.len()..][..v.len()]);
            }
        }
    }
}

fn validate_raw(meta: SourceMeta, data_len: usize) -> Result<()> {
    let row = meta
        .width
        .checked_mul(4)
        .ok_or_else(|| Error::invalid("frame width overflows"))?;
    let needed = meta
        .stride
        .checked_mul(meta.height.saturating_sub(1))
        .and_then(|bytes| bytes.checked_add(row))
        .ok_or_else(|| Error::invalid("frame size overflows"))?;
    if meta.width == 0 || meta.height == 0 || meta.stride < row || data_len < needed {
        return Err(Error::invalid("frame planes do not match its size"));
    }
    Ok(())
}

/// Fit `frame` into `width` x `height` 4:2:0 `output` (exactly `width * height * 3 / 2` bytes), keeping the aspect
/// ratio and filling the rest with black.
pub(crate) fn to_yuv420(
    frame: Raw<'_>,
    width: usize,
    height: usize,
    chroma: Chroma,
    output: &mut [u8],
) -> Result<()> {
    to_yuv420_impl(
        Input::Slice(frame.data),
        SourceMeta {
            width: frame.width,
            height: frame.height,
            stride: frame.stride,
            order: frame.order,
        },
        width,
        height,
        chroma,
        output,
    )
}

/// Same as [`to_yuv420`], sharing `source` across persistent conversion workers without copying pixel bytes.
pub(crate) fn to_yuv420_vec(
    source: &mut Vec<u8>,
    meta: SourceMeta,
    width: usize,
    height: usize,
    chroma: Chroma,
    output: &mut [u8],
) -> Result<()> {
    to_yuv420_impl(Input::Vec(source), meta, width, height, chroma, output)
}

fn to_yuv420_impl(
    input: Input<'_>,
    meta: SourceMeta,
    width: usize,
    height: usize,
    chroma: Chroma,
    output: &mut [u8],
) -> Result<()> {
    let input_len = match &input {
        Input::Slice(slice) => slice.len(),
        Input::Vec(vec) => vec.len(),
    };
    validate_raw(meta, input_len)?;
    if width == 0
        || height == 0
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || output.len() != width * height * 3 / 2
    {
        return Err(Error::invalid("encoder picture size must be even"));
    }
    let axes = cached_axes(AxisKey {
        src_width: meta.width,
        src_height: meta.height,
        stride: meta.stride,
        dst_width: width,
        dst_height: height,
    });
    let identity = meta.width == width && meta.height == height;
    let offsets = meta.order.offsets();

    let (mut luma, chroma_planes) = output.split_at_mut(width * height);
    let bands = band_pool::band_count(height);
    // Even row counts keep every chroma row inside one band.
    let band_rows = height.div_ceil(bands).next_multiple_of(2);
    let (mut u, mut v): (&mut [u8], &mut [u8]) = match chroma {
        Chroma::Interleaved => (chroma_planes, &mut []),
        Chroma::Planar => chroma_planes.split_at_mut(width * height / 4),
    };

    let mut worker_tasks = Vec::with_capacity(bands.saturating_sub(1));
    let mut worker_targets = Vec::with_capacity(bands.saturating_sub(1));
    let mut caller: Option<(usize, &mut [u8], Out<'_>)> = None;

    let mut first = 0;
    while first < height {
        let count = band_rows.min(height - first);
        let (band_luma, rest_luma) = std::mem::take(&mut luma).split_at_mut(count * width);
        luma = rest_luma;
        let chroma_bytes = count / 2 * width / 2;
        if first + count >= height {
            let caller_chroma = match chroma {
                Chroma::Interleaved => Out::Interleaved(std::mem::take(&mut u)),
                Chroma::Planar => Out::Planar(std::mem::take(&mut u), std::mem::take(&mut v)),
            };
            caller = Some((first, band_luma, caller_chroma));
        } else {
            let target = match chroma {
                Chroma::Interleaved => {
                    let (band, rest) = std::mem::take(&mut u).split_at_mut(chroma_bytes * 2);
                    u = rest;
                    BandTarget::Interleaved {
                        luma: band_luma,
                        uv: band,
                    }
                }
                Chroma::Planar => {
                    let (band_u, rest_u) = std::mem::take(&mut u).split_at_mut(chroma_bytes);
                    let (band_v, rest_v) = std::mem::take(&mut v).split_at_mut(chroma_bytes);
                    (u, v) = (rest_u, rest_v);
                    BandTarget::Planar {
                        luma: band_luma,
                        u: band_u,
                        v: band_v,
                    }
                }
            };
            worker_targets.push(target);
            worker_tasks.push(Task::Yuv420(YuvBand {
                identity,
                offsets,
                axes: Arc::clone(&axes),
                width,
                first,
                row_count: count,
                chroma,
            }));
        }
        first += count;
    }

    let (caller_first, caller_luma, caller_chroma) =
        caller.ok_or_else(|| Error::invalid("encoder picture size must be even"))?;

    band_pool::dispatch(
        input,
        worker_tasks,
        |source, scratch| {
            Band {
                source,
                identity,
                offsets,
                columns: &axes.columns,
                rows: &axes.rows,
                width,
                first: caller_first,
                luma: caller_luma,
                chroma: caller_chroma,
            }
            .run_into(&mut scratch.yuv);
        },
        |index, bytes| worker_targets[index].copy_from_worker(bytes),
    );
    Ok(())
}

enum Out<'a> {
    Interleaved(&'a mut [u8]),
    Planar(&'a mut [u8], &'a mut [u8]),
}

struct Band<'a> {
    source: &'a [u8],
    /// The source is already the destination size (a share at the source's resolution): no scaling taps.
    identity: bool,
    offsets: [usize; 3],
    columns: &'a Axis,
    rows: &'a Axis,
    width: usize,
    first: usize,
    luma: &'a mut [u8],
    chroma: Out<'a>,
}

impl Band<'_> {
    #[cfg(test)]
    fn run(self) {
        let mut scratch = YuvScratch::default();
        self.run_into(&mut scratch);
    }

    fn run_into(mut self, scratch: &mut YuvScratch) {
        let width = self.width;
        scratch.reset_frame(width);
        let bgra = self.offsets == [2, 1, 0];
        let pairs = self.luma.len() / width / 2;
        for pair in 0..pairs {
            let row = self.first + pair * 2;
            sample_row_into(
                self.source,
                self.identity,
                bgra,
                self.offsets,
                self.columns,
                self.rows,
                row,
                width,
                true,
                scratch,
            );
            sample_row_into(
                self.source,
                self.identity,
                bgra,
                self.offsets,
                self.columns,
                self.rows,
                row + 1,
                width,
                false,
                scratch,
            );
            let offset = pair * 2 * width;
            write_luma_row(
                &scratch.top_r,
                &scratch.top_g,
                &scratch.top_b,
                &mut self.luma[offset..offset + width],
            );
            write_luma_row(
                &scratch.bot_r,
                &scratch.bot_g,
                &scratch.bot_b,
                &mut self.luma[offset + width..offset + 2 * width],
            );
            let chroma_row = pair * width / 2;
            let half = width / 2;
            match &mut self.chroma {
                Out::Interleaved(uv) => write_chroma_interleaved(
                    &scratch.top_r,
                    &scratch.top_g,
                    &scratch.top_b,
                    &scratch.bot_r,
                    &scratch.bot_g,
                    &scratch.bot_b,
                    &mut uv[2 * chroma_row..2 * (chroma_row + half)],
                ),
                Out::Planar(plane_u, plane_v) => write_chroma_planar(
                    &scratch.top_r,
                    &scratch.top_g,
                    &scratch.top_b,
                    &scratch.bot_r,
                    &scratch.bot_g,
                    &scratch.bot_b,
                    &mut plane_u[chroma_row..chroma_row + half],
                    &mut plane_v[chroma_row..chroma_row + half],
                ),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sample_row_into(
    source: &[u8],
    identity: bool,
    bgra: bool,
    offsets: [usize; 3],
    columns: &Axis,
    rows: &Axis,
    row: usize,
    width: usize,
    into_top: bool,
    scratch: &mut YuvScratch,
) {
    let Some(y) = rows.tap(row) else {
        let (dst_r, dst_g, dst_b) = if into_top {
            (&mut scratch.top_r, &mut scratch.top_g, &mut scratch.top_b)
        } else {
            (&mut scratch.bot_r, &mut scratch.bot_g, &mut scratch.bot_b)
        };
        dst_r.fill(0);
        dst_g.fill(0);
        dst_b.fill(0);
        return;
    };
    if identity {
        let line = &source[y[0].0..][..width * 4];
        let (dst_r, dst_g, dst_b) = if into_top {
            (&mut scratch.top_r, &mut scratch.top_g, &mut scratch.top_b)
        } else {
            (&mut scratch.bot_r, &mut scratch.bot_g, &mut scratch.bot_b)
        };
        if bgra {
            unpack_identity::<true>(line, dst_r, dst_g, dst_b);
        } else {
            unpack_identity::<false>(line, dst_r, dst_g, dst_b);
        }
        return;
    }

    let col_start = columns.start;
    let col_end = columns.end;
    match y {
        [(row_off, row_w)] => {
            let slot = ensure_horiz_row(source, columns, bgra, offsets, *row_off, width, scratch);
            let (dst_r, dst_g, dst_b) = if into_top {
                (&mut scratch.top_r, &mut scratch.top_g, &mut scratch.top_b)
            } else {
                (&mut scratch.bot_r, &mut scratch.bot_g, &mut scratch.bot_b)
            };
            let cached = &scratch.cache[slot];
            let w0 = *row_w;
            if col_start > 0 {
                dst_r[..col_start].fill(0);
                dst_g[..col_start].fill(0);
                dst_b[..col_start].fill(0);
            }
            if col_end < width {
                dst_r[col_end..width].fill(0);
                dst_g[col_end..width].fill(0);
                dst_b[col_end..width].fill(0);
            }
            blend_vertical_1(
                &cached.r[col_start..col_end],
                &cached.g[col_start..col_end],
                &cached.b[col_start..col_end],
                w0,
                &mut dst_r[col_start..col_end],
                &mut dst_g[col_start..col_end],
                &mut dst_b[col_start..col_end],
            );
        }
        [(row_off0, row_w0), (row_off1, row_w1)] => {
            let slot0 = ensure_horiz_row(source, columns, bgra, offsets, *row_off0, width, scratch);
            let slot1 = ensure_horiz_row(source, columns, bgra, offsets, *row_off1, width, scratch);
            let (dst_r, dst_g, dst_b) = if into_top {
                (&mut scratch.top_r, &mut scratch.top_g, &mut scratch.top_b)
            } else {
                (&mut scratch.bot_r, &mut scratch.bot_g, &mut scratch.bot_b)
            };
            if col_start > 0 {
                dst_r[..col_start].fill(0);
                dst_g[..col_start].fill(0);
                dst_b[..col_start].fill(0);
            }
            if col_end < width {
                dst_r[col_end..width].fill(0);
                dst_g[col_end..width].fill(0);
                dst_b[col_end..width].fill(0);
            }
            if slot0 == slot1 {
                let cached = &scratch.cache[slot0];
                blend_vertical_1(
                    &cached.r[col_start..col_end],
                    &cached.g[col_start..col_end],
                    &cached.b[col_start..col_end],
                    row_w0 + row_w1,
                    &mut dst_r[col_start..col_end],
                    &mut dst_g[col_start..col_end],
                    &mut dst_b[col_start..col_end],
                );
            } else {
                let (c0, c1) = if slot0 < slot1 {
                    let (left, right) = scratch.cache.split_at_mut(slot1);
                    (&left[slot0], &right[0])
                } else {
                    let (left, right) = scratch.cache.split_at_mut(slot0);
                    (&right[0], &left[slot1])
                };
                blend_vertical_2(
                    &c0.r[col_start..col_end],
                    &c0.g[col_start..col_end],
                    &c0.b[col_start..col_end],
                    *row_w0,
                    &c1.r[col_start..col_end],
                    &c1.g[col_start..col_end],
                    &c1.b[col_start..col_end],
                    *row_w1,
                    &mut dst_r[col_start..col_end],
                    &mut dst_g[col_start..col_end],
                    &mut dst_b[col_start..col_end],
                );
            }
        }
        many => {
            if scratch.acc_r.len() != width {
                scratch.acc_r.resize(width, 0);
                scratch.acc_g.resize(width, 0);
                scratch.acc_b.resize(width, 0);
            }
            scratch.acc_r[col_start..col_end].fill(0);
            scratch.acc_g[col_start..col_end].fill(0);
            scratch.acc_b[col_start..col_end].fill(0);
            for &(row_off, row_w) in many {
                let slot = ensure_horiz_row(source, columns, bgra, offsets, row_off, width, scratch);
                let cached = &scratch.cache[slot];
                for x in col_start..col_end {
                    scratch.acc_r[x] += u32::from(cached.r[x]) * row_w;
                    scratch.acc_g[x] += u32::from(cached.g[x]) * row_w;
                    scratch.acc_b[x] += u32::from(cached.b[x]) * row_w;
                }
            }
            let (dst_r, dst_g, dst_b) = if into_top {
                (&mut scratch.top_r, &mut scratch.top_g, &mut scratch.top_b)
            } else {
                (&mut scratch.bot_r, &mut scratch.bot_g, &mut scratch.bot_b)
            };
            if col_start > 0 {
                dst_r[..col_start].fill(0);
                dst_g[..col_start].fill(0);
                dst_b[..col_start].fill(0);
            }
            if col_end < width {
                dst_r[col_end..width].fill(0);
                dst_g[col_end..width].fill(0);
                dst_b[col_end..width].fill(0);
            }
            for x in col_start..col_end {
                dst_r[x] = ((scratch.acc_r[x] + 32_768) >> 16) as u16;
                dst_g[x] = ((scratch.acc_g[x] + 32_768) >> 16) as u16;
                dst_b[x] = ((scratch.acc_b[x] + 32_768) >> 16) as u16;
            }
        }
    }
}

fn ensure_horiz_row(
    source: &[u8],
    columns: &Axis,
    bgra: bool,
    offsets: [usize; 3],
    row_offset: usize,
    width: usize,
    scratch: &mut YuvScratch,
) -> usize {
    scratch.clock = scratch.clock.wrapping_add(1);
    let stamp = scratch.clock;
    if let Some(hit) = scratch
        .cache
        .iter()
        .position(|slot| slot.row_offset == row_offset)
    {
        scratch.cache[hit].stamp = stamp;
        return hit;
    }
    let victim = scratch
        .cache
        .iter()
        .enumerate()
        .min_by_key(|(_, slot)| (slot.row_offset != usize::MAX, slot.stamp))
        .map_or(0, |(idx, _)| idx);
    let slot = &mut scratch.cache[victim];
    slot.row_offset = row_offset;
    slot.stamp = stamp;
    let line = &source[row_offset..row_offset + columns.max_src_bytes];
    filter_horiz_row(
        line,
        columns,
        bgra,
        offsets,
        width,
        &mut slot.r,
        &mut slot.g,
        &mut slot.b,
    );
    victim
}

fn unpack_identity<const BGRA: bool>(
    line: &[u8],
    dst_r: &mut [u16],
    dst_g: &mut [u16],
    dst_b: &mut [u16],
) {
    let [ri, gi, bi] = if BGRA { [2, 1, 0] } else { [0, 1, 2] };
    for (i, px) in line.chunks_exact(4).enumerate() {
        dst_r[i] = u16::from(px[ri]);
        dst_g[i] = u16::from(px[gi]);
        dst_b[i] = u16::from(px[bi]);
    }
}

#[allow(clippy::too_many_arguments)]
fn filter_horiz_row(
    line: &[u8],
    columns: &Axis,
    bgra: bool,
    offsets: [usize; 3],
    _width: usize,
    dst_r: &mut [u16],
    dst_g: &mut [u16],
    dst_b: &mut [u16],
) {
    let start = columns.start;
    let end = columns.end;
    if let Some(pairs) = columns.fast_pairs.as_deref() {
        let pixels = line.as_chunks::<4>().0;
        let out_r = &mut dst_r[start..end];
        let out_g = &mut dst_g[start..end];
        let out_b = &mut dst_b[start..end];
        if bgra {
            filter_horiz_pairs::<true>(pixels, pairs, out_r, out_g, out_b);
        } else {
            filter_horiz_pairs::<false>(pixels, pairs, out_r, out_g, out_b);
        }
        return;
    }
    let [ri, gi, bi] = offsets;
    for (col, tap) in columns.taps.iter().enumerate() {
        let mut r = 0u32;
        let mut g = 0u32;
        let mut b = 0u32;
        for &(col_off, col_w) in &columns.spans[tap.first..tap.first + tap.len] {
            let px = &line[col_off..col_off + 4];
            r += u32::from(px[ri]) * col_w;
            g += u32::from(px[gi]) * col_w;
            b += u32::from(px[bi]) * col_w;
        }
        dst_r[start + col] = r as u16;
        dst_g[start + col] = g as u16;
        dst_b[start + col] = b as u16;
    }
}

fn filter_horiz_pairs<const BGRA: bool>(
    pixels: &[[u8; 4]],
    pairs: &[(usize, usize, u16, u16)],
    out_r: &mut [u16],
    out_g: &mut [u16],
    out_b: &mut [u16],
) {
    let [ri, gi, bi] = if BGRA { [2, 1, 0] } else { [0, 1, 2] };
    for (((&(i0, i1, w0, w1), dst_r), dst_g), dst_b) in pairs
        .iter()
        .zip(out_r)
        .zip(out_g)
        .zip(out_b)
    {
        let p0 = pixels[i0];
        let p1 = pixels[i1];
        *dst_r = u16::from(p0[ri]) * w0 + u16::from(p1[ri]) * w1;
        *dst_g = u16::from(p0[gi]) * w0 + u16::from(p1[gi]) * w1;
        *dst_b = u16::from(p0[bi]) * w0 + u16::from(p1[bi]) * w1;
    }
}

fn blend_vertical_1(
    src_r: &[u16],
    src_g: &[u16],
    src_b: &[u16],
    w0: u32,
    dst_r: &mut [u16],
    dst_g: &mut [u16],
    dst_b: &mut [u16],
) {
    if w0 == 256 {
        for (s, d) in src_r.iter().zip(dst_r) {
            *d = (*s + 128) >> 8;
        }
        for (s, d) in src_g.iter().zip(dst_g) {
            *d = (*s + 128) >> 8;
        }
        for (s, d) in src_b.iter().zip(dst_b) {
            *d = (*s + 128) >> 8;
        }
        return;
    }
    for (s, d) in src_r.iter().zip(dst_r) {
        *d = ((u32::from(*s) * w0 + 32_768) >> 16) as u16;
    }
    for (s, d) in src_g.iter().zip(dst_g) {
        *d = ((u32::from(*s) * w0 + 32_768) >> 16) as u16;
    }
    for (s, d) in src_b.iter().zip(dst_b) {
        *d = ((u32::from(*s) * w0 + 32_768) >> 16) as u16;
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_vertical_2(
    src0_r: &[u16],
    src0_g: &[u16],
    src0_b: &[u16],
    w0: u32,
    src1_r: &[u16],
    src1_g: &[u16],
    src1_b: &[u16],
    w1: u32,
    dst_r: &mut [u16],
    dst_g: &mut [u16],
    dst_b: &mut [u16],
) {
    for ((&a, &b), d) in src0_r.iter().zip(src1_r).zip(dst_r) {
        *d = ((u32::from(a) * w0 + u32::from(b) * w1 + 32_768) >> 16) as u16;
    }
    for ((&a, &b), d) in src0_g.iter().zip(src1_g).zip(dst_g) {
        *d = ((u32::from(a) * w0 + u32::from(b) * w1 + 32_768) >> 16) as u16;
    }
    for ((&a, &b), d) in src0_b.iter().zip(src1_b).zip(dst_b) {
        *d = ((u32::from(a) * w0 + u32::from(b) * w1 + 32_768) >> 16) as u16;
    }
}

fn write_luma_row(r: &[u16], g: &[u16], b: &[u16], out: &mut [u8]) {
    for (((&rv, &gv), &bv), dst) in r.iter().zip(g).zip(b).zip(out) {
        *dst = (((66 * rv + 129 * gv + 25 * bv + 128) >> 8) + 16) as u8;
    }
}

#[allow(clippy::too_many_arguments)]
fn write_chroma_interleaved(
    top_r: &[u16],
    top_g: &[u16],
    top_b: &[u16],
    bot_r: &[u16],
    bot_g: &[u16],
    bot_b: &[u16],
    uv_out: &mut [u8],
) {
    for (((((tr, tg), tb), (br, bg)), bb), uv) in top_r
        .chunks_exact(2)
        .zip(top_g.chunks_exact(2))
        .zip(top_b.chunks_exact(2))
        .zip(bot_r.chunks_exact(2).zip(bot_g.chunks_exact(2)))
        .zip(bot_b.chunks_exact(2))
        .zip(uv_out.chunks_exact_mut(2))
    {
        let r = ((tr[0] + tr[1] + br[0] + br[1] + 2) >> 2) as i32;
        let g = ((tg[0] + tg[1] + bg[0] + bg[1] + 2) >> 2) as i32;
        let b = ((tb[0] + tb[1] + bb[0] + bb[1] + 2) >> 2) as i32;
        let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
        let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
        uv[0] = u.clamp(0, 255) as u8;
        uv[1] = v.clamp(0, 255) as u8;
    }
}

#[allow(clippy::too_many_arguments)]
fn write_chroma_planar(
    top_r: &[u16],
    top_g: &[u16],
    top_b: &[u16],
    bot_r: &[u16],
    bot_g: &[u16],
    bot_b: &[u16],
    u_out: &mut [u8],
    v_out: &mut [u8],
) {
    for ((((((tr, tg), tb), (br, bg)), bb), u_dst), v_dst) in top_r
        .chunks_exact(2)
        .zip(top_g.chunks_exact(2))
        .zip(top_b.chunks_exact(2))
        .zip(bot_r.chunks_exact(2).zip(bot_g.chunks_exact(2)))
        .zip(bot_b.chunks_exact(2))
        .zip(u_out)
        .zip(v_out)
    {
        let r = ((tr[0] + tr[1] + br[0] + br[1] + 2) >> 2) as i32;
        let g = ((tg[0] + tg[1] + bg[0] + bg[1] + 2) >> 2) as i32;
        let b = ((tb[0] + tb[1] + bb[0] + bb[1] + 2) >> 2) as i32;
        let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
        let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
        *u_dst = u.clamp(0, 255) as u8;
        *v_dst = v.clamp(0, 255) as u8;
    }
}

/// Interleaves tight I420 planes into NV12, or back. Adapted from Serein's `screen.rs` (`i420_to_nv12`).
pub(crate) fn i420_to_nv12(i420: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let (luma, chroma) = planes(i420, width, height)?;
    let (u, v) = chroma.split_at(chroma.len() / 2);
    let mut out = Vec::with_capacity(i420.len());
    out.extend_from_slice(luma);
    out.extend(u.iter().zip(v).flat_map(|(&u, &v)| [u, v]));
    Ok(out)
}

pub(crate) fn nv12_to_i420(nv12: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let (luma, chroma) = planes(nv12, width, height)?;
    let mut out = Vec::with_capacity(nv12.len());
    out.extend_from_slice(luma);
    out.extend(chroma.chunks_exact(2).map(|pair| pair[0]));
    out.extend(chroma.chunks_exact(2).map(|pair| pair[1]));
    Ok(out)
}

fn planes(data: &[u8], width: usize, height: usize) -> Result<(&[u8], &[u8])> {
    if width == 0
        || height == 0
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || data.len() != width * height * 3 / 2
    {
        return Err(Error::invalid("4:2:0 planes do not match the picture size"));
    }
    Ok(data.split_at(width * height))
}

/// Box-filter `frame` down to fit `max_width` x `max_height`, keeping the aspect ratio and never scaling up. Each
/// destination pixel averages the source pixels it covers, so a thumbnail a tenth the size does not alias.
pub(crate) fn downscale_rgba(frame: Raw<'_>, max_width: u32, max_height: u32) -> Result<Picture> {
    frame.validate()?;
    let (width, height) = fit_size(
        frame.width as u32,
        frame.height as u32,
        max_width,
        max_height,
    );
    let (width, height) = (width as usize, height as usize);
    let [r, g, b] = frame.order.offsets();
    let mut out = vec![0u8; width * height * 4];
    for (y, row) in out.chunks_exact_mut(width * 4).enumerate() {
        let y0 = y * frame.height / height;
        let y1 = ((y + 1) * frame.height / height).max(y0 + 1);
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let x0 = x * frame.width / width;
            let x1 = ((x + 1) * frame.width / width).max(x0 + 1);
            let mut sum = [0u64; 3];
            for sy in y0..y1 {
                let line = &frame.data[sy * frame.stride..];
                for sx in x0..x1 {
                    let at = sx * 4;
                    sum[0] += u64::from(line[at + r]);
                    sum[1] += u64::from(line[at + g]);
                    sum[2] += u64::from(line[at + b]);
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            pixel.copy_from_slice(&[
                ((sum[0] + count / 2) / count) as u8,
                ((sum[1] + count / 2) / count) as u8,
                ((sum[2] + count / 2) / count) as u8,
                255,
            ]);
        }
    }
    Picture::rgba(width as u32, height as u32, out)
        .ok_or_else(|| Error::failed("downscaled picture has the wrong size"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: usize, height: usize, stride: usize, bgra: [u8; 4]) -> Vec<u8> {
        let mut data = vec![0xee; stride * height];
        for row in data.chunks_exact_mut(stride) {
            for pixel in row[..width * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&bgra);
            }
        }
        data
    }

    fn raw(data: &[u8], width: usize, height: usize, stride: usize, order: PixelOrder) -> Raw<'_> {
        Raw {
            width,
            height,
            stride,
            order,
            data,
        }
    }

    #[test]
    fn scales_letterboxes_and_matches_bt601_limited_range() {
        // Padded 4:3 red source into 16:9: a red picture between black pillars, in both layouts.
        let data = solid(64, 48, 64 * 4 + 12, [0, 0, 255, 255]);
        let frame = raw(&data, 64, 48, 64 * 4 + 12, PixelOrder::Bgra);
        for chroma in [Chroma::Interleaved, Chroma::Planar] {
            let (width, height) = (128, 72);
            let mut out = vec![0; width * height * 3 / 2];
            to_yuv420(frame, width, height, chroma, &mut out).unwrap();
            let (y, uv) = out.split_at(width * height);
            assert_eq!(y[36 * width + 64], 82);
            assert_eq!(y[36 * width], 16);
            let (u, v) = match chroma {
                Chroma::Interleaved => (uv[18 * width + 64], uv[18 * width + 65]),
                Chroma::Planar => (uv[18 * 64 + 32], uv[width * height / 4 + 18 * 64 + 32]),
            };
            assert_eq!((u, v), (90, 240));
            let black = match chroma {
                Chroma::Interleaved => (uv[18 * width], uv[18 * width + 1]),
                Chroma::Planar => (uv[18 * 64], uv[width * height / 4 + 18 * 64]),
            };
            assert_eq!(black, (128, 128));
        }
    }

    #[test]
    fn rgba_and_bgra_sources_give_the_same_picture() {
        let bgra = solid(8, 8, 32, [10, 200, 30, 255]);
        let rgba = solid(8, 8, 32, [30, 200, 10, 255]);
        let (mut a, mut b) = (vec![0; 96], vec![0; 96]);
        to_yuv420(
            raw(&bgra, 8, 8, 32, PixelOrder::Bgra),
            8,
            8,
            Chroma::Planar,
            &mut a,
        )
        .unwrap();
        to_yuv420(
            raw(&rgba, 8, 8, 32, PixelOrder::Rgba),
            8,
            8,
            Chroma::Planar,
            &mut b,
        )
        .unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn identity_size_keeps_a_sharp_edge_and_bad_sizes_fail() {
        let mut data = solid(4, 2, 16, [0, 0, 0, 255]);
        data[4..8].copy_from_slice(&[255, 255, 255, 255]);
        let frame = raw(&data, 4, 2, 16, PixelOrder::Bgra);
        let mut out = vec![0; 12];
        to_yuv420(frame, 4, 2, Chroma::Planar, &mut out).unwrap();
        assert_eq!(&out[..4], &[16, 235, 16, 16]);
        assert!(to_yuv420(frame, 3, 2, Chroma::Planar, &mut out).is_err());
        assert!(to_yuv420(frame, 4, 2, Chroma::Planar, &mut out[..11]).is_err());
        // A buffer shorter than stride * height is refused instead of read past.
        assert!(
            to_yuv420(
                raw(&data[..20], 4, 2, 16, PixelOrder::Bgra),
                4,
                2,
                Chroma::Planar,
                &mut out
            )
            .is_err()
        );
    }

    #[test]
    fn banded_conversion_equals_a_single_band() {
        let (width, height) = (320, 180);
        let mut data = solid(333, 250, 333 * 4, [0; 4]);
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (index * 31 % 251) as u8;
        }
        let frame = raw(&data, 333, 250, 333 * 4, PixelOrder::Bgra);
        let mut banded = vec![0; width * height * 3 / 2];
        to_yuv420(frame, width, height, Chroma::Interleaved, &mut banded).unwrap();
        let columns = Axis::new(333, 240, width, 4);
        let rows = Axis::new(250, 180, height, frame.stride);
        let mut single = vec![0; width * height * 3 / 2];
        let (luma, uv) = single.split_at_mut(width * height);
        Band {
            source: &data,
            identity: false,
            offsets: PixelOrder::Bgra.offsets(),
            columns: &columns,
            rows: &rows,
            width,
            first: 0,
            luma,
            chroma: Out::Interleaved(uv),
        }
        .run();
        assert!(banded == single);
    }

    #[test]
    fn the_same_size_fast_path_equals_the_scaling_path() {
        let (width, height) = (256, 130);
        let mut data = solid(width, height, width * 4, [0; 4]);
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (index * 37 % 253) as u8;
        }
        for chroma in [Chroma::Interleaved, Chroma::Planar] {
            let frame = raw(&data, width, height, width * 4, PixelOrder::Rgba);
            let mut fast = vec![0; width * height * 3 / 2];
            to_yuv420(frame, width, height, chroma, &mut fast).unwrap();
            let columns = Axis::new(width, width, width, 4);
            let rows = Axis::new(height, height, height, frame.stride);
            let mut slow = vec![0; width * height * 3 / 2];
            let (luma, rest) = slow.split_at_mut(width * height);
            let out = match chroma {
                Chroma::Interleaved => Out::Interleaved(rest),
                Chroma::Planar => {
                    let (u, v) = rest.split_at_mut(width * height / 4);
                    Out::Planar(u, v)
                }
            };
            Band {
                source: &data,
                identity: false,
                offsets: PixelOrder::Rgba.offsets(),
                columns: &columns,
                rows: &rows,
                width,
                first: 0,
                luma,
                chroma: out,
            }
            .run();
            assert!(fast == slow, "{chroma:?}");
        }
    }

    #[test]
    fn planar_shuffles_round_trip() {
        let mut nv12 = [0; 12];
        nv12[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        nv12[8..].copy_from_slice(&[9, 11, 10, 12]);
        let i420 = nv12_to_i420(&nv12, 4, 2).unwrap();
        assert_eq!(i420, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(i420_to_nv12(&i420, 4, 2).unwrap(), nv12);
        assert!(nv12_to_i420(&nv12[..11], 4, 2).is_err());
        assert!(i420_to_nv12(&i420, 3, 2).is_err());
    }

    #[test]
    fn fit_size_keeps_aspect_and_never_scales_up() {
        assert_eq!(fit_size(1920, 1080, 320, 320), (320, 180));
        assert_eq!(fit_size(1080, 1920, 320, 320), (180, 320));
        assert_eq!(fit_size(100, 50, 320, 320), (100, 50));
        assert_eq!(fit_size(3840, 2160, 1, 1), (1, 1));
        assert_eq!(fit_size(0, 5, 10, 10), (1, 1));
        assert_eq!(fit_size(10000, 10, 100, 100), (100, 1));
    }

    #[test]
    fn thumbnails_average_the_pixels_they_cover() {
        // A 4x2 BGRA picture, left half black and right half white, halved to 2x1 and quartered to 1x1.
        let mut data = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 2..4 {
                data[(y * 4 + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let frame = raw(&data, 4, 2, 16, PixelOrder::Bgra);
        let half = downscale_rgba(frame, 2, 1).unwrap();
        assert_eq!((half.width, half.height), (2, 1));
        assert_eq!(half.cpu_bytes().unwrap(), &[0, 0, 0, 255, 255, 255, 255, 255]);
        let one = downscale_rgba(frame, 1, 1).unwrap();
        assert_eq!(one.cpu_bytes().unwrap(), &[128, 128, 128, 255]);
        // Channels land in RGBA order whatever the source order was.
        let blue_bgra = vec![255, 0, 0, 255];
        let pixel = downscale_rgba(raw(&blue_bgra, 1, 1, 4, PixelOrder::Bgra), 8, 8).unwrap();
        assert_eq!(pixel.cpu_bytes().unwrap(), &[0, 0, 255, 255]);
    }

    #[test]
    fn vec_conversion_matches_slice_path_and_preserves_caller_buffer() {
        let (width, height) = (512, 288);
        let mut owned = solid(width, height, width * 4, [40, 120, 200, 255]);
        let ptr = owned.as_ptr();
        let cap = owned.capacity();
        let mut expected = vec![0; width * height * 3 / 2];
        let mut actual = vec![0; width * height * 3 / 2];
        for chroma in [Chroma::Interleaved, Chroma::Planar] {
            let frame = raw(&owned, width, height, width * 4, PixelOrder::Bgra);
            to_yuv420(frame, width, height, chroma, &mut expected).unwrap();
            to_yuv420_vec(
                &mut owned,
                SourceMeta {
                    width,
                    height,
                    stride: width * 4,
                    order: PixelOrder::Bgra,
                },
                width,
                height,
                chroma,
                &mut actual,
            )
            .unwrap();
            assert_eq!(owned.as_ptr(), ptr);
            assert_eq!(owned.capacity(), cap);
            assert!(actual == expected, "{chroma:?}");
        }
    }

    /// Screen text through the downscaler, against the exact area average of the same text. Bilinear on a
    /// shrink drops one-pixel strokes between its taps; the area path keeps every stroke at its true weight.
    #[test]
    fn shrinking_text_keeps_its_strokes() {
        let text = |width: usize, height: usize| {
            let mut data = solid(width, height, width * 4, [255, 255, 255, 255]);
            let mut seed = 0x2545_f491_u32;
            for glyph_y in (4..height - 14).step_by(16) {
                for glyph_x in (4..width - 9).step_by(9) {
                    for y in 0..12 {
                        for x in 0..7 {
                            seed ^= seed << 13;
                            seed ^= seed >> 17;
                            seed ^= seed << 5;
                            if (x == 0 || y == 0 || x == 6 || y == 11 || x == y / 2)
                                && seed.is_multiple_of(3)
                            {
                                let at = ((glyph_y + y) * width + glyph_x + x) * 4;
                                data[at..at + 4].copy_from_slice(&[30, 30, 30, 255]);
                            }
                        }
                    }
                }
            }
            data
        };
        let psnr = |source: (usize, usize), destination: (usize, usize), area: bool| {
            let data = text(source.0, source.1);
            let (width, height) = destination;
            let columns = Axis::with_filter(source.0, width, width, 4, area);
            let rows = Axis::with_filter(source.1, height, height, source.0 * 4, area);
            let mut out = vec![0; width * height * 3 / 2];
            let (luma_out, uv) = out.split_at_mut(width * height);
            Band {
                source: &data,
                identity: false,
                offsets: PixelOrder::Bgra.offsets(),
                columns: &columns,
                rows: &rows,
                width,
                first: 0,
                luma: luma_out,
                chroma: Out::Interleaved(uv),
            }
            .run();
            let rx = source.0 as f64 / width as f64;
            let ry = source.1 as f64 / height as f64;
            let cover = |index: usize, pixel: usize, ratio: f64| {
                ((index + 1) as f64 * ratio).min(pixel as f64 + 1.0)
                    - (index as f64 * ratio).max(pixel as f64)
            };
            let mut error = 0.0;
            for y in 0..height {
                for x in 0..width {
                    let (mut sum, mut total) = (0.0, 0.0);
                    let rows =
                        (y as f64 * ry).floor() as usize..((y + 1) as f64 * ry).ceil() as usize;
                    for sy in rows {
                        let columns =
                            (x as f64 * rx).floor() as usize..((x + 1) as f64 * rx).ceil() as usize;
                        for sx in columns {
                            let weight = cover(y, sy, ry) * cover(x, sx, rx);
                            let at = (sy * source.0 + sx) * 4;
                            let [b, g, r] = [0, 1, 2].map(|i| f64::from(data[at + i]));
                            sum += (16.0 + (66.0 * r + 129.0 * g + 25.0 * b) / 256.0) * weight;
                            total += weight;
                        }
                    }
                    let difference = f64::from(out[y * width + x]) - sum / total;
                    error += difference * difference;
                }
            }
            10.0 * (255.0 * 255.0 / (error / (width * height) as f64)).log10()
        };
        for (source, destination) in [
            // The ratios of 2160p, 1440p and 1080p shares sent at 1080p or 720p, on small frames.
            ((768, 432), (384, 216)),
            ((480, 270), (320, 180)),
            ((640, 360), (480, 270)),
            ((500, 280), (400, 224)),
            ((768, 432), (256, 144)),
            ((640, 360), (160, 90)),
        ] {
            let bilinear = psnr(source, destination, false);
            let area = psnr(source, destination, true);
            eprintln!(
                "{source:?} -> {destination:?}: bilinear {bilinear:.1} dB, area {area:.1} dB"
            );
            let ratio = source.0 as f64 / destination.0 as f64;
            let chosen = Axis::new(source.0, destination.0, destination.0, 4).spans;
            let expected = Axis::with_filter(
                source.0,
                destination.0,
                destination.0,
                4,
                ratio > AREA_RATIO,
            );
            assert!(chosen == expected.spans, "{source:?}");
            if ratio > AREA_RATIO {
                // Exactly 2:1 the two filters are the same average.
                assert!(area >= bilinear - 0.01, "{source:?}: {area} vs {bilinear}");
                assert!(area > 55.0, "{source:?}: {area}");
            }
        }
    }

    #[test]
    fn separable_converter_is_bit_exact_against_reference_scalar() {
        #[allow(clippy::too_many_arguments)]
        fn reference(
            src: &[u8],
            src_w: usize,
            src_h: usize,
            stride: usize,
            order: PixelOrder,
            dst_w: usize,
            dst_h: usize,
            chroma: Chroma,
        ) -> Vec<u8> {
            let scale = (dst_w as f64 / src_w as f64).min(dst_h as f64 / src_h as f64);
            let sw = ((src_w as f64 * scale).round() as usize).clamp(1, dst_w);
            let sh = ((src_h as f64 * scale).round() as usize).clamp(1, dst_h);
            let columns = Axis::new(src_w, sw, dst_w, 4);
            let rows = Axis::new(src_h, sh, dst_h, stride);
            let offsets = order.offsets();
            let sample = |row: usize, out: &mut [[u32; 3]]| {
                let Some(y) = rows.tap(row) else {
                    out.fill([0; 3]);
                    return;
                };
                for (column, rgb) in out.iter_mut().enumerate() {
                    let Some(x) = columns.tap(column) else {
                        *rgb = [0; 3];
                        continue;
                    };
                    let mut sum = [0u32; 3];
                    for &(row_off, row_w) in y {
                        let line = &src[row_off..];
                        let mut across = [0u32; 3];
                        for &(col_off, col_w) in x {
                            let pixel = &line[col_off..col_off + 4];
                            for c in 0..3 {
                                across[c] += u32::from(pixel[offsets[c]]) * col_w;
                            }
                        }
                        for c in 0..3 {
                            sum[c] += across[c] * row_w;
                        }
                    }
                    *rgb = sum.map(|t| (t + 32_768) >> 16);
                }
            };
            let mut out = vec![0u8; dst_w * dst_h * 3 / 2];
            let (luma_plane, chroma_plane) = out.split_at_mut(dst_w * dst_h);
            let mut top = vec![[0u32; 3]; dst_w];
            let mut bot = vec![[0u32; 3]; dst_w];
            for pair in 0..dst_h / 2 {
                sample(pair * 2, &mut top);
                sample(pair * 2 + 1, &mut bot);
                for x in 0..dst_w {
                    let l = |[r, g, b]: [u32; 3]| (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
                    luma_plane[pair * 2 * dst_w + x] = l(top[x]);
                    luma_plane[(pair * 2 + 1) * dst_w + x] = l(bot[x]);
                }
                for x in 0..dst_w / 2 {
                    let mut sum = [0u32; 3];
                    for rgb in [top[2 * x], top[2 * x + 1], bot[2 * x], bot[2 * x + 1]] {
                        for c in 0..3 {
                            sum[c] += rgb[c];
                        }
                    }
                    let [r, g, b] = sum.map(|t| ((t + 2) / 4) as i32);
                    let u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
                    let v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
                    match chroma {
                        Chroma::Interleaved => {
                            chroma_plane[2 * (pair * (dst_w / 2) + x)] = u;
                            chroma_plane[2 * (pair * (dst_w / 2) + x) + 1] = v;
                        }
                        Chroma::Planar => {
                            chroma_plane[pair * (dst_w / 2) + x] = u;
                            chroma_plane[dst_w * dst_h / 4 + pair * (dst_w / 2) + x] = v;
                        }
                    }
                }
            }
            out
        }

        for (src_w, src_h, dst_w, dst_h) in [
            (256, 144, 192, 108),
            (192, 108, 192, 108),
            (100, 60, 160, 90),
            (300, 100, 120, 120),
        ] {
            let stride = src_w * 4 + 16;
            let mut src = vec![0u8; stride * src_h];
            for (i, byte) in src.iter_mut().enumerate() {
                *byte = ((i * 73 + 19) % 251) as u8;
            }
            for order in [PixelOrder::Bgra, PixelOrder::Rgba] {
                for chroma in [Chroma::Interleaved, Chroma::Planar] {
                    let expected =
                        reference(&src, src_w, src_h, stride, order, dst_w, dst_h, chroma);
                    let mut actual = vec![0u8; dst_w * dst_h * 3 / 2];
                    to_yuv420(
                        raw(&src, src_w, src_h, stride, order),
                        dst_w,
                        dst_h,
                        chroma,
                        &mut actual,
                    )
                    .unwrap();
                    assert_eq!(
                        actual, expected,
                        "{src_w}x{src_h} -> {dst_w}x{dst_h} {order:?} {chroma:?}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "measures 2560x1440 -> 1920x1080 BGRA->NV12 conversion speed"]
    fn bench_1440p_to_1080p_nv12() {
        let (sw, sh, dw, dh) = (2560, 1440, 1920, 1080);
        let mut src = vec![0u8; sw * sh * 4];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i * 31 % 251) as u8;
        }
        let mut dst = vec![0u8; dw * dh * 3 / 2];
        let meta = SourceMeta {
            width: sw,
            height: sh,
            stride: sw * 4,
            order: PixelOrder::Bgra,
        };
        let raw_frame = raw(&src, sw, sh, sw * 4, PixelOrder::Bgra);
        // Warm up thread pool & axis cache.
        for _ in 0..4 {
            to_yuv420(raw_frame, dw, dh, Chroma::Interleaved, &mut dst).unwrap();
        }
        let frames = 60;
        let start = std::time::Instant::now();
        for _ in 0..frames {
            to_yuv420(raw(&src, sw, sh, sw * 4, PixelOrder::Bgra), dw, dh, Chroma::Interleaved, &mut dst).unwrap();
        }
        let slice_ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        let start = std::time::Instant::now();
        for _ in 0..frames {
            to_yuv420_vec(&mut src, meta, dw, dh, Chroma::Interleaved, &mut dst).unwrap();
        }
        let vec_ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        println!(
            "convert BGRA->NV12 {sw}x{sh} -> {dw}x{dh}: slice={slice_ms:.2} ms/frame, vec={vec_ms:.2} ms/frame"
        );
    }
}
