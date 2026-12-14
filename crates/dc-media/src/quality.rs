//! Picture quality of the Go Live path, measured in one process: a synthetic 2560x1440 desktop (small text, coloured
//! text that scrolls, one-pixel lines and a moving gradient) goes through the share's scaler and colour conversion, the
//! encoder at each preset's size, frame rate and top bitrate, and the viewer's decoder, and every decoded picture is
//! compared with the picture the encoder was given. A second part draws a decoded Source picture into smaller tiles the
//! way the renderer samples it and compares that with an area average of the original.
//!
//! The tests are `#[ignore]`d: they open the hardware encoder and decoder and take a while. Run them with
//! `cargo test --release -p dc-media quality -- --ignored --nocapture`; set `DC_MEDIA_QUALITY_OUT` to a folder to also
//! get PNG crops (left the encoder's input, right what the viewer decoded, both enlarged 2x). Nothing is captured,
//! no device but the codecs is opened and nothing leaves the process.

use crate::convert::{Chroma, PixelOrder, Raw, nv12_to_i420, to_yuv420};
use crate::decode::Decoder;
use crate::encode::{Backend, Config, Content, Encoder, Profile};
use crate::{Layout, Picture, h264, screen};
use std::collections::VecDeque;
use std::time::Duration;

const SOURCE_W: usize = 2560;
const SOURCE_H: usize = 1440;

