//! Pictures in the layout a decoder or capture API hands over. Planar YUV stays planar so a renderer can convert colour
//! on the GPU; [`Picture::to_rgba`] is the CPU path for the preview, tests and thumbnails.
//!
//! Colour is BT.601 limited range (luma 16-235, chroma 16-240) everywhere: that is what WebRTC assumes for camera and
//! Go Live H.264 and what Serein converts with. Adapted from Serein's `crates/platform/src/video/picture.rs` (MIT OR
//! Apache-2.0), with the matrix and range fixed instead of carried per picture. The encoders here write no VUI colour
//! description, so a viewer makes the same assumption.

/// Plane layout of [`Picture`]; every plane is tightly packed, row after row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// One plane of 4-byte RGBA pixels; alpha is opaque.
    Rgba,
    /// Full-size luma, then half-size interleaved Cb/Cr pairs.
    Nv12,
    /// Full-size luma, then half-size Cb, then half-size Cr.
    I420,
}

impl Layout {
    /// Exact byte length of a `width` x `height` picture, or `None` on overflow.
    pub fn len(self, width: u32, height: u32) -> Option<usize> {
        let (width, height) = (width as usize, height as usize);
        let luma = width.checked_mul(height)?;
        let chroma = width.div_ceil(2).checked_mul(height.div_ceil(2))?;
        match self {
            Self::Rgba => luma.checked_mul(4),
            Self::Nv12 | Self::I420 => luma.checked_add(chroma.checked_mul(2)?),
        }
    }
}

/// Tightly packed plane bytes of a [`Picture`], either borrowed directly from CPU storage or backed by a cached
/// GPU readback without an extra copy.
#[derive(Clone, Debug)]
pub enum PictureData<'a> {
    Borrowed(&'a [u8]),
    Shared(std::sync::Arc<[u8]>),
}

impl std::ops::Deref for PictureData<'_> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }
}

impl AsRef<[u8]> for PictureData<'_> {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq<[u8]> for PictureData<'_> {
    fn eq(&self, other: &[u8]) -> bool {
        &**self == other
    }
}

impl<const N: usize> PartialEq<[u8; N]> for PictureData<'_> {
    fn eq(&self, other: &[u8; N]) -> bool {
        &**self == other.as_slice()
    }
}

#[derive(Clone)]
enum PictureStorage {
    Cpu(Vec<u8>),
    #[cfg(windows)]
    GpuNv12(crate::decode::SharedNv12Handle),
}

/// One picture in either tightly packed CPU storage or (on Windows) a zero-copy shared D3D11 NV12 texture slot.
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub layout: Layout,
    storage: PictureStorage,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("Picture");
        s.field("width", &self.width)
            .field("height", &self.height)
            .field("layout", &self.layout);
        match &self.storage {
            PictureStorage::Cpu(data) => s.field("cpu_bytes", &data.len()),
            #[cfg(windows)]
            PictureStorage::GpuNv12(handle) => s.field("gpu_nv12", handle),
        };
        s.finish()
    }
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        if self.width != other.width || self.height != other.height || self.layout != other.layout {
            return false;
        }
        match (&self.storage, &other.storage) {
            (PictureStorage::Cpu(a), PictureStorage::Cpu(b)) => a == b,
            #[cfg(windows)]
            (PictureStorage::GpuNv12(a), PictureStorage::GpuNv12(b)) if a.same_frame(b) => true,
            #[cfg(windows)]
            _ => match (self.materialize(), other.materialize()) {
                (Some(a), Some(b)) => *a == *b,
                _ => false,
            },
        }
    }
}

impl Eq for Picture {}

/// BT.601 limited range, as `rgb = row.xyz . [y, cb, cr] + row.w` over 0-1 samples.
const COEFFICIENTS: [[f32; 4]; 3] = {
    const KR: f32 = 0.299;
    const KB: f32 = 0.114;
    const KG: f32 = 1.0 - KR - KB;
    const LUMA_SCALE: f32 = 255.0 / 219.0;
    const LUMA_OFFSET: f32 = -16.0 / 219.0;
    const CHROMA_SCALE: f32 = 255.0 / 224.0;
    const CHROMA_OFFSET: f32 = -128.0 / 224.0;
    const CR_R: f32 = 2.0 * (1.0 - KR);
    const CB_B: f32 = 2.0 * (1.0 - KB);
    const CB_G: f32 = 2.0 * KB * (1.0 - KB) / KG;
    const CR_G: f32 = 2.0 * KR * (1.0 - KR) / KG;
    [
        [
            LUMA_SCALE,
            0.0,
            CR_R * CHROMA_SCALE,
            LUMA_OFFSET + CR_R * CHROMA_OFFSET,
        ],
        [
            LUMA_SCALE,
            -CB_G * CHROMA_SCALE,
            -CR_G * CHROMA_SCALE,
            LUMA_OFFSET - (CB_G + CR_G) * CHROMA_OFFSET,
        ],
        [
            LUMA_SCALE,
            CB_B * CHROMA_SCALE,
            0.0,
            LUMA_OFFSET + CB_B * CHROMA_OFFSET,
        ],
    ]
};

impl Picture {
    /// Builds a CPU-backed picture from raw plane bytes without validating length (use [`Picture::is_valid`] or
    /// typed constructors such as [`Picture::rgba`] / [`Picture::nv12`] / [`Picture::i420`] when validating).
    pub fn from_bytes(width: u32, height: u32, layout: Layout, data: Vec<u8>) -> Self {
        Self {
            width,
            height,
            layout,
            storage: PictureStorage::Cpu(data),
        }
    }

