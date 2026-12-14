//! Timing spans for what the user waits on: pictures (asked for, bytes in, decoded, first painted), channel and DM
//! openings (selected, route switched, first frame, first message list frame, its avatars painted), the clip editor
//! (opened, shown, file read, first and all timeline thumbnails painted, first video frame painted), and every frame
//! of the main window (from what caused it to its paint and to its present, and from one present to the next) with the
//! waits of asynchronous results before a frame shows them.
//!
//! Off unless `CLOUDCORD_LATENCY` is set (to anything but `0`) when the process starts. Off, every hook is one relaxed
//! atomic load and returns; nothing is allocated or formatted. On, finished spans are kept in memory for the
//! harness's `latency report` and `latency dump` steps, and each is written as a debug event (`target:
//! "cloudcord::latency"`). A build without the harness (and a capture build with `CLOUDCORD_LATENCY=log`) also writes
//! the report every 30 seconds and at exit to a file of its own, `latency/cloudcord-latency-<seconds>.log` in the data folder, and starts
//! the next stretch afresh. None of it ever holds an image key, a URL, an id, a name or any content: a span is named by
//! an opaque sequence number, its kind and its source, so the file can be shared as it is.

use std::collections::HashMap;
use std::panic::Location;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Region views rebuilt since the main view's frame began.
static REGIONS_RENDERED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);
/// The file the report goes to each [`LOG_EVERY`], when the report is logged.
static LOG_FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
/// How often the logged report is written.
const LOG_EVERY: Duration = Duration::from_secs(30);

/// Reads `CLOUDCORD_LATENCY` once, first thing in `main`, and installs gpui's image hooks when it is on.
pub fn init() {
    let value = std::env::var("CLOUDCORD_LATENCY").unwrap_or_default();
    if value.is_empty() || value == "0" {
        return;
    }
    if (!cfg!(feature = "capture") || value == "log")
        && let Some(folder) = crate::storage::data_dir().map(|dir| dir.join("latency"))
        && std::fs::create_dir_all(&folder).is_ok()
    {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let path = folder.join(format!("cloudcord-latency-{stamp}.log"));
        if let Ok(file) = std::fs::File::create(&path)
            && let Ok(mut log) = LOG_FILE.lock()
        {
            *log = Some(file);
        }
    }
    if let Ok(mut recorder) = RECORDER.lock() {
        *recorder = Some(Recorder::new(Instant::now()));
    }
    gpui::set_image_timing_hooks(gpui::ImageTimingHooks {
        decoded: image_decoded,
        painted: image_painted,
    });
    gpui::set_frame_presented_hook(frame_presented);
    gpui::set_dirty_stamps(true);
    ENABLED.store(true, Ordering::Release);
}

/// Writes the report of the stretch since the last one to the log file, if there is one, and forgets the finished spans.
fn log_report(recorder: &mut Recorder, now: Instant) {
    use std::io::Write;
    let Ok(mut log) = LOG_FILE.lock() else {
        return;
    };
    let Some(file) = log.as_mut() else {
        return;
    };
    recorder.prune(now);
    let mut text = format!(
        "latency window: since_start_s={:.0} window_s={:.0}\n",
        recorder.since_start_ms(now) / 1000.,
        ms(recorder.window_start, now) / 1000.,
    );
    for line in recorder.report() {
        text.push_str(&line);
        text.push('\n');
    }
    let _ = file.write_all(text.as_bytes());
    let _ = file.flush();
    recorder.reset();
    recorder.window_start = now;
}

/// Whether spans are recorded in this process.
#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Runs `record` on the recorder when spans are on.
#[inline]
fn with(record: impl FnOnce(&mut Recorder)) {
    if !enabled() {
        return;
    }
    if let Ok(mut recorder) = RECORDER.lock()
        && let Some(recorder) = recorder.as_mut()
    {
        record(recorder);
    }
}

/// What a picture is drawn as, from its image key's prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImageKind {
    Avatar,
    GuildIcon,
    Emoji,
    Attachment,
    Embed,
    AppIcon,
    Sticker,
    Other,
}

impl ImageKind {
    pub fn of(key: &str) -> Self {
        let prefix = key.split(':').next().unwrap_or("");
        match prefix {
            "avatar" | "avatar-live" | "avatar-full" | "userpfp" | "tag-avatar" | "cp-user" => {
                Self::Avatar
            }
            "guild" | "guild-live" | "cp-guild" => Self::GuildIcon,
            "custom" | "custom-animated" | "emoji-id" | "emoji" | "sprite" | "dsprite"
            | "button-sprite" | "reaction" => Self::Emoji,
            "attachment" | "lightbox" | "full" | "gallery" | "forum-thumbnail" => Self::Attachment,
            "embed" | "gifv" => Self::Embed,
            "app-icon" | "presence-app" | "game-icon" | "shelf-icon" | "linked-lobby-app"
            | "launcher-cover" | "game-cover" | "cp-game" => Self::AppIcon,
            "sticker" | "stickeranim" | "ms-sticker" => Self::Sticker,
            _ if key.contains("/avatars/") => Self::Avatar,
            _ => Self::Other,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Avatar => "avatar",
            Self::GuildIcon => "guild_icon",
            Self::Emoji => "emoji",
            Self::Attachment => "attachment",
            Self::Embed => "embed",
            Self::AppIcon => "app_icon",
            Self::Sticker => "sticker",
            Self::Other => "other",
        }
    }

    const ALL: [Self; 8] = [
        Self::Avatar,
        Self::GuildIcon,
        Self::Emoji,
        Self::Attachment,
        Self::Embed,
        Self::AppIcon,
        Self::Sticker,
        Self::Other,
    ];
}

/// Where a picture's encoded bytes came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// Downloaded.
    Network,
    /// Read from the picture cache on disk (or the emoji cell packs).
    Disk,
    /// Decoded from the address itself (`data:`) or read from a plugin's own file.
    Inline,
    /// Already in memory when a view asked for it.
    Memory,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Disk => "disk",
            Self::Inline => "inline",
            Self::Memory => "memory",
        }
    }
}

/// What a picture still needed when a view first drew it from memory: nothing (its decoded copy or atlas tiles were
/// there), a decode by `img()`, or a decode of its pixels again by the decoded-picture cache (`image_cache::refill`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Decoded {
    Present,
    Decode,
    Refill,
}

impl Decoded {
    fn name(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Decode => "decode",
            Self::Refill => "refill",
        }
    }
}

/// What started a frame: the earliest such event since the frame before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Trigger {
    /// A press, a key or a scroll.
    Input,
    /// The pointer moved (a hover).
    Hover,
    /// A picture's bytes or pixels landed.
    Image,
    /// The decoded-picture cache's sweep, or a GIF tile's release, redrew the main view.
    Sweep,
    Async,
    Timer,
    /// Nothing the app stamped: gpui's own wakes (a decode that finished, a resize).
    Other,
}

impl Trigger {
    fn name(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Hover => "hover",
            Self::Image => "image",
            Self::Sweep => "sweep",
            Self::Async => "async",
            Self::Timer => "timer",
            Self::Other => "other",
        }
    }
}

/// An asynchronous result that a frame has to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Completion {
    /// The open channel's page of messages was applied.
    Messages,
    /// A picture's bytes were applied.
    Image,
    /// Any other update from the network side.
    Update,
    /// The decoded-picture cache put a picture's pixels back.
    Refill,
    /// gpui finished decoding a picture.
    Decode,
    /// The clip player cut a timeline thumbnail.
    ClipThumb,
    /// The clip player decoded a video frame.
    ClipFrame,
    /// A background thread's result redrew the main view (the harness's `pulse`, a stream's frames).
    Pulse,
}

impl Completion {
    fn name(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Image => "image",
            Self::Update => "update",
            Self::Refill => "refill",
            Self::Decode => "decode",
            Self::ClipThumb => "clip_thumb",
            Self::ClipFrame => "clip_frame",
            Self::Pulse => "pulse",
        }
    }

    const ALL: [Self; 8] = [
        Self::Messages,
        Self::Image,
        Self::Update,
        Self::Refill,
        Self::Decode,
        Self::ClipThumb,
        Self::ClipFrame,
        Self::Pulse,
    ];
}

/// What the clip player thread reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipStage {
    /// The whole file was read and indexed (`loaded`).
    Probed,
    /// The first video frame was decoded and scaled.
    FirstFrame,
    /// The first timeline thumbnail was cut.
    FirstThumb,
}

/// A trigger counts as the cause of a change it came at most this long before.
const TRIGGER_REACH: Duration = Duration::from_millis(50);
/// A picture span is given up (counted as never painted) this long after it was asked for.
const IMAGE_GIVE_UP: Duration = Duration::from_secs(20);
/// A navigation or clip span is closed with what it reached this long after it began.
const SPAN_GIVE_UP: Duration = Duration::from_secs(20);
/// A picture painted this recently counts as on screen: a view asking for it again starts no span.
const ON_SCREEN: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
struct DecodeTimes {
    asked: Instant,
    started: Instant,
    finished: Instant,
    pixels: u64,
}

#[derive(Clone, Debug)]
struct ImageSpan {
    seq: u64,
    kind: ImageKind,
    source: Option<Source>,
    asked: Instant,
    bytes: Option<Instant>,
    arrived: Option<Instant>,
    decode: Option<DecodeTimes>,
    refill: Option<Instant>,
    /// A view drew in its place (asked for it and did not have it) before it came: it was on screen, waited for.
    wanted: bool,
}

/// A picture span that reached its first paint.
#[derive(Clone, Debug)]
pub struct ImageRecord {
    pub seq: u64,
    pub kind: ImageKind,
    pub source: Source,
    /// For a picture drawn from memory: what it still needed.
    pub decoded: Decoded,
    pub total_ms: f64,
    /// Asked for to bytes in (network side).
    pub fetch_ms: Option<f64>,
    /// Bytes in to applied by the main thread.
    pub deliver_ms: Option<f64>,
    /// Decode asked for to begun, and its own time.
    pub decode_wait_ms: Option<f64>,
    pub decode_ms: Option<f64>,
    /// From the last of applied or decoded to the paint.
    pub paint_ms: f64,
    pub pixels: u64,
    /// A view was waiting for it; otherwise it was asked for ahead of being shown (or shown only later).
    pub wanted: bool,
}

