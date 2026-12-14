//! Lottie sticker art (`format_type` 3). The official client plays these with lottie-web on a canvas (module 148355);
//! here `rasterlottie` (pure Rust, MIT OR Apache-2.0, over tiny-skia) renders a frame to a PNG, off the UI thread.
//! The approach follows Serein's avatar worker, which uses the same crate.

use image::ImageEncoder;
use rasterlottie::{Animation, RasterFrame, RenderConfig, Renderer, Rgba8};

/// Microseconds spent parsing and preparing files, microseconds spent rendering frames, and how many of each, for the
/// capture log (`sticker state`).
pub static PARSE_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static PARSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static RENDER_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static RENDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A prepared animation. It holds its own copy of the parsed file (expressions resolved), which is what its frames are
/// drawn from; the parsed file itself is dropped once it is prepared.
type Prepared = rasterlottie::PreparedAnimation;

/// Render workers. A single worker caps total prepared animation memory at `WORKER_BUDGET`, saves a worker thread,
/// and keeps every batch for a file on the thread holding its `!Send` prepared animation.
const WORKERS: usize = 1;
/// Approximate memory expansion factor from raw Lottie JSON bytes to a `rasterlottie::PreparedAnimation`
/// (measured ~69x parse expansion; `prepare_owned` resolves in place without cloning expression-free ASTs).
const PREPARED_BYTES_MULTIPLIER: usize = 80;
/// Estimated bytes of prepared animations one worker keeps, and how long an unused one stays.
const WORKER_BUDGET: usize = 12 * 1024 * 1024;
const PREPARED_IDLE: std::time::Duration = std::time::Duration::from_secs(10);
/// Serializes `rasterlottie` `parse()` + `prepare_owned()` across still decoders and the render worker so at most one
/// thread holds a transient parse/prepare spike at once. Per-frame `render_frame()` runs outside this lock.
static LOTTIE_PREPARE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

type Reply = Vec<(usize, Option<image::RgbaImage>)>;

struct Task {
    id: u64,
    json: std::sync::Arc<Vec<u8>>,
    frames: usize,
    indices: Vec<usize>,
    size: u32,
    reply: std::sync::mpsc::Sender<Reply>,
}

/// What a worker is asked: frames of a file, or to let go of every prepared animation it keeps.
enum Job {
    Render(Task),
    Release,
}

static POOL: std::sync::OnceLock<Vec<std::sync::mpsc::Sender<Job>>> = std::sync::OnceLock::new();

fn workers() -> &'static [std::sync::mpsc::Sender<Job>] {
    POOL.get_or_init(|| {
        (0..WORKERS)
            .map(|index| {
                let (send, receive) = std::sync::mpsc::channel::<Job>();
                std::thread::Builder::new()
                    .name(format!("lottie-{index}"))
                    .spawn(move || worker(receive))
                    .expect("a lottie worker thread");
                send
            })
            .collect()
    })
}

struct Kept {
    id: u64,
    bytes: usize,
    used: std::time::Instant,
    prepared: Prepared,
}

/// Drops the prepared animations every worker keeps (`ui::memory_release`): a file asked for again is prepared again.
/// Starts no worker.
pub fn release_prepared() {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("lottie") {
        return;
    }
    for worker in POOL.get().into_iter().flatten() {
        let _ = worker.send(Job::Release);
    }
}

fn prepare_locked(json: &[u8]) -> Option<Prepared> {
    let _guard = LOTTIE_PREPARE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let animation = parse(json)?;
    Renderer::default().prepare_owned(animation).ok()
}

/// Drops the oldest cached entries until adding `needed` bytes fits within `budget` (or `kept` is empty when
/// `needed` exceeds `budget`), freeing old ASTs before parsing the next file.
fn evict_before_prepare(kept: &mut Vec<Kept>, needed: usize, budget: usize) {
    let limit = budget.saturating_sub(needed);
    while kept.iter().map(|entry| entry.bytes).sum::<usize>() > limit {
        let Some(oldest) = (0..kept.len()).min_by_key(|index| kept[*index].used) else {
            break;
        };
        kept.remove(oldest);
    }
}

