//! The connecting and updater screen's spinner: an embedded 60 fps animated WebP loop of the
//! CloudCord gravestone emerging from a sculpted graveyard soil mound, snapping its eyes open,
//! blinking, and sinking back underground.
//!
//! Also keeps the lightweight MP4/H.264 box readers shared by `mp4_info`, `video_container`, and `gif_maker`.

use image::{AnimationDecoder, codecs::webp::WebPDecoder};
#[cfg(test)]
use openh264::formats::YUVSource;
use std::io::Cursor;

/// Embedded 200 x 200 @ 60 fps transparent animated WebP for the CloudCord splash spinner.
const SPINNER_WEBP: &[u8] = include_bytes!("../assets/branding/gravecord/spinner.webp");
#[cfg(test)]
/// Canvas edge in pixels for the bundled loop (200 x 200).
const SPINNER_SIZE: u32 = 200;
#[cfg(test)]
/// Number of frames in one full cycle at [`FPS`] (2.40 s).
const SPINNER_FRAMES: usize = 144;
#[cfg(test)]
/// White in limited range video, the top of the luma scale.
const LUMA_WHITE: f32 = 235.0;
#[cfg(test)]
/// Alpha below this is compression noise on the matte.
const ALPHA_FLOOR: f32 = 0.03;
/// The clip's frame rate (60 fps).
pub const FPS: f32 = 60.0;

/// Frames of the loop: either full-color straight BGRA (`width * height * 4` bytes) or white alpha
/// (`width * height` bytes) for legacy matte clips.
pub struct Clip {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Vec<u8>>,
}

impl Clip {
    /// Frame `index` as straight BGRA, as gpui's atlas takes it.
    pub fn bgra(&self, index: usize) -> Vec<u8> {
        let frame = &self.frames[index];
        let rgba_len = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4);
        if frame.len() == rgba_len {
            return frame.clone();
        }
        frame
            .iter()
            .flat_map(|alpha| [255, 255, 255, *alpha])
            .collect()
    }
}

fn gravecord_clip() -> Option<Clip> {
    let decoder = WebPDecoder::new(Cursor::new(SPINNER_WEBP)).ok()?;
    let decoded = decoder.into_frames().collect_frames().ok()?;
    let first = decoded.first()?;
    let (width, height) = first.buffer().dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let mut frames = Vec::with_capacity(decoded.len());
    for frame in decoded {
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = if den == 0 {
            0.0
        } else {
            num as f32 / den as f32
        };
        let repeats = ((ms * FPS / 1000.0).round() as usize).max(1);
        let mut raw = frame.into_buffer().into_raw();
        for px in raw.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        for _ in 1..repeats {
            frames.push(raw.clone());
        }
        frames.push(raw);
    }
    Some(Clip {
        width,
        height,
        frames,
    })
}

#[cfg(test)]
/// Writes through a temporary file in the same folder and renames it over `path`, so a crash or a full disk leaves
/// the old file or none, never half of one.
fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("part");
    let written = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
/// What the decode says about the cache: a download that decoded is kept, a cached file that did not is deleted.
fn settle_cache(path: &std::path::Path, decoded: bool, cached: bool, bytes: &[u8]) {
    match (decoded, cached) {
        (true, false) => {
            if let Err(error) = write_atomic(path, bytes) {
                tracing::debug!("keeping spinner: {error}");
            }
        }
        (false, true) => {
            let _ = std::fs::remove_file(path);
        }
        _ => {}
    }
}

/// Synchronously decodes the bundled CloudCord splash spinner clip (no network or CDN cache required).
pub fn load_cached() -> Option<Clip> {
    gravecord_clip()
}

/// Decodes the bundled CloudCord splash spinner clip on a blocking thread.
pub async fn load(_client: &dc_http::Client) -> Option<Clip> {
    tokio::task::spawn_blocking(gravecord_clip)
        .await
        .ok()
        .flatten()
}

// ---- MP4 ----

/// One box: its four-character type and its payload.
pub(crate) struct BoxRef<'a> {
    pub(crate) kind: [u8; 4],
    pub(crate) payload: &'a [u8],
}

pub(crate) fn be32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

pub(crate) fn be64(bytes: &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(bytes.get(..8)?.try_into().ok()?))
}