#[derive(Clone, Debug)]
struct NavSpan {
    seq: u64,
    dm: bool,
    first: bool,
    cached: Option<bool>,
    began: Instant,
    routed: Option<Instant>,
    view: Option<Instant>,
    fetched: Option<Instant>,
    messages: Option<Instant>,
    /// The frame being drawn shows the new route, and its message list.
    frame_view: bool,
    frame_messages: bool,
    /// Avatars the message list asked for in its first frame: key, image id once known, when asked, when painted.
    avatars: HashMap<String, (Option<u64>, Instant, Option<Instant>)>,
    collecting: bool,
}

/// A channel or DM opening.
#[derive(Clone, Debug)]
pub struct NavRecord {
    pub seq: u64,
    pub dm: bool,
    /// The first opening of this channel in the process.
    pub first: bool,
    /// Its messages were in memory when the route switched.
    pub cached: bool,
    pub route_ms: Option<f64>,
    pub view_ms: Option<f64>,
    pub fetched_ms: Option<f64>,
    pub messages_ms: Option<f64>,
    pub avatars_ms: Option<f64>,
    pub avatars: usize,
}

#[derive(Clone, Debug, Default)]
struct ClipSpan {
    seq: u64,
    opened: Option<Instant>,
    shown: Option<Instant>,
    probed: Option<Instant>,
    thumbs_asked: Option<(Instant, usize)>,
    first_thumb_ready: Option<Instant>,
    first_thumb_polled: Option<Instant>,
    first_thumb_painted: Option<Instant>,
    all_thumbs_polled: Option<Instant>,
    all_thumbs_painted: Option<Instant>,
    first_frame_ready: Option<Instant>,
    first_frame_polled: Option<Instant>,
    first_frame_painted: Option<Instant>,
    frame_pending: [bool; 4],
}

/// A clip editor opening: milliseconds from the open to each stage it reached.
#[derive(Clone, Debug, Default)]
pub struct ClipRecord {
    pub seq: u64,
    pub shown_ms: Option<f64>,
    pub probed_ms: Option<f64>,
    pub thumbs_asked_ms: Option<f64>,
    pub thumbs: usize,
    pub first_thumb_ready_ms: Option<f64>,
    pub first_thumb_painted_ms: Option<f64>,
    pub all_thumbs_painted_ms: Option<f64>,
    pub first_frame_ready_ms: Option<f64>,
    pub first_frame_painted_ms: Option<f64>,
}

/// A video's start, counted from the play that began its load: milliseconds to each step it reached.
#[derive(Clone, Debug, Default)]
pub struct VideoRecord {
    pub seq: u64,
    pub container: &'static str,
    pub codec: &'static str,
    pub backend: &'static str,
    /// The first byte of the file arrived.
    pub first_byte_ms: Option<f64>,
    /// The sample index was read (the `moov` box, or the WebM clusters).
    pub indexed_ms: Option<f64>,
    /// The video decoder was opened.
    pub decoder_ms: Option<f64>,
    /// The first picture was decoded and made ready for the screen.
    pub first_picture_ms: Option<f64>,
    /// The first picture was handed to the view.
    pub shown_ms: Option<f64>,
    /// The sound started moving.
    pub audio_ms: Option<f64>,
    /// The whole file was in.
    pub downloaded_ms: Option<f64>,
}

/// One frame of the main window.
#[derive(Clone, Copy, Debug)]
pub struct FrameRecord {
    pub trigger: Trigger,
    /// From the window turning dirty to the frame's start: the wait for the frame clock and the paint message.
    pub dirty_to_start_ms: Option<f64>,
    /// From the trigger to the frame's start (`Root::render`) and to its paint's end.
    pub to_start_ms: f64,
    pub to_paint_ms: f64,
    pub draw_ms: f64,
    /// From the trigger to the return of the frame's present, and from the paint's end to it (gpui's own frames only).
    pub to_present_ms: Option<f64>,
    pub present_ms: Option<f64>,
    /// The region views rebuilt in the frame (`regions.rs`).
    pub regions: u32,
    /// The input events (presses, keys, scrolls, pointer moves) dispatched since the frame before.
    pub inputs: u32,
    /// The caller of the notify or refresh that turned the window dirty for the frame (`None`: not known, or no
    /// change).
    pub by: Option<&'static Location<'static>>,
}

/// An asynchronous result and the frame that first showed it.
#[derive(Clone, Copy, Debug)]
pub struct WaitRecord {
    pub completion: Completion,
    pub to_start_ms: f64,
    pub to_paint_ms: f64,
    /// It waited longer than one refresh interval before a frame began drawing it.
    pub late: bool,
}

fn ms(from: Instant, to: Instant) -> f64 {
    to.saturating_duration_since(from).as_secs_f64() * 1000.
}

/// Every span, apart from gpui and the clock so it can be tested.
pub struct Recorder {
    origin: Instant,
    window_start: Instant,
    seq: u64,
    by_key: HashMap<String, ImageSpan>,
    by_id: HashMap<u64, Vec<ImageSpan>>,
    last_painted: HashMap<u64, Instant>,
    images: Vec<ImageRecord>,
    unpainted: HashMap<(Source, ImageKind, bool), usize>,
    decodes: Vec<(f64, f64, u64)>,
    nav: Option<NavSpan>,
    navs: Vec<NavRecord>,
    visited: std::collections::HashSet<u64>,
    clip: Option<ClipSpan>,
    clips: Vec<ClipRecord>,
    videos: Vec<VideoRecord>,
    /// The recent triggers, oldest first.
    triggers: std::collections::VecDeque<(Instant, Trigger)>,
    /// The frame being drawn: when it began, when the window turned dirty for it, and what it is counted from.
    frame_start: Option<Instant>,
    frame_dirty: Option<Instant>,
    frame_from: Option<(Instant, Trigger)>,
    /// Who turned the window dirty, as gpui says before the frame begins, and for the frame being drawn.
    next_by: Option<&'static Location<'static>>,
    frame_by: Option<&'static Location<'static>>,
    last_dirty: Option<Instant>,
    frames: Vec<FrameRecord>,
    pending: Vec<(Instant, Completion)>,
    waits: Vec<WaitRecord>,
    interval_ms: f64,
    last_prune: Instant,
    /// The main window (`WindowId::as_u64`), the frame of it waiting for its present (index in `frames`, trigger
    /// time, paint end), the last present, and the gaps between presents (whether the later frame followed a hover).
    main_window: Option<u64>,
    awaiting_present: Option<(usize, Instant, Instant)>,
    last_present: Option<Instant>,
    present_gaps: Vec<(f64, bool)>,
    /// Input events since the last frame, and how long each input waited in the system's queue before it was
    /// dispatched (the system's millisecond clock, so its resolution is coarse: about 16 ms).
    inputs: u32,
    queue_delays: Vec<f64>,
    /// Frames drawn while the window was not the active one, and while the system saved power (battery saver or
    /// energy saver): gpui spaces those frames out.
    frames_inactive: u32,
    frames_low_power: u32,
    /// Picture spans given up that a view had been waiting for.
    unpainted_wanted: u32,
    /// Keys a view drew in the place of before they were asked for.
    wanted: std::collections::HashSet<String>,
    /// How often each named branch of the app ran (`mark`).
    marks: std::collections::BTreeMap<&'static str, u32>,
}