thread_local! {
    /// Runs on this thread start at 2 Mb/s for a second, as a share's estimate does (see [`run`]).
    static RAMP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
const SECONDS: u32 = 4;

// ---- the test desktop ----

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// A glyph of 1-pixel strokes in a 5x9 box, picked by `seed`: two or three of the strokes Latin letters are made of.
fn glyph(seed: u32, x: usize, y: usize) -> bool {
    let strokes = hash(seed) | 1;
    let on = |bit: u32| strokes >> bit & 1 == 1;
    (on(0) && x == 0)
        || (on(1) && x == 4)
        || (on(2) && x == 2 && y >= 2)
        || (on(3) && y == 0)
        || (on(4) && y == 4)
        || (on(5) && y == 8)
        || (on(6) && x * 2 == y)
        || (on(7) && y >= 6 && x == 4 - (y - 6).min(4))
}

/// Text lines 18 pixels apart with 7x14 cells, one word gap in six, `ink` on `paper`, `line` offset for scrolling;
/// `palette` colours the words (syntax highlighting) when given.
fn text_pixel(
    x: usize,
    y: usize,
    line_offset: usize,
    palette: Option<&[[u8; 3]]>,
) -> Option<[u8; 3]> {
    let y = y + line_offset;
    let (line, row) = (y / 18, y % 18);
    let (cell, column) = (x / 7, x % 7);
    if !(2..11).contains(&row) || !(1..6).contains(&column) || x < 8 {
        return None;
    }
    let seed = hash(line as u32 * 7919 + cell as u32);
    // One cell in six is a word gap, and every line ends somewhere between 40 and 180 cells.
    if seed.is_multiple_of(6) || cell as u32 > 40 + hash(line as u32) % 140 {
        return None;
    }
    glyph(seed, column - 1, row - 2).then(|| match palette {
        Some(colours) => {
            colours[(hash(line as u32 * 131 + cell as u32 / 6) as usize) % colours.len()]
        }
        None => [219, 222, 225],
    })
}

/// The desktop at picture `index` as BGRA: four quarters, each testing one thing.
struct Desktop {
    page: Vec<u8>,
}

const DARK: [u8; 3] = [49, 51, 56];
const CODE_BG: [u8; 3] = [30, 31, 34];
const SYNTAX: [[u8; 3]; 5] = [
    [255, 115, 158],
    [104, 172, 255],
    [152, 222, 117],
    [255, 196, 85],
    [235, 235, 235],
];

impl Desktop {
    fn new() -> Self {
        let (w, h) = (SOURCE_W / 2, SOURCE_H / 2);
        let mut page = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = text_pixel(x, y, 0, None).unwrap_or(DARK);
                page[(y * w + x) * 4..][..4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        Self { page }
    }

    fn picture(&self, index: usize) -> Vec<u8> {
        let (w, h) = (SOURCE_W, SOURCE_H);
        let (half_w, half_h) = (w / 2, h / 2);
        let mut bgra = vec![0u8; w * h * 4];
        for y in 0..h {
            let row = &mut bgra[y * w * 4..(y + 1) * w * 4];
            // Top left: a still page of small UI text (what Screenshare mode is for).
            if y < half_h {
                row[..half_w * 4].copy_from_slice(&self.page[y * half_w * 4..(y + 1) * half_w * 4]);
            }
            for x in 0..w {
                let rgb = if y < half_h && x < half_w {
                    continue;
                } else if y < half_h {
                    // Top right: highlighted code scrolling two pixels a picture.
                    text_pixel(x - half_w, y, index * 2, Some(&SYNTAX)).unwrap_or(CODE_BG)
                } else if x < half_w {
                    lines(x, y - half_h)
                } else {
                    gradient(x - half_w, y - half_h, index)
                };
                row[x * 4..][..4].copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
            }
        }
        bgra
    }
}

/// Bottom left: one-pixel vertical and horizontal lines, a one-pixel checkerboard, two-pixel lines and hairline
/// diagonals, all still.
fn lines(x: usize, y: usize) -> [u8; 3] {
    let band = y / 120;
    let on = match band {
        0 => x.is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => (x + y).is_multiple_of(2),
        3 => (x / 2).is_multiple_of(2),
        4 => (x + y).is_multiple_of(12) || (x + 1000 - y % 1000).is_multiple_of(12),
        _ => (x / 3 + y / 3).is_multiple_of(2),
    };
    if on { [235, 235, 235] } else { [20, 20, 20] }
}

/// Bottom right: a hue sweep moving four pixels a picture with a vertical brightness ramp, and a white square
/// crossing it.
fn gradient(x: usize, y: usize, index: usize) -> [u8; 3] {
    let (sx, sy) = ((index * 9) % 1100, 100 + (index * 5) % 500);
    if (sx..sx + 120).contains(&x) && (sy..sy + 120).contains(&y) {
        return [250, 250, 250];
    }
    let hue = ((x + index * 4) % 768) as f32 / 768.0 * 6.0;
    let light = 0.25 + 0.75 * (y as f32 / 720.0);
    let f = hue.fract();
    let (r, g, b) = match hue as u32 {
        0 => (1.0, f, 0.0),
        1 => (1.0 - f, 1.0, 0.0),
        2 => (0.0, 1.0, f),
        3 => (0.0, 1.0 - f, 1.0),
        4 => (f, 0.0, 1.0),
        _ => (1.0, 0.0, 1.0 - f),
    };
    let level = |c: f32| (c * light * 255.0).round() as u8;
    [level(r), level(g), level(b)]
}

// ---- metrics ----

fn psnr_of(mse: f64) -> f64 {
    if mse <= 1e-10 {
        99.0
    } else {
        10.0 * (255.0f64 * 255.0 / mse).log10()
    }
}

/// Mean squared error of a `width`-wide rectangle of two planes of `stride` bytes.
fn mse(a: &[u8], b: &[u8], stride: usize, rect: (usize, usize, usize, usize)) -> f64 {
    let (x0, y0, w, h) = rect;
    let mut sum = 0.0;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let d = f64::from(a[y * stride + x]) - f64::from(b[y * stride + x]);
            sum += d * d;
        }
    }
    sum / (w * h) as f64
}

/// Mean SSIM of two luma planes over 8x8 windows every 4 pixels (Wang et al., 2004, with its C1 and C2).
fn ssim(a: &[u8], b: &[u8], width: usize, height: usize) -> f64 {
    const C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
    const C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
    let (mut total, mut count) = (0.0, 0usize);
    for y in (0..height.saturating_sub(8)).step_by(4) {
        for x in (0..width.saturating_sub(8)).step_by(4) {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for dy in 0..8 {
                for dx in 0..8 {
                    let at = (y + dy) * width + x + dx;
                    let (pa, pb) = (f64::from(a[at]), f64::from(b[at]));
                    sa += pa;
                    sb += pb;
                    saa += pa * pa;
                    sbb += pb * pb;
                    sab += pa * pb;
                }
            }
            let n = 64.0;
            let (ma, mb) = (sa / n, sb / n);
            let va = saa / n - ma * ma;
            let vb = sbb / n - mb * mb;
            let cov = sab / n - ma * mb;
            total += ((2.0 * ma * mb + C1) * (2.0 * cov + C2))
                / ((ma * ma + mb * mb + C1) * (va + vb + C2));
            count += 1;
        }
    }
    total / count.max(1) as f64
}