    /// An RGBA picture, or `None` when `data` is not exactly `width * height * 4` bytes.
    pub fn rgba(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let picture = Self::from_bytes(width, height, Layout::Rgba, data);
        picture.is_valid().then_some(picture)
    }

    /// A tightly packed NV12 picture, or `None` when `data` does not match `width` x `height`.
    pub fn nv12(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let picture = Self::from_bytes(width, height, Layout::Nv12, data);
        picture.is_valid().then_some(picture)
    }

    /// A tightly packed I420 picture, or `None` when `data` does not match `width` x `height`.
    pub fn i420(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let picture = Self::from_bytes(width, height, Layout::I420, data);
        picture.is_valid().then_some(picture)
    }

    /// A zero-copy shared D3D11 NV12 picture referencing an active slot lease.
    #[cfg(windows)]
    pub(crate) fn gpu_nv12(handle: crate::decode::SharedNv12Handle) -> Self {
        Self {
            width: handle.width(),
            height: handle.height(),
            layout: Layout::Nv12,
            storage: PictureStorage::GpuNv12(handle),
        }
    }

    /// Whether this picture is backed by a GPU texture handle rather than CPU RAM.
    pub fn is_gpu(&self) -> bool {
        match &self.storage {
            PictureStorage::Cpu(_) => false,
            #[cfg(windows)]
            PictureStorage::GpuNv12(_) => true,
        }
    }

    /// The underlying shared D3D11 NV12 handle when this picture is GPU-backed. Never triggers CPU readback.
    #[cfg(windows)]
    pub fn shared_nv12(&self) -> Option<&crate::decode::SharedNv12Handle> {
        match &self.storage {
            PictureStorage::Cpu(_) => None,
            PictureStorage::GpuNv12(handle) => Some(handle),
        }
    }

    /// Borrows tightly packed CPU plane bytes directly when already in CPU memory (`None` for GPU-backed pictures;
    /// never triggers a GPU readback).
    pub fn cpu_bytes(&self) -> Option<&[u8]> {
        match &self.storage {
            PictureStorage::Cpu(data) => Some(data),
            #[cfg(windows)]
            PictureStorage::GpuNv12(_) => None,
        }
    }

    /// Returns tightly packed plane bytes, lazily reading back and caching GPU-backed NV12 pictures on first call.
    pub fn materialize(&self) -> Option<PictureData<'_>> {
        match &self.storage {
            PictureStorage::Cpu(data) => Some(PictureData::Borrowed(data)),
            #[cfg(windows)]
            PictureStorage::GpuNv12(handle) => handle.to_cpu_nv12().map(PictureData::Shared),
        }
    }

    /// Returns tightly packed NV12 plane bytes when `layout == Layout::Nv12`, lazily reading back GPU-backed frames.
    pub fn nv12_bytes(&self) -> Option<PictureData<'_>> {
        (self.layout == Layout::Nv12)
            .then(|| self.materialize())
            .flatten()
    }

    /// Dimensions and plane storage agree with each other. Does not trigger a GPU readback.
    pub fn is_valid(&self) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        let Some(expected) = self.layout.len(self.width, self.height) else {
            return false;
        };
        match &self.storage {
            PictureStorage::Cpu(data) => data.len() == expected,
            #[cfg(windows)]
            PictureStorage::GpuNv12(handle) => {
                self.layout == Layout::Nv12
                    && self.width.is_multiple_of(2)
                    && self.height.is_multiple_of(2)
                    && handle.width() == self.width
                    && handle.height() == self.height
            }
        }
    }

    /// Packed RGBA pixels, or `None` for an invalid picture.
    ///
    /// NV12 and I420 chroma is interpolated bilinearly at each pixel centre with clamped edges, the same taps a GPU
    /// sampler uses, so a renderer converting on the GPU and this path agree up to rounding.
    pub fn to_rgba(&self) -> Option<Vec<u8>> {
        if !self.is_valid() {
            return None;
        }
        let data = self.materialize()?;
        if data.len() != self.layout.len(self.width, self.height)? {
            return None;
        }
        let (width, height) = (self.width as usize, self.height as usize);
        if self.layout == Layout::Rgba {
            return Some(data.to_vec());
        }
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        let (luma, chroma) = data.split_at(width * height);
        let (first, second) = chroma.split_at(chroma_width * chroma_height);
        let fetch = |x: usize, y: usize| {
            let at = y * chroma_width + x;
            match self.layout {
                Layout::Nv12 => [chroma[at * 2], chroma[at * 2 + 1]],
                _ => [first[at], second[at]],
            }
            .map(f32::from)
        };
        // The default siting (`Colour::chroma_centred` false): columns co-sited with the even luma columns, rows half
        // way between luma rows.
        let columns = chroma_taps(width, chroma_width, 0.0);
        let lines = chroma_taps(height, chroma_height, 0.25);
        let mut rgba = vec![0; width * height * 4];
        for (y, row) in rgba.chunks_exact_mut(width * 4).enumerate() {
            let (top, bottom, down) = lines[y];
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let (left, right, across) = columns[x];
                let blend = |a: [f32; 2], b: [f32; 2], t: f32| {
                    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                };
                let [cb, cr] = blend(
                    blend(fetch(left, top), fetch(right, top), across),
                    blend(fetch(left, bottom), fetch(right, bottom), across),
                    down,
                );
                let sample = [
                    f32::from(luma[y * width + x]) / 255.0,
                    cb / 255.0,
                    cr / 255.0,
                ];
                let channel = |row: [f32; 4]| {
                    let value =
                        row[0] * sample[0] + row[1] * sample[1] + row[2] * sample[2] + row[3];
                    (value * 255.0).round().clamp(0.0, 255.0) as u8
                };
                pixel.copy_from_slice(&[
                    channel(COEFFICIENTS[0]),
                    channel(COEFFICIENTS[1]),
                    channel(COEFFICIENTS[2]),
                    255,
                ]);
            }
        }
        Some(rgba)
    }
}