/// The boxes laid one after another in `data`. A box that claims more than is there ends the walk.
pub(crate) fn boxes(mut data: &[u8]) -> Vec<BoxRef<'_>> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let size = be32(data).unwrap_or(0) as usize;
        let kind: [u8; 4] = data[4..8].try_into().unwrap_or_default();
        let (head, total) = match size {
            0 => (8, data.len()),
            1 => match data.get(8..).and_then(be64) {
                Some(large) => (16, large as usize),
                None => break,
            },
            _ => (8, size),
        };
        if total < head || total > data.len() {
            break;
        }
        out.push(BoxRef {
            kind,
            payload: &data[head..total],
        });
        data = &data[total..];
    }
    out
}

pub(crate) fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data)
        .into_iter()
        .find(|entry| &entry.kind == kind)
        .map(|entry| entry.payload)
}

pub(crate) fn path<'a>(mut data: &'a [u8], kinds: &[&[u8; 4]]) -> Option<&'a [u8]> {
    for kind in kinds {
        data = child(data, kind)?;
    }
    Some(data)
}

/// What the decoder needs besides the samples: the parameter sets and the length prefix size.
struct Avc {
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    length_size: usize,
}

fn avcc(payload: &[u8]) -> Option<Avc> {
    let length_size = usize::from(*payload.get(4)? & 3) + 1;
    let mut at = 6;
    let sets = |count: usize, at: &mut usize| -> Option<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        for _ in 0..count {
            let len = usize::from(u16::from_be_bytes(
                payload.get(*at..*at + 2)?.try_into().ok()?,
            ));
            out.push(payload.get(*at + 2..*at + 2 + len)?.to_vec());
            *at += 2 + len;
        }
        Some(out)
    };
    let sps = sets(usize::from(*payload.get(5)? & 31), &mut at)?;
    let pps_count = usize::from(*payload.get(at)?);
    at += 1;
    let pps = sets(pps_count, &mut at)?;
    Some(Avc {
        sps,
        pps,
        length_size,
    })
}

/// Where each sample of a track lies in the file: `(offset, size)` in decoding order.
fn samples(stbl: &[u8], file_len: usize) -> Option<Vec<(usize, usize)>> {
    let stsz = child(stbl, b"stsz")?;
    let fixed = be32(stsz.get(4..)?)? as usize;
    let count = be32(stsz.get(8..)?)? as usize;
    if count > file_len || count > 100_000 {
        return None;
    }
    let sizes: Vec<usize> = (0..count)
        .map(|index| {
            if fixed != 0 {
                Some(fixed)
            } else {
                be32(stsz.get(12 + index * 4..)?).map(|size| size as usize)
            }
        })
        .collect::<Option<_>>()?;
    let offsets: Vec<usize> = if let Some(stco) = child(stbl, b"stco") {
        let n = be32(stco.get(4..)?)? as usize;
        (0..n)
            .map(|i| be32(stco.get(8 + i * 4..)?).map(|v| v as usize))
            .collect::<Option<_>>()?
    } else {
        let co64 = child(stbl, b"co64")?;
        let n = be32(co64.get(4..)?)? as usize;
        (0..n)
            .map(|i| be64(co64.get(8 + i * 8..)?).map(|v| v as usize))
            .collect::<Option<_>>()?
    };
    let stsc = child(stbl, b"stsc")?;
    let runs = be32(stsc.get(4..)?)? as usize;
    let table: Vec<(usize, usize)> = (0..runs)
        .map(|i| {
            let first = be32(stsc.get(8 + i * 12..)?)? as usize;
            let per = be32(stsc.get(12 + i * 12..)?)? as usize;
            Some((first, per))
        })
        .collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(sizes.len());
    let mut sample = 0;
    for (chunk, offset) in offsets.iter().enumerate() {
        let per = table
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk + 1)
            .map(|(_, per)| *per)?;
        let mut at = *offset;
        for _ in 0..per {
            let Some(size) = sizes.get(sample) else {
                return Some(out);
            };
            out.push((at, *size));
            at = at.checked_add(*size)?;
            sample += 1;
        }
    }
    Some(out)
}

/// Length prefixed NAL units to Annex B start codes.
fn annex_b(sample: &[u8], length_size: usize, out: &mut Vec<u8>) -> Option<()> {
    let mut at = 0;
    while at < sample.len() {
        let len = sample
            .get(at..at + length_size)?
            .iter()
            .fold(0usize, |acc, byte| (acc << 8) | usize::from(*byte));
        at += length_size;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(sample.get(at..at + len)?);
        at += len;
    }
    Some(())
}