/// The picture as tight I420 at `width` x `height` (cropped when a decoder hands over a padded one).
fn as_i420(picture: &Picture, width: usize, height: usize) -> Option<Vec<u8>> {
    let (pw, ph) = (picture.width as usize, picture.height as usize);
    if pw < width || ph < height {
        return None;
    }
    let data = picture.materialize()?;
    let i420 = match picture.layout {
        Layout::I420 => data.to_vec(),
        Layout::Nv12 => nv12_to_i420(&data, pw, ph).ok()?,
        Layout::Rgba => return None,
    };
    if (pw, ph) == (width, height) {
        return Some(i420);
    }
    let mut out = Vec::with_capacity(width * height * 3 / 2);
    for y in 0..height {
        out.extend_from_slice(&i420[y * pw..y * pw + width]);
    }
    let (cw, chh) = (pw / 2, ph / 2);
    for plane in 0..2 {
        let base = pw * ph + plane * cw * chh;
        for y in 0..height / 2 {
            out.extend_from_slice(&i420[base + y * cw..base + y * cw + width / 2]);
        }
    }
    Some(out)
}

/// Running totals of one measured run.
#[derive(Default)]
struct Tally {
    pictures: usize,
    bytes: usize,
    keyframes: Vec<usize>,
    y: Vec<f64>,
    ssim: Vec<f64>,
    u: f64,
    v: f64,
    regions: [f64; 4],
    keyframe_psnr: Vec<f64>,
    before_keyframe_psnr: Vec<f64>,
    /// The still text quarter over the last second: what a page looks like once the share has settled.
    late_text: (f64, usize),
}

/// Quarters of the picture, in the order of [`Desktop::picture`].
const REGIONS: [&str; 4] = ["text", "code", "lines", "motion"];

/// What [`run`] gives back: the tally, the encoder used, the size, and the last decoded picture and its reference
/// (both I420).
type Run = (Tally, Backend, (usize, usize), Vec<u8>, Vec<u8>);

/// One preset run: what was asked and what the viewer got.
struct Case {
    name: &'static str,
    resolution: screen::Resolution,
    fps: u32,
}

const CASES: [Case; 7] = [
    Case {
        name: "720p30",
        resolution: screen::Resolution::P720,
        fps: 30,
    },
    Case {
        name: "720p60",
        resolution: screen::Resolution::P720,
        fps: 60,
    },
    Case {
        name: "1080p30",
        resolution: screen::Resolution::P1080,
        fps: 30,
    },
    Case {
        name: "1080p60",
        resolution: screen::Resolution::P1080,
        fps: 60,
    },
    Case {
        name: "1440p60",
        resolution: screen::Resolution::P1440,
        fps: 60,
    },
    Case {
        name: "source15",
        resolution: screen::Resolution::Source,
        fps: 15,
    },
    Case {
        name: "source5",
        resolution: screen::Resolution::Source,
        fps: 5,
    },
];

fn out_dir() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("DC_MEDIA_QUALITY_OUT")?);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Writes `crop` of two RGBA pictures side by side, each enlarged `zoom` times without filtering.
fn save_pair(
    path: &std::path::Path,
    left: &[u8],
    right: &[u8],
    width: usize,
    crop: (usize, usize, usize, usize),
    zoom: usize,
) {
    let (x0, y0, w, h) = crop;
    let out_w = (w * 2 + 4) * zoom;
    let mut image = image::RgbaImage::new(out_w as u32, (h * zoom) as u32);
    for (side, source) in [left, right].into_iter().enumerate() {
        for y in 0..h * zoom {
            for x in 0..w * zoom {
                let at = ((y0 + y / zoom) * width + x0 + x / zoom) * 4;
                let pixel = image::Rgba([source[at], source[at + 1], source[at + 2], 255]);
                image.put_pixel((side * (w + 4) * zoom + x) as u32, y as u32, pixel);
            }
        }
    }
    image.save(path).expect("the crop is written");
}

fn rgba_of_i420(i420: &[u8], width: usize, height: usize) -> Vec<u8> {
    Picture::from_bytes(width as u32, height as u32, Layout::I420, i420.to_vec())
        .to_rgba()
        .expect("a valid I420 picture")
}