impl Recorder {
    pub fn new(now: Instant) -> Self {
        Self {
            origin: now,
            window_start: now,
            seq: 0,
            by_key: HashMap::new(),
            by_id: HashMap::new(),
            last_painted: HashMap::new(),
            images: Vec::new(),
            unpainted: HashMap::new(),
            decodes: Vec::new(),
            nav: None,
            navs: Vec::new(),
            visited: std::collections::HashSet::new(),
            clip: None,
            clips: Vec::new(),
            videos: Vec::new(),
            triggers: std::collections::VecDeque::new(),
            frame_start: None,
            frame_dirty: None,
            frame_from: None,
            next_by: None,
            frame_by: None,
            last_dirty: None,
            frames: Vec::new(),
            pending: Vec::new(),
            waits: Vec::new(),
            interval_ms: 1000. / 60.,
            last_prune: now,
            main_window: None,
            awaiting_present: None,
            last_present: None,
            present_gaps: Vec::new(),
            inputs: 0,
            queue_delays: Vec::new(),
            frames_inactive: 0,
            frames_low_power: 0,
            unpainted_wanted: 0,
            wanted: std::collections::HashSet::new(),
            marks: std::collections::BTreeMap::new(),
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Forgets every finished span (the harness's `latency reset`); open spans stay.
    pub fn reset(&mut self) {
        self.images.clear();
        self.unpainted.clear();
        self.decodes.clear();
        self.navs.clear();
        self.clips.clear();
        self.videos.clear();
        self.frames.clear();
        self.waits.clear();
        self.present_gaps.clear();
        self.queue_delays.clear();
        self.frames_inactive = 0;
        self.frames_low_power = 0;
        self.unpainted_wanted = 0;
        self.awaiting_present = None;
        self.marks.clear();
    }

    /// The branch `name` of the app ran once.
    pub fn mark(&mut self, name: &'static str) {
        *self.marks.entry(name).or_default() += 1;
    }

    // Pictures.

    /// `key` was asked for from the network side (`Request::Image`).
    pub fn image_requested(&mut self, key: &str, now: Instant) {
        if self.by_key.contains_key(key) {
            return;
        }
        let seq = self.next_seq();
        self.by_key.insert(
            key.to_owned(),
            ImageSpan {
                seq,
                kind: ImageKind::of(key),
                source: None,
                asked: now,
                bytes: None,
                arrived: None,
                decode: None,
                refill: None,
                wanted: self.wanted.remove(key),
            },
        );
    }

    /// The network side has the bytes of `key` from `source` (the first source counts).
    pub fn image_bytes(&mut self, key: &str, source: Source, now: Instant) {
        if let Some(span) = self.by_key.get_mut(key)
            && span.bytes.is_none()
        {
            span.bytes = Some(now);
            span.source = Some(source);
        }
    }

    /// The main thread applied the bytes of `key`, which make the image `id`.
    pub fn image_arrived(&mut self, key: &str, id: u64, now: Instant) {
        if let Some(mut span) = self.by_key.remove(key) {
            span.arrived = Some(now);
            if span.bytes.is_none() {
                span.bytes = Some(now);
            }
            if span.source.is_none() {
                span.source = Some(Source::Disk);
            }
            self.by_id.entry(id).or_default().push(span);
        }
        if let Some(nav) = self.nav.as_mut()
            && let Some((known, _, _)) = nav.avatars.get_mut(key)
        {
            *known = Some(id);
        }
    }

    /// A view drew in the place of `key`, which it does not have yet (asked for already, or about to be).
    pub fn image_wanted(&mut self, key: &str) {
        if let Some(span) = self.by_key.get_mut(key) {
            span.wanted = true;
        } else if !self.wanted.contains(key) {
            if self.wanted.len() >= 4096 {
                self.wanted.clear();
            }
            self.wanted.insert(key.to_owned());
        }
    }

    /// A view asked for `key`, held in memory as the image `id`. Starts a span unless the picture is on screen or one
    /// is open for it.
    pub fn image_drawn_from_memory(&mut self, key: &str, id: u64, now: Instant) {
        if self.by_key.contains_key(key) || self.by_id.contains_key(&id) {
            return;
        }
        if self
            .last_painted
            .get(&id)
            .is_some_and(|at| now.saturating_duration_since(*at) < ON_SCREEN)
        {
            return;
        }
        let seq = self.next_seq();
        self.by_id.entry(id).or_default().push(ImageSpan {
            seq,
            kind: ImageKind::of(key),
            source: Some(Source::Memory),
            asked: now,
            bytes: Some(now),
            arrived: Some(now),
            decode: None,
            refill: None,
            wanted: true,
        });
    }

    /// `img()` decoded the image `id`.
    pub fn image_decoded(&mut self, timing: &gpui::ImageDecodeTiming) {
        let pixels = u64::from(timing.width) * u64::from(timing.height);
        self.completion(Completion::Decode, timing.finished);
        self.decodes.push((
            ms(timing.asked, timing.started),
            ms(timing.started, timing.finished),
            pixels,
        ));
        if let Some(spans) = self.by_id.get_mut(&timing.image_id) {
            for span in spans.iter_mut().filter(|span| span.decode.is_none()) {
                span.decode = Some(DecodeTimes {
                    asked: timing.asked,
                    started: timing.started,
                    finished: timing.finished,
                    pixels,
                });
            }
        }
    }

    /// The decoded-picture cache put the pixels of the image `id` back.
    pub fn image_refilled(&mut self, id: u64, now: Instant) {
        if let Some(spans) = self.by_id.get_mut(&id) {
            for span in spans.iter_mut() {
                span.refill.get_or_insert(now);
            }
        }
    }

    /// A window painted the image `id`.
    pub fn image_painted(&mut self, id: u64, now: Instant) {
        self.last_painted.insert(id, now);
        if let Some(nav) = self.nav.as_mut() {
            for (known, asked, painted) in nav.avatars.values_mut() {
                if *known == Some(id) && painted.is_none() && now >= *asked {
                    *painted = Some(now);
                }
            }
        }
        let Some(spans) = self.by_id.remove(&id) else {
            return;
        };
        for span in spans {
            let record = image_record(&span, now);
            tracing::debug!(
                target: "cloudcord::latency",
                seq = record.seq,
                kind = record.kind.name(),
                source = record.source.name(),
                decoded = record.decoded.name(),
                total_ms = record.total_ms,
                paint_ms = record.paint_ms,
                pixels = record.pixels,
                "picture painted"
            );
            self.images.push(record);
        }
    }

    // Channel and DM openings.

    /// A channel or DM is being selected.
    pub fn nav_begin(&mut self, channel: u64, dm: bool, now: Instant) {
        self.nav_finish(false);
        let first = self.visited.insert(channel);
        let seq = self.next_seq();
        self.nav = Some(NavSpan {
            seq,
            dm,
            first,
            cached: None,
            began: now,
            routed: None,
            view: None,
            fetched: None,
            messages: None,
            frame_view: false,
            frame_messages: false,
            avatars: HashMap::new(),
            collecting: false,
        });
    }

    /// The route switched to the channel; `cached`: its messages were in memory.
    pub fn nav_routed(&mut self, cached: bool, now: Instant) {
        if let Some(nav) = self.nav.as_mut()
            && nav.routed.is_none()
        {
            nav.routed = Some(now);
            nav.cached = Some(cached);
        }
    }

    /// The open channel's page of messages was applied.
    pub fn nav_fetched(&mut self, now: Instant) {
        if let Some(nav) = self.nav.as_mut()
            && nav.routed.is_some()
            && nav.fetched.is_none()
        {
            nav.fetched = Some(now);
        }
    }

    /// Whether the message list's avatars of a new route are being noted.
    pub fn collecting_avatars(&self) -> bool {
        self.nav.as_ref().is_some_and(|nav| nav.collecting)
    }

    /// The message list asked for the avatar `key` (`id`: the image, when it is in memory).
    pub fn nav_avatar(&mut self, key: &str, id: Option<u64>, now: Instant) {
        if let Some(nav) = self.nav.as_mut()
            && nav.collecting
            && !nav.avatars.contains_key(key)
        {
            nav.avatars.insert(key.to_owned(), (id, now, None));
        }
    }

    fn nav_finish(&mut self, complete: bool) {
        let Some(nav) = self.nav.take() else {
            return;
        };
        let since = |at: Option<Instant>| at.map(|at| ms(nav.began, at));
        // All the first message list frame's avatars painted (none: that frame itself), or never measured.
        let all_painted = nav
            .avatars
            .values()
            .all(|(_, _, painted)| painted.is_some());
        let avatars_at = if complete && all_painted {
            nav.avatars
                .values()
                .filter_map(|(_, _, painted)| *painted)
                .max()
                .or(nav.messages)
        } else {
            None
        };
        let record = NavRecord {
            seq: nav.seq,
            dm: nav.dm,
            first: nav.first,
            cached: nav.cached.unwrap_or(false),
            route_ms: since(nav.routed),
            view_ms: since(nav.view),
            fetched_ms: since(nav.fetched),
            messages_ms: since(nav.messages),
            avatars_ms: since(avatars_at),
            avatars: nav.avatars.len(),
        };
        tracing::debug!(
            target: "cloudcord::latency",
            seq = record.seq,
            dm = record.dm,
            first = record.first,
            cached = record.cached,
            view_ms = record.view_ms,
            messages_ms = record.messages_ms,
            avatars_ms = record.avatars_ms,
            avatars = record.avatars,
            "channel opened"
        );
        self.navs.push(record);
    }

    // The clip editor.

    pub fn clip_open(&mut self, now: Instant) {
        self.clip_finish();
        let seq = self.next_seq();
        self.clip = Some(ClipSpan {
            seq,
            opened: Some(now),
            ..ClipSpan::default()
        });
    }

    /// The player thread reached `stage`.
    pub fn clip_player(&mut self, stage: ClipStage, now: Instant) {
        let Some(clip) = self.clip.as_mut() else {
            return;
        };
        let slot = match stage {
            ClipStage::Probed => &mut clip.probed,
            ClipStage::FirstFrame => &mut clip.first_frame_ready,
            ClipStage::FirstThumb => &mut clip.first_thumb_ready,
        };
        if slot.is_none() {
            *slot = Some(now);
            match stage {
                ClipStage::FirstFrame => self.pending.push((now, Completion::ClipFrame)),
                ClipStage::FirstThumb => self.pending.push((now, Completion::ClipThumb)),
                ClipStage::Probed => {}
            }
        }
    }

    /// The editor asked the player for `count` thumbnails.
    pub fn clip_thumbs_asked(&mut self, count: usize, now: Instant) {
        if let Some(clip) = self.clip.as_mut()
            && clip.thumbs_asked.is_none()
        {
            clip.thumbs_asked = Some((now, count));
        }
    }

    /// The editor took what the player made: `thumbs` of `total` thumbnails held, and whether it holds a video frame.
    pub fn clip_polled(&mut self, thumbs: usize, total: usize, frame: bool, now: Instant) {
        let Some(clip) = self.clip.as_mut() else {
            return;
        };
        if thumbs > 0 && clip.first_thumb_polled.is_none() {
            clip.first_thumb_polled = Some(now);
        }
        if total > 0 && thumbs >= total && clip.all_thumbs_polled.is_none() {
            clip.all_thumbs_polled = Some(now);
        }
        if frame && clip.first_frame_polled.is_none() {
            clip.first_frame_polled = Some(now);
        }
    }

    fn clip_finish(&mut self) {
        let Some(clip) = self.clip.take() else {
            return;
        };
        let Some(opened) = clip.opened else {
            return;
        };
        let since = |at: Option<Instant>| at.map(|at| ms(opened, at));
        let record = ClipRecord {
            seq: clip.seq,
            shown_ms: since(clip.shown),
            probed_ms: since(clip.probed),
            thumbs_asked_ms: since(clip.thumbs_asked.map(|(at, _)| at)),
            thumbs: clip.thumbs_asked.map_or(0, |(_, count)| count),
            first_thumb_ready_ms: since(clip.first_thumb_ready),
            first_thumb_painted_ms: since(clip.first_thumb_painted),
            all_thumbs_painted_ms: since(clip.all_thumbs_painted),
            first_frame_ready_ms: since(clip.first_frame_ready),
            first_frame_painted_ms: since(clip.first_frame_painted),
        };
        tracing::debug!(
            target: "cloudcord::latency",
            seq = record.seq,
            shown_ms = record.shown_ms,
            probed_ms = record.probed_ms,
            first_thumb_painted_ms = record.first_thumb_painted_ms,
            all_thumbs_painted_ms = record.all_thumbs_painted_ms,
            first_frame_painted_ms = record.first_frame_painted_ms,
            thumbs = record.thumbs,
            "clip editor opened"
        );
        self.clips.push(record);
    }

    // Videos.

    /// A video started: its first picture is on screen and its sound (if any) is moving, or the span was given up.
    pub fn video_started(&mut self, mut record: VideoRecord) {
        record.seq = self.next_seq();
        tracing::debug!(
            target: "cloudcord::latency",
            seq = record.seq,
            container = record.container,
            codec = record.codec,
            backend = record.backend,
            first_byte_ms = record.first_byte_ms,
            indexed_ms = record.indexed_ms,
            decoder_ms = record.decoder_ms,
            first_picture_ms = record.first_picture_ms,
            shown_ms = record.shown_ms,
            audio_ms = record.audio_ms,
            downloaded_ms = record.downloaded_ms,
            "video started"
        );
        self.videos.push(record);
    }

    // Frames.

    /// Something that asks for a frame happened.
    pub fn trigger(&mut self, kind: Trigger, now: Instant) {
        if matches!(kind, Trigger::Input | Trigger::Hover) {
            self.inputs = self.inputs.saturating_add(1);
        }
        if self.triggers.len() >= 256 {
            self.triggers.pop_front();
        }
        self.triggers.push_back((now, kind));
    }

    /// An asynchronous result that a frame has to show came in.
    pub fn completion(&mut self, kind: Completion, now: Instant) {
        let trigger = match kind {
            Completion::Image | Completion::Refill | Completion::Decode => Trigger::Image,
            _ => Trigger::Async,
        };
        self.trigger(trigger, now);
        if self.pending.len() < 10_000 {
            self.pending.push((now, kind));
        }
    }

    /// The main view began building a frame. `has_messages`: the open channel has messages to list; `dirty`: when the
    /// window last turned dirty (gpui's stamp).
    pub fn frame_begin(&mut self, has_messages: bool, dirty: Option<Instant>, now: Instant) {
        self.frame_start = Some(now);
        // A stamp the frame before already had: this frame was drawn without a new change (forced, or a callback).
        let dirty = dirty.filter(|at| Some(*at) != self.last_dirty && *at <= now);
        if dirty.is_some() {
            self.last_dirty = dirty;
        }
        self.frame_dirty = dirty;
        let by = self.next_by.take();
        self.frame_by = dirty.and(by);
        // The trigger is the latest one at or just before the change: what was being handled when the window
        // turned dirty. Without a change, or with none just before it, the frame counts from its change or its start.
        let cut = dirty.unwrap_or(now);
        let mut cause = None;
        while let Some((at, kind)) = self.triggers.front().copied() {
            if at > cut {
                break;
            }
            self.triggers.pop_front();
            if cut.saturating_duration_since(at) <= TRIGGER_REACH {
                cause = Some((at, kind));
            }
        }
        self.frame_from = Some(match (dirty, cause) {
            (Some(_), Some(cause)) => cause,
            (Some(dirty), None) => (dirty, Trigger::Other),
            (None, _) => (now, Trigger::Other),
        });
        if let Some(nav) = self.nav.as_mut()
            && nav.routed.is_some()
        {
            nav.frame_view = nav.view.is_none();
            nav.frame_messages = nav.messages.is_none() && has_messages;
            nav.collecting = nav.frame_messages;
        }
        if let Some(clip) = self.clip.as_mut() {
            clip.frame_pending = [
                clip.shown.is_none(),
                clip.first_thumb_painted.is_none() && clip.first_thumb_polled.is_some(),
                clip.all_thumbs_painted.is_none() && clip.all_thumbs_polled.is_some(),
                clip.first_frame_painted.is_none() && clip.first_frame_polled.is_some(),
            ];
        }
    }

    /// The main window `window` finished painting a frame. `interval`: the display's refresh interval.
    pub fn frame_end(&mut self, window: u64, interval: Option<Duration>, now: Instant) {
        let Some(start) = self.frame_start.take() else {
            return;
        };
        self.main_window = Some(window);
        if let Some(interval) = interval.filter(|interval| !interval.is_zero()) {
            self.interval_ms = interval.as_secs_f64() * 1000.;
        }
        let (from, kind) = self.frame_from.take().unwrap_or((start, Trigger::Other));
        let dirty = self.frame_dirty.take();
        if self.frames.len() < 200_000 {
            self.awaiting_present = Some((self.frames.len(), from, now));
            self.frames.push(FrameRecord {
                trigger: kind,
                dirty_to_start_ms: dirty.map(|dirty| ms(dirty, start)),
                to_start_ms: ms(from, start),
                to_paint_ms: ms(from, now),
                draw_ms: ms(start, now),
                to_present_ms: None,
                present_ms: None,
                regions: REGIONS_RENDERED.swap(0, Ordering::Relaxed),
                inputs: std::mem::take(&mut self.inputs),
                by: self.frame_by.take(),
            });
        }
        let interval_ms = self.interval_ms;
        let mut waiting = Vec::new();
        for (at, completion) in std::mem::take(&mut self.pending) {
            if at <= start {
                let to_start_ms = ms(at, start);
                self.waits.push(WaitRecord {
                    completion,
                    to_start_ms,
                    to_paint_ms: ms(at, now),
                    late: to_start_ms > interval_ms,
                });
            } else {
                waiting.push((at, completion));
            }
        }
        self.pending = waiting;
        let mut nav_done = false;
        if let Some(nav) = self.nav.as_mut() {
            if std::mem::take(&mut nav.frame_view) {
                nav.view = Some(now);
            }
            if std::mem::take(&mut nav.frame_messages) {
                nav.messages = Some(now);
            }
            nav.collecting = false;
            let avatars_done = nav
                .avatars
                .values()
                .all(|(_, _, painted)| painted.is_some());
            nav_done = nav.messages.is_some() && avatars_done;
        }
        if nav_done {
            self.nav_finish(true);
        }
        let mut clip_done = false;
        if let Some(clip) = self.clip.as_mut() {
            let pending = std::mem::take(&mut clip.frame_pending);
            let slots = [
                &mut clip.shown,
                &mut clip.first_thumb_painted,
                &mut clip.all_thumbs_painted,
                &mut clip.first_frame_painted,
            ];
            for (slot, pending) in slots.into_iter().zip(pending) {
                if pending && slot.is_none() {
                    *slot = Some(now);
                }
            }
            clip_done = clip.shown.is_some()
                && clip.all_thumbs_painted.is_some()
                && clip.first_frame_painted.is_some();
        }
        if clip_done {
            self.clip_finish();
        }
        if now.saturating_duration_since(self.last_prune) >= Duration::from_secs(1) {
            self.last_prune = now;
            self.prune(now);
        }
    }

    /// The frames of the input-less triggers by what turned the window dirty for them, most frequent first: the
    /// caller of the notify or refresh (a source file and line), `untracked` for a change that came another way,
    /// `unchanged` for a frame drawn without a change.
    fn frames_by_caller(&self) -> Vec<String> {
        let mut by: HashMap<(Trigger, String), (u32, u64)> = HashMap::new();
        for frame in &self.frames {
            if matches!(frame.trigger, Trigger::Input | Trigger::Hover) {
                continue;
            }
            let caller = match (frame.dirty_to_start_ms, frame.by) {
                (None, _) => "unchanged".to_owned(),
                (Some(_), None) => "untracked".to_owned(),
                (Some(_), Some(at)) => caller_label(at),
            };
            let slot = by.entry((frame.trigger, caller)).or_default();
            slot.0 += 1;
            slot.1 += u64::from(frame.regions);
        }
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.1.cmp(&b.0.1)));
        by.into_iter()
            .take(BY_CALLER_LINES)
            .map(|((trigger, caller), (count, regions))| {
                format!(
                    "latency frame.by {} {caller}: n={count} regions_mean={:.2}",
                    trigger.name(),
                    regions as f64 / f64::from(count),
                )
            })
            .collect()
    }

    /// Closes the opening and the clip editor span still open, with the stages they reached.
    #[cfg(any(test, feature = "capture"))]
    pub fn finish_open(&mut self) {
        let complete = self.nav.as_ref().is_some_and(|nav| nav.messages.is_some());
        self.nav_finish(complete);
        self.clip_finish();
    }

    /// gpui presented a frame of `window`; `presented`: when the present returned.
    pub fn frame_presented(&mut self, window: u64, presented: Instant) {
        if self.main_window != Some(window) {
            return;
        }
        let hover = match self.awaiting_present.take() {
            Some((index, from, painted)) => match self.frames.get_mut(index) {
                Some(frame) => {
                    frame.to_present_ms = Some(ms(from, presented));
                    frame.present_ms = Some(ms(painted, presented));
                    frame.trigger == Trigger::Hover
                }
                None => false,
            },
            None => false,
        };
        // Gaps past a second are idle, not a slow frame rate.
        if let Some(last) = self.last_present.replace(presented) {
            let gap = ms(last, presented);
            if gap < 1000. && self.present_gaps.len() < 200_000 {
                self.present_gaps.push((gap, hover));
            }
        }
    }

    /// Gives up the spans that waited too long: pictures never painted, openings that never completed.
    pub fn prune(&mut self, now: Instant) {
        let stale = |span: &ImageSpan| now.saturating_duration_since(span.asked) >= IMAGE_GIVE_UP;
        let mut given_up = Vec::new();
        let mut unpainted_wanted = 0;
        self.by_key.retain(|_, span| {
            let keep = !stale(span);
            if !keep {
                unpainted_wanted += u32::from(span.wanted);
                given_up.push((span.source.unwrap_or(Source::Network), span.kind, false));
            }
            keep
        });
        self.by_id.retain(|_, spans| {
            spans.retain(|span| {
                let keep = !stale(span);
                if !keep {
                    unpainted_wanted += u32::from(span.wanted);
                    given_up.push((span.source.unwrap_or(Source::Disk), span.kind, true));
                }
                keep
            });
            !spans.is_empty()
        });
        for key in given_up {
            *self.unpainted.entry(key).or_default() += 1;
        }
        self.unpainted_wanted += unpainted_wanted;
        self.last_painted
            .retain(|_, at| now.saturating_duration_since(*at) < ON_SCREEN);
        if self
            .nav
            .as_ref()
            .is_some_and(|nav| now.saturating_duration_since(nav.began) >= SPAN_GIVE_UP)
        {
            let complete = self.nav.as_ref().is_some_and(|nav| nav.messages.is_some());
            self.nav_finish(complete);
        }
        if self.clip.as_ref().is_some_and(|clip| {
            clip.opened
                .is_some_and(|at| now.saturating_duration_since(at) >= SPAN_GIVE_UP)
        }) {
            self.clip_finish();
        }
    }

    // Reports.

    /// One line per measure: `latency <name>: n=<count> p50_ms=.. p90_ms=.. p99_ms=.. max_ms=..`, then the counts.
    pub fn report(&self) -> Vec<String> {
        let mut lines = Vec::new();
        fn line(lines: &mut Vec<String>, name: String, mut values: Vec<f64>) {
            if let Some(stats) = stats(&mut values) {
                lines.push(format!("latency {name}: {stats}"));
            }
        }
        let painted_kinds = |filter: &dyn Fn(&ImageRecord) -> bool| -> Vec<f64> {
            self.images
                .iter()
                .filter(|record| filter(record))
                .map(|record| record.total_ms)
                .collect()
        };
        for source in [Source::Network, Source::Disk, Source::Inline] {
            line(
                &mut lines,
                format!("image.{}.all", source.name()),
                painted_kinds(&|record| record.source == source),
            );
            line(
                &mut lines,
                format!("image.{}.wanted", source.name()),
                painted_kinds(&|record| record.source == source && record.wanted),
            );
            line(
                &mut lines,
                format!("image.{}.ahead", source.name()),
                painted_kinds(&|record| record.source == source && !record.wanted),
            );
            for kind in ImageKind::ALL {
                line(
                    &mut lines,
                    format!("image.{}.{}", source.name(), kind.name()),
                    painted_kinds(&|record| record.source == source && record.kind == kind),
                );
            }
            let stage = |pick: &dyn Fn(&ImageRecord) -> Option<f64>| -> Vec<f64> {
                self.images
                    .iter()
                    .filter(|record| record.source == source)
                    .filter_map(pick)
                    .collect()
            };
            line(
                &mut lines,
                format!("image.{}.stage.fetch", source.name()),
                stage(&|record| record.fetch_ms),
            );
            line(
                &mut lines,
                format!("image.{}.stage.deliver", source.name()),
                stage(&|record| record.deliver_ms),
            );
            line(
                &mut lines,
                format!("image.{}.stage.decode_wait", source.name()),
                stage(&|record| record.decode_wait_ms),
            );
            line(
                &mut lines,
                format!("image.{}.stage.decode", source.name()),
                stage(&|record| record.decode_ms),
            );
            line(
                &mut lines,
                format!("image.{}.stage.paint", source.name()),
                stage(&|record| Some(record.paint_ms)),
            );
        }
        // Warm: the pictures drawn from memory, apart by what they still needed.
        line(
            &mut lines,
            "image.memory.all".to_owned(),
            painted_kinds(&|record| record.source == Source::Memory),
        );
        for decoded in [Decoded::Present, Decoded::Decode, Decoded::Refill] {
            line(
                &mut lines,
                format!("image.memory.{}", decoded.name()),
                painted_kinds(&|record| {
                    record.source == Source::Memory && record.decoded == decoded
                }),
            );
        }
        line(
            &mut lines,
            "image.memory.needed_work".to_owned(),
            painted_kinds(&|record| {
                record.source == Source::Memory && record.decoded != Decoded::Present
            }),
        );
        line(
            &mut lines,
            "image.memory.avatar".to_owned(),
            painted_kinds(&|record| {
                record.source == Source::Memory && record.kind == ImageKind::Avatar
            }),
        );
        line(
            &mut lines,
            "decode.queue".to_owned(),
            self.decodes.iter().map(|(wait, _, _)| *wait).collect(),
        );
        line(
            &mut lines,
            "decode.time".to_owned(),
            self.decodes.iter().map(|(_, took, _)| *took).collect(),
        );
        line(
            &mut lines,
            "decode.time.large".to_owned(),
            self.decodes
                .iter()
                .filter(|(_, _, pixels)| *pixels >= 256 * 256)
                .map(|(_, took, _)| *took)
                .collect(),
        );
        // Openings: DMs and server channels, first and later visits, by where their messages came from.
        for dm in [true, false] {
            for first in [true, false] {
                for cached in [true, false] {
                    let name = format!(
                        "nav.{}.{}.{}",
                        if dm { "dm" } else { "channel" },
                        if first { "first" } else { "again" },
                        if cached { "cache" } else { "network" }
                    );
                    let picked: Vec<&NavRecord> = self
                        .navs
                        .iter()
                        .filter(|nav| nav.dm == dm && nav.first == first && nav.cached == cached)
                        .collect();
                    let stage = |pick: fn(&NavRecord) -> Option<f64>| -> Vec<f64> {
                        picked.iter().filter_map(|nav| pick(nav)).collect()
                    };
                    line(
                        &mut lines,
                        format!("{name}.route"),
                        stage(|nav| nav.route_ms),
                    );
                    line(&mut lines, format!("{name}.view"), stage(|nav| nav.view_ms));
                    line(
                        &mut lines,
                        format!("{name}.fetched"),
                        stage(|nav| nav.fetched_ms),
                    );
                    line(
                        &mut lines,
                        format!("{name}.messages"),
                        stage(|nav| nav.messages_ms),
                    );
                    line(
                        &mut lines,
                        format!("{name}.avatars"),
                        stage(|nav| nav.avatars_ms),
                    );
                }
            }
        }
        let clip_stage = |pick: fn(&ClipRecord) -> Option<f64>| -> Vec<f64> {
            self.clips.iter().filter_map(pick).collect()
        };
        line(
            &mut lines,
            "clip.shown".to_owned(),
            clip_stage(|clip| clip.shown_ms),
        );
        line(
            &mut lines,
            "clip.probed".to_owned(),
            clip_stage(|clip| clip.probed_ms),
        );
        line(
            &mut lines,
            "clip.thumbs_asked".to_owned(),
            clip_stage(|clip| clip.thumbs_asked_ms),
        );
        line(
            &mut lines,
            "clip.first_thumb_ready".to_owned(),
            clip_stage(|clip| clip.first_thumb_ready_ms),
        );
        line(
            &mut lines,
            "clip.first_thumb".to_owned(),
            clip_stage(|clip| clip.first_thumb_painted_ms),
        );
        line(
            &mut lines,
            "clip.all_thumbs".to_owned(),
            clip_stage(|clip| clip.all_thumbs_painted_ms),
        );
        line(
            &mut lines,
            "clip.first_frame_ready".to_owned(),
            clip_stage(|clip| clip.first_frame_ready_ms),
        );
        line(
            &mut lines,
            "clip.first_frame".to_owned(),
            clip_stage(|clip| clip.first_frame_painted_ms),
        );
        type Pick = fn(&VideoRecord) -> Option<f64>;
        let video_stage = |pick: Pick| -> Vec<f64> { self.videos.iter().filter_map(pick).collect() };
        let stages: [(&str, Pick); 7] = [
            ("video.first_byte", |video| video.first_byte_ms),
            ("video.indexed", |video| video.indexed_ms),
            ("video.decoder", |video| video.decoder_ms),
            ("video.first_picture", |video| video.first_picture_ms),
            ("video.shown", |video| video.shown_ms),
            ("video.audio", |video| video.audio_ms),
            ("video.downloaded", |video| video.downloaded_ms),
        ];
        for (name, pick) in stages {
            line(&mut lines, name.to_owned(), video_stage(pick));
        }
        for trigger in [
            Trigger::Input,
            Trigger::Hover,
            Trigger::Image,
            Trigger::Sweep,
            Trigger::Async,
            Trigger::Timer,
            Trigger::Other,
        ] {
            let picked = self.frames.iter().filter(|frame| frame.trigger == trigger);
            line(
                &mut lines,
                format!("frame.{}.to_paint", trigger.name()),
                picked.clone().map(|frame| frame.to_paint_ms).collect(),
            );
            line(
                &mut lines,
                format!("frame.{}.to_start", trigger.name()),
                picked.clone().map(|frame| frame.to_start_ms).collect(),
            );
            line(
                &mut lines,
                format!("frame.{}.to_present", trigger.name()),
                picked
                    .clone()
                    .filter_map(|frame| frame.to_present_ms)
                    .collect(),
            );
            line(
                &mut lines,
                format!("frame.{}.dirty_to_start", trigger.name()),
                picked
                    .clone()
                    .filter_map(|frame| frame.dirty_to_start_ms)
                    .collect(),
            );
            line(
                &mut lines,
                format!("frame.{}.draw", trigger.name()),
                picked.clone().map(|frame| frame.draw_ms).collect(),
            );
            for (what, counts) in [
                (
                    "regions",
                    picked
                        .clone()
                        .map(|frame| frame.regions)
                        .collect::<Vec<_>>(),
                ),
                ("inputs", picked.map(|frame| frame.inputs).collect()),
            ] {
                if let Some(max) = counts.iter().max() {
                    let mean = counts.iter().map(|count| f64::from(*count)).sum::<f64>()
                        / counts.len() as f64;
                    lines.push(format!(
                        "latency frame.{}.{what}: n={} mean={mean:.2} max={max}",
                        trigger.name(),
                        counts.len(),
                    ));
                }
            }
        }
        line(
            &mut lines,
            "input.queue_delay".to_owned(),
            self.queue_delays.clone(),
        );
        line(
            &mut lines,
            "frame.draw".to_owned(),
            self.frames.iter().map(|frame| frame.draw_ms).collect(),
        );
        line(
            &mut lines,
            "frame.present".to_owned(),
            self.frames
                .iter()
                .filter_map(|frame| frame.present_ms)
                .collect(),
        );
        line(
            &mut lines,
            "frame.present_gap".to_owned(),
            self.present_gaps.iter().map(|(gap, _)| *gap).collect(),
        );
        line(
            &mut lines,
            "frame.hover.present_gap".to_owned(),
            self.present_gaps
                .iter()
                .filter(|(_, hover)| *hover)
                .map(|(gap, _)| *gap)
                .collect(),
        );
        lines.extend(self.frames_by_caller());
        for completion in Completion::ALL {
            let picked: Vec<&WaitRecord> = self
                .waits
                .iter()
                .filter(|wait| wait.completion == completion)
                .collect();
            if picked.is_empty() {
                continue;
            }
            let late = picked.iter().filter(|wait| wait.late).count();
            if let Some(stats) = stats(
                &mut picked
                    .iter()
                    .map(|wait| wait.to_paint_ms)
                    .collect::<Vec<_>>(),
            ) {
                lines.push(format!(
                    "latency wait.{}: late={late} late_pct={:.1} {stats}",
                    completion.name(),
                    100. * late as f64 / picked.len() as f64,
                ));
            }
            if let Some(stats) = stats(
                &mut picked
                    .iter()
                    .map(|wait| wait.to_start_ms)
                    .collect::<Vec<_>>(),
            ) {
                lines.push(format!(
                    "latency wait.{}.to_start: {stats}",
                    completion.name()
                ));
            }
        }
        let late = self.waits.iter().filter(|wait| wait.late).count();
        lines.push(format!(
            "latency counts: images_painted={} images_open={} images_unpainted={} images_unpainted_wanted={} decodes={} navs={} clips={} frames={} frames_inactive={} frames_low_power={} waits={} waits_late={late} interval_ms={:.2}",
            self.images.len(),
            self.by_key.len() + self.by_id.values().map(Vec::len).sum::<usize>(),
            self.unpainted.values().sum::<usize>(),
            self.unpainted_wanted,
            self.decodes.len(),
            self.navs.len(),
            self.clips.len(),
            self.frames.len(),
            self.frames_inactive,
            self.frames_low_power,
            self.waits.len(),
            self.interval_ms,
        ));
        if !self.marks.is_empty() {
            let marks: Vec<String> = self
                .marks
                .iter()
                .map(|(name, count)| format!("{name}={count}"))
                .collect();
            lines.push(format!("latency marks: {}", marks.join(" ")));
        }
        let mut unpainted: Vec<_> = self.unpainted.iter().collect();
        unpainted.sort();
        for ((source, kind, arrived), count) in unpainted {
            lines.push(format!(
                "latency unpainted.{}.{}.{}: n={count}",
                source.name(),
                kind.name(),
                if *arrived { "arrived" } else { "no_bytes" }
            ));
        }
        lines
    }

    /// One line per finished span, by sequence number, for a closer look.
    #[cfg(any(test, feature = "capture"))]
    pub fn dump(&self) -> Vec<String> {
        let opt = |value: Option<f64>| value.map_or("-".to_owned(), |value| format!("{value:.1}"));
        let mut lines = Vec::new();
        for record in &self.images {
            lines.push(format!(
                "latency image seq={} kind={} source={} decoded={} wanted={} total_ms={:.1} fetch_ms={} deliver_ms={} decode_wait_ms={} decode_ms={} paint_ms={:.1} px={}",
                record.seq,
                record.kind.name(),
                record.source.name(),
                record.decoded.name(),
                record.wanted,
                record.total_ms,
                opt(record.fetch_ms),
                opt(record.deliver_ms),
                opt(record.decode_wait_ms),
                opt(record.decode_ms),
                record.paint_ms,
                record.pixels,
            ));
        }
        for nav in &self.navs {
            lines.push(format!(
                "latency nav seq={} dm={} first={} cached={} route_ms={} view_ms={} fetched_ms={} messages_ms={} avatars_ms={} avatars={}",
                nav.seq,
                nav.dm,
                nav.first,
                nav.cached,
                opt(nav.route_ms),
                opt(nav.view_ms),
                opt(nav.fetched_ms),
                opt(nav.messages_ms),
                opt(nav.avatars_ms),
                nav.avatars,
            ));
        }
        for clip in &self.clips {
            lines.push(format!(
                "latency clip seq={} shown_ms={} probed_ms={} thumbs_asked_ms={} thumbs={} first_thumb_ready_ms={} first_thumb_ms={} all_thumbs_ms={} first_frame_ready_ms={} first_frame_ms={}",
                clip.seq,
                opt(clip.shown_ms),
                opt(clip.probed_ms),
                opt(clip.thumbs_asked_ms),
                clip.thumbs,
                opt(clip.first_thumb_ready_ms),
                opt(clip.first_thumb_painted_ms),
                opt(clip.all_thumbs_painted_ms),
                opt(clip.first_frame_ready_ms),
                opt(clip.first_frame_painted_ms),
            ));
        }
        for video in &self.videos {
            lines.push(format!(
                "latency video seq={} container={} codec={} backend={} first_byte_ms={} indexed_ms={} decoder_ms={} first_picture_ms={} shown_ms={} audio_ms={} downloaded_ms={}",
                video.seq,
                video.container,
                video.codec,
                video.backend,
                opt(video.first_byte_ms),
                opt(video.indexed_ms),
                opt(video.decoder_ms),
                opt(video.first_picture_ms),
                opt(video.shown_ms),
                opt(video.audio_ms),
                opt(video.downloaded_ms),
            ));
        }
        lines
    }

    /// Milliseconds since the recorder started.
    pub fn since_start_ms(&self, now: Instant) -> f64 {
        ms(self.origin, now)
    }
}

fn image_record(span: &ImageSpan, painted: Instant) -> ImageRecord {
    let arrived = span.arrived.unwrap_or(span.asked);
    let source = span.source.unwrap_or(Source::Disk);
    let decoded = if span.refill.is_some() {
        Decoded::Refill
    } else if span.decode.is_some() {
        Decoded::Decode
    } else {
        Decoded::Present
    };
    let ready = span
        .decode
        .as_ref()
        .map(|decode| decode.finished)
        .into_iter()
        .chain(span.refill)
        .chain(std::iter::once(arrived))
        .max()
        .unwrap_or(arrived);
    let network_side = source != Source::Memory;
    ImageRecord {
        seq: span.seq,
        kind: span.kind,
        source,
        decoded,
        total_ms: ms(span.asked, painted),
        fetch_ms: network_side
            .then_some(span.bytes)
            .flatten()
            .map(|at| ms(span.asked, at)),
        deliver_ms: network_side
            .then(|| Some(ms(span.bytes?, span.arrived?)))
            .flatten(),
        decode_wait_ms: span
            .decode
            .as_ref()
            .map(|decode| ms(decode.asked, decode.started)),
        decode_ms: span
            .decode
            .as_ref()
            .map(|decode| ms(decode.started, decode.finished)),
        paint_ms: ms(ready, painted),
        pixels: span.decode.as_ref().map_or(0, |decode| decode.pixels),
        wanted: span.wanted,
    }
}

/// `n=.. p50_ms=.. p90_ms=.. p99_ms=.. max_ms=..` of `values` (nearest rank), or nothing for none.
fn stats(values: &mut [f64]) -> Option<String> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let at = |share: f64| {
        let rank = ((share * values.len() as f64).ceil() as usize).clamp(1, values.len());
        values[rank - 1]
    };
    Some(format!(
        "n={} p50_ms={:.1} p90_ms={:.1} p99_ms={:.1} max_ms={:.1}",
        values.len(),
        at(0.5),
        at(0.9),
        at(0.99),
        values[values.len() - 1],
    ))
}