/// Whether a frame height uses HD BT.709 colorimetry (`height >= 720`); smaller frames keep BT.601.
#[inline]
pub const fn is_hd_bt709(height: u32) -> bool {
    height >= 720
}

/// What a decoded picture's samples mean, as its SPS declares it (`h264::video_signal`): the matrix and the range.
/// The default, also for a stream that declares nothing or something else, is BT.601 limited range, what this client
/// and WebRTC assume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Colour {
    /// `matrix_coefficients` 1 (BT.709); otherwise BT.601.
    pub bt709: bool,
    /// `video_full_range_flag`: luma and chroma use 0 to 255 instead of 16 to 235 and 16 to 240.
    pub full_range: bool,
    /// The chroma samples sit horizontally half way between two luma columns (`chroma_sample_loc_type` 1, 3 or 5)
    /// rather than on the even ones (0, 2 or 4; 0 when the stream says nothing). Vertically they are taken as half
    /// way between two luma rows either way.
    pub chroma_centred: bool,
}

impl Colour {
    /// The colour an SPS declares; BT.601 limited range when it declares none.
    pub fn from_signal(signal: Option<crate::h264::VideoSignal>) -> Self {
        signal.map_or_else(Self::default, |signal| Self {
            bt709: signal.matrix == Some(1),
            full_range: signal.full_range,
            chroma_centred: matches!(signal.chroma_location, Some(1 | 3 | 5)),
        })
    }

    /// The matrix in 14-bit fixed point for the integer path of [`Picture::write_bgra`].
    pub(crate) fn fixed(self) -> Fixed {
        let (kr, kb) = if self.bt709 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let kg = 1.0 - kr - kb;
        let (luma_scale, chroma_scale) = if self.full_range {
            (1.0, 1.0)
        } else {
            (255.0 / 219.0, 255.0 / 224.0)
        };
        let fixed = |value: f64| (value * 16384.0).round() as i32;
        Fixed {
            centred: self.chroma_centred,
            black: if self.full_range { 0 } else { 16 },
            luma: fixed(luma_scale),
            cr_r: fixed(2.0 * (1.0 - kr) * chroma_scale),
            cb_b: fixed(2.0 * (1.0 - kb) * chroma_scale),
            cb_g: fixed(2.0 * kb * (1.0 - kb) / kg * chroma_scale),
            cr_g: fixed(2.0 * kr * (1.0 - kr) / kg * chroma_scale),
        }
    }
}

/// A [`Colour`] in 14-bit fixed point: the luma of black, the luma scale, Cr into red, Cb into blue, Cb and Cr out of
/// green.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fixed {
    /// Chroma samples half way between luma columns ([`Colour::chroma_centred`]).
    centred: bool,
    black: i32,
    luma: i32,
    cr_r: i32,
    cb_b: i32,
    cb_g: i32,
    cr_g: i32,
}

/// Shrinks packed 4-byte pixels (BGRA or RGBA, the order is kept) from `width` x `height` to `out_width` x
/// `out_height` by averaging every source pixel each destination pixel covers, weighted by how much of it it covers
/// (an area average, in two separable passes of 12-bit weights). A renderer that draws a picture smaller than its size
/// with one bilinear tap per screen pixel weighs one-pixel strokes by where they fall between its taps and past 2:1
/// skips source pixels, so small text breaks up and shimmers; drawing the averaged picture at its own size does not.
/// `None` when a size is zero, `out` is larger than the source on a side or `pixels` has the wrong length.
pub fn shrink_packed(
    pixels: &[u8],
    width: usize,
    height: usize,
    out_width: usize,
    out_height: usize,
) -> Option<Vec<u8>> {
    let mut out = vec![0u8; out_width.checked_mul(out_height)?.checked_mul(4)?];
    shrink::<4>(pixels, width, height, out_width, out_height, &mut out)?;
    Some(out)
}

/// [`shrink_packed`] into `out`, which must be exactly `out_width * out_height * 4` bytes: a caller that shrinks a
/// picture of the same size again and again (video) reuses one buffer.
pub fn shrink_packed_into(
    pixels: &[u8],
    width: usize,
    height: usize,
    out_width: usize,
    out_height: usize,
    out: &mut [u8],
) -> Option<()> {
    shrink::<4>(pixels, width, height, out_width, out_height, out)
}