/// The existing MP4 reader, shared by the spinner and animated video backgrounds.
pub(crate) struct H264Track<'a> {
    file: &'a [u8],
    mdhd: &'a [u8],
    stbl: &'a [u8],
    config: Avc,
    located: Vec<(usize, usize)>,
}

impl<'a> H264Track<'a> {
    pub fn read(file: &'a [u8]) -> Result<Self, String> {
        let moov = child(file, b"moov").ok_or("no moov box")?;
        let (mdhd, stbl, config) = boxes(moov)
            .into_iter()
            .filter(|entry| &entry.kind == b"trak")
            .find_map(|trak| {
                let mdia = child(trak.payload, b"mdia")?;
                let mdhd = child(mdia, b"mdhd")?;
                let stbl = path(mdia, &[b"minf", b"stbl"])?;
                let stsd = child(stbl, b"stsd")?;
                let entry = boxes(stsd.get(8..)?)
                    .into_iter()
                    .find(|entry| &entry.kind == b"avc1" || &entry.kind == b"avc3")?;
                let config = avcc(child(entry.payload.get(78..)?, b"avcC")?)?;
                Some((mdhd, stbl, config))
            })
            .ok_or("no H.264 track")?;
        let located = samples(stbl, file.len()).ok_or("unreadable sample table")?;
        Ok(Self {
            file,
            mdhd,
            stbl,
            config,
            located,
        })
    }

    pub fn len(&self) -> usize {
        self.located.len()
    }

    pub fn sample(&self, index: usize) -> Result<Vec<u8>, String> {
        let (offset, length) = self.located.get(index).ok_or("sample not found")?;
        let end = offset.checked_add(*length).ok_or("sample overflow")?;
        let data = self.file.get(*offset..end).ok_or("sample outside file")?;
        let mut unit = Vec::new();
        if index == 0 {
            for set in self.config.sps.iter().chain(&self.config.pps) {
                unit.extend_from_slice(&[0, 0, 0, 1]);
                unit.extend_from_slice(set);
            }
        }
        annex_b(data, self.config.length_size, &mut unit).ok_or("broken sample")?;
        Ok(unit)
    }

    /// Durations in presentation order, including composition offsets for reordered H.264 pictures.
    pub fn durations(&self) -> Option<Vec<std::time::Duration>> {
        let scale = self.timescale()?;
        timing(
            child(self.stbl, b"stts")?,
            child(self.stbl, b"ctts"),
            scale,
            self.len(),
        )
    }

    fn timescale(&self) -> Option<u32> {
        let offset = match self.mdhd.first()? {
            0 => 12,
            1 => 20,
            _ => return None,
        };
        be32(self.mdhd.get(offset..)?)
    }
}

#[derive(Clone, Copy)]
struct SamplePoint {
    pts: i64,
    delta: u32,
}

fn sample_points(
    stts: &[u8],
    ctts: Option<&[u8]>,
    count: usize,
    tolerant: bool,
) -> Option<Vec<SamplePoint>> {
    if count == 0 {
        return None;
    }
    let mut points = Vec::with_capacity(count);
    let mut timestamp = 0i64;
    for index in 0..be32(stts.get(4..)?)? as usize {
        let row = stts.get(8 + index * 8..)?;
        let samples = be32(row)? as usize;
        let delta = be32(row.get(4..)?)?;
        if (!tolerant && delta == 0) || samples > count - points.len() {
            return None;
        }
        let step = if tolerant { delta.max(1) } else { delta };
        for _ in 0..samples {
            points.push(SamplePoint {
                pts: timestamp,
                delta: step,
            });
            timestamp = timestamp.checked_add(i64::from(step))?;
        }
    }
    if points.len() != count {
        return None;
    }
    if let Some(ctts) = ctts {
        let version = *ctts.first()?;
        if version > 1 {
            return None;
        }
        let mut at = 0usize;
        for index in 0..be32(ctts.get(4..)?)? as usize {
            let row = ctts.get(8 + index * 8..)?;
            let samples = be32(row)? as usize;
            let value = be32(row.get(4..)?)?;
            // Treat version 0 ctts offsets as signed 32-bit as well; real-world encoders write
            // negative two's-complement values in v0 boxes.
            let _ = version;
            let offset = i64::from(value as i32);
            let end = if tolerant {
                at.checked_add(samples)?.min(count)
            } else {
                at.checked_add(samples)?
            };
            for point in points.get_mut(at..end)? {
                point.pts = point.pts.checked_add(offset)?;
            }
            at = end;
            if tolerant && at >= count {
                break;
            }
        }
        if !tolerant && at != count {
            return None;
        }
    }
    Some(points)
}