// The hooks the app calls. Each returns at once when spans are off.

fn image_decoded(timing: gpui::ImageDecodeTiming) {
    with(|recorder| recorder.image_decoded(&timing));
}

fn image_painted(_window: u64, image_id: u64) {
    let now = Instant::now();
    with(|recorder| recorder.image_painted(image_id, now));
}

/// A custom element painted a picture made from the image `id` (gpui's own image elements report theirs).
pub fn image_painted_here(id: u64) {
    if enabled() {
        image_painted(0, id);
    }
}

pub fn image_requested(key: &str) {
    let now = Instant::now();
    with(|recorder| recorder.image_requested(key, now));
}

pub fn image_bytes(key: &str, source: Source) {
    let now = Instant::now();
    with(|recorder| recorder.image_bytes(key, source, now));
}

pub fn image_arrived(key: &str, id: u64) {
    let now = Instant::now();
    with(|recorder| recorder.image_arrived(key, id, now));
}

pub fn image_wanted(key: &str) {
    with(|recorder| recorder.image_wanted(key));
}

pub fn image_drawn_from_memory(key: &str, id: u64) {
    let now = Instant::now();
    with(|recorder| recorder.image_drawn_from_memory(key, id, now));
}

pub fn image_refilled(id: u64) {
    let now = Instant::now();
    with(|recorder| {
        recorder.image_refilled(id, now);
        recorder.completion(Completion::Refill, now);
    });
}