/// [`shrink_packed`] for samples of `C` interleaved channels.
fn shrink<const C: usize>(
    pixels: &[u8],
    width: usize,
    height: usize,
    out_width: usize,
    out_height: usize,
    out: &mut [u8],
) -> Option<()> {
    if out_width == 0 || out_height == 0 || out_width > width || out_height > height {
        return None;
    }
    if pixels.len() != width.checked_mul(height)?.checked_mul(C)?
        || out.len() != out_width.checked_mul(out_height)?.checked_mul(C)?
    {
        return None;
    }
    let columns = area_taps(width, out_width);
    let rows = area_taps(height, out_height);
    // Per destination row: the covered source rows summed by weight over the full width (contiguous, so it
    // vectorizes), then that one row shrunk across. 8 fractional bits are kept between the passes.
    let mut down = vec![0u32; width * C];
    let mut kept = vec![0u16; width * C];
    for ((first, weights), line) in rows.iter().zip(out.chunks_exact_mut(out_width * C)) {
        down.fill(0);
        for (row, weight) in pixels[first * width * C..]
            .chunks_exact(width * C)
            .zip(weights)
        {
            for (total, sample) in down.iter_mut().zip(row) {
                *total += u32::from(*sample) * weight;
            }
        }
        for (value, total) in kept.iter_mut().zip(&down) {
            *value = ((total + (1 << 3)) >> 4) as u16;
        }
        for ((first, weights), out) in columns.iter().zip(line.as_chunks_mut::<C>().0) {
            let mut sum = [0u32; C];
            for (sample, weight) in kept[first * C..].as_chunks::<C>().0.iter().zip(weights) {
                for channel in 0..C {
                    sum[channel] += u32::from(sample[channel]) * weight;
                }
            }
            for channel in 0..C {
                out[channel] = ((sum[channel] + (1 << 19)) >> 20).min(255) as u8;
            }
        }
    }
    Some(())
}

/// For each of `out` destination samples over `source` ones: the first source sample it covers and the 12-bit weights
/// (summing to 4096) of the samples from there on.
fn area_taps(source: usize, out: usize) -> Vec<(usize, Vec<u32>)> {
    let ratio = source as f64 / out as f64;
    (0..out)
        .map(|index| {
            let (from, to) = (
                index as f64 * ratio,
                ((index + 1) as f64 * ratio).min(source as f64),
            );
            let first = from.floor() as usize;
            let mut weights: Vec<u32> = (first..(to.ceil() as usize).min(source))
                .map(|pixel| {
                    let cover = to.min(pixel as f64 + 1.0) - from.max(pixel as f64);
                    (cover.max(0.0) / ratio * 4096.0).round() as u32
                })
                .collect();
            // Rounding may leave the weights a little off 4096: the largest takes the difference.
            let total: u32 = weights.iter().sum();
            if let Some(largest) = weights.iter_mut().max() {
                *largest = (*largest + 4096).saturating_sub(total);
            }
            (first, weights)
        })
        .collect()
}

impl Picture {
    /// Packed BGRA pixels (what gpui's atlas takes), or `None` for an invalid picture. Same colours as
    /// [`Picture::to_rgba`] within one level, at a fraction of its cost: see [`Picture::write_bgra`].
    pub fn to_bgra(&self) -> Option<Vec<u8>> {
        self.to_bgra_in(Colour::default())
    }

    /// [`Picture::to_bgra`] for samples in `colour` (what the stream's SPS declares).
    pub fn to_bgra_in(&self, colour: Colour) -> Option<Vec<u8>> {
        let mut out = vec![0; Layout::Rgba.len(self.width, self.height)?];
        self.write_bgra_in(&mut out, colour)?;
        Some(out)
    }

    /// Writes the picture as packed BGRA into `out` (exactly `width * height * 4` bytes). `None` for an invalid picture
    /// or a wrong `out` length.
    ///
    /// Even-sized NV12 and I420 pictures (every picture a decoder hands over) take an integer path split into row bands
    /// across a few threads; the chroma taps are the bilinear ones of `to_rgba` (weights 1/4 and 3/4 at a 2:1 ratio),
    /// so the result is the same up to the rounding of the fixed-point matrix. A 2560x1440 picture costs about a
    /// tenth of `to_rgba` plus the byte swap the call view used to do. Odd sizes go through `to_rgba`.
    pub fn write_bgra(&self, out: &mut [u8]) -> Option<()> {
        self.write_bgra_in(out, Colour::default())
    }

    /// [`Picture::write_bgra`] for samples in `colour`. Odd-sized pictures, which no decoder hands over, are converted
    /// as BT.601 limited range whatever `colour` says.
    pub fn write_bgra_in(&self, out: &mut [u8], colour: Colour) -> Option<()> {
        if !self.is_valid() {
            return None;
        }
        let (width, height) = (self.width as usize, self.height as usize);
        if out.len() != width * height * 4 {
            return None;
        }
        if self.layout == Layout::Rgba {
            let data = self.materialize()?;
            for (to, from) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(data.as_chunks::<4>().0)
            {
                *to = [from[2], from[1], from[0], from[3]];
            }
            return Some(());
        }
        if !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            let rgba = self.to_rgba()?;
            for (to, from) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(rgba.as_chunks::<4>().0)
            {
                *to = [from[2], from[1], from[0], from[3]];
            }
            return Some(());
        }
        let luma_len = width * height;
        let interleaved = self.layout == Layout::Nv12;
        let fixed = colour.fixed();
        let bands = crate::band_pool::band_count(height);
        let band_rows = height.div_ceil(bands);
        let mut worker_tasks = Vec::with_capacity(bands.saturating_sub(1));
        let mut worker_targets = Vec::with_capacity(bands.saturating_sub(1));
        let mut caller: Option<(usize, &mut [u8])> = None;