fn drop_kept(kept: &mut Vec<Kept>) {
    if !kept.is_empty() || kept.capacity() > 0 {
        *kept = Vec::new();
        crate::heap_trim::wake();
    }
}

fn worker(receive: std::sync::mpsc::Receiver<Job>) {
    let mut kept: Vec<Kept> = Vec::new();
    loop {
        match receive.recv_timeout(PREPARED_IDLE) {
            Ok(Job::Render(task)) => {
                let reply = task.reply.clone();
                let _ = reply.send(render_task(&mut kept, &task));
            }
            Ok(Job::Release) => drop_kept(&mut kept),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => drop_kept(&mut kept),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn estimated_prepared_bytes(json_len: usize) -> usize {
    json_len.saturating_mul(PREPARED_BYTES_MULTIPLIER)
}

fn render_task_with_budget(kept: &mut Vec<Kept>, task: &Task, budget: usize) -> Reply {
    use std::sync::atomic::Ordering::Relaxed;
    let now = std::time::Instant::now();
    kept.retain(|entry| now.duration_since(entry.used) < PREPARED_IDLE);
    let mut transient: Option<Prepared> = None;
    let at = match kept.iter().position(|entry| entry.id == task.id) {
        Some(at) => {
            kept[at].used = now;
            Some(at)
        }
        None => {
            let bytes = estimated_prepared_bytes(task.json.len());
            evict_before_prepare(kept, bytes, budget);
            let started = std::time::Instant::now();
            let built = prepare_locked(&task.json);
            PARSE_US.fetch_add(started.elapsed().as_micros() as u64, Relaxed);
            PARSES.fetch_add(1, Relaxed);
            match built {
                Some(prepared) if bytes <= budget => {
                    kept.push(Kept {
                        id: task.id,
                        bytes,
                        used: now,
                        prepared,
                    });
                    Some(kept.len() - 1)
                }
                Some(prepared) => {
                    transient = Some(prepared);
                    None
                }
                None => None,
            }
        }
    };
    let prepared_ref = at.map(|index| &kept[index].prepared).or(transient.as_ref());
    let reply = task
        .indices
        .iter()
        .map(|index| {
            let started = std::time::Instant::now();
            let frame = prepared_ref.and_then(|prepared| {
                let animation = prepared.animation();
                let frame_at = animation.in_point + (*index).min(task.frames - 1) as f32;
                let rendered = prepared
                    .render_frame(frame_at, config_for(animation, task.size))
                    .ok()?;
                let (pixels, width, height) = unpremultiply(rendered);
                image::RgbaImage::from_raw(width, height, pixels)
            });
            RENDER_US.fetch_add(started.elapsed().as_micros() as u64, Relaxed);
            RENDERS.fetch_add(1, Relaxed);
            (*index, frame)
        })
        .collect();
    if transient.take().is_some() {
        crate::heap_trim::wake();
    }
    reply
}

fn render_task(kept: &mut Vec<Kept>, task: &Task) -> Reply {
    render_task_with_budget(kept, task, WORKER_BUDGET)
}

/// The largest Lottie JSON read (stickers are a few tens of KiB; gift box animations can exceed 512 KiB).
const MAX_JSON: usize = 2 * 1024 * 1024;
/// The largest canvas an animation may declare.
const MAX_DIMENSION: u32 = 1024;

/// Removes Lottie merge-path shape entries (`ty == "mm"`) recursively so `rasterlottie` keeps the shapes' own fills
/// and strokes (used for the `STANDARD_BOX` gift animations whose "Zipper" layer carries merge paths).
pub fn strip_merge_paths(json: &[u8]) -> Option<Vec<u8>> {
    use serde_json::Value;
    fn strip(value: &mut Value) {
        match value {
            Value::Object(map) => {
                if let Some(Value::Array(items)) = map.get_mut("it") {
                    items.retain(|item| item["ty"] != "mm");
                }
                map.values_mut().for_each(strip);
            }
            Value::Array(list) => list.iter_mut().for_each(strip),
            _ => {}
        }
    }
    if json.len() > MAX_JSON {
        return None;
    }
    let mut document: Value = serde_json::from_slice(json).ok()?;
    strip(&mut document);
    serde_json::to_vec(&document).ok()
}

/// The first frame of a Lottie file, `size` pixels on its longer side, as PNG bytes.
pub fn first_frame_png(json: &[u8], size: u32) -> Option<Vec<u8>> {
    frame_png(json, size, None)
}

/// Frame `frame` (in the animation's own frame numbers; `None` is its in point) as PNG bytes.
pub fn frame_png(json: &[u8], size: u32, frame: Option<f32>) -> Option<Vec<u8>> {
    let prepared = prepare_locked(json)?;
    let animation = prepared.animation();
    let at = frame.unwrap_or(animation.in_point);
    let rendered = prepared
        .render_frame(at, config_for(animation, size))
        .ok()?;
    drop(prepared);
    let (pixels, width, height) = unpremultiply(rendered);
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

/// The top-level fields of a Lottie file, as `rasterlottie::Animation` names them; the layers and assets are skipped
/// without being kept.
#[derive(serde::Deserialize)]
struct Header {
    #[serde(rename = "fr")]
    frame_rate: f32,
    #[serde(rename = "ip")]
    in_point: f32,
    #[serde(rename = "op")]
    out_point: f32,
    #[serde(rename = "w")]
    width: u32,
    #[serde(rename = "h")]
    height: u32,
}

impl Header {
    /// The header of a file [`parse`] would take: no larger than [`MAX_JSON`], with a canvas of 1 to
    /// [`MAX_DIMENSION`] pixels a side.
    fn read(json: &[u8]) -> Option<Self> {
        if json.len() > MAX_JSON {
            return None;
        }
        let header: Header = serde_json::from_slice(json).ok()?;
        ((1..=MAX_DIMENSION).contains(&header.width)
            && (1..=MAX_DIMENSION).contains(&header.height))
        .then_some(header)
    }
}

fn parse(json: &[u8]) -> Option<Animation> {
    if json.len() > MAX_JSON {
        return None;
    }
    let animation = Animation::from_json_str(std::str::from_utf8(json).ok()?).ok()?;
    if animation.width == 0
        || animation.height == 0
        || animation.width > MAX_DIMENSION
        || animation.height > MAX_DIMENSION
    {
        return None;
    }
    Some(animation)
}

fn config_for(animation: &Animation, size: u32) -> RenderConfig {
    let scale = size as f32 / animation.width.max(animation.height) as f32;
    RenderConfig::new(Rgba8::TRANSPARENT, scale)
}

/// The renderer returns premultiplied pixels; PNG and GPUI's images hold straight alpha.
fn unpremultiply(rendered: RasterFrame) -> (Vec<u8>, u32, u32) {
    let mut pixels = rendered.pixels;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha == 0 {
            pixel[..3].fill(0);
        } else if alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    (pixels, rendered.width, rendered.height)
}

/// A Lottie file played frame by frame. The official player (module 445972, rlottie) reads the frame count
/// and rate from the file: `lottie_frame_count` is the in point to the out point, and frame `i` is drawn at the in
/// point plus `i`.
///
/// Only the file itself is kept. The parsed animation is about thirty times the size of the JSON, so it lives for
/// one render job and is dropped with it.
pub struct Source {
    /// Key of this file in its worker's prepared-animation cache.
    id: u64,
    json: std::sync::Arc<Vec<u8>>,
    frames: usize,
    frame_rate: f32,
}

impl Source {
    /// The file's frame count and rate, from its top-level fields only. Parsing the whole animation here (as the
    /// worker does again when it renders) took some 30 MB for a moment per sticker, on as many threads as a picker
    /// opened stickers at once. A file whose layers do not parse is caught by the worker, whose frames then fail.
    pub fn parse(json: &[u8]) -> Option<Self> {
        let header = Header::read(json)?;
        let frames = ((header.out_point - header.in_point).max(0.).floor() as usize).max(1);
        (header.frame_rate > 0.).then(|| Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            json: std::sync::Arc::new(json.to_vec()),
            frames,
            frame_rate: header.frame_rate,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.frames
    }

    /// The file's frame rate in frames per second.
    pub fn frame_rate(&self) -> f32 {
        self.frame_rate
    }

    #[cfg(test)]
    /// Frame `index` as straight-alpha RGBA pixels, `size` on the longer side.
    pub fn render(&self, index: usize, size: u32) -> Option<image::RgbaImage> {
        self.render_many(&[index], size).pop()?.1
    }

    /// The frames `indices`, each as straight-alpha RGBA pixels, `size` on the longer side. The file is parsed and
    /// prepared once for the whole batch.
    pub fn render_many(
        &self,
        indices: &[usize],
        size: u32,
    ) -> Vec<(usize, Option<image::RgbaImage>)> {
        let (reply, answer) = std::sync::mpsc::channel();
        let pool = workers();
        let sent = pool[self.id as usize % pool.len()].send(Job::Render(Task {
            id: self.id,
            json: self.json.clone(),
            frames: self.frames,
            indices: indices.to_vec(),
            size,
            reply,
        }));
        match sent.ok().and_then(|()| answer.recv().ok()) {
            Some(frames) => frames,
            None => indices.iter().map(|index| (*index, None)).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One 100 by 100 layer holding a filled red rectangle.
    const SQUARE: &str = include_str!("../../tests/fixtures/sticker_square.json");

    #[test]
    fn a_frame_renders_to_a_png_with_transparent_corners() {
        let png = first_frame_png(SQUARE.as_bytes(), 50).expect("renders");
        let decoded = image::load_from_memory(&png).expect("png").to_rgba8();
        assert_eq!(decoded.dimensions(), (50, 50));
        assert_eq!(decoded.get_pixel(0, 0)[3], 0);
        let middle = decoded.get_pixel(25, 25);
        assert!(middle[0] > 240 && middle[1] < 15 && middle[3] == 255);
    }

    /// `CLOUDCORD_LOTTIE_FILE=<json> cargo test -p cloudcord lottie::tests::frame_cost -- --ignored --nocapture`
    /// prints what one frame of a real sticker costs at the picker's and the message list's device sizes.
    #[test]
    #[ignore]
    fn frame_cost() {
        let path = std::env::var("CLOUDCORD_LOTTIE_FILE").expect("CLOUDCORD_LOTTIE_FILE");
        let json = std::fs::read(path).expect("read");
        let source = Source::parse(&json).expect("parses");
        println!(
            "frames={} fps={}",
            source.frame_count(),
            source.frame_rate()
        );
        for size in [96, 192, 160, 320] {
            let _ = source.render(0, size);
            let started = std::time::Instant::now();
            let runs = source.frame_count().min(60);
            for index in 0..runs {
                source.render(index, size).expect("renders");
            }
            let each = started.elapsed() / runs as u32;
            println!("size={size} per_frame={each:?} bytes={}", size * size * 4);
        }
    }

    #[test]
    fn the_header_reads_what_the_whole_file_says() {
        let source = Source::parse(SQUARE.as_bytes()).expect("parses");
        let animation = parse(SQUARE.as_bytes()).expect("parses");
        assert_eq!(
            source.frame_count(),
            (animation.duration_frames().floor() as usize).max(1)
        );
        assert_eq!(source.frame_rate(), animation.frame_rate);
        assert!(Source::parse(b"not json").is_none());
        assert!(Source::parse(br#"{"fr":30,"ip":0,"op":30,"w":0,"h":100}"#).is_none());
        assert!(Source::parse(br#"{"fr":30,"ip":0,"op":30,"w":100,"h":2000}"#).is_none());
        assert!(Source::parse(br#"{"fr":0,"ip":0,"op":30,"w":100,"h":100}"#).is_none());
        // Layers that do not parse pass the header; the worker's frames then fail.
        let broken = br#"{"fr":30,"ip":0,"op":30,"w":100,"h":100,"layers":5}"#;
        assert!(parse(broken).is_none());
        let source = Source::parse(broken).expect("the header reads");
        assert!(source.render(0, 50).is_none());
    }
    /// A file whose prepared animation was released renders again (its worker prepares it anew).
    #[test]
    fn a_released_file_renders_again() {
        let source = Source::parse(SQUARE.as_bytes()).expect("parses");
        assert!(source.render(0, 50).is_some());
        release_prepared();
        assert!(source.render(0, 50).is_some());
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(first_frame_png(b"not json", 50).is_none());
        assert!(first_frame_png(&vec![b' '; MAX_JSON + 1], 50).is_none());
    }

    #[test]
    fn evict_before_prepare_drops_oldest_entries_to_make_room() {
        let now = std::time::Instant::now();
        let entry = |id: u64, bytes: usize, age_secs: u64| Kept {
            id,
            bytes,
            used: now - std::time::Duration::from_secs(age_secs),
            prepared: prepare_locked(SQUARE.as_bytes()).expect("prepares"),
        };
        let mut kept = vec![entry(1, 5, 30), entry(2, 5, 10), entry(3, 2, 20)];
        // Adding 6 bytes under a 12-byte budget requires existing entries <= 6 bytes.
        evict_before_prepare(&mut kept, 6, 12);
        let ids: Vec<u64> = kept.iter().map(|entry| entry.id).collect();
        assert_eq!(ids, vec![2]);
        // An entry larger than the whole budget empties the cache before parsing.
        evict_before_prepare(&mut kept, 15, 12);
        assert!(kept.is_empty());
    }

    #[test]
    fn oversized_prepared_animation_renders_without_being_retained() {
        let json = std::sync::Arc::new(SQUARE.as_bytes().to_vec());
        let estimated = estimated_prepared_bytes(json.len());
        assert_eq!(estimated, json.len() * 80);
        // A 463 KiB sticker (~37 MiB estimated) exceeds `WORKER_BUDGET` (12 MiB).
        assert!(estimated_prepared_bytes(463 * 1024) > WORKER_BUDGET);

        let (tx, _rx) = std::sync::mpsc::channel();
        let make_task = |id: u64| Task {
            id,
            json: json.clone(),
            frames: 1,
            indices: vec![0],
            size: 32,
            reply: tx.clone(),
        };

        // Within budget: entry stays cached in `kept`.
        let mut kept = Vec::new();
        let fit_reply = render_task_with_budget(&mut kept, &make_task(1), estimated);
        assert_eq!(fit_reply.len(), 1);
        assert!(fit_reply[0].1.is_some());
        assert_eq!(kept.len(), 1);

        // Over budget: evicts existing entries, renders the batch, and drops immediately without caching.
        let over_reply = render_task_with_budget(&mut kept, &make_task(2), estimated - 1);
        assert_eq!(over_reply.len(), 1);
        assert!(over_reply[0].1.is_some());
        assert!(
            kept.is_empty(),
            "oversized Lottie animation must not stay pinned in worker cache"
        );
    }

    #[test]
    fn prepare_owned_matches_prepare_for_expression_free_animation() {
        let animation = parse(SQUARE.as_bytes()).expect("parses");
        let renderer = Renderer::default();
        let config = config_for(&animation, 64);
        let layers_ptr = animation.layers.as_ptr();
        let from_ref = renderer.prepare(&animation).expect("prepare");
        let from_owned = renderer.prepare_owned(animation).expect("prepare_owned");
        assert_eq!(
            from_owned.animation().layers.as_ptr(),
            layers_ptr,
            "expression-free prepare_owned must move layers without cloning"
        );
        let ref_frame = from_ref.render_frame(0.0, config).expect("render ref");
        let owned_frame = from_owned.render_frame(0.0, config).expect("render owned");
        assert_eq!(ref_frame.width, owned_frame.width);
        assert_eq!(ref_frame.height, owned_frame.height);
        assert_eq!(ref_frame.pixels, owned_frame.pixels);
    }

    #[test]
    fn prepare_owned_matches_prepare_for_supported_path_expression() {
        const PATH_EXPR: &str = r#"{
            "v":"5.7.6",
            "fr":30,
            "ip":0,
            "op":60,
            "w":64,
            "h":64,
            "layers":[
                {
                    "nm":"Head",
                    "ind":1,
                    "ty":4,
                    "hd":true,
                    "shapes":[
                        {
                            "ty":"gr",
                            "nm":"Group 1",
                            "it":[
                                {
                                    "ty":"sh",
                                    "nm":"Path 1",
                                    "ks":{
                                        "a":0,
                                        "k":{"c":true,"i":[[0,0],[0,0],[0,0],[0,0]],"o":[[0,0],[0,0],[0,0],[0,0]],"v":[[16,16],[48,16],[48,48],[16,48]]}
                                    }
                                }
                            ]
                        }
                    ]
                },
                {
                    "nm":"Mask",
                    "ind":2,
                    "ty":4,
                    "shapes":[
                        {
                            "ty":"gr",
                            "it":[
                                {
                                    "ty":"sh",
                                    "nm":"Path 1",
                                    "ks":{
                                        "x":"var $bm_rt; $bm_rt = thisComp.layer('Head').content('Group 1').content('Path 1').path;"
                                    }
                                },
                                {"ty":"fl","c":{"a":0,"k":[1,0,0,1]},"o":{"a":0,"k":100}},
                                {"ty":"tr","a":{"a":0,"k":[0,0]},"p":{"a":0,"k":[0,0]},"s":{"a":0,"k":[100,100]},"r":{"a":0,"k":0},"o":{"a":0,"k":100}}
                            ]
                        }
                    ]
                }
            ]
        }"#;
        let animation = parse(PATH_EXPR.as_bytes()).expect("parses");
        let renderer = Renderer::default();
        let config = config_for(&animation, 64);
        let from_ref = renderer.prepare(&animation).expect("prepare");
        let from_owned = renderer.prepare_owned(animation).expect("prepare_owned");
        let ref_frame = from_ref.render_frame(0.0, config).expect("render ref");
        let owned_frame = from_owned.render_frame(0.0, config).expect("render owned");
        assert_eq!(ref_frame.width, owned_frame.width);
        assert_eq!(ref_frame.height, owned_frame.height);
        assert_eq!(ref_frame.pixels, owned_frame.pixels);
        let center = (32 * 64 + 32) * 4;
        assert!(owned_frame.pixels[center] > 240 && owned_frame.pixels[center + 3] == 255);
    }

    #[test]
    fn unsupported_non_path_expression_still_rejected_identically() {
        const UNSUPPORTED_EXPR: &str = r#"{
            "v":"5.7.6",
            "fr":30,
            "ip":0,
            "op":30,
            "w":64,
            "h":64,
            "layers":[
                {
                    "nm":"Rect",
                    "ind":1,
                    "ty":4,
                    "ks":{
                        "a":{"a":0,"k":[0,0]},
                        "p":{"a":0,"k":[32,32]},
                        "s":{"a":0,"k":[100,100]},
                        "r":{"a":0,"k":0},
                        "o":{"a":0,"k":100,"x":"wiggle(2, 10)"}
                    },
                    "shapes":[
                        {
                            "ty":"rc",
                            "p":{"a":0,"k":[0,0]},
                            "s":{"a":0,"k":[32,32]},
                            "r":{"a":0,"k":0}
                        },
                        {"ty":"fl","c":{"a":0,"k":[1,0,0,1]},"o":{"a":0,"k":100}}
                    ]
                }
            ]
        }"#;
        let animation = parse(UNSUPPORTED_EXPR.as_bytes()).expect("parses");
        let profile = rasterlottie::SupportProfile::target_corpus();
        let analyzed = rasterlottie::analyze_animation_with_profile(&animation, profile);
        assert!(!analyzed.is_supported());
        let renderer = Renderer::new(profile);
        let ref_report = match renderer.prepare(&animation) {
            Err(rasterlottie::RasterlottieError::UnsupportedFeatures { report }) => report,
            other => panic!("expected UnsupportedFeatures from prepare, got {other:?}"),
        };
        let owned_report = match renderer.prepare_owned(animation) {
            Err(rasterlottie::RasterlottieError::UnsupportedFeatures { report }) => report,
            other => panic!("expected UnsupportedFeatures from prepare_owned, got {other:?}"),
        };
        assert_eq!(analyzed.issues, ref_report.issues);
        assert_eq!(ref_report.issues, owned_report.issues);
    }
}