pub fn nav_begin(channel: u64, dm: bool) {
    let now = Instant::now();
    with(|recorder| recorder.nav_begin(channel, dm, now));
}

pub fn nav_routed(cached: bool) {
    let now = Instant::now();
    with(|recorder| recorder.nav_routed(cached, now));
}

/// The message list asked for an avatar during the first frame of a new route.
pub fn nav_avatar(key: &str, id: Option<u64>) {
    let now = Instant::now();
    with(|recorder| {
        if recorder.collecting_avatars() {
            recorder.nav_avatar(key, id, now);
        }
    });
}

thread_local! {
    static IN_MESSAGE_ROWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the building of the message list's rows, whose avatars an opening waits for.
pub struct MessageRows(bool);

impl MessageRows {
    pub fn enter() -> Self {
        Self(enabled() && !IN_MESSAGE_ROWS.with(|rows| rows.replace(true)))
    }

    /// Whether the message list's rows are being built.
    pub fn building() -> bool {
        IN_MESSAGE_ROWS.with(std::cell::Cell::get)
    }
}

impl Drop for MessageRows {
    fn drop(&mut self) {
        if self.0 {
            IN_MESSAGE_ROWS.with(|rows| rows.set(false));
        }
    }
}

pub fn clip_open() {
    let now = Instant::now();
    with(|recorder| recorder.clip_open(now));
}

pub fn clip_player(stage: ClipStage) {
    let now = Instant::now();
    with(|recorder| recorder.clip_player(stage, now));
}

pub fn clip_thumbs_asked(count: usize) {
    let now = Instant::now();
    with(|recorder| recorder.clip_thumbs_asked(count, now));
}

pub fn clip_polled(thumbs: usize, total: usize, frame: bool) {
    let now = Instant::now();
    with(|recorder| recorder.clip_polled(thumbs, total, frame, now));
}

pub fn video_started(record: VideoRecord) {
    with(|recorder| recorder.video_started(record));
}

/// The branch `name` of the app ran once: the report counts each name.
pub fn mark(name: &'static str) {
    with(|recorder| recorder.mark(name));
}

pub fn trigger(kind: Trigger) {
    let now = Instant::now();
    with(|recorder| {
        recorder.trigger(kind, now);
        if matches!(kind, Trigger::Input | Trigger::Hover)
            && let Some(delay) = input_queue_delay_ms()
            && recorder.queue_delays.len() < 200_000
        {
            recorder.queue_delays.push(delay);
        }
    });
}

/// How long the input being dispatched waited since the system queued it: the system's tick count now against the
/// time of the message being handled (`GetMessageTime`), both in milliseconds.
#[cfg(windows)]
fn input_queue_delay_ms() -> Option<f64> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::WindowsAndMessaging::GetMessageTime;
    // SAFETY: both read the calling thread's message state and the system clock; neither takes arguments.
    let (now, queued) = unsafe { (GetTickCount(), GetMessageTime() as u32) };
    let delay = now.wrapping_sub(queued);
    (delay < 10_000).then_some(f64::from(delay))
}