        let mut rest = out;
        let mut first = 0;
        while first < height {
            let count = band_rows.min(height - first);
            let (band, tail) = std::mem::take(&mut rest).split_at_mut(count * width * 4);
            rest = tail;
            if first + count >= height {
                caller = Some((first, band));
            } else {
                worker_targets.push(band);
                worker_tasks.push(crate::band_pool::Task::Bgra(BgraBand {
                    width,
                    height,
                    interleaved,
                    first,
                    rows: count,
                    fixed,
                }));
            }
            first += count;
        }
        let data = self.materialize()?;
        if data.len() != self.layout.len(self.width, self.height)? {
            return None;
        }
        let (caller_first, caller_band) = caller?;
        crate::band_pool::dispatch(
            crate::band_pool::Input::Slice(&data),
            worker_tasks,
            |source, scratch| {
                Planes {
                    luma: &source[..luma_len],
                    chroma: &source[luma_len..],
                    width,
                    height,
                    interleaved,
                    fixed,
                }
                .rows_into(caller_first, caller_band, &mut scratch.chroma_line);
            },
            |index, bytes| worker_targets[index].copy_from_slice(bytes),
        );
        Some(())
    }
}

/// Geometry descriptor for one worker row band of BGRA conversion.
pub(crate) struct BgraBand {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) interleaved: bool,
    pub(crate) first: usize,
    pub(crate) rows: usize,
    pub(crate) fixed: Fixed,
}

impl BgraBand {
    pub(crate) fn out_len(&self) -> usize {
        self.rows * self.width * 4
    }
}

pub(crate) fn run_band(
    source: &[u8],
    out: &mut [u8],
    scratch: &mut crate::band_pool::Scratch,
    job: &BgraBand,
) {
    let luma_len = job.width * job.height;
    Planes {
        luma: &source[..luma_len],
        chroma: &source[luma_len..],
        width: job.width,
        height: job.height,
        interleaved: job.interleaved,
        fixed: job.fixed,
    }
    .rows_into(job.first, out, &mut scratch.chroma_line);
}

/// The planes of an even-sized 4:2:0 picture, for the banded BGRA conversion.
struct Planes<'a> {
    luma: &'a [u8],
    chroma: &'a [u8],
    width: usize,
    height: usize,
    interleaved: bool,
    fixed: Fixed,
}

impl Planes<'_> {
    /// Cb and Cr of chroma column `x` on chroma row `y`.
    fn sample(&self, x: usize, y: usize) -> (i32, i32) {
        let chroma_width = self.width / 2;
        if self.interleaved {
            let at = (y * chroma_width + x) * 2;
            (i32::from(self.chroma[at]), i32::from(self.chroma[at + 1]))
        } else {
            let plane = chroma_width * (self.height / 2);
            let at = y * chroma_width + x;
            (
                i32::from(self.chroma[at]),
                i32::from(self.chroma[plane + at]),
            )
        }
    }

    /// Converts the `out.len() / (width * 4)` rows from `first` on using caller-provided scratch storage.
    fn rows_into(&self, first: usize, out: &mut [u8], line: &mut Vec<(i32, i32)>) {
        let (width, chroma_width, chroma_height) = (self.width, self.width / 2, self.height / 2);
        // The vertically blended chroma row, times 4.
        line.resize(chroma_width, (0, 0));
        for (row, pixels) in out.chunks_exact_mut(width * 4).enumerate() {
            let y = first + row;
            let k = y / 2;
            // Pixel centre y maps to chroma position y / 2 - 1/4: rows (k - 1, k) at 1:3 for even y, (k, k + 1) at
            // 3:1 for odd y, clamped at the edges.
            let (near, far) = if y.is_multiple_of(2) {
                (k, k.saturating_sub(1))
            } else {
                (k, (k + 1).min(chroma_height - 1))
            };
            for (x, blended) in line.iter_mut().enumerate() {
                let (a, b) = self.sample(x, near);
                let (c, d) = self.sample(x, far);
                *blended = (3 * a + c, 3 * b + d);
            }
            let luma = &self.luma[y * width..][..width];
            for (x, (pixel, &value)) in pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(luma)
                .enumerate()
            {
                let j = x / 2;
                // Centred samples: pixel x is at chroma position x / 2 - 1/4, between columns (j - 1, j) at 1:3 for
                // even x and (j, j + 1) at 3:1 for odd x. Co-sited samples: an even pixel is on column j, an odd one
                // half way between j and j + 1. Clamped at the edges.
                let next = (j + 1).min(chroma_width - 1);
                let (near, far) = match (self.fixed.centred, x.is_multiple_of(2)) {
                    (true, true) => ((j, 3), (j.saturating_sub(1), 1)),
                    (true, false) => ((j, 3), (next, 1)),
                    (false, true) => ((j, 4), (j, 0)),
                    (false, false) => ((j, 2), (next, 2)),
                };
                // Chroma times 16, centred.
                let cb = near.1 * line[near.0].0 + far.1 * line[far.0].0 - 128 * 16;
                let cr = near.1 * line[near.0].1 + far.1 * line[far.0].1 - 128 * 16;
                let fixed = &self.fixed;
                let luma = (i32::from(value) - fixed.black) * fixed.luma + (1 << 13);
                let channel = |sum: i32| (sum >> 14).clamp(0, 255) as u8;
                *pixel = [
                    channel(luma + ((cb * fixed.cb_b) >> 4)),
                    channel(luma - ((cb * fixed.cb_g + cr * fixed.cr_g) >> 4)),
                    channel(luma + ((cr * fixed.cr_r) >> 4)),
                    255,
                ];
            }
        }
    }
}