fn timing(
    stts: &[u8],
    ctts: Option<&[u8]>,
    scale: u32,
    count: usize,
) -> Option<Vec<std::time::Duration>> {
    if scale == 0 || count == 0 {
        return None;
    }
    let mut points = sample_points(stts, ctts, count, false)?;
    points.sort_by_key(|point| point.pts);
    points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let delta = points
                .get(index + 1)
                .map_or(i64::from(point.delta), |next| next.pts - point.pts);
            if delta <= 0 {
                return None;
            }
            Some(std::time::Duration::from_secs_f64(
                delta as f64 / f64::from(scale),
            ))
        })
        .collect()
}

#[cfg(test)]
/// A pixel's alpha from its luma and the matte's.
fn alpha(luma: u8, matte: u8) -> u8 {
    let matte = f32::from(matte);
    let span = (LUMA_WHITE - matte).max(1.0);
    let value = ((f32::from(luma) - matte) / span).clamp(0.0, 1.0);
    if value < ALPHA_FLOOR {
        0
    } else {
        (value * 255.0).round() as u8
    }
}

#[cfg(test)]
/// The alpha of a white mark from one luma plane.
fn frame(plane: &[u8], stride: usize, width: usize, height: usize) -> Vec<u8> {
    let matte = plane.first().copied().unwrap_or(0);
    let mut out = Vec::with_capacity(width * height);
    for row in 0..height {
        for luma in &plane[row * stride..row * stride + width] {
            out.push(alpha(*luma, matte));
        }
    }
    out
}