#[cfg(not(windows))]
fn input_queue_delay_ms() -> Option<f64> {
    None
}

/// An update from the network side was applied; `messages`: the open channel's page of messages, `image`: a
/// picture's bytes.
pub fn update_applied(messages: bool, image: bool) {
    let now = Instant::now();
    with(|recorder| {
        let kind = if messages {
            recorder.nav_fetched(now);
            Completion::Messages
        } else if image {
            Completion::Image
        } else {
            Completion::Update
        };
        recorder.completion(kind, now);
    });
}

/// A background thread's result is about to redraw the main view.
#[cfg(feature = "capture")]
pub fn pulse() {
    let now = Instant::now();
    with(|recorder| recorder.completion(Completion::Pulse, now));
}

/// A region view was rebuilt (`regions.rs`).
#[inline]
pub fn region_rendered() {
    if enabled() {
        REGIONS_RENDERED.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn frame_begin(
    has_messages: bool,
    dirty: Option<Instant>,
    by: Option<&'static Location<'static>>,
) {
    if !enabled() {
        return;
    }
    REGIONS_RENDERED.store(0, Ordering::Relaxed);
    let now = Instant::now();
    with(|recorder| {
        recorder.next_by = by;
        recorder.frame_begin(has_messages, dirty, now);
    });
}

/// How many callers the report names per window.
const BY_CALLER_LINES: usize = 16;

/// A caller as `<crate>/src/<path>:<line>`, with `/` separators and without the directories above the crate.
fn caller_label(at: &Location<'_>) -> String {
    let file = at.file().replace('\\', "/");
    let parts: Vec<&str> = file.split('/').collect();
    let start = parts
        .iter()
        .rposition(|part| *part == "src")
        .map_or(0, |src| src.saturating_sub(1));
    format!("{}:{}", parts[start..].join("/"), at.line())
}

/// The main window finished painting a frame: `active`, it is the active window; `low_power`, the system saves power.
pub fn frame_end(window: u64, interval: Option<Duration>, active: bool, low_power: bool) {
    let now = Instant::now();
    with(|recorder| {
        recorder.frames_inactive += u32::from(!active);
        recorder.frames_low_power += u32::from(low_power);
        recorder.frame_end(window, interval, now);
        if now.saturating_duration_since(recorder.window_start) >= LOG_EVERY {
            log_report(recorder, now);
        }
    });
}

/// Writes what the log file has not had yet, at exit.
pub fn flush() {
    let now = Instant::now();
    with(|recorder| log_report(recorder, now));
}

fn frame_presented(window: u64, _drawn: Instant, presented: Instant) {
    with(|recorder| recorder.frame_presented(window, presented));
}

/// The harness's `latency report` lines, or one saying spans are off.
#[cfg(any(test, feature = "capture"))]
pub fn report() -> Vec<String> {
    let mut lines = None;
    with(|recorder| {
        recorder.prune(Instant::now());
        recorder.finish_open();
        lines = Some(recorder.report());
    });
    lines.unwrap_or_else(|| vec!["latency off: set CLOUDCORD_LATENCY=1".to_owned()])
}

/// The harness's `latency dump` lines.
#[cfg(any(test, feature = "capture"))]
pub fn dump() -> Vec<String> {
    let mut lines = Vec::new();
    with(|recorder| lines = recorder.dump());
    lines
}

/// The harness's `latency reset`.
#[cfg(feature = "capture")]
pub fn reset() {
    with(Recorder::reset);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(origin: Instant, ms: u64) -> Instant {
        origin + Duration::from_millis(ms)
    }

    fn decode(id: u64, origin: Instant, from: u64, to: u64) -> gpui::ImageDecodeTiming {
        gpui::ImageDecodeTiming {
            image_id: id,
            asked: at(origin, from),
            started: at(origin, from),
            finished: at(origin, to),
            width: 80,
            height: 80,
            frames: 1,
        }
    }

    #[test]
    fn off_by_default_and_every_hook_is_a_no_op() {
        // No test switches the process-wide recorder on, so this holds whatever runs beside it.
        assert!(!enabled());
        image_requested("avatar:1:abc");
        image_bytes("avatar:1:abc", Source::Network);
        image_arrived("avatar:1:abc", 7);
        image_drawn_from_memory("avatar:1:abc", 7);
        image_wanted("avatar:1:abc");
        image_painted_here(7);
        nav_begin(1, true);
        nav_routed(false);
        clip_open();
        trigger(Trigger::Input);
        update_applied(true, false);
        frame_begin(true, None, None);
        frame_end(0, None, true, false);
        flush();
        assert!(RECORDER.lock().unwrap().is_none());
        assert!(LOG_FILE.lock().unwrap().is_none());
        assert_eq!(report(), vec!["latency off: set CLOUDCORD_LATENCY=1"]);
        assert!(dump().is_empty());
    }

    #[test]
    fn a_downloaded_picture_runs_from_request_to_paint() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        // The view draws a placeholder first, then the picture is asked for.
        recorder.image_wanted("avatar:1:abc");
        recorder.image_requested("avatar:1:abc", at(origin, 0));
        recorder.image_bytes("avatar:1:abc", Source::Network, at(origin, 120));
        // A stale disk copy and a download: the first source counts.
        recorder.image_bytes("avatar:1:abc", Source::Disk, at(origin, 300));
        recorder.image_arrived("avatar:1:abc", 7, at(origin, 125));
        recorder.image_decoded(&decode(7, origin, 130, 134));
        recorder.image_painted(7, at(origin, 150));
        let record = &recorder.images[0];
        assert_eq!(record.kind, ImageKind::Avatar);
        assert_eq!(record.source, Source::Network);
        assert_eq!(record.decoded, Decoded::Decode);
        assert!(record.wanted);
        assert_eq!(record.total_ms, 150.);
        assert_eq!(record.fetch_ms, Some(120.));
        assert_eq!(record.deliver_ms, Some(5.));
        assert_eq!(record.decode_ms, Some(4.));
        assert_eq!(record.paint_ms, 16.);
        // Painted again: no second record.
        recorder.image_painted(7, at(origin, 170));
        assert_eq!(recorder.images.len(), 1);
        let report = recorder.report().join("\n");
        assert!(report.contains("latency image.network.avatar: n=1 p50_ms=150.0"));
        assert!(!report.contains("abc"), "a report never names a key");
    }

    #[test]
    fn a_picture_on_screen_starts_no_memory_span() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.image_painted(9, at(origin, 0));
        recorder.image_drawn_from_memory("guild:5", 9, at(origin, 100));
        assert!(recorder.by_id.is_empty());
        // Gone from screen for a while, then drawn again: a warm span, painted without a decode.
        recorder.image_drawn_from_memory("guild:5", 9, at(origin, 10_000));
        recorder.image_painted(9, at(origin, 10_020));
        let record = &recorder.images[0];
        assert_eq!(record.source, Source::Memory);
        assert_eq!(record.decoded, Decoded::Present);
        assert_eq!(record.kind, ImageKind::GuildIcon);
        assert_eq!(record.total_ms, 20.);
        assert_eq!(record.fetch_ms, None);
    }

    #[test]
    fn a_picture_never_painted_is_given_up() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.image_requested("custom:1", at(origin, 0));
        recorder.prune(at(origin, 25_000));
        assert!(recorder.by_key.is_empty());
        assert_eq!(
            recorder.unpainted[&(Source::Network, ImageKind::Emoji, false)],
            1
        );
    }

    #[test]
    fn an_opening_waits_for_its_messages_and_avatars() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.nav_begin(42, true, at(origin, 0));
        recorder.nav_routed(false, at(origin, 2));
        // The first frame shows the route without messages.
        recorder.frame_begin(false, None, at(origin, 10));
        recorder.frame_end(1, None, at(origin, 16));
        recorder.update_applied_for_test(true, at(origin, 300));
        recorder.frame_begin(true, None, at(origin, 305));
        assert!(recorder.collecting_avatars());
        recorder.nav_avatar("avatar:2:x", None, at(origin, 306));
        recorder.frame_end(1, None, at(origin, 312));
        assert!(recorder.nav.is_some(), "the avatar is not painted yet");
        recorder.image_arrived("avatar:2:x", 11, at(origin, 400));
        recorder.frame_begin(true, None, at(origin, 415));
        recorder.image_painted(11, at(origin, 420));
        recorder.frame_end(1, None, at(origin, 421));
        let nav = &recorder.navs[0];
        assert!(nav.dm && nav.first && !nav.cached);
        assert_eq!(nav.view_ms, Some(16.));
        assert_eq!(nav.fetched_ms, Some(300.));
        assert_eq!(nav.messages_ms, Some(312.));
        assert_eq!(nav.avatars_ms, Some(420.));
        // The same DM again is not a first visit.
        recorder.nav_begin(42, true, at(origin, 1000));
        assert!(!recorder.nav.as_ref().unwrap().first);
    }

    #[test]
    fn a_completion_counts_as_late_after_a_refresh_interval() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.completion(Completion::Image, at(origin, 0));
        recorder.frame_begin(false, Some(at(origin, 1)), at(origin, 5));
        recorder.frame_end(1, Some(Duration::from_micros(16_667)), at(origin, 9));
        recorder.completion(Completion::Image, at(origin, 20));
        // Comes in while a frame draws: it waits for the next one.
        recorder.frame_begin(false, Some(at(origin, 21)), at(origin, 60));
        recorder.completion(Completion::Messages, at(origin, 62));
        recorder.frame_end(1, None, at(origin, 66));
        recorder.frame_begin(false, Some(at(origin, 63)), at(origin, 70));
        recorder.frame_end(1, None, at(origin, 74));
        assert_eq!(recorder.waits.len(), 3);
        assert!(!recorder.waits[0].late);
        assert!(recorder.waits[1].late);
        assert_eq!(recorder.waits[1].to_paint_ms, 46.);
        assert_eq!(recorder.waits[2].completion, Completion::Messages);
        assert_eq!(recorder.waits[2].to_start_ms, 8.);
        assert_eq!(recorder.frames[0].trigger, Trigger::Image);
        assert_eq!(recorder.frames[0].to_paint_ms, 9.);
        // The result that came while the second frame drew is what asked for the third.
        assert_eq!(recorder.frames[2].trigger, Trigger::Async);
        assert_eq!(recorder.frames[2].to_start_ms, 8.);
    }

    #[test]
    fn marks_are_counted_by_name_until_a_reset() {
        let mut recorder = Recorder::new(Instant::now());
        assert!(
            !recorder
                .report()
                .iter()
                .any(|line| line.starts_with("latency marks:"))
        );
        recorder.mark("b");
        recorder.mark("a");
        recorder.mark("b");
        assert!(
            recorder
                .report()
                .iter()
                .any(|line| line == "latency marks: a=1 b=2")
        );
        recorder.reset();
        assert!(
            !recorder
                .report()
                .iter()
                .any(|line| line.starts_with("latency marks:"))
        );
    }

    #[test]
    fn frames_are_counted_by_the_caller_that_dirtied_the_window() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        let caller = Location::caller();
        for frame in 0..3u64 {
            recorder.next_by = Some(caller);
            recorder.frame_begin(
                false,
                Some(at(origin, frame * 20)),
                at(origin, frame * 20 + 1),
            );
            recorder.frame_end(7, None, at(origin, frame * 20 + 5));
        }
        // A frame without a new change, and one changed with no caller known.
        recorder.frame_begin(false, None, at(origin, 70));
        recorder.frame_end(7, None, at(origin, 72));
        recorder.frame_begin(false, Some(at(origin, 80)), at(origin, 81));
        recorder.frame_end(7, None, at(origin, 85));
        let report = recorder.report().join("\n");
        let label = caller_label(caller);
        assert!(label.starts_with("app/src/latency.rs:"), "{label}");
        assert!(
            report.contains(&format!(
                "latency frame.by other {label}: n=3 regions_mean="
            )),
            "{report}"
        );
        assert!(
            report.contains("latency frame.by other unchanged: n=1"),
            "{report}"
        );
        assert!(
            report.contains("latency frame.by other untracked: n=1"),
            "{report}"
        );
    }

    #[test]
    fn a_hover_frame_runs_to_its_present() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.trigger(Trigger::Hover, at(origin, 0));
        recorder.frame_begin(false, Some(at(origin, 1)), at(origin, 2));
        recorder.frame_end(7, None, at(origin, 6));
        // Another window's present is not the main window's.
        recorder.frame_presented(8, at(origin, 7));
        recorder.frame_presented(7, at(origin, 9));
        recorder.trigger(Trigger::Hover, at(origin, 40));
        recorder.frame_begin(false, Some(at(origin, 40)), at(origin, 41));
        recorder.frame_end(7, None, at(origin, 45));
        recorder.frame_presented(7, at(origin, 59));
        assert_eq!(recorder.frames[0].to_present_ms, Some(9.));
        assert_eq!(recorder.frames[0].dirty_to_start_ms, Some(1.));
        assert_eq!(recorder.frames[0].present_ms, Some(3.));
        assert_eq!(recorder.frames[1].to_present_ms, Some(19.));
        assert_eq!(recorder.present_gaps, vec![(50., true)]);
        let report = recorder.report().join(
            "
",
        );
        assert!(report.contains("latency frame.hover.to_present: n=2 p50_ms=9.0"));
        assert!(report.contains("latency frame.hover.present_gap: n=1 p50_ms=50.0"));
    }

    #[test]
    fn a_trigger_that_changed_nothing_is_not_the_cause_of_a_later_frame() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.trigger(Trigger::Hover, at(origin, 0));
        // The window turns dirty 400 ms later, for a reason nothing stamped.
        recorder.frame_begin(false, Some(at(origin, 400)), at(origin, 410));
        recorder.frame_end(1, None, at(origin, 415));
        // A frame drawn again without a new change counts from its own start.
        recorder.frame_begin(false, Some(at(origin, 400)), at(origin, 430));
        recorder.frame_end(1, None, at(origin, 433));
        assert_eq!(recorder.frames[0].trigger, Trigger::Other);
        assert_eq!(recorder.frames[0].to_paint_ms, 15.);
        assert_eq!(recorder.frames[0].inputs, 1);
        assert_eq!(recorder.frames[1].dirty_to_start_ms, None);
        assert_eq!(recorder.frames[1].to_paint_ms, 3.);
    }

    #[test]
    fn a_clip_opening_runs_to_its_last_thumbnail() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.clip_open(at(origin, 0));
        recorder.frame_begin(false, None, at(origin, 5));
        recorder.frame_end(1, None, at(origin, 12));
        recorder.clip_player(ClipStage::Probed, at(origin, 400));
        recorder.clip_player(ClipStage::FirstFrame, at(origin, 450));
        recorder.clip_thumbs_asked(10, at(origin, 460));
        recorder.clip_player(ClipStage::FirstThumb, at(origin, 600));
        recorder.clip_polled(1, 10, true, at(origin, 610));
        recorder.frame_begin(false, None, at(origin, 615));
        recorder.frame_end(1, None, at(origin, 620));
        recorder.clip_polled(10, 10, true, at(origin, 900));
        recorder.frame_begin(false, None, at(origin, 905));
        recorder.frame_end(1, None, at(origin, 910));
        let clip = &recorder.clips[0];
        assert_eq!(clip.shown_ms, Some(12.));
        assert_eq!(clip.first_frame_ready_ms, Some(450.));
        assert_eq!(clip.probed_ms, Some(400.));
        assert_eq!(clip.thumbs, 10);
        assert_eq!(clip.first_thumb_painted_ms, Some(620.));
        assert_eq!(clip.first_frame_painted_ms, Some(620.));
        assert_eq!(clip.all_thumbs_painted_ms, Some(910.));
    }

    #[test]
    fn the_report_closes_the_spans_still_open() {
        let origin = Instant::now();
        let mut recorder = Recorder::new(origin);
        recorder.clip_open(at(origin, 0));
        recorder.clip_player(ClipStage::Probed, at(origin, 300));
        recorder.nav_begin(5, false, at(origin, 400));
        recorder.finish_open();
        assert_eq!(recorder.clips[0].probed_ms, Some(300.));
        assert_eq!(recorder.clips[0].first_thumb_painted_ms, None);
        assert_eq!(recorder.navs.len(), 1);
        assert_eq!(recorder.navs[0].messages_ms, None);
    }

    #[test]
    fn kinds_follow_the_key_prefixes() {
        assert_eq!(ImageKind::of("avatar:1:abc@128"), ImageKind::Avatar);
        assert_eq!(
            ImageKind::of("https://cdn.discordapp.com/avatars/1/a.webp"),
            ImageKind::Avatar
        );
        assert_eq!(ImageKind::of("guild:1"), ImageKind::GuildIcon);
        assert_eq!(ImageKind::of("custom:1"), ImageKind::Emoji);
        assert_eq!(ImageKind::of("attachment:1:2"), ImageKind::Attachment);
        assert_eq!(ImageKind::of("embed:1"), ImageKind::Embed);
        assert_eq!(ImageKind::of("app-icon:1"), ImageKind::AppIcon);
        assert_eq!(ImageKind::of("sticker:1"), ImageKind::Sticker);
        assert_eq!(ImageKind::of("shop:img:1"), ImageKind::Other);
    }

    #[test]
    fn stats_use_the_nearest_rank() {
        let mut values: Vec<f64> = (1..=10).map(f64::from).collect();
        assert_eq!(
            stats(&mut values).unwrap(),
            "n=10 p50_ms=5.0 p90_ms=9.0 p99_ms=10.0 max_ms=10.0"
        );
        assert!(stats(&mut []).is_none());
    }

    impl Recorder {
        fn update_applied_for_test(&mut self, messages: bool, now: Instant) {
            if messages {
                self.nav_fetched(now);
            }
            self.completion(Completion::Messages, now);
        }
    }
}