/// Bilinear taps (low, high, weight of high) on a plane of `source` chroma samples for each of `output` pixels, the
/// plane subsampled 2:1: pixel `i` is at chroma position `i / 2 - offset` (0 for samples co-sited with the even
/// pixels, a quarter for samples half way between two), clamped to the edges like a GPU sampler.
fn chroma_taps(output: usize, source: usize, offset: f32) -> Vec<(usize, usize, f32)> {
    (0..output)
        .map(|index| {
            let position = index as f32 / 2.0 - offset;
            let base = position.floor();
            let clamp = |value: f32| (value.max(0.0) as usize).min(source - 1);
            (clamp(base), clamp(base + 1.0), position - base)
        })
        .collect()
}

/// Copies one plane out of a strided buffer into `out`, `row_bytes` per row.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn pack_plane(
    out: &mut Vec<u8>,
    source: &[u8],
    stride: usize,
    row_bytes: usize,
    rows: usize,
) -> Option<()> {
    if stride < row_bytes || rows == 0 {
        return (rows == 0).then_some(());
    }
    let needed = stride.checked_mul(rows - 1)?.checked_add(row_bytes)?;
    let source = source.get(..needed)?;
    if stride == row_bytes {
        out.extend_from_slice(source);
    } else {
        for row in 0..rows {
            out.extend_from_slice(&source[row * stride..][..row_bytes]);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: u32, height: u32, layout: Layout, y: u8, cb: u8, cr: u8) -> Picture {
        let luma = (width * height) as usize;
        let chroma = (width.div_ceil(2) * height.div_ceil(2)) as usize;
        let mut data = vec![y; luma];
        match layout {
            Layout::Nv12 => data.extend((0..chroma).flat_map(|_| [cb, cr])),
            _ => {
                data.extend(std::iter::repeat_n(cb, chroma));
                data.extend(std::iter::repeat_n(cr, chroma));
            }
        }
        Picture::from_bytes(width, height, layout, data)
    }

    fn first_pixel(picture: &Picture) -> [u8; 4] {
        picture.to_rgba().unwrap()[..4].try_into().unwrap()
    }

    /// Known BT.601 limited-range studio values (the colour-bar references) against full-range RGB. Rounding in the
    /// 8-bit studio values allows a couple of levels.
    #[test]
    fn bt601_limited_range_matches_the_reference_colours() {
        let cases = [
            ((16, 128, 128), [0, 0, 0]),
            ((235, 128, 128), [255, 255, 255]),
            ((126, 128, 128), [128, 128, 128]),
            ((82, 90, 240), [255, 0, 0]),
            ((145, 54, 34), [0, 255, 0]),
            ((41, 240, 110), [0, 0, 255]),
            ((210, 16, 146), [255, 255, 0]),
            ((170, 166, 16), [0, 255, 255]),
            ((106, 202, 222), [255, 0, 255]),
        ];
        for layout in [Layout::Nv12, Layout::I420] {
            for ((y, cb, cr), want) in cases {
                let got = first_pixel(&flat(4, 4, layout, y, cb, cr));
                for channel in 0..3 {
                    assert!(
                        got[channel].abs_diff(want[channel]) <= 3,
                        "{layout:?} yuv {y},{cb},{cr}: got {got:?} want {want:?}"
                    );
                }
                assert_eq!(got[3], 255);
            }
        }
    }

    #[test]
    fn out_of_range_samples_clamp_and_rgba_passes_through() {
        // Below black and above white in limited range clamp to the ends instead of wrapping.
        assert_eq!(
            &first_pixel(&flat(2, 2, Layout::I420, 0, 128, 128))[..3],
            &[0, 0, 0]
        );
        assert_eq!(
            &first_pixel(&flat(2, 2, Layout::I420, 255, 128, 128))[..3],
            &[255, 255, 255]
        );
        let rgba = Picture::rgba(1, 2, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        assert_eq!(rgba.to_rgba().unwrap(), rgba.cpu_bytes().unwrap());
    }

    #[test]
    fn nv12_and_i420_agree_and_odd_sizes_are_sized_right() {
        // 3x1: two chroma columns, one chroma row.
        let nv12 = Picture::from_bytes(3, 1, Layout::Nv12, vec![16, 126, 235, 128, 128, 90, 240]);
        let i420 = Picture::from_bytes(3, 1, Layout::I420, vec![16, 126, 235, 128, 90, 128, 240]);
        assert!(nv12.is_valid() && i420.is_valid());
        assert_eq!(nv12.to_rgba().unwrap(), i420.to_rgba().unwrap());
        assert_eq!(&nv12.to_rgba().unwrap()[..4], &[0, 0, 0, 255]);
        let short = Picture::from_bytes(nv12.width, nv12.height, nv12.layout, vec![0; 6]);
        assert!(!short.is_valid());
        assert_eq!(Layout::Rgba.len(u32::MAX, u32::MAX), None);
        assert!(Picture::rgba(2, 2, vec![0; 15]).is_none());
    }

    #[test]
    fn chroma_is_interpolated_like_a_gpu_sampler() {
        // 4x1 mid-grey luma over two chroma columns, Cb 64 then 192. Centred samples: pixel centres map to chroma
        // positions -0.25, 0.25, 0.75 and 1.25, so the edges clamp and the middle pixels blend 3:1 and 1:3. Co-sited
        // with the even pixels (the default): 0, 0.5, 1 and 1.5.
        assert_eq!(
            chroma_taps(4, 2, 0.25),
            vec![(0, 0, 0.75), (0, 1, 0.25), (0, 1, 0.75), (1, 1, 0.25)]
        );
        assert_eq!(
            chroma_taps(4, 2, 0.0),
            vec![(0, 1, 0.0), (0, 1, 0.5), (1, 1, 0.0), (1, 1, 0.5)]
        );
        let picture = Picture::from_bytes(
            4,
            1,
            Layout::I420,
            vec![128, 128, 128, 128, 64, 192, 128, 128],
        );
        let blue: Vec<u8> = picture
            .to_rgba()
            .unwrap()
            .chunks_exact(4)
            .map(|pixel| pixel[2])
            .collect();
        assert!(
            blue[0] < blue[1] && blue[1] < blue[2] && blue[2] == blue[3],
            "{blue:?}"
        );
    }

    /// The fast BGRA path agrees with `to_rgba` (channels swapped) within one level on busy pictures of both 4:2:0
    /// layouts, at the edges too, and handles RGBA and odd sizes through the exact path.
    #[test]
    fn bgra_matches_rgba_within_one_level() {
        let mut state = 0x1234_5678u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        };
        for (width, height) in [(2u32, 2u32), (8, 6), (130, 66), (320, 180)] {
            let len = Layout::I420.len(width, height).unwrap();
            let data: Vec<u8> = (0..len).map(|_| next()).collect();
            for layout in [Layout::Nv12, Layout::I420] {
                let picture = Picture::from_bytes(width, height, layout, data.clone());
                let rgba = picture.to_rgba().unwrap();
                let bgra = picture.to_bgra().unwrap();
                for (index, (a, b)) in rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks::<4>().0)
                    .enumerate()
                {
                    for (channel, swapped) in [(0, 2), (1, 1), (2, 0), (3, 3)] {
                        assert!(
                            a[channel].abs_diff(b[swapped]) <= 1,
                            "{width}x{height} {layout:?} pixel {index}: rgba {a:?} bgra {b:?}"
                        );
                    }
                }
            }
        }
        let odd = flat(3, 3, Layout::I420, 82, 90, 240);
        assert_eq!(&odd.to_bgra().unwrap()[..4], &{
            let p = first_pixel(&odd);
            [p[2], p[1], p[0], p[3]]
        });
        let rgba = Picture::rgba(1, 1, vec![1, 2, 3, 255]).unwrap();
        assert_eq!(rgba.to_bgra().unwrap(), [3, 2, 1, 255]);
        let mut short = vec![0; 3];
        assert!(rgba.write_bgra(&mut short).is_none());
    }

    #[test]
    fn shrinking_averages_what_each_pixel_covers() {
        // A one-pixel black and white column pattern shrunk 2:1 is an even grey, not every other column.
        let (width, height) = (8, 4);
        let pixels: Vec<u8> = (0..width * height)
            .flat_map(|i| {
                if i % 2 == 0 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        let half = shrink_packed(&pixels, width, height, 4, 2).unwrap();
        assert!(half.chunks_exact(4).all(|p| p == [128, 128, 128, 255]));
        // 3:1 and odd ratios keep the size asked for, the colour of a flat picture and the channel order.
        let red: Vec<u8> = [10u8, 20, 200, 255].repeat(9 * 6);
        let third = shrink_packed(&red, 9, 6, 3, 2).unwrap();
        assert_eq!(third, [10u8, 20, 200, 255].repeat(6));
        assert_eq!(
            shrink_packed(&red, 9, 6, 4, 5).unwrap(),
            [10u8, 20, 200, 255].repeat(20)
        );
        // 3:2 splits the middle pixel between both sides: black, white, black becomes two equal greys.
        let thirds: Vec<u8> = [[0u8, 0, 0, 255], [255, 255, 255, 255], [0, 0, 0, 255]].concat();
        assert_eq!(
            shrink_packed(&thirds, 3, 1, 2, 1).unwrap(),
            [[85u8, 85, 85, 255], [85, 85, 85, 255]].concat()
        );
        // Never enlarged, never empty, and the length must match.
        assert!(shrink_packed(&red, 9, 6, 10, 6).is_none());
        assert!(shrink_packed(&red, 9, 6, 0, 1).is_none());
        assert!(shrink_packed(&red[4..], 9, 6, 3, 2).is_none());
    }

    #[test]
    fn the_declared_colour_decides_the_matrix_and_range() {
        // BT.601 limited range is what the fixed-point path always used.
        let fixed = Colour::default().fixed();
        assert_eq!(
            (
                fixed.black,
                fixed.luma,
                fixed.cr_r,
                fixed.cb_b,
                fixed.cb_g,
                fixed.cr_g
            ),
            (16, 19_077, 26_149, 33_050, 6_419, 13_320)
        );
        let bgra = |picture: &Picture, colour| picture.to_bgra_in(colour).unwrap()[..4].to_vec();
        // BT.709 limited red (Y 63, Cb 102, Cr 240) is red only read as BT.709.
        let red = flat(4, 2, Layout::I420, 63, 102, 240);
        let bt709 = Colour {
            bt709: true,
            full_range: false,
            chroma_centred: false,
        };
        let shown = bgra(&red, bt709);
        assert!(
            shown[2] >= 253 && shown[1] <= 2 && shown[0] <= 2,
            "{shown:?}"
        );
        let as_601 = bgra(&red, Colour::default());
        assert!(
            as_601[2] <= 240,
            "read as BT.601 the same red comes out darker: {as_601:?}"
        );
        // Full range: 0 and 255 are black and white; limited range clips them to the same.
        let full = Colour {
            bt709: false,
            full_range: true,
            chroma_centred: false,
        };
        assert_eq!(
            bgra(&flat(4, 2, Layout::Nv12, 0, 128, 128), full),
            [0, 0, 0, 255]
        );
        assert_eq!(
            bgra(&flat(4, 2, Layout::Nv12, 255, 128, 128), full),
            [255, 255, 255, 255]
        );
        assert_eq!(
            bgra(&flat(4, 2, Layout::Nv12, 128, 128, 128), full),
            [128, 128, 128, 255]
        );
        assert_eq!(
            bgra(&flat(4, 2, Layout::Nv12, 126, 128, 128), Colour::default()),
            [128, 128, 128, 255]
        );
        // What an SPS says, and the default when it says nothing.
        let signal = |matrix, full_range| crate::h264::VideoSignal {
            full_range,
            primaries: Some(1),
            transfer: Some(1),
            matrix,
            chroma_location: None,
        };
        assert_eq!(Colour::from_signal(None), Colour::default());
        assert_eq!(Colour::from_signal(Some(signal(Some(1), false))), bt709);
        assert_eq!(Colour::from_signal(Some(signal(Some(6), true))), full);
        assert_eq!(
            Colour::from_signal(Some(signal(None, false))),
            Colour::default()
        );
    }

    /// The integer path against the conversion written out in floating point: the matrix and range signalled, chroma
    /// interpolated linearly at the position its siting gives each pixel (co-sited with the even columns, or half way
    /// between columns; half way between rows), clamped at the edges.
    #[test]
    fn the_integer_conversion_matches_the_exact_one_for_both_sitings() {
        let (width, height) = (16usize, 8usize);
        let mut data = Vec::with_capacity(width * height * 3 / 2);
        data.extend((0..width * height).map(|i| (16 + (i * 37) % 220) as u8));
        data.extend((0..width * height / 2).map(|i| (16 + (i * 53 + i / 7 * 29) % 225) as u8));
        let picture = Picture::from_bytes(width as u32, height as u32, Layout::Nv12, data.clone());
        for (bt709, full_range, chroma_centred) in [
            (false, false, false),
            (false, false, true),
            (true, false, false),
            (true, true, true),
        ] {
            let colour = Colour {
                bt709,
                full_range,
                chroma_centred,
            };
            let mut out = vec![0; width * height * 4];
            picture.write_bgra_in(&mut out, colour).unwrap();
            let (cw, ch) = (width / 2, height / 2);
            let chroma = |x: usize, y: usize, k: usize| {
                f64::from(data[width * height + (y * cw + x) * 2 + k])
            };
            let lerp = |position: f64, size: usize| {
                let base = position.floor();
                let clamp = |v: f64| (v.max(0.0) as usize).min(size - 1);
                (clamp(base), clamp(base + 1.0), position - base)
            };
            let (kr, kb) = if bt709 {
                (0.2126, 0.0722)
            } else {
                (0.299, 0.114)
            };
            let kg = 1.0 - kr - kb;
            let mut worst = 0.0f64;
            for y in 0..height {
                for x in 0..width {
                    let (x0, x1, tx) =
                        lerp(x as f64 / 2.0 - if chroma_centred { 0.25 } else { 0.0 }, cw);
                    let (y0, y1, ty) = lerp(y as f64 / 2.0 - 0.25, ch);
                    let c = |k| {
                        let row = |yy| chroma(x0, yy, k) * (1.0 - tx) + chroma(x1, yy, k) * tx;
                        row(y0) * (1.0 - ty) + row(y1) * ty - 128.0
                    };
                    let luma = f64::from(data[y * width + x]);
                    let (l, cb, cr) = if full_range {
                        (luma, c(0), c(1))
                    } else {
                        (
                            (luma - 16.0) * 255.0 / 219.0,
                            c(0) * 255.0 / 224.0,
                            c(1) * 255.0 / 224.0,
                        )
                    };
                    let rgb = [
                        l + 2.0 * (1.0 - kr) * cr,
                        l - (2.0 * kb * (1.0 - kb) * cb + 2.0 * kr * (1.0 - kr) * cr) / kg,
                        l + 2.0 * (1.0 - kb) * cb,
                    ];
                    let pixel = &out[(y * width + x) * 4..][..4];
                    for (got, want) in [pixel[2], pixel[1], pixel[0]].into_iter().zip(rgb) {
                        worst = worst.max((f64::from(got) - want.clamp(0.0, 255.0)).abs());
                    }
                }
            }
            assert!(worst <= 0.51, "{colour:?}: off by {worst}");
        }
    }

    #[test]
    fn strided_planes_pack_tightly() {
        let mut out = Vec::new();
        pack_plane(&mut out, &[1, 2, 0, 3, 4], 3, 2, 2).unwrap();
        assert_eq!(out, [1, 2, 3, 4]);
        assert!(pack_plane(&mut out, &[1, 2, 0, 3], 3, 2, 2).is_none());
        assert!(pack_plane(&mut out, &[1, 2], 1, 2, 1).is_none());
    }
}