/// Encodes `case` from `desktop` with the hardware or software encoder, decodes every unit with the viewer's default
/// decoder and returns the tally and the last decoded picture with its reference (both I420), or `None` when the
/// backend is not on this machine.
fn run(desktop: &Desktop, case: &Case, hardware: bool) -> Option<Run> {
    let (width, height) = screen::output_size(case.resolution, SOURCE_W as u32, SOURCE_H as u32)?;
    let bitrate = screen::max_bitrate(case.resolution, case.fps);
    // A share opens below its top rate and the estimate climbs (`stream_start_bitrate`: 2 Mb/s for a 9 Mb/s share);
    // with RAMP on, the first second runs at that rate and the rest at the top.
    let ramp = RAMP.with(std::cell::Cell::get);
    let start = if ramp {
        bitrate.min(2_000_000)
    } else {
        bitrate
    };
    let config = Config {
        codec: crate::VideoCodec::H264,
        width,
        height,
        fps: case.fps,
        bitrate: start,
        max_bytes: h264::MAX_ACCESS_UNIT,
        profile: Profile::Main,
        content: Content::Screen,
    };
    let mut encoder = if hardware {
        Encoder::new(config).ok()?
    } else {
        Encoder::software(config).ok()?
    };
    let backend = encoder.backend();
    if hardware && backend != Backend::Hardware {
        return None;
    }
    let mut decoder = Decoder::new().ok()?;
    let (w, h) = (width as usize, height as usize);
    let pictures = (case.fps * SECONDS) as usize;
    let mut refs: VecDeque<(usize, Vec<u8>)> = VecDeque::new();
    let mut tally = Tally::default();
    let mut last = None;
    let mut previous_psnr = None;
    let mut signal_reported = false;
    let mut handle = |output: crate::encode::Output,
                      refs: &mut VecDeque<(usize, Vec<u8>)>,
                      tally: &mut Tally| {
        let index = (output.at.as_secs_f64() * f64::from(case.fps)).round() as usize;
        tally.pictures += 1;
        tally.bytes += output.data.len();
        if output.keyframe {
            tally.keyframes.push(output.data.len());
            if !signal_reported {
                signal_reported = true;
                let sps = h264::nals(&output.data).find(|nal| nal[0] & 31 == h264::NAL_SPS);
                println!(
                    "    SPS profile {:?}, video signal {:?}",
                    sps.and_then(|sps| sps.get(1).copied()),
                    sps.and_then(h264::video_signal)
                );
                if let Some(sps) = sps {
                    let hex: String = sps.iter().map(|byte| format!("{byte:02x}")).collect();
                    println!("    SPS bytes {hex}");
                }
            }
        }
        let Ok(Some(picture)) = decoder.decode(&output.data) else {
            return;
        };
        let Some(decoded) = as_i420(&picture, w, h) else {
            return;
        };
        while refs.front().is_some_and(|(at, _)| *at < index) {
            refs.pop_front();
        }
        let Some((_, reference)) = refs.front() else {
            return;
        };
        let luma = w * h;
        let y = psnr_of(mse(&decoded, reference, w, (0, 0, w, h)));
        tally.y.push(y);
        if output.keyframe {
            tally.keyframe_psnr.push(y);
            if let Some(before) = previous_psnr {
                tally.before_keyframe_psnr.push(before);
            }
        }
        previous_psnr = Some(y);
        if tally.y.len() % 4 == 1 {
            tally.ssim.push(ssim(&decoded, reference, w, h));
        }
        let (cw, ch) = (w / 2, h / 2);
        tally.u += mse(&decoded[luma..], &reference[luma..], cw, (0, 0, cw, ch));
        tally.v += mse(
            &decoded[luma + cw * ch..],
            &reference[luma + cw * ch..],
            cw,
            (0, 0, cw, ch),
        );
        if index + case.fps as usize >= (case.fps * SECONDS) as usize {
            tally.late_text.0 += mse(&decoded, reference, w, (0, 0, w / 2, h / 2));
            tally.late_text.1 += 1;
        }
        for (region, total) in tally.regions.iter_mut().enumerate() {
            let rect = ((region % 2) * w / 2, (region / 2) * h / 2, w / 2, h / 2);
            *total += mse(&decoded, reference, w, rect);
        }
        last = Some((decoded, reference.clone()));
    };
    for index in 0..pictures {
        let bgra = desktop.picture(index);
        let raw = Raw {
            width: SOURCE_W,
            height: SOURCE_H,
            stride: SOURCE_W * 4,
            order: PixelOrder::Bgra,
            data: &bgra,
        };
        let chroma = encoder.chroma();
        let mut input = vec![0u8; w * h * 3 / 2];
        to_yuv420(raw, w, h, chroma, &mut input).expect("the desktop converts");
        let reference = match chroma {
            Chroma::Planar => input.clone(),
            Chroma::Interleaved => nv12_to_i420(&input, w, h).expect("NV12 converts"),
        };
        refs.push_back((index, reference));
        let at = Duration::from_secs_f64(index as f64 / f64::from(case.fps));
        if ramp && index == case.fps as usize {
            encoder
                .set_bitrate(bitrate)
                .expect("the encoder takes the rate");
        }
        if let Some(output) = encoder
            .encode_at(&input, chroma, index == 0, at)
            .expect("the encoder takes the picture")
        {
            handle(output, &mut refs, &mut tally);
        }
        while let Some(output) = encoder.take_pending_output().expect("pending output") {
            handle(output, &mut refs, &mut tally);
        }
        while refs.len() > 32 {
            refs.pop_front();
        }
    }
    let (decoded, reference) = last?;
    Some((tally, backend, (w, h), decoded, reference))
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

#[test]
#[ignore = "opens the hardware encoder and decoder; run with --ignored --nocapture"]
fn quality_of_every_preset_through_encoder_and_decoder() {
    let desktop = Desktop::new();
    let dir = out_dir();
    println!(
        "case       backend   size        target   sent     fps    keyframes (avg kB)   Y PSNR (min)    SSIM    U/V PSNR      text   code   lines  motion  key/before-key"
    );
    for case in &CASES {
        for hardware in [true, false] {
            let Some((tally, backend, (w, h), decoded, reference)) = run(&desktop, case, hardware)
            else {
                println!(
                    "{:<10} {}: unavailable",
                    case.name,
                    if hardware { "hardware" } else { "software" }
                );
                continue;
            };
            let seconds = f64::from(SECONDS);
            let decoded_count = tally.y.len().max(1) as f64;
            println!(
                "{:<10} {:<9} {:>4}x{:<5} {:>5.1}M  {:>5.2}M  {:>5.1}  {:>3} ({:>6.0})         {:>5.2} ({:>5.2})  {:.4}  {:>5.2}/{:<5.2}  {:>5.2}  {:>5.2}  {:>5.2}  {:>5.2}  {:.2}/{:.2}",
                case.name,
                format!("{backend:?}"),
                w,
                h,
                f64::from(screen::max_bitrate(case.resolution, case.fps)) / 1e6,
                tally.bytes as f64 * 8.0 / seconds / 1e6,
                tally.pictures as f64 / seconds,
                tally.keyframes.len(),
                tally.keyframes.iter().sum::<usize>() as f64
                    / tally.keyframes.len().max(1) as f64
                    / 1000.0,
                mean(&tally.y),
                tally.y.iter().copied().fold(f64::INFINITY, f64::min),
                mean(&tally.ssim),
                psnr_of(tally.u / decoded_count),
                psnr_of(tally.v / decoded_count),
                psnr_of(tally.regions[0] / decoded_count),
                psnr_of(tally.regions[1] / decoded_count),
                psnr_of(tally.regions[2] / decoded_count),
                psnr_of(tally.regions[3] / decoded_count),
                mean(&tally.keyframe_psnr),
                mean(&tally.before_keyframe_psnr),
            );
            if let Some(dir) = &dir {
                let (left, right) = (rgba_of_i420(&reference, w, h), rgba_of_i420(&decoded, w, h));
                let crop = (w / 4).min(320);
                let crop_h = crop * 9 / 16;
                for (region, name) in REGIONS.iter().enumerate() {
                    let (x0, y0) = ((region % 2) * w / 2 + 8, (region / 2) * h / 2 + 8);
                    let path = dir.join(format!(
                        "{}-{}-{name}.png",
                        case.name,
                        if hardware { "hw" } else { "sw" }
                    ));
                    save_pair(&path, &left, &right, w, (x0, y0, crop, crop_h), 2);
                }
            }
            assert!(
                mean(&tally.y) > 20.0,
                "{} decodes to something like its input",
                case.name
            );
        }
    }
}

/// The 2-second group of pictures against the screen share's default, keyframes only on request, at 1440p 60 and
/// Source 15 (9 Mb/s): what the periodic keyframes cost the pictures around them, and what a still page gains from
/// them.
#[test]
#[ignore = "opens the hardware encoder and decoder; run with --ignored --nocapture"]
fn quality_of_a_long_group_of_pictures() {
    let desktop = Desktop::new();
    let cases = [
        Case {
            name: "1440p60",
            resolution: screen::Resolution::P1440,
            fps: 60,
        },
        Case {
            name: "source15",
            resolution: screen::Resolution::Source,
            fps: 15,
        },
    ];
    for (case, hardware) in cases.iter().flat_map(|case| [(case, true), (case, false)]) {
        for (periodic, ramp) in [(true, false), (false, false), (true, true), (false, true)] {
            crate::encode::TWO_SECOND_GOP.with(|cell| cell.set(periodic));
            RAMP.with(|cell| cell.set(ramp));
            let Some((tally, backend, ..)) = run(&desktop, case, hardware) else {
                continue;
            };
            println!(
                "{} {backend:?} {:<22}{}: keyframes {} ({:.0} kB avg), sent {:.2} Mb/s, Y PSNR {:.2} (min {:.2}), text {:.2}, code {:.2}, key/before {:.2}/{:.2}, text in the last second {:.2}",
                case.name,
                if periodic {
                    "keyframe every 2 s"
                } else {
                    "keyframes on request"
                },
                if ramp { " from 2 Mb/s" } else { "            " },
                tally.keyframes.len(),
                tally.keyframes.iter().sum::<usize>() as f64
                    / tally.keyframes.len().max(1) as f64
                    / 1000.0,
                tally.bytes as f64 * 8.0 / f64::from(SECONDS) / 1e6,
                mean(&tally.y),
                tally.y.iter().copied().fold(f64::INFINITY, f64::min),
                psnr_of(tally.regions[0] / tally.y.len().max(1) as f64),
                psnr_of(tally.regions[1] / tally.y.len().max(1) as f64),
                mean(&tally.keyframe_psnr),
                mean(&tally.before_keyframe_psnr),
                psnr_of(tally.late_text.0 / tally.late_text.1.max(1) as f64),
            );
        }
    }
    crate::encode::TWO_SECOND_GOP.with(|cell| cell.set(false));
    RAMP.with(|cell| cell.set(false));
}

// ---- the viewer's tile ----

/// What the renderer's sprite sampler does to a picture drawn smaller than its size: one bilinear tap of the full-size
/// texture per screen pixel (`D3D11_FILTER_MIN_MAG_MIP_LINEAR` over an atlas texture with no smaller levels).
fn gpu_bilinear(rgba: &[u8], width: usize, height: usize, out_w: usize, out_h: usize) -> Vec<u8> {
    let mut out = vec![0u8; out_w * out_h * 4];
    for y in 0..out_h {
        let v =
            ((y as f64 + 0.5) * height as f64 / out_h as f64 - 0.5).clamp(0.0, (height - 1) as f64);
        let (y0, fy) = (v.floor() as usize, v.fract());
        let y1 = (y0 + 1).min(height - 1);
        for x in 0..out_w {
            let u = ((x as f64 + 0.5) * width as f64 / out_w as f64 - 0.5)
                .clamp(0.0, (width - 1) as f64);
            let (x0, fx) = (u.floor() as usize, u.fract());
            let x1 = (x0 + 1).min(width - 1);
            for c in 0..3 {
                let p = |x: usize, y: usize| f64::from(rgba[(y * width + x) * 4 + c]);
                let top = p(x0, y0) * (1.0 - fx) + p(x1, y0) * fx;
                let bottom = p(x0, y1) * (1.0 - fx) + p(x1, y1) * fx;
                out[(y * out_w + x) * 4 + c] = (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
            out[(y * out_w + x) * 4 + 3] = 255;
        }
    }
    out
}

fn rgb_psnr(a: &[u8], b: &[u8]) -> f64 {
    let (mut sum, mut count) = (0.0, 0usize);
    for (pa, pb) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for c in 0..3 {
            let d = f64::from(pa[c]) - f64::from(pb[c]);
            sum += d * d;
            count += 1;
        }
    }
    psnr_of(sum / count.max(1) as f64)
}

/// The exact area average of `rgba` at `out_w` x `out_h` (every covered source pixel by its covered fraction, in
/// floating point): what a picture drawn that small should look like.
fn area(rgba: &[u8], width: usize, height: usize, out_w: usize, out_h: usize) -> Vec<u8> {
    let spans = |source: usize, out: usize| -> Vec<Vec<(usize, f64)>> {
        let ratio = source as f64 / out as f64;
        (0..out)
            .map(|index| {
                let (from, to) = (index as f64 * ratio, (index + 1) as f64 * ratio);
                (from.floor() as usize..(to.ceil() as usize).min(source))
                    .map(|pixel| {
                        (
                            pixel,
                            (to.min(pixel as f64 + 1.0) - from.max(pixel as f64)) / ratio,
                        )
                    })
                    .collect()
            })
            .collect()
    };
    let (columns, rows) = (spans(width, out_w), spans(height, out_h));
    let mut out = vec![255u8; out_w * out_h * 4];
    for (y, row) in rows.iter().enumerate() {
        for (x, column) in columns.iter().enumerate() {
            for c in 0..3 {
                let mut sum = 0.0;
                for &(sy, wy) in row {
                    for &(sx, wx) in column {
                        sum += f64::from(rgba[(sy * width + sx) * 4 + c]) * wx * wy;
                    }
                }
                out[(y * out_w + x) * 4 + c] = sum.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[test]
#[ignore = "opens the hardware encoder and decoder; run with --ignored --nocapture"]
fn quality_of_a_source_stream_drawn_into_smaller_tiles() {
    let desktop = Desktop::new();
    let case = Case {
        name: "source60",
        resolution: screen::Resolution::Source,
        fps: 60,
    };
    let (_, backend, (w, h), decoded, _) = run(&desktop, &case, true)
        .or_else(|| run(&desktop, &case, false))
        .expect("an encoder runs");
    let shown = rgba_of_i420(&decoded, w, h);
    // The original desktop of the same picture, as the ideal the tile should look like.
    let pictures = (case.fps * SECONDS) as usize;
    let mut original = desktop.picture(pictures - 1);
    for pixel in original.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    println!(
        "{backend:?} Source 2560x1440 drawn smaller; PSNR against an area average of the original desktop:"
    );
    println!(
        "bilinear is the renderer drawing the whole picture smaller; text is the still text quarter, in that order"
    );
    let dir = out_dir();
    for (out_w, out_h) in [
        (1920, 1080),
        (1600, 900),
        (1280, 720),
        (960, 540),
        (640, 360),
    ] {
        let ideal = area(&original, w, h, out_w, out_h);
        let bilinear = gpu_bilinear(&shown, w, h, out_w, out_h);
        // What the tile does now: the whole picture converted, then the BGRA shrunk (`render_image_fitted`).
        let planes = Picture::from_bytes(w as u32, h as u32, Layout::I420, decoded.clone());
        let started = std::time::Instant::now();
        let whole = planes.to_bgra().expect("the picture converts");
        let whole_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = std::time::Instant::now();
        let mut averaged =
            crate::shrink_packed(&whole, w, h, out_w, out_h).expect("the picture shrinks");
        let packed_ms = whole_ms + started.elapsed().as_secs_f64() * 1000.0;
        for pixel in averaged.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let quarter = |rgba: &[u8]| -> Vec<u8> {
            rgba.chunks_exact(out_w * 4)
                .take(out_h / 2)
                .flat_map(|row| row[..out_w / 2 * 4].to_vec())
                .collect()
        };
        println!(
            "{out_w:>4}x{out_h:<5}  bilinear {:>6.2} dB  convert+shrink {:>6.2} dB ({packed_ms:.1} ms)  whole convert {whole_ms:.1} ms  [text: {:.2} / {:.2}]",
            rgb_psnr(&bilinear, &ideal),
            rgb_psnr(&averaged, &ideal),
            rgb_psnr(&quarter(&bilinear), &quarter(&ideal)),
            rgb_psnr(&quarter(&averaged), &quarter(&ideal)),
        );
        if let Some(dir) = &dir {
            let crop = (out_w / 4).min(240);
            save_pair(
                &dir.join(format!("tile-{out_w}x{out_h}-bilinear-vs-area.png")),
                &bilinear,
                &averaged,
                out_w,
                (8, 8, crop, crop * 9 / 16),
                3,
            );
        }
    }
}