#[cfg(test)]
/// The loop of an H.264 MP4 with one video track, as frames of a white mark.
pub fn decode(mp4: &[u8]) -> Result<Clip, String> {
    let track = H264Track::read(mp4)?;
    let mut decoder = openh264::decoder::Decoder::new().map_err(|error| error.to_string())?;
    let mut frames = Vec::new();
    let mut size = (0, 0);
    let mut keep = |yuv: &openh264::decoder::DecodedYUV<'_>| {
        let (width, height) = yuv.dimensions();
        size = (width as u32, height as u32);
        frames.push(frame(yuv.y(), yuv.strides().0, width, height));
    };
    for index in 0..track.len() {
        let unit = track.sample(index)?;
        // This file contains B-frames. Flushing between samples drains pictures that later samples reference.
        let options = openh264::decoder::DecodeOptions::new()
            .flush_after_decode(openh264::decoder::Flush::NoFlush);
        if let Some(yuv) = decoder
            .decode_with_options(&unit, options)
            .map_err(|error| format!("sample {index}: {error}"))?
        {
            keep(&yuv);
        }
    }
    for yuv in decoder
        .flush_remaining()
        .map_err(|error| error.to_string())?
    {
        keep(&yuv);
    }
    if frames.is_empty() {
        return Err("the clip decoded to no frames".to_owned());
    }
    Ok(Clip {
        width: size.0,
        height: size.1,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_timing_follows_presentation_order_and_rejects_incomplete_tables() {
        let table = |version: u8, rows: &[(u32, u32)]| {
            let mut out = vec![version, 0, 0, 0];
            out.extend_from_slice(&(rows.len() as u32).to_be_bytes());
            for (count, value) in rows {
                out.extend_from_slice(&count.to_be_bytes());
                out.extend_from_slice(&value.to_be_bytes());
            }
            out
        };
        let stts = table(0, &[(3, 10)]);
        let ctts = table(1, &[(1, 0), (1, 10), (1, (-10i32) as u32)]);
        assert_eq!(
            timing(&stts, Some(&ctts), 100, 3).unwrap(),
            vec![std::time::Duration::from_millis(100); 3]
        );
        assert!(timing(&stts, None, 0, 3).is_none());
        assert!(timing(&stts, None, 100, 4).is_none());
        assert!(timing(&stts, Some(&table(0, &[(2, 0)])), 100, 3).is_none());
    }

    #[test]
    #[ignore = "requires the pinned clip path in CLOUDCORD_SPINNER_TEST_FILE"]
    fn pinned_clip_has_visible_frames() {
        let file = std::env::var("CLOUDCORD_SPINNER_TEST_FILE").unwrap();
        let clip = decode(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!((clip.width, clip.height), (400, 400));
        assert_eq!(clip.frames.len(), 64);
        assert!(
            clip.frames
                .iter()
                .all(|frame| frame.iter().any(|alpha| *alpha > 128))
        );
    }

    fn make_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn alpha_climbs_from_the_matte_to_white() {
        assert_eq!(alpha(40, 40), 0);
        assert_eq!(alpha(235, 40), 255);
        assert_eq!(alpha(42, 40), 0, "noise on the matte is not mark");
        let middle = alpha(137, 40);
        assert!((120..=135).contains(&middle), "{middle}");
        assert_eq!(alpha(250, 40), 255, "overshoot stays opaque");
    }

    #[test]
    fn frame_is_white_with_the_recovered_alpha() {
        // A 2 x 2 picture in a stride of 3: the matte, white, and two midtones.
        let plane = [40, 235, 99, 40, 137, 99];
        let out = frame(&plane, 3, 2, 2);
        assert_eq!(out.len(), 4);
        assert_eq!(&out[..2], &[0, 255]);
        assert_eq!(out[2], alpha(40, 40));
        assert_eq!(out[3], alpha(137, 40));
    }

    #[test]
    fn a_frame_is_drawn_as_white_with_its_alpha() {
        let clip = Clip {
            width: 2,
            height: 1,
            frames: vec![vec![0, 255], vec![9, 128]],
        };
        assert_eq!(clip.bgra(0), [255, 255, 255, 0, 255, 255, 255, 255]);
        assert_eq!(clip.bgra(1), [255, 255, 255, 9, 255, 255, 255, 128]);
    }

    #[test]
    fn length_prefixed_samples_become_start_codes() {
        let sample = [0, 0, 0, 2, 0x65, 0x88, 0, 0, 0, 1, 0x06];
        let mut out = Vec::new();
        annex_b(&sample, 4, &mut out).unwrap();
        assert_eq!(out, [0, 0, 0, 1, 0x65, 0x88, 0, 0, 0, 1, 0x06]);
        assert!(annex_b(&[0, 0, 0, 9, 1], 4, &mut Vec::new()).is_none());
    }

    #[test]
    fn boxes_nest_and_a_lying_size_ends_the_walk() {
        let inner = make_box(b"stbl", &[1, 2, 3]);
        let outer = make_box(b"minf", &inner);
        assert_eq!(path(&outer, &[b"stbl"]), None);
        let wrapped = make_box(b"moov", &make_box(b"mdia", &outer));
        assert_eq!(
            path(&wrapped, &[b"moov", b"mdia", b"minf", b"stbl"]),
            Some(&[1u8, 2, 3][..])
        );
        let mut lying = make_box(b"free", &[0; 4]);
        lying.extend_from_slice(&[0, 0, 1, 0, b'm', b'o', b'o', b'v', 1]);
        assert_eq!(boxes(&lying).len(), 1);
    }

    #[test]
    fn sample_table_follows_chunks_and_runs() {
        // Three samples of 4, 5 and 6 bytes: chunk 1 holds two (at 100), chunk 2 one (at 200).
        let mut stsz = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3];
        for size in [4u32, 5, 6] {
            stsz.extend_from_slice(&size.to_be_bytes());
        }
        let mut stco = vec![0, 0, 0, 0, 0, 0, 0, 2];
        stco.extend_from_slice(&100u32.to_be_bytes());
        stco.extend_from_slice(&200u32.to_be_bytes());
        let mut stsc = vec![0, 0, 0, 0, 0, 0, 0, 2];
        for (first, per) in [(1u32, 2u32), (2, 1)] {
            stsc.extend_from_slice(&first.to_be_bytes());
            stsc.extend_from_slice(&per.to_be_bytes());
            stsc.extend_from_slice(&1u32.to_be_bytes());
        }
        let mut stbl = make_box(b"stsz", &stsz);
        stbl.extend(make_box(b"stco", &stco));
        stbl.extend(make_box(b"stsc", &stsc));
        assert_eq!(
            samples(&stbl, 206),
            Some(vec![(100, 4), (104, 5), (200, 6)])
        );
    }

    #[test]
    fn avcc_reads_parameter_sets() {
        let payload = [
            1, 100, 0, 30, 0xFF, 0xE1, 0, 2, 0x67, 0x64, 1, 0, 3, 0x68, 0xEE, 0x3C,
        ];
        let config = avcc(&payload).unwrap();
        assert_eq!(config.length_size, 4);
        assert_eq!(config.sps, vec![vec![0x67, 0x64]]);
        assert_eq!(config.pps, vec![vec![0x68, 0xEE, 0x3C]]);
    }
}

#[cfg(test)]
mod cache_tests {
    use super::{settle_cache, write_atomic};

    #[test]
    fn a_cache_write_replaces_the_file_whole_and_leaves_no_temporary() {
        let dir = std::env::temp_dir().join(format!("cloudcord-spinner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert!(!path.with_extension("part").exists());
        // A target that cannot be written (a folder is in the way) fails and still leaves no temporary.
        let blocked = dir.join("blocked.mp4");
        std::fs::create_dir_all(&blocked).unwrap();
        assert!(write_atomic(&blocked, b"x").is_err());
        assert!(!blocked.with_extension("part").exists());
        // A download that decoded is kept; one that did not is not; a cached file that stopped decoding goes.
        let fresh = dir.join("fresh.mp4");
        settle_cache(&fresh, false, false, b"bad");
        assert!(!fresh.exists());
        settle_cache(&fresh, true, false, b"good");
        assert_eq!(std::fs::read(&fresh).unwrap(), b"good");
        settle_cache(&fresh, true, true, b"other");
        assert_eq!(std::fs::read(&fresh).unwrap(), b"good");
        settle_cache(&fresh, false, true, b"");
        assert!(!fresh.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_points_treats_v0_ctts_offsets_as_signed() {
        let mut stts = Vec::new();
        stts.extend_from_slice(&[0u8; 4]);
        stts.extend_from_slice(&1u32.to_be_bytes());
        stts.extend_from_slice(&2u32.to_be_bytes());
        stts.extend_from_slice(&200_000u32.to_be_bytes());

        let mut ctts = Vec::new();
        ctts.extend_from_slice(&[0u8; 4]); // version 0
        ctts.extend_from_slice(&2u32.to_be_bytes());
        ctts.extend_from_slice(&1u32.to_be_bytes());
        ctts.extend_from_slice(&0xFFF9_E580u32.to_be_bytes()); // -400_000
        ctts.extend_from_slice(&1u32.to_be_bytes());
        ctts.extend_from_slice(&0u32.to_be_bytes());

        let points = super::sample_points(&stts, Some(&ctts), 2, false).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].pts, -400_000);
        assert_eq!(points[1].pts, 200_000);
    }

    #[test]
    fn gravecord_soil_spinner_decodes_all_frames_without_edge_clipping() {
        let clip = super::gravecord_clip().expect("cloudcord spinner clip decodes");
        assert_eq!(clip.width, super::SPINNER_SIZE);
        assert_eq!(clip.height, super::SPINNER_SIZE);
        assert_eq!(clip.frames.len(), super::SPINNER_FRAMES);
        let w = clip.width as usize;
        let h = clip.height as usize;
        let mut peak_lit = 0usize;
        for (idx, frame) in clip.frames.iter().enumerate() {
            assert_eq!(frame.len(), w * h * 4);
            let alpha_at = |x: usize, y: usize| frame[(y * w + x) * 4 + 3];
            peak_lit = peak_lit.max(frame.as_chunks::<4>().0.iter().filter(|px| px[3] > 128).count());
            // Perimeter stays clean (no edge clipping during emergence, clod bursts, or sink).
            for x in 0..w {
                assert!(alpha_at(x, 0) <= 4, "top edge clipped on frame {idx}");
                assert!(alpha_at(x, h - 1) <= 4, "bottom edge clipped on frame {idx}");
            }
            for y in 0..h {
                assert!(alpha_at(0, y) <= 4, "left edge clipped on frame {idx}");
                assert!(alpha_at(w - 1, y) <= 4, "right edge clipped on frame {idx}");
            }
        }
        assert!(
            peak_lit > 4_000,
            "standing grave frame should draw full soil mound and stone: {peak_lit}"
        );
        assert_eq!(clip.bgra(0), clip.frames[0]);
        assert_ne!(clip.frames[0], clip.frames[72], "frames should animate");
    }
}
