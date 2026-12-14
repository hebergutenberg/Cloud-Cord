//! Animated pictures drawn as tiles: the GIF picker's results (module 884037), playing avatars and server icons, and
//! the animated attachments of the chat (module 619517).
//!
//! The renderer's own `img()` decodes every frame of an animation at its full size and keeps them all, in memory and
//! in the sprite atlas (a 300-frame GIF of 500 x 280 is 170 MB), and it only moves on while the whole window is redrawn
//! every frame. A tile instead decodes its own copy at the size it is drawn, cropped to its box, and only while it is on
//! screen:
//!
//! - its first frame is kept as the poster: what shows before playing, while paused and when the animation cannot
//!   have room;
//! - while it plays, a decoder thread runs ahead of the clock by at most `AHEAD` frames (a bounded channel), and goes
//!   round again at the end of the file as many times as the file says: memory does not grow with the length of the
//!   animation;
//! - frame times follow the browser's rule for very short delays (`browser_delay`), and the window is woken when the
//!   next frame is due, on a 60 Hz grid, never by a timer that can be lost: every render looks again.
use super::nameplate_animation::Playback;
use gpui::{
    AnyElement, Context, Corners, EntityId, IntoElement, RenderImage, Window, canvas, div,
    prelude::*, px,
};
use image::{AnimationDecoder, RgbaImage, imageops::FilterType};
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    sync::{
        Arc, OnceLock,
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

#[cfg(feature = "capture")]
static PAINTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "capture")]
static PAINT_ERRORS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "capture")]
static LAST_BOUNDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Capture only: why tiles lost the picture they showed, and how many posters and streams started (`gif losses`).
#[cfg(feature = "capture")]
pub(crate) mod losses {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub static DROPPED_UNPAINTED: AtomicU64 = AtomicU64::new(0);
    pub static POSTER_OFF_SCREEN: AtomicU64 = AtomicU64::new(0);
    pub static STOPPED_FOR_ROOM: AtomicU64 = AtomicU64::new(0);
    pub static NEW_PICTURE: AtomicU64 = AtomicU64::new(0);
    pub static DECODE_FAILED: AtomicU64 = AtomicU64::new(0);
    pub static POSTERS: AtomicU64 = AtomicU64::new(0);
    pub static STREAMS: AtomicU64 = AtomicU64::new(0);
    pub static RELEASED_ALL: AtomicU64 = AtomicU64::new(0);
    pub static RELEASED_LOOPS: AtomicU64 = AtomicU64::new(0);
    pub static EVICTED_PICKER: AtomicU64 = AtomicU64::new(0);
    /// Paints of a tile on screen with nothing to draw (an empty box), and of one with a picture.
    pub static BLANK_PAINTS: AtomicU64 = AtomicU64::new(0);
    pub static DRAWN_PAINTS: AtomicU64 = AtomicU64::new(0);

    pub fn bump(counter: &AtomicU64) {
        counter.fetch_add(1, Relaxed);
    }

    pub fn report() -> String {
        format!(
            concat!(
                "dropped_unpainted={} poster_off_screen={} stopped_for_room={} new_picture={} ",
                "decode_failed={} posters={} streams={} released_all={} released_loops={} ",
                "evicted_picker={} blank_paints={} drawn_paints={}",
            ),
            DROPPED_UNPAINTED.load(Relaxed),
            POSTER_OFF_SCREEN.load(Relaxed),
            STOPPED_FOR_ROOM.load(Relaxed),
            NEW_PICTURE.load(Relaxed),
            DECODE_FAILED.load(Relaxed),
            POSTERS.load(Relaxed),
            STREAMS.load(Relaxed),
            RELEASED_ALL.load(Relaxed),
            RELEASED_LOOPS.load(Relaxed),
            EVICTED_PICKER.load(Relaxed),
            BLANK_PAINTS.load(Relaxed),
            DRAWN_PAINTS.load(Relaxed),
        )
    }
}

/// Counts a tile losing its picture (capture builds only).
macro_rules! lost {
    ($counter:ident) => {
        #[cfg(feature = "capture")]
        losses::bump(&losses::$counter);
    };
}

/// Decoded frames of every tile on screen together (posters, the frame shown and the frames decoded ahead).
const TOTAL_DECODED: usize = 64 * 1024 * 1024;
/// Maximum frames in a looping tile eligible for in-memory playback caching after round 1.
const MAX_CACHED_LOOP_FRAMES: usize = 240;
/// Maximum decoded RGBA bytes kept for one cached looping tile (avatars, decorations, icons, and profile banners so
/// they promote out of software `gif-stream` re-decoding after round 1 instead of running slowly on CPU).
const MAX_CACHED_LOOP_BYTES: usize = 10 * 1024 * 1024;
/// Global cap on decoded RGBA bytes kept across all cached looping tiles together (LRU off-screen evicted first).
const TOTAL_CACHED_LOOP_BYTES: usize = 32 * 1024 * 1024;
/// Maximum wake coalescing window between independent animation subsystems (nameplates and GIF tiles).
const COALESCE_WINDOW: Duration = Duration::from_millis(34);
/// Frames a playing tile's decoder may have ready ahead of the one shown.
const AHEAD: usize = 3;
/// Poster decodes running at once.
const DECODING: usize = 8;
/// Wakes for the next frame fall on this grid (60 a second), so tiles with their own frame times share redraws.
const GRID: Duration = Duration::from_nanos(16_666_667);
/// A tile that fell further behind than this (a window that did not draw for a while) starts its clock again
/// instead of racing through the frames it missed.
const CATCH_UP: Duration = Duration::from_millis(250);

/// Whether a tile keeps its first frame while it is scrolled out of sight: the GIF picker's tiles. The official
/// masonry list keeps the tiles around its view mounted, and a mounted `<video>` or `<img>` keeps its picture, so a tile
/// scrolled back into view shows at once instead of decoding again. Other tiles (chat, avatars) let go of it.
pub(super) fn keeps_poster_off_screen(key: &str) -> bool {
    key.starts_with("gif-result:") || crate::net::is_picker_image(key)
}

/// Shared animation clock epoch so `nameplates` and `gif_tiles` align ticks onto a common grid.
pub(super) fn shared_epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Whether an animation wake scheduler should arm a fresh timer for `next` given any stored `existing` deadline.
/// Reschedules whenever no timer is armed, `next` is strictly earlier than `existing`, or `existing` has already
/// elapsed (`old <= now`, preventing a stale past deadline from ever stalling future frames).
pub(super) fn should_reschedule_deadline(
    existing: Option<Instant>,
    next: Instant,
    now: Instant,
) -> bool {
    existing.is_none_or(|old| next < old || old <= now)
}

/// Aligns `deadline` forward to `other` when both are due within [`COALESCE_WINDOW`], letting independent
/// animation timers share one GPUI draw and swapchain present instead of firing out of phase.
pub(super) fn coalesce_deadline(
    deadline: Option<Instant>,
    other: Option<Instant>,
    now: Instant,
) -> Option<Instant> {
    let wake = deadline?;
    if let Some(peer) = other
        && peer >= wake
        && peer > now
        && peer.saturating_duration_since(wake) <= COALESCE_WINDOW
    {
        return Some(peer);
    }
    Some(wake)
}

/// A tile plays while it is on screen, the window is focused, and its owner wants it to (the picker always does;
/// an attachment while "Play GIFs when Discord is focused" is on, or under the pointer).
pub(super) fn should_play(visible: bool, focused: bool, wanted: bool) -> bool {
    visible && focused && wanted
}

/// Whether `bytes` is a picture with more than one frame: an animated WebP (`VP8X` with its animation flag), a GIF,
/// or an animated PNG (an `acTL` chunk before the first `IDAT`).
pub(crate) fn animated(bytes: &[u8]) -> bool {
    (bytes.len() > 21
        && bytes.starts_with(b"RIFF")
        && &bytes[8..12] == b"WEBP"
        && &bytes[12..16] == b"VP8X"
        && bytes[20] & 0x02 != 0)
        || bytes.starts_with(b"GIF8")
        || apng(bytes)
}

fn apng(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    let mut at = 8;
    while at + 8 <= bytes.len() {
        let length = u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        match &bytes[at + 4..at + 8] {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => match (length as usize)
                .checked_add(12)
                .and_then(|step| at.checked_add(step))
            {
                Some(next) => at = next,
                None => return false,
            },
        }
    }
    false
}

/// The duration a browser shows a frame for. Chromium's image decoders (as WebKit and Firefox before them) show a
/// frame that asks for 10 ms or less (a GIF delay of 0 or 1 hundredths) for 100 ms instead: many files carry 0 to
/// mean "as fast as possible" and would otherwise spin.
pub(super) fn browser_delay(asked: Duration) -> Duration {
    if asked <= Duration::from_millis(10) {
        Duration::from_millis(100)
    } else {
        asked
    }
}

/// How many times the file says to play: `None` for ever. A GIF's `NETSCAPE2.0` (or `ANIMEXTS1.0`) block holds the
/// number of repeats after the first play, 0 meaning for ever, and a GIF without it plays once (Chromium's
/// `SkCodec::getRepetitionCount`). An animated WebP's `ANIM` chunk and an APNG's `acTL` hold the number of plays,
/// 0 meaning for ever.
pub(super) fn plays(bytes: &[u8]) -> Option<u32> {
    if bytes.starts_with(b"GIF8") {
        for marker in [&b"NETSCAPE2.0"[..], &b"ANIMEXTS1.0"[..]] {
            if let Some(at) = bytes.windows(marker.len()).position(|w| w == marker) {
                let block = &bytes[at + marker.len()..];
                if block.len() >= 4 && block[0] == 3 && block[1] == 1 {
                    let repeats = u16::from_le_bytes([block[2], block[3]]);
                    return (repeats != 0).then(|| u32::from(repeats) + 1);
                }
            }
        }
        return Some(1);
    }
    let count = if bytes.starts_with(b"RIFF") {
        let mut at = 12usize;
        let mut found = None;
        while at + 8 <= bytes.len() {
            let length =
                u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
            if &bytes[at..at + 4] == b"ANIM" {
                let data = bytes.get(at + 8..at + 14)?;
                found = Some(u32::from(u16::from_le_bytes([data[4], data[5]])));
                break;
            }
            let padded = (length as usize).checked_add(length as usize & 1)?;
            at = padded
                .checked_add(8)
                .and_then(|step| at.checked_add(step))?;
        }
        found?
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut at = 8usize;
        let mut found = None;
        while at + 8 <= bytes.len() {
            let length =
                u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
            match &bytes[at + 4..at + 8] {
                b"acTL" => {
                    let data = bytes.get(at + 8..at + 16)?;
                    found = Some(u32::from_be_bytes([data[4], data[5], data[6], data[7]]));
                    break;
                }
                b"IDAT" | b"IEND" => break,
                _ => {
                    at = (length as usize)
                        .checked_add(12)
                        .and_then(|step| at.checked_add(step))?;
                }
            }
        }
        found?
    } else {
        return None;
    };
    (count != 0).then_some(count)
}

/// Counts encoded frames without decoding pixels so we can decide upfront whether a looping tile fits in
/// the bounded [`CachedLoop`] budget.
fn frame_count(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"GIF8") {
        if bytes.len() < 13 {
            return None;
        }
        let mut at = 13usize;
        if bytes[10] & 0x80 != 0 {
            let gct = 3usize << ((bytes[10] & 0x07) + 1);
            at = at.checked_add(gct)?;
        }
        let mut count = 0usize;
        while at < bytes.len() {
            match bytes[at] {
                0x2C => {
                    count += 1;
                    let packed = *bytes.get(at.checked_add(9)?)?;
                    at = at.checked_add(10)?;
                    if packed & 0x80 != 0 {
                        let lct = 3usize << ((packed & 0x07) + 1);
                        at = at.checked_add(lct)?;
                    }
                    // LZW minimum code size, then data sub-blocks.
                    at = at.checked_add(1)?;
                    while at < bytes.len() {
                        let len = usize::from(bytes[at]);
                        at = at.checked_add(1)?;
                        if len == 0 {
                            break;
                        }
                        at = at.checked_add(len)?;
                    }
                }
                0x21 => {
                    at = at.checked_add(2)?;
                    while at < bytes.len() {
                        let len = usize::from(bytes[at]);
                        at = at.checked_add(1)?;
                        if len == 0 {
                            break;
                        }
                        at = at.checked_add(len)?;
                    }
                }
                0x3B => break,
                _ => return None,
            }
        }
        (count > 0).then_some(count)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        let mut at = 12usize;
        let mut count = 0usize;
        while at + 8 <= bytes.len() {
            let length =
                u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
                    as usize;
            if &bytes[at..at + 4] == b"ANMF" {
                count += 1;
            }
            let padded = length.checked_add(length & 1)?;
            at = at.checked_add(8)?.checked_add(padded)?;
        }
        (count > 0).then_some(count)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut at = 8usize;
        while at + 8 <= bytes.len() {
            let length =
                u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
                    as usize;
            match &bytes[at + 4..at + 8] {
                b"acTL" => {
                    let data = bytes.get(at + 8..at + 12)?;
                    let count = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
                    return (count > 0).then_some(count);
                }
                b"IDAT" | b"IEND" => return None,
                _ => at = at.checked_add(12)?.checked_add(length)?,
            }
        }
        None
    } else {
        None
    }
}

/// What a tile's frames go through after scaling and before they are swapped for the renderer: the status ring and
/// decoration of a member's avatar are composed into every frame this way.
pub(super) type Post = Arc<dyn Fn(RgbaImage) -> RgbaImage + Send + Sync>;

pub(super) enum Decoded {
    Frame(Duration, RgbaImage),
    /// Emitted once after the first full pass of an infinite-looping animation so small tiles can stop decoding.
    RoundEnd,
    End,
}

/// A playing tile backed by a streaming decoder thread.
struct Stream {
    frames: Receiver<Decoded>,
    due: Option<Instant>,
    /// Delay of the frame currently governing `due`, used to re-anchor if the clock rewinds.
    last_delay: Duration,
    /// Frames shown since the stream started.
    shown: u64,
    /// Round-1 frames captured for promotion into [`CachedLoop`] when eligible.
    recording: Option<Vec<(Duration, Arc<RenderImage>)>>,
    recorded_bytes: usize,
    shortest: Duration,
}

/// A small looping animation whose scaled, post-processed frames are already decoded and resident in the atlas.
struct CachedLoop {
    frames: Vec<(Duration, Arc<RenderImage>)>,
    bytes: usize,
    index: usize,
    due: Option<Instant>,
    shortest: Duration,
    shown: u64,
}

struct Tile {
    post: Option<Post>,
    image: Arc<gpui::Image>,
    /// The drawn box in physical pixels.
    size: (u32, u32),
    cover: bool,
    generation: u64,
    epoch: u64,
    /// Whether the code that draws it wants it to play (the setting, the pointer).
    wanted: bool,
    decoding: bool,
    failed: bool,
    poster: Option<Arc<RenderImage>>,
    stream: Option<Stream>,
    /// Cached loop replacing `stream` after round 1 for small infinite-looping tiles.
    cached_loop: Option<CachedLoop>,
    /// The animation played as many times as the file says: the last frame stays until the tile stops playing.
    ended: bool,
    /// The frame drawn now, when it is not the poster.
    frame: Option<Arc<RenderImage>>,
    /// The region view that last registered this tile (used to keep reused regions' tiles alive and target wakes).
    view: Option<EntityId>,
    /// Whether this tile is actively advancing frames after the last `prepare`.
    playing_now: bool,
    /// Kept for the harness's report.
    clock: Playback,
    /// The render (`Cache::epoch`) it was last on screen in: of the posters kept off screen, the one away longest goes
    /// first when room is needed.
    shown_at: u64,
    /// A memory release took its poster while it was out of view: it is decoded again only once it shows.
    parked: bool,
}

impl Tile {
    fn frame_bytes(&self) -> usize {
        self.size.0.max(1) as usize * self.size.1.max(1) as usize * 4
    }

    fn is_playing(&self) -> bool {
        self.stream.is_some() || self.cached_loop.is_some()
    }

    #[cfg(any(test, feature = "capture"))]
    fn shown_count(&self) -> u64 {
        if let Some(stream) = &self.stream {
            stream.shown
        } else if let Some(cached) = &self.cached_loop {
            cached.shown
        } else {
            0
        }
    }

    /// The memory this tile holds or may hold: its poster, and while playing either its cached loop or stream window.
    fn bytes(&self) -> usize {
        let poster = usize::from(self.poster.is_some() || self.decoding) * self.frame_bytes();
        if let Some(cached) = &self.cached_loop {
            poster + cached.bytes
        } else if let Some(stream) = &self.stream {
            poster + (AHEAD + 2) * self.frame_bytes() + stream.recorded_bytes
        } else {
            poster
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    entries: HashMap<String, Tile>,
    seen: HashMap<String, bool>,
    visible: HashMap<String, bool>,
    epoch: u64,
    deadline: Option<Instant>,
    generation: u64,
    /// Frames let go of between two renders, released by the next `prepare`.
    retired: Vec<Arc<RenderImage>>,
}

type DecodeJob = (
    String,
    Arc<gpui::Image>,
    (u32, u32),
    bool,
    Option<Post>,
    u64,
);

#[derive(Default)]
struct Work {
    posters: Vec<DecodeJob>,
    retired: Vec<Arc<RenderImage>>,
    deadline: Option<Instant>,
}

fn render_image(frame: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![image::Frame::new(frame)]))
}

fn render_image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    usize::try_from(size.width.0).unwrap_or(0) * usize::try_from(size.height.0).unwrap_or(0) * 4
}

fn push_unique_retired(retired: &mut Vec<Arc<RenderImage>>, image: Arc<RenderImage>) {
    if !retired.iter().any(|existing| Arc::ptr_eq(existing, &image)) {
        retired.push(image);
    }
}

impl Cache {
    pub(super) fn active_image_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.entries.values().map(|tile| tile.image.id)
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// The region views hosting tiles currently advancing frames, or `None` if a playing tile has no known view.
    fn playing_views(&self) -> Option<Vec<EntityId>> {
        let mut views = Vec::new();
        for tile in self.entries.values() {
            if !tile.playing_now {
                continue;
            }
            let view = tile.view?;
            if !views.contains(&view) {
                views.push(view);
            }
        }
        Some(views)
    }

    /// Tiles registered, for the harness.
    #[cfg(feature = "capture")]
    pub(super) fn len(&self) -> String {
        self.entries
            .iter()
            .map(|(key, tile)| {
                format!(
                    "{}:{}x{} wanted={} decoding={} failed={} poster={} playing={} shown={} ended={}",
                    key.chars()
                        .rev()
                        .take(12)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect::<String>(),
                    tile.size.0,
                    tile.size.1,
                    tile.wanted,
                    tile.decoding,
                    tile.failed,
                    tile.poster.is_some(),
                    tile.is_playing(),
                    tile.shown_count(),
                    tile.ended,
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
            + &format!(
                " decoded={} paints={} errors={} at={:#x}",
                self.decoded_used(),
                PAINTS.load(std::sync::atomic::Ordering::Relaxed),
                PAINT_ERRORS.load(std::sync::atomic::Ordering::Relaxed),
                LAST_BOUNDS.load(std::sync::atomic::Ordering::Relaxed)
            )
    }

    pub(super) fn decoded_used(&self) -> usize {
        self.entries.values().map(Tile::bytes).sum()
    }

    /// Registers or refreshes `key`, returning `true` when an existing entry was reset due to size, fit, or image change.
    fn register(
        &mut self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        cover: bool,
        post: Option<Post>,
        wanted: bool,
    ) -> bool {
        let epoch = self.epoch;
        let view = super::motion::current_view();
        let tile = self.entries.entry(key.to_owned()).or_insert_with(|| Tile {
            post: post.clone(),
            image: image.clone(),
            size,
            cover,
            generation: 0,
            epoch,
            wanted,
            decoding: false,
            failed: false,
            poster: None,
            stream: None,
            cached_loop: None,
            ended: false,
            frame: None,
            view,
            playing_now: false,
            clock: Playback::default(),
            shown_at: epoch,
            parked: false,
        });
        tile.epoch = epoch;
        tile.wanted = wanted;
        tile.post = post;
        tile.view = view;
        if tile.size != size || tile.cover != cover || !Arc::ptr_eq(&tile.image, image) {
            // Drawn at another size, fit, or picture bytes: decoded again cleanly.
            if tile.poster.is_some() {
                lost!(NEW_PICTURE);
            }
            tile.size = size;
            tile.cover = cover;
            tile.image = image.clone();
            tile.generation = tile.generation.wrapping_add(1);
            Self::stop(tile, &mut self.retired);
            self.retired.extend(tile.poster.take());
            tile.decoding = false;
            tile.failed = false;
            return true;
        }
        false
    }

    /// Drops cached replay loops (`only_not_drawn`: skip currently visible playing loops) and returns
    /// `(retired_frames, views_to_wake)`: `Some(vec![])` when only off-screen/inactive loops were dropped,
    /// `Some(views)` for the owning views of active loops that must restart on the next frame, or `None` when an
    /// active loop had no recorded view.
    fn take_kept_loops(&mut self) -> (Vec<Arc<RenderImage>>, Option<Vec<EntityId>>) {
        self.take_kept_loops_filtered(false)
    }

    fn take_kept_loops_not_drawn(&mut self) -> (Vec<Arc<RenderImage>>, Option<Vec<EntityId>>) {
        self.take_kept_loops_filtered(true)
    }

    fn take_kept_loops_filtered(
        &mut self,
        only_not_drawn: bool,
    ) -> (Vec<Arc<RenderImage>>, Option<Vec<EntityId>>) {
        let mut images = Vec::new();
        let mut views = Some(Vec::new());
        for (key, tile) in &mut self.entries {
            if tile.cached_loop.is_some() {
                let is_visible = self.visible.get(key).copied().unwrap_or(false);
                if only_not_drawn && is_visible && tile.playing_now {
                    continue;
                }
                lost!(RELEASED_LOOPS);
                let active = tile.playing_now || (tile.wanted && !tile.ended && is_visible);
                if active {
                    match (&mut views, tile.view) {
                        (Some(list), Some(view)) => {
                            if !list.contains(&view) {
                                list.push(view);
                            }
                        }
                        (_, None) => views = None,
                        (None, _) => {}
                    }
                }
                Self::stop(tile, &mut images);
                tile.clock = Playback::default();
            }
        }
        if !matches!(&views, Some(list) if list.is_empty()) {
            self.deadline = None;
            self.generation = self.generation.wrapping_add(1);
        }
        (images, views)
    }

    /// Enforces [`TOTAL_CACHED_LOOP_BYTES`] across all cached looping tiles, evicting off-screen LRU loops first,
    /// then oldest visible loops other than `keep_key`.
    fn enforce_cached_loop_cap(
        &mut self,
        keep_key: &str,
        used: &mut usize,
        retired: &mut Vec<Arc<RenderImage>>,
    ) {
        let mut total_loop_bytes: usize = self
            .entries
            .values()
            .filter_map(|tile| tile.cached_loop.as_ref().map(|cached| cached.bytes))
            .sum();
        if total_loop_bytes <= TOTAL_CACHED_LOOP_BYTES {
            return;
        }
        let mut victims: Vec<(bool, u64, String, usize)> = self
            .entries
            .iter()
            .filter(|(key, _)| key.as_str() != keep_key)
            .filter_map(|(key, tile)| {
                let cached = tile.cached_loop.as_ref()?;
                let visible = self.visible.get(key).copied().unwrap_or(false);
                Some((visible, tile.shown_at, key.clone(), cached.bytes))
            })
            .collect();
        // Off-screen (`visible == false`) first, then least recently shown (`shown_at` ascending).
        victims.sort_unstable();
        for (_, _, victim_key, loop_bytes) in victims {
            if total_loop_bytes <= TOTAL_CACHED_LOOP_BYTES {
                break;
            }
            if let Some(tile) = self.entries.get_mut(&victim_key) {
                let before = tile.bytes();
                Self::stop(tile, retired);
                tile.clock = Playback::default();
                let after = tile.bytes();
                *used = used.saturating_sub(before.saturating_sub(after));
                total_loop_bytes = total_loop_bytes.saturating_sub(loop_bytes);
                lost!(RELEASED_LOOPS);
            }
        }
    }

    /// Ends a tile's playing: the decoder thread stops at its next frame (its channel is gone) and the poster shows.
    fn stop(tile: &mut Tile, retired: &mut Vec<Arc<RenderImage>>) {
        if let Some(mut stream) = tile.stream.take()
            && let Some(recorded) = stream.recording.take()
        {
            for (_, frame) in recorded {
                push_unique_retired(retired, frame);
            }
        }
        if let Some(cached) = tile.cached_loop.take() {
            for (_, frame) in cached.frames {
                push_unique_retired(retired, frame);
            }
        }
        tile.ended = false;
        tile.playing_now = false;
        if let Some(frame) = tile.frame.take() {
            push_unique_retired(retired, frame);
        }
    }

    /// Pauses a wanted on-screen tile when the window loses focus or is hidden. Stops any running decoder stream,
    /// keeps any promoted `cached_loop` warm with `due = None` so resuming advances cleanly without a catch-up burst
    /// or thread spawn, and either preserves `frame` (`keep_frame = true`, e.g. `AlwaysAnimate` while hidden) or clears
    /// it to show the poster (`keep_frame = false`, official unfocused mode) without retiring frames still owned by
    /// `cached_loop`.
    fn pause_focus(tile: &mut Tile, keep_frame: bool, retired: &mut Vec<Arc<RenderImage>>) {
        if let Some(mut stream) = tile.stream.take()
            && let Some(recorded) = stream.recording.take()
        {
            for (_, frame) in recorded {
                if keep_frame
                    && tile
                        .frame
                        .as_ref()
                        .is_some_and(|cur| Arc::ptr_eq(cur, &frame))
                {
                    continue;
                }
                push_unique_retired(retired, frame);
            }
        }
        if let Some(cached) = tile.cached_loop.as_mut() {
            cached.due = None;
        }
        tile.playing_now = false;
        if !keep_frame {
            tile.ended = false;
            if let Some(frame) = tile.frame.take() {
                let shared_with_loop = tile.cached_loop.as_ref().is_some_and(|cached| {
                    cached
                        .frames
                        .iter()
                        .any(|(_, kept)| Arc::ptr_eq(kept, &frame))
                });
                if !shared_with_loop {
                    push_unique_retired(retired, frame);
                }
            }
        }
    }

    /// Once per render: retires what is no longer drawn, starts poster decodes and decoder threads, moves every
    /// playing tile on to the frame due now, and says when the next one is due.
    #[cfg(test)]
    fn prepare(&mut self, focused: bool, now: Instant, spawn: &mut dyn FnMut(StreamJob)) -> Work {
        self.prepare_with_reused(focused, now, &HashSet::new(), spawn)
    }

    #[cfg(test)]
    fn prepare_with_reused(
        &mut self,
        focused: bool,
        now: Instant,
        reused: &HashSet<EntityId>,
        spawn: &mut dyn FnMut(StreamJob),
    ) -> Work {
        self.prepare_with_options(focused, false, false, now, reused, spawn)
    }

    fn prepare_with_options(
        &mut self,
        focused: bool,
        keep_frame: bool,
        force_stop: bool,
        now: Instant,
        reused: &HashSet<EntityId>,
        spawn: &mut dyn FnMut(StreamJob),
    ) -> Work {
        let mut work = Work {
            retired: std::mem::take(&mut self.retired),
            ..Work::default()
        };
        if !reused.is_empty() {
            for (key, tile) in &mut self.entries {
                if tile.view.is_some_and(|view| reused.contains(&view)) {
                    tile.epoch = self.epoch;
                    if let Some(&was_visible) = self.visible.get(key) {
                        self.seen.entry(key.clone()).or_insert(was_visible);
                    }
                }
            }
        }
        self.epoch += 1;
        let before = std::mem::replace(&mut self.visible, std::mem::take(&mut self.seen));
        let epoch = self.epoch;
        self.entries.retain(|_, tile| {
            if tile.epoch + 1 >= epoch {
                true
            } else {
                if tile.poster.is_some() {
                    lost!(DROPPED_UNPAINTED);
                }
                Self::stop(tile, &mut work.retired);
                work.retired.extend(tile.poster.take());
                false
            }
        });
        let mut decoding = self.entries.values().filter(|tile| tile.decoding).count();
        let mut keys: Vec<String> = self.entries.keys().cloned().collect();
        // Older keys first is as good as any order; sorting keeps the budget's choice stable from frame to frame.
        keys.sort();
        for key in &keys {
            if self.visible.get(key) == Some(&true) {
                let tile = self.entries.get_mut(key).expect("listed");
                tile.shown_at = epoch;
                tile.parked = false;
                continue;
            }
            // Off screen: nothing plays, and a picture that failed to decode is tried again when it returns. A picker
            // tile keeps its poster (and a poster decode on its way) for when it is scrolled back; others let go of it.
            let keep = keeps_poster_off_screen(key);
            let tile = self.entries.get_mut(key).expect("listed");
            tile.playing_now = false;
            Self::stop(tile, &mut work.retired);
            if !keep {
                if tile.poster.is_some() {
                    lost!(POSTER_OFF_SCREEN);
                }
                work.retired.extend(tile.poster.take());
                if tile.decoding {
                    tile.generation = tile.generation.wrapping_add(1);
                    tile.decoding = false;
                }
            }
            if !keep || before.get(key) == Some(&true) {
                tile.failed = false;
            }
            tile.clock = Playback::default();
        }
        let mut used = self.decoded_used();
        // Posters come before playing: a tile on screen without one is an empty box. The posters this frame can start
        // are kept room for: the posters kept off screen go first, then tiles that play give their frames back.
        let mut pending = self.poster_room(&keys, DECODING.saturating_sub(decoding));
        self.free_off_screen(&mut used, pending, &mut work.retired);
        if used + pending > TOTAL_DECODED {
            for key in &keys {
                if used + pending <= TOTAL_DECODED {
                    break;
                }
                if self.visible.get(key) != Some(&true) {
                    continue;
                }
                let tile = self.entries.get_mut(key).expect("listed");
                if tile.is_playing() || tile.ended {
                    lost!(STOPPED_FOR_ROOM);
                    used -= tile.bytes();
                    Self::stop(tile, &mut work.retired);
                    used += tile.bytes();
                }
            }
        }
        let mut shortest: Option<Duration> = None;
        for key in keys {
            let visible = self.visible.get(&key) == Some(&true);
            let tile = self.entries.get_mut(&key).expect("listed");
            tile.playing_now = false;
            if !visible || tile.failed {
                continue;
            }
            if tile.poster.is_none() && !tile.decoding {
                if decoding < DECODING && used + tile.frame_bytes() <= TOTAL_DECODED {
                    tile.decoding = true;
                    lost!(POSTERS);
                    decoding += 1;
                    used += tile.frame_bytes();
                    pending = pending.saturating_sub(tile.frame_bytes());
                    work.posters.push((
                        key.clone(),
                        tile.image.clone(),
                        tile.size,
                        tile.cover,
                        tile.post.clone(),
                        tile.generation,
                    ));
                }
                continue;
            }
            if tile.poster.is_none() {
                continue;
            }
            let play = should_play(true, focused, tile.wanted);
            if !play {
                if !tile.wanted || force_stop {
                    if tile.is_playing() || tile.ended || tile.frame.is_some() {
                        used -= tile.bytes();
                        Self::stop(tile, &mut work.retired);
                        used += tile.bytes();
                    }
                } else if tile.is_playing()
                    || (!keep_frame && (tile.ended || tile.frame.is_some()))
                {
                    used -= tile.bytes();
                    Self::pause_focus(tile, keep_frame, &mut work.retired);
                    used += tile.bytes();
                }
                tile.clock.playing = false;
                continue;
            }
            if let Some(cached) = tile.cached_loop.as_mut() {
                tile.clock.playing = true;
                if cached.frames.len() <= 1 {
                    continue;
                }
                let current_delay = cached.frames[cached.index].0;
                if cached
                    .due
                    .is_some_and(|due| due.saturating_duration_since(now) > current_delay)
                {
                    cached.due = Some(now + current_delay);
                }
                let mut stepped = 0usize;
                while cached.due.is_none_or(|due| now >= due) && stepped < cached.frames.len() {
                    let starts = match cached.due {
                        Some(due) if now.saturating_duration_since(due) <= CATCH_UP => due,
                        _ => now,
                    };
                    cached.index = (cached.index + 1) % cached.frames.len();
                    let (delay, ref img) = cached.frames[cached.index];
                    cached.due = Some(starts + delay);
                    cached.shown += 1;
                    tile.frame = Some(img.clone());
                    stepped += 1;
                }
                tile.playing_now = true;
                shortest = Some(shortest.map_or(cached.shortest, |s| s.min(cached.shortest)));
                let wake = cached
                    .due
                    .unwrap_or(now)
                    .max(now + Duration::from_millis(1));
                work.deadline = Some(work.deadline.map_or(wake, |old| old.min(wake)));
                continue;
            }
            if tile.stream.is_none() && !tile.ended {
                let more = (AHEAD + 2) * tile.frame_bytes();
                // Room for this tile to play comes before the posters kept off screen.
                self.free_off_screen(&mut used, more + pending, &mut work.retired);
                let tile = self.entries.get_mut(&key).expect("listed");
                if used + more + pending > TOTAL_DECODED {
                    // No room: the poster stays until a tile leaves the screen.
                    continue;
                }
                let can_cache_loop = plays(tile.image.bytes()).is_none()
                    && frame_count(tile.image.bytes()).is_some_and(|n| {
                        n > 0
                            && n <= MAX_CACHED_LOOP_FRAMES
                            && n.saturating_mul(tile.frame_bytes()) <= MAX_CACHED_LOOP_BYTES
                    });
                let (sender, frames) = sync_channel(AHEAD);
                lost!(STREAMS);
                spawn(StreamJob {
                    image: tile.image.clone(),
                    size: tile.size,
                    cover: tile.cover,
                    post: tile.post.clone(),
                    sender,
                });
                tile.stream = Some(Stream {
                    frames,
                    due: None,
                    last_delay: Duration::ZERO,
                    shown: 0,
                    recording: can_cache_loop.then(Vec::new),
                    recorded_bytes: 0,
                    shortest: Duration::MAX,
                });
                used += more;
            }
            let tile = self.entries.get_mut(&key).expect("listed");
            tile.clock.playing = true;
            let Some(stream) = tile.stream.as_mut() else {
                continue;
            };
            if stream
                .due
                .is_some_and(|due| due.saturating_duration_since(now) > stream.last_delay)
            {
                stream.due = Some(now + stream.last_delay);
            }
            let mut finished = false;
            let mut promoted: Option<CachedLoop> = None;
            loop {
                if stream.due.is_some_and(|due| now < due) {
                    break;
                }
                match stream.frames.try_recv() {
                    Ok(Decoded::Frame(delay, frame)) => {
                        let starts = match stream.due {
                            Some(due) if now.saturating_duration_since(due) <= CATCH_UP => due,
                            _ => now,
                        };
                        stream.due = Some(starts + delay);
                        stream.last_delay = delay;
                        stream.shown += 1;
                        stream.shortest = stream.shortest.min(delay);
                        let img = render_image(frame);
                        if let Some(rec) = stream.recording.as_mut() {
                            let fb = render_image_bytes(&img);
                            if rec.len() < MAX_CACHED_LOOP_FRAMES
                                && stream.recorded_bytes + fb <= MAX_CACHED_LOOP_BYTES
                                && used + fb <= TOTAL_DECODED
                            {
                                rec.push((delay, img.clone()));
                                stream.recorded_bytes += fb;
                                used += fb;
                                if let Some(old) = tile.frame.replace(img)
                                    && !rec.iter().any(|(_, kept)| Arc::ptr_eq(kept, &old))
                                {
                                    push_unique_retired(&mut work.retired, old);
                                }
                            } else {
                                // Exceeded cache budget mid-stream: retire recorded history and keep streaming.
                                let kept_prev = tile.frame.replace(img);
                                used -= stream.recorded_bytes;
                                for (_, old) in rec.drain(..) {
                                    push_unique_retired(&mut work.retired, old);
                                }
                                if let Some(old) = kept_prev {
                                    push_unique_retired(&mut work.retired, old);
                                }
                                stream.recording = None;
                                stream.recorded_bytes = 0;
                            }
                        } else if let Some(old) = tile.frame.replace(img) {
                            work.retired.push(old);
                        }
                    }
                    Ok(Decoded::RoundEnd) => {
                        if let Some(frames) = stream.recording.take()
                            && !frames.is_empty()
                        {
                            let last_index = frames.len() - 1;
                            let min_delay = if stream.shortest == Duration::MAX {
                                GRID
                            } else {
                                stream.shortest
                            };
                            promoted = Some(CachedLoop {
                                frames,
                                bytes: stream.recorded_bytes,
                                index: last_index,
                                due: stream.due,
                                shortest: min_delay,
                                shown: stream.shown,
                            });
                            break;
                        }
                    }
                    Ok(Decoded::End) | Err(TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                    // The decoder is behind: the frame stays, and the next render looks again.
                    Err(TryRecvError::Empty) => {
                        stream.due = stream.due.map(|due| due.max(now));
                        break;
                    }
                }
            }
            if let Some(cached) = promoted {
                // Dropping `tile.stream` closes the channel so the `gif-stream` decoder thread exits immediately.
                tile.stream = None;
                used = used.saturating_sub((AHEAD + 2) * tile.frame_bytes());
                let more_than_one = cached.frames.len() > 1;
                let wake = cached
                    .due
                    .unwrap_or(now)
                    .max(now + Duration::from_millis(1));
                let loop_shortest = cached.shortest;
                tile.cached_loop = Some(cached);
                if more_than_one {
                    tile.playing_now = true;
                    shortest = Some(shortest.map_or(loop_shortest, |s| s.min(loop_shortest)));
                    work.deadline = Some(work.deadline.map_or(wake, |old| old.min(wake)));
                }
                self.enforce_cached_loop_cap(&key, &mut used, &mut work.retired);
                continue;
            }
            if finished {
                if let Some(mut stream) = tile.stream.take() {
                    used = used.saturating_sub(stream.recorded_bytes);
                    if let Some(recorded) = stream.recording.take() {
                        for (_, old) in recorded {
                            if !tile
                                .frame
                                .as_ref()
                                .is_some_and(|cur| Arc::ptr_eq(cur, &old))
                            {
                                push_unique_retired(&mut work.retired, old);
                            }
                        }
                    }
                }
                tile.ended = true;
                used = used.saturating_sub((AHEAD + 2) * tile.frame_bytes());
                continue;
            }
            tile.playing_now = true;
            if stream.shortest != Duration::MAX {
                shortest = Some(shortest.map_or(stream.shortest, |s| s.min(stream.shortest)));
            }
            let wake = stream
                .due
                .unwrap_or(now)
                .max(now + Duration::from_millis(1));
            work.deadline = Some(work.deadline.map_or(wake, |old| old.min(wake)));
        }
        // Decode slots left over go to the picker tiles off screen that have their picture but no poster yet (the ones
        // just loaded ahead of the view), while there is room: scrolled into view, they show at once.
        let mut ahead: Vec<(&String, u64)> = self
            .entries
            .iter()
            .filter(|(key, tile)| {
                self.visible.get(*key) != Some(&true)
                    && keeps_poster_off_screen(key)
                    && tile.poster.is_none()
                    && !tile.decoding
                    && !tile.failed
                    && !tile.parked
            })
            .map(|(key, tile)| (key, tile.shown_at))
            .collect();
        ahead.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let ahead: Vec<String> = ahead.into_iter().map(|(key, _)| key.clone()).collect();
        for key in ahead {
            if decoding >= DECODING {
                break;
            }
            let tile = self.entries.get_mut(&key).expect("listed");
            if used + tile.frame_bytes() > TOTAL_DECODED {
                break;
            }
            tile.decoding = true;
            lost!(POSTERS);
            decoding += 1;
            used += tile.frame_bytes();
            work.posters.push((
                key,
                tile.image.clone(),
                tile.size,
                tile.cover,
                tile.post.clone(),
                tile.generation,
            ));
        }
        let grid = shortest.map_or(GRID, |s| s.max(GRID));
        work.deadline = work
            .deadline
            .map(|wake| super::nameplates::shared_tick(wake, shared_epoch(), grid, now));
        work
    }

    /// Takes every poster a tile off screen holds, for a memory release; those tiles wait to show before they decode
    /// again.
    fn take_off_screen_posters(&mut self) -> Vec<Arc<RenderImage>> {
        let mut taken = Vec::new();
        for (key, tile) in &mut self.entries {
            if self.visible.get(key) == Some(&true) {
                continue;
            }
            tile.parked = true;
            if let Some(poster) = tile.poster.take() {
                lost!(POSTER_OFF_SCREEN);
                taken.push(poster);
            }
        }
        taken
    }

    /// Whether the tile is on screen with a picture to draw.
    #[cfg(feature = "capture")]
    pub(super) fn drawn_on_screen(&self, key: &str) -> bool {
        self.visible.get(key) == Some(&true) && self.has_frame(key)
    }

    /// Lets go of the posters kept off screen, the tile away longest first, until `needed` more bytes fit in
    /// `TOTAL_DECODED`.
    fn free_off_screen(
        &mut self,
        used: &mut usize,
        needed: usize,
        retired: &mut Vec<Arc<RenderImage>>,
    ) {
        if *used + needed <= TOTAL_DECODED {
            return;
        }
        let mut kept: Vec<(u64, String)> = self
            .entries
            .iter()
            .filter(|(key, tile)| self.visible.get(*key) != Some(&true) && tile.poster.is_some())
            .map(|(key, tile)| (tile.shown_at, key.clone()))
            .collect();
        kept.sort();
        for (_, key) in kept {
            if *used + needed <= TOTAL_DECODED {
                break;
            }
            let tile = self.entries.get_mut(&key).expect("listed");
            if let Some(poster) = tile.poster.take() {
                lost!(POSTER_OFF_SCREEN);
                *used = used.saturating_sub(tile.frame_bytes());
                retired.push(poster);
            }
        }
    }

    /// The room the posters about to start need: the first `slots` tiles on screen (in `keys` order) without a
    /// poster or a decode on its way.
    fn poster_room(&self, keys: &[String], slots: usize) -> usize {
        keys.iter()
            .filter(|key| self.visible.get(*key) == Some(&true))
            .filter_map(|key| self.entries.get(key))
            .filter(|tile| !tile.failed && tile.poster.is_none() && !tile.decoding)
            .take(slots)
            .map(Tile::frame_bytes)
            .sum()
    }

    fn poster_decoded(
        &mut self,
        key: &str,
        generation: u64,
        result: Option<RgbaImage>,
    ) -> Option<Option<EntityId>> {
        let tile = self.entries.get_mut(key)?;
        if tile.generation != generation {
            return None;
        }
        tile.decoding = false;
        match result {
            Some(frame) => self
                .retired
                .extend(tile.poster.replace(render_image(frame))),
            None => {
                lost!(DECODE_FAILED);
                tile.failed = true;
            }
        }
        Some(tile.view)
    }

    /// The picture to draw now.
    fn frame(&self, key: &str) -> Option<Arc<RenderImage>> {
        let tile = self.entries.get(key)?;
        tile.frame.clone().or_else(|| tile.poster.clone())
    }

    /// Whether the tile has a picture to draw (its poster or a frame).
    pub(super) fn has_frame(&self, key: &str) -> bool {
        self.frame(key).is_some()
    }

    /// Whether the tile already has a decoded picture matching `image`, `size`, and `cover`.
    pub(super) fn has_frame_for(
        &self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        cover: bool,
    ) -> bool {
        let Some(tile) = self.entries.get(key) else {
            return false;
        };
        tile.size == size
            && tile.cover == cover
            && Arc::ptr_eq(&tile.image, image)
            && (tile.frame.is_some() || tile.poster.is_some())
    }

    /// Starts decoding the tile `key` without drawing it: it counts as on screen for the next frame's decodes, so its
    /// first frame is ready before it replaces what is drawn in its place. Returns `true` when another render is needed
    /// to kick off the decode (fresh entry, image/size/fit reset, or returning on screen without a poster/in-flight decode).
    pub(super) fn warm(
        &mut self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        cover: bool,
    ) -> bool {
        self.warm_with_wanted(key, image, size, cover, true)
    }

    /// Like [`Self::warm`], but keeps `wanted = false` so only the first frame (poster) is decoded and held ready
    /// without starting a background playback stream early (used by profile-effect lookahead / loop-delay windows).
    pub(super) fn warm_still(
        &mut self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        cover: bool,
    ) -> bool {
        self.warm_with_wanted(key, image, size, cover, false)
    }

    fn warm_with_wanted(
        &mut self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        cover: bool,
        wanted: bool,
    ) -> bool {
        let new = !self.entries.contains_key(key);
        let newly_seen =
            self.visible.get(key) != Some(&true) && self.seen.get(key) != Some(&true);
        let reset = self.register(key, image, size, cover, None, wanted);
        self.seen.insert(key.to_owned(), true);
        let needs_decode = self
            .entries
            .get(key)
            .is_some_and(|tile| !tile.decoding && !tile.failed && tile.poster.is_none());
        new || reset || (newly_seen && needs_decode)
    }
}

/// `wake` moved up to the next slot of `GRID` counted from `now`.
#[cfg(test)]
pub(super) fn on_grid(wake: Instant, now: Instant) -> Instant {
    let ahead = wake.saturating_duration_since(now).as_nanos();
    let slots = ahead.div_ceil(GRID.as_nanos()).max(1);
    now + Duration::from_nanos((slots * GRID.as_nanos()) as u64)
}

/// A decoder thread to start.
pub(super) struct StreamJob {
    image: Arc<gpui::Image>,
    size: (u32, u32),
    cover: bool,
    post: Option<Post>,
    sender: SyncSender<Decoded>,
}

type Frames = Box<dyn Iterator<Item = image::ImageResult<image::Frame>>>;

/// Zero-copy `AsRef<[u8]>` adapter over a shared `gpui::Image` so animated decoders read compressed bytes directly
/// without cloning the entire buffer on poster decode or loop wraparound.
struct ImageBytes(Arc<gpui::Image>);

impl AsRef<[u8]> for ImageBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.bytes()
    }
}

fn frames_of(image: &Arc<gpui::Image>) -> Option<Frames> {
    let bytes = image.bytes();
    let cursor = Cursor::new(ImageBytes(Arc::clone(image)));
    if bytes.starts_with(b"GIF8") {
        let decoder = image::codecs::gif::GifDecoder::new(cursor).ok()?;
        Some(Box::new(decoder.into_frames()))
    } else if bytes.starts_with(b"RIFF") {
        let mut decoder = image::codecs::webp::WebPDecoder::new(cursor).ok()?;
        if !decoder.has_animation() {
            return None;
        }
        let _ = decoder.set_background_color(image::Rgba([0, 0, 0, 0]));
        Some(Box::new(decoder.into_frames()))
    } else {
        let decoder = image::codecs::png::PngDecoder::new(cursor).ok()?;
        if !decoder.is_apng().ok()? {
            return None;
        }
        Some(Box::new(decoder.apng().ok()?.into_frames()))
    }
}

/// A decoded frame made ready for the renderer: its delay, scaled (and cropped when `cover` is set) to `size`,
/// `post` applied, blue and red swapped.
fn prepared(
    frame: image::Frame,
    size: (u32, u32),
    cover_fit: bool,
    post: Option<&Post>,
) -> (Duration, RgbaImage) {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    let asked = Duration::from_secs_f64(numerator as f64 / denominator.max(1) as f64 / 1000.);
    let raw = frame.into_buffer();
    let mut buffer = if cover_fit {
        cover(raw, size)
    } else {
        fit(raw, size)
    };
    if let Some(post) = post {
        buffer = post(buffer);
    }
    for pixel in buffer.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    (browser_delay(asked), buffer)
}

/// The first frame of an animation, ready for the renderer.
fn poster(
    image: &Arc<gpui::Image>,
    size: (u32, u32),
    cover_fit: bool,
    post: Option<&Post>,
) -> Option<RgbaImage> {
    let frame = frames_of(image)?.next()?.ok()?;
    Some(prepared(frame, size, cover_fit, post).1)
}

/// The decoder thread: frames in order, as many rounds as the file plays, blocking while `AHEAD` wait unshown. It
/// ends when the tile drops its end of the channel.
fn stream(job: StreamJob) {
    let rounds = plays(job.image.bytes());
    let mut round = 0u32;
    loop {
        let Some(frames) = frames_of(&job.image) else {
            let _ = job.sender.send(Decoded::End);
            return;
        };
        let mut any = false;
        for frame in frames {
            let Ok(frame) = frame else {
                break;
            };
            any = true;
            let (delay, buffer) = prepared(frame, job.size, job.cover, job.post.as_ref());
            if job.sender.send(Decoded::Frame(delay, buffer)).is_err() {
                return;
            }
        }
        round += 1;
        if !any || rounds.is_some_and(|rounds| round >= rounds) {
            let _ = job.sender.send(Decoded::End);
            return;
        }
        if round == 1 && rounds.is_none() && job.sender.send(Decoded::RoundEnd).is_err() {
            return;
        }
    }
}

/// Scales straight-alpha RGBA frames in premultiplied space so translucent edges (profile effects,
/// stickers, decorations) never darken or wash out when downscaled.
fn scale_premultiplied(mut image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    let mut has_partial_alpha = false;
    for pixel in image.pixels_mut() {
        let alpha = u32::from(pixel.0[3]);
        if alpha < 255 {
            has_partial_alpha = true;
            if alpha == 0 {
                pixel.0[0] = 0;
                pixel.0[1] = 0;
                pixel.0[2] = 0;
            } else {
                for channel in &mut pixel.0[..3] {
                    *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
                }
            }
        }
    }
    let mut scaled = image::imageops::resize(&image, width, height, FilterType::Triangle);
    if has_partial_alpha {
        for pixel in scaled.pixels_mut() {
            let alpha = u32::from(pixel.0[3]);
            if alpha > 0 && alpha < 255 {
                for channel in &mut pixel.0[..3] {
                    *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }
    scaled
}

/// `image` scaled (never up) to fill `size` without cropping.
fn fit(image: RgbaImage, size: (u32, u32)) -> RgbaImage {
    let (width, height) = image.dimensions();
    let (box_width, box_height) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (box_width / width as f32)
        .min(box_height / height as f32)
        .min(1.);
    if scale < 1. {
        scale_premultiplied(
            image,
            ((width as f32 * scale).round() as u32).max(1),
            ((height as f32 * scale).round() as u32).max(1),
        )
    } else {
        image
    }
}

/// `image` scaled (never up) so it covers `size` and cropped to the proportions of `size`.
fn cover(image: RgbaImage, size: (u32, u32)) -> RgbaImage {
    let (width, height) = image.dimensions();
    let (box_width, box_height) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (box_width / width as f32)
        .max(box_height / height as f32)
        .min(1.);
    let scaled = if scale < 1. {
        scale_premultiplied(
            image,
            ((width as f32 * scale).round() as u32).max(1),
            ((height as f32 * scale).round() as u32).max(1),
        )
    } else {
        image
    };
    let (width, height) = scaled.dimensions();
    let crop_width = width.min(((height as f32 * box_width / box_height).round() as u32).max(1));
    let crop_height = height.min(((width as f32 * box_height / box_width).round() as u32).max(1));
    if (crop_width, crop_height) == (width, height) {
        return scaled;
    }
    image::imageops::crop_imm(
        &scaled,
        (width - crop_width) / 2,
        (height - crop_height) / 2,
        crop_width,
        crop_height,
    )
    .to_image()
}

/// How a tile is drawn: `pixels` is the box its frames are decoded to, `radius` its corners, `post` what is done to
/// each frame after scaling, `wanted` whether it should play now (it also needs to be on screen in a focused window).
pub(super) struct TileLook {
    pub pixels: (u32, u32),
    pub radius: f32,
    pub cover: bool,
    pub post: Option<Post>,
    pub wanted: bool,
}

/// Capture only: `gifs still` (the harness) keeps every tile on its first frame, so a capture never depends on how far
/// an animation got on the real clock.
static HELD_STILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "capture")]
pub(crate) fn hold_still(still: bool) {
    HELD_STILL.store(still, std::sync::atomic::Ordering::Relaxed);
}

fn held_still() -> bool {
    HELD_STILL.load(std::sync::atomic::Ordering::Relaxed)
}

fn needs_main_wake(views: &[EntityId], is_region: impl Fn(EntityId) -> bool) -> bool {
    views.iter().any(|view| !is_region(*view))
}

fn wake_tile_views(views: &[EntityId], cx: &mut gpui::App) {
    let wake_main = needs_main_wake(views, super::regions::is_region_view);
    super::regions::wake_views(cx, views);
    if wake_main {
        super::regions::wake_main(cx);
    }
}

impl super::Root {
    /// Starts the decodes the tiles drawn last frame call for and releases what left the screen. Called once per
    /// render, before the tiles are built.
    pub(super) fn prepare_gif_tiles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut jobs = Vec::new();
        // The client's focus, not this window's: a popout of the client that has the focus keeps tiles playing
        // (and the harness's `dmcall fake-unfocused` draws the client as unfocused). With `AlwaysAnimate` enabled,
        // visible unfocused windows keep advancing and pause only when truly hidden.
        // The harness's `gifs still` holds every tile on its first frame, clearing loops as a hard stop.
        let visible = super::memory_release::window_effectively_visible(window);
        let always = super::plugin_hooks::always_animate_enabled();
        let fake_unfocused = super::voice_video::is_fake_unfocused();
        let still = held_still();
        let focused = super::motion::effective_focus(
            !super::voice_video::client_unfocused(cx),
            visible,
            always && !fake_unfocused,
        ) && !still;
        let keep_frame = always && !visible && !still && !fake_unfocused;
        let reused = super::regions::reused();
        let work = self.gif_tiles.borrow_mut().prepare_with_options(
            focused,
            keep_frame,
            still,
            Instant::now(),
            &reused,
            &mut |job| jobs.push(job),
        );
        for job in jobs {
            // A plain thread: the decoder blocks while its frames wait to be shown, which would hold a worker of
            // the shared pool.
            let _ = std::thread::Builder::new()
                .name("gif-stream".into())
                .spawn(move || stream(job));
        }
        for image in work.retired {
            cx.drop_image(image, Some(window));
        }
        for (key, image, size, cover_fit, post, generation) in work.posters {
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move { poster(&image, size, cover_fit, post.as_ref()) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let view = this
                        .gif_tiles
                        .borrow_mut()
                        .poster_decoded(&key, generation, decoded);
                    match view {
                        Some(Some(view)) => wake_tile_views(&[view], cx),
                        Some(None) => cx.notify(),
                        None => {}
                    }
                });
            })
            .detach();
        }
        let now = Instant::now();
        let np_deadline = self.nameplates.borrow().next_deadline();
        let coalesced_deadline = coalesce_deadline(work.deadline, np_deadline, now);
        // If nameplates is scheduled slightly *earlier* than our wake (within `COALESCE_WINDOW`), push nameplates
        // forward to our wake so both regions update on the same frame and present.
        if let (Some(gif_wake), Some(np_wake)) = (coalesced_deadline, np_deadline)
            && gif_wake > np_wake
            && gif_wake.saturating_duration_since(np_wake) <= COALESCE_WINDOW
        {
            self.align_nameplate_deadline(gif_wake, cx);
        }
        let scheduled = {
            let mut cache = self.gif_tiles.borrow_mut();
            match coalesced_deadline {
                Some(deadline) if should_reschedule_deadline(cache.deadline, deadline, now) => {
                    cache.deadline = Some(deadline);
                    cache.generation += 1;
                    Some((cache.generation, deadline))
                }
                None if cache.deadline.is_some() => {
                    cache.deadline = None;
                    cache.generation += 1;
                    None
                }
                _ => None,
            }
        };
        if let Some((generation, deadline)) = scheduled {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let mut cache = this.gif_tiles.borrow_mut();
                    if cache.generation == generation {
                        cache.deadline = None;
                        let views = cache.playing_views();
                        drop(cache);
                        match views {
                            Some(views) if !views.is_empty() => wake_tile_views(&views, cx),
                            Some(_) => {}
                            None => cx.notify(),
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// The picture of a GIF tile `width` x `height` logical pixels: an animation plays (see the module comment), a
    /// still picture is drawn as it is. Nothing is drawn until the first frame is ready, so the tile's own colour
    /// shows.
    pub(super) fn gif_art(
        &self,
        key: &str,
        image: Arc<gpui::Image>,
        size: (f32, f32),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.gif_art_rounded(key, image, size, 5., window, cx)
    }

    /// `gif_art` with the corner radius of the box it fills (an avatar's is half its side).
    pub(super) fn gif_art_rounded(
        &self,
        key: &str,
        image: Arc<gpui::Image>,
        size: (f32, f32),
        radius: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = window.scale_factor().max(1.);
        let pixels = (
            (size.0 * scale).round() as u32,
            (size.1 * scale).round() as u32,
        );
        self.gif_art_pixels(key, image, pixels, radius, None, cx)
    }

    /// A tile that always wants to play: `pixels` is the box the frames are decoded to, `post` what is done to each
    /// frame after that.
    pub(super) fn gif_art_pixels(
        &self,
        key: &str,
        image: Arc<gpui::Image>,
        pixels: (u32, u32),
        radius: f32,
        post: Option<Post>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.media_tile(
            key,
            image,
            TileLook {
                pixels,
                radius,
                cover: true,
                post,
                wanted: true,
            },
            cx,
        )
    }

    /// The tile itself.
    pub(super) fn media_tile(
        &self,
        key: &str,
        image: Arc<gpui::Image>,
        look: TileLook,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        self.media_tile_weak(key, image, look)
    }

    /// The tile itself, callable with either `&Context<Self>` or `&self` (via `self.weak`).
    pub(super) fn media_tile_weak(
        &self,
        key: &str,
        image: Arc<gpui::Image>,
        look: TileLook,
    ) -> AnyElement {
        let TileLook {
            pixels,
            radius,
            cover: cover_fit,
            post,
            wanted,
        } = look;
        if !animated(image.bytes()) {
            return gpui::img(image)
                .id(gpui::SharedString::from(format!("{key}:still")))
                .absolute()
                .size_full()
                .rounded(px(radius))
                .when(cover_fit, |this| this.object_fit(gpui::ObjectFit::Cover))
                .into_any_element();
        }
        let reset = self
            .gif_tiles
            .borrow_mut()
            .register(key, &image, pixels, cover_fit, post, wanted);
        let needs_reset_notify = std::cell::Cell::new(reset);
        let cache = self.gif_tiles.clone();
        let key = key.to_owned();
        let root = self.weak.clone();
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window, cx| {
                        let area = f32::from(bounds.size.width) * f32::from(bounds.size.height);
                        let shown = bounds.intersect(&window.content_mask().bounds);
                        let on_screen = area > 0.
                            && f32::from(shown.size.width) > 0.
                            && f32::from(shown.size.height) > 0.;
                        let changed = {
                            let mut cache = cache.borrow_mut();
                            if on_screen {
                                cache.seen.insert(key.clone(), true);
                                let epoch = cache.epoch;
                                if let Some(tile) = cache.entries.get_mut(&key) {
                                    tile.epoch = epoch;
                                }
                            }
                            cache.visible.get(&key).copied().unwrap_or(false) != on_screen
                        };
                        if changed || (on_screen && needs_reset_notify.replace(false)) {
                            let root = root.clone();
                            cx.defer(move |cx| {
                                let _ = root.update(cx, |_, cx| cx.notify());
                            });
                        }
                        if !on_screen {
                            return;
                        }
                        let frame = cache.borrow().frame(&key);
                        #[cfg(feature = "capture")]
                        if frame.is_some() {
                            losses::bump(&losses::DRAWN_PAINTS);
                        } else {
                            losses::bump(&losses::BLANK_PAINTS);
                        }
                        if let Some(image) = frame {
                            let painted = window.paint_image(
                                bounds,
                                bounds,
                                Corners::all(px(radius)),
                                image,
                                0,
                                false,
                            );
                            #[cfg(feature = "capture")]
                            {
                                use std::sync::atomic::Ordering::Relaxed;
                                PAINTS.fetch_add(1, Relaxed);
                                if painted.is_err() {
                                    PAINT_ERRORS.fetch_add(1, Relaxed);
                                }
                                LAST_BOUNDS.store(
                                    (f32::from(bounds.origin.x) as u32) << 16
                                        | f32::from(bounds.origin.y) as u32,
                                    Relaxed,
                                );
                            }
                            #[cfg(not(feature = "capture"))]
                            let _ = painted;
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    /// Lets go of the decoded frames kept to replay looping animations (`memory_release.rs`): such a tile shows its
    /// poster and starts again, decoding as it plays. Active looping tiles wake their owning views so `Moderate`
    /// releases (which do not redraw every window) never freeze visible animations.
    pub(super) fn release_kept_loops(&mut self, cx: &mut gpui::App) {
        let (images, views) = self.gif_tiles.borrow_mut().take_kept_loops();
        self.finish_release_kept_loops(images, views, cx);
    }

    /// Drops cached replay loops that are not actively playing on screen (e.g. when unfocused).
    pub(super) fn release_not_drawn_kept_loops(&mut self, cx: &mut gpui::App) {
        let (images, views) = self.gif_tiles.borrow_mut().take_kept_loops_not_drawn();
        self.finish_release_kept_loops(images, views, cx);
    }

    fn finish_release_kept_loops(
        &self,
        images: Vec<Arc<RenderImage>>,
        views: Option<Vec<EntityId>>,
        cx: &mut gpui::App,
    ) {
        let wake_needed = !matches!(&views, Some(list) if list.is_empty());
        if images.is_empty() && !wake_needed {
            return;
        }
        cx.defer(move |cx| {
            for image in images {
                cx.drop_image(image, None);
            }
            match views {
                Some(views) if !views.is_empty() => wake_tile_views(&views, cx),
                Some(_) => {}
                None => {
                    crate::latency::trigger(crate::latency::Trigger::Sweep);
                    super::regions::notify_root(cx);
                }
            }
        });
    }

    /// Lets go of the first frames picker tiles keep while they are out of view (`memory_release.rs`): scrolled back,
    /// such a tile decodes it again.
    pub(super) fn release_off_screen_posters(&mut self, cx: &mut gpui::App) {
        let images = self.gif_tiles.borrow_mut().take_off_screen_posters();
        if images.is_empty() {
            return;
        }
        cx.defer(move |cx| {
            for image in images {
                cx.drop_image(image, None);
            }
        });
    }

    pub(super) fn release_gif_tiles(&mut self, cx: &mut gpui::App) {
        let images: Vec<_> = {
            let mut cache = self.gif_tiles.borrow_mut();
            cache.seen.clear();
            cache.visible.clear();
            let mut images = std::mem::take(&mut cache.retired);
            for (_, mut tile) in cache.entries.drain() {
                if tile.poster.is_some() {
                    lost!(RELEASED_ALL);
                }
                Cache::stop(&mut tile, &mut images);
                if let Some(poster) = tile.poster.take() {
                    push_unique_retired(&mut images, poster);
                }
            }
            images
        };
        cx.defer(move |cx| {
            for image in images {
                cx.drop_image(image, None);
            }
        });
    }
}

#[cfg(test)]
pub(super) struct TestStreamJob {
    pub(super) sender: SyncSender<Decoded>,
    pub(super) size: (u32, u32),
}

#[cfg(test)]
pub(super) struct TestWork {
    pub(super) posters: Vec<DecodeJob>,
    pub(super) streams: Vec<TestStreamJob>,
    pub(super) deadline: Option<Instant>,
}

#[cfg(test)]
impl Cache {
    pub(super) fn register_visible_for_test(
        &mut self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        wanted: bool,
        view: Option<EntityId>,
    ) -> bool {
        let reset = self.register(key, image, size, true, None, wanted);
        if let Some(tile) = self.entries.get_mut(key) {
            tile.view = view;
        }
        self.seen.insert(key.to_owned(), true);
        reset
    }

    pub(super) fn register_offscreen_for_test(
        &mut self,
        key: &str,
        image: &Arc<gpui::Image>,
        size: (u32, u32),
        wanted: bool,
        view: Option<EntityId>,
    ) -> bool {
        let reset = self.register(key, image, size, true, None, wanted);
        if let Some(tile) = self.entries.get_mut(key) {
            tile.view = view;
        }
        reset
    }

    pub(super) fn step_for_test(
        &mut self,
        focused: bool,
        now: Instant,
        reused: &HashSet<EntityId>,
    ) -> TestWork {
        self.step_with_pause_for_test(focused, false, false, now, reused)
    }

    pub(super) fn step_with_pause_for_test(
        &mut self,
        focused: bool,
        keep_frame: bool,
        force_stop: bool,
        now: Instant,
        reused: &HashSet<EntityId>,
    ) -> TestWork {
        let mut streams = Vec::new();
        let work = self.prepare_with_options(
            focused,
            keep_frame,
            force_stop,
            now,
            reused,
            &mut |job| {
                streams.push(TestStreamJob {
                    sender: job.sender,
                    size: job.size,
                });
            },
        );
        TestWork {
            posters: work.posters,
            streams,
            deadline: work.deadline,
        }
    }

    pub(super) fn decode_posters_for_test(&mut self, work: &TestWork) {
        for (key, image, size, cover_fit, post, generation) in &work.posters {
            let decoded = poster(image, *size, *cover_fit, post.as_ref());
            self.poster_decoded(key, *generation, decoded);
        }
    }

    pub(super) fn take_kept_loops_for_test(&mut self) -> (usize, Option<Vec<EntityId>>) {
        let (images, views) = self.take_kept_loops();
        (images.len(), views)
    }

    pub(super) fn take_off_screen_posters_for_test(&mut self) -> usize {
        self.take_off_screen_posters().len()
    }

    pub(super) fn clear_all_for_test(&mut self) {
        self.seen.clear();
        self.visible.clear();
        self.retired.clear();
        let mut dropped = Vec::new();
        for (_, mut tile) in self.entries.drain() {
            Self::stop(&mut tile, &mut dropped);
            tile.poster = None;
        }
        self.deadline = None;
        self.generation = self.generation.wrapping_add(1);
    }

    pub(super) fn is_playing_for_test(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(|tile| tile.playing_now && tile.is_playing())
    }

    pub(super) fn has_cached_loop_for_test(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(|tile| tile.cached_loop.is_some())
    }

    pub(super) fn shown_count_for_test(&self, key: &str) -> u64 {
        self.entries.get(key).map_or(0, Tile::shown_count)
    }

    pub(super) fn entry_count_for_test(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn any_playing_for_test(&self) -> bool {
        self.entries
            .values()
            .any(|tile| tile.playing_now || tile.stream.is_some())
    }

    pub(super) fn has_live_frame_for_test(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(|tile| tile.frame.is_some())
    }
}

#[cfg(test)]
pub(super) fn decoded_frame_for_test(
    delay: Duration,
    width: u32,
    height: u32,
    shade: u8,
) -> Decoded {
    Decoded::Frame(
        delay,
        RgbaImage::from_pixel(width, height, image::Rgba([shade, 100, 200, 255])),
    )
}

#[cfg(test)]
pub(super) fn decoded_round_end_for_test() -> Decoded {
    Decoded::RoundEnd
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GIF of `frames` 2 x 2 frames of `delay_cs` hundredths each, with a `NETSCAPE2.0` block of `repeats` when given.
    fn gif(frames: usize, delay_cs: u16, repeats: Option<u16>) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            if let Some(repeats) = repeats {
                encoder
                    .set_repeat(if repeats == 0 {
                        image::codecs::gif::Repeat::Infinite
                    } else {
                        image::codecs::gif::Repeat::Finite(repeats)
                    })
                    .unwrap();
            }
            let frames = (0..frames).map(|index| {
                image::Frame::from_parts(
                    RgbaImage::from_pixel(2, 2, image::Rgba([(index % 256) as u8, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(u32::from(delay_cs) * 10, 1),
                )
            });
            encoder.encode_frames(frames).unwrap();
        }
        bytes
    }

    #[test]
    fn a_tile_plays_only_on_screen_in_a_focused_window_when_wanted() {
        for visible in [false, true] {
            for focused in [false, true] {
                for wanted in [false, true] {
                    assert_eq!(
                        should_play(visible, focused, wanted),
                        visible && focused && wanted
                    );
                }
            }
        }
    }

    #[test]
    fn only_a_file_with_frames_is_an_animation() {
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\n\0\0\0".to_vec();
        webp.extend([0x02, 0, 0, 0]);
        assert!(animated(&webp));
        webp[20] = 0;
        assert!(!animated(&webp));
        assert!(animated(b"GIF89a....................."));
        assert!(!animated(b"\x89PNG\r\n\x1a\n.............."));
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend([0, 0, 0, 13]);
        png.extend(b"IHDR");
        png.extend([0; 17]);
        png.extend([0, 0, 0, 8]);
        png.extend(b"acTL");
        assert!(animated(&png));
    }

    #[test]
    fn very_short_delays_last_a_tenth_of_a_second_as_in_the_browser() {
        assert_eq!(browser_delay(Duration::ZERO), Duration::from_millis(100));
        assert_eq!(
            browser_delay(Duration::from_millis(10)),
            Duration::from_millis(100)
        );
        assert_eq!(
            browser_delay(Duration::from_millis(20)),
            Duration::from_millis(20)
        );
    }

    #[test]
    fn the_file_says_how_many_times_it_plays() {
        assert_eq!(plays(&gif(2, 5, Some(0))), None);
        assert_eq!(plays(&gif(2, 5, Some(2))), Some(3));
        assert_eq!(plays(&gif(2, 5, None)), Some(1));
    }

    #[test]
    fn a_tile_is_scaled_to_cover_and_cropped_to_its_box() {
        // A 400 x 200 picture in a 100 x 100 box: scaled to 200 x 100 would cover it, then cropped square.
        let picture = RgbaImage::new(400, 200);
        let out = cover(picture, (100, 100));
        assert_eq!(out.dimensions(), (100, 100));
        // A picture smaller than its box is not enlarged, only cropped to the box's proportions.
        let out = cover(RgbaImage::new(60, 30), (100, 100));
        assert_eq!(out.dimensions(), (30, 30));
    }

    fn seen(cache: &mut Cache, key: &str, image: &Arc<gpui::Image>, wanted: bool) {
        cache.register(key, image, (2, 2), true, None, wanted);
        cache.seen.insert(key.to_owned(), true);
    }

    /// Runs `prepare`, starting the decoder threads it asks for.
    fn step(cache: &mut Cache, focused: bool, now: Instant) -> Work {
        cache.prepare(focused, now, &mut |job| {
            std::thread::spawn(move || stream(job));
        })
    }

    #[test]
    fn a_long_animation_streams_with_bounded_frames_and_loops_for_ever() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(300, 4, Some(0)),
        ));
        let mut cache = Cache::default();
        // Not seen yet: nothing to decode.
        cache.register("a", &image, (2, 2), true, None, true);
        assert!(step(&mut cache, true, Instant::now()).posters.is_empty());
        seen(&mut cache, "a", &image, true);
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 1);
        cache.poster_decoded(
            "a",
            work.posters[0].5,
            poster(&image, (2, 2), true, None),
        );
        // Plays: frames arrive in order, 40 ms apart, past the end of the file and round again.
        let start = Instant::now();
        let mut shown = 0;
        for tick in 0..2000u64 {
            seen(&mut cache, "a", &image, true);
            step(&mut cache, true, start + Duration::from_millis(tick * 10));
            // At most the shown frame, the poster and `AHEAD` more are ever decoded.
            assert!(cache.decoded_used() <= (AHEAD + 3) * 16);
            shown = cache.entries["a"].stream.as_ref().map_or(0, |s| s.shown);
            if shown > 320 {
                break;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        assert!(shown > 300, "the animation stopped at frame {shown}");
        assert!(!cache.entries["a"].ended);
    }

    #[test]
    fn a_finite_animation_ends_on_its_last_frame_and_a_pause_shows_the_poster() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(3, 2, None),
        ));
        let mut cache = Cache::default();
        seen(&mut cache, "a", &image, true);
        let work = step(&mut cache, true, Instant::now());
        cache.poster_decoded(
            "a",
            work.posters[0].5,
            poster(&image, (2, 2), true, None),
        );
        let start = Instant::now();
        for tick in 0..400u64 {
            seen(&mut cache, "a", &image, true);
            step(&mut cache, true, start + Duration::from_millis(tick * 10));
            if cache.entries["a"].ended {
                break;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        assert!(
            cache.entries["a"].ended,
            "a GIF without a loop block plays once"
        );
        assert!(cache.entries["a"].frame.is_some());
        // Not wanted any more (the pointer left, the setting is off): back to the poster, and it may play again.
        seen(&mut cache, "a", &image, false);
        step(&mut cache, true, start + Duration::from_secs(10));
        let tile = &cache.entries["a"];
        assert!(tile.frame.is_none() && tile.stream.is_none() && !tile.ended);
        // An unfocused window does not play either.
        seen(&mut cache, "a", &image, true);
        step(&mut cache, false, start + Duration::from_secs(11));
        assert!(cache.entries["a"].stream.is_none());
        // Off screen: nothing stays decoded.
        cache.register("a", &image, (2, 2), true, None, true);
        step(&mut cache, true, start + Duration::from_secs(12));
        assert_eq!(cache.decoded_used(), 0);
    }

    #[test]
    fn wakes_fall_on_the_sixty_hertz_grid() {
        let now = Instant::now();
        assert_eq!(on_grid(now + Duration::from_millis(5), now), now + GRID);
        assert_eq!(
            on_grid(now + Duration::from_millis(20), now),
            now + GRID * 2
        );
    }

    #[test]
    fn small_looping_tile_caches_after_round_one_stops_stream_and_retires_cleanly() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(4, 5, Some(0)),
        ));
        assert_eq!(frame_count(image.bytes()), Some(4));
        let mut cache = Cache::default();
        seen(&mut cache, "small", &image, true);
        let work = step(&mut cache, true, Instant::now());
        cache.poster_decoded(
            "small",
            work.posters[0].5,
            poster(&image, (2, 2), true, None),
        );
        let start = Instant::now();
        let mut promoted_at = None;
        for tick in 0..400u64 {
            seen(&mut cache, "small", &image, true);
            step(&mut cache, true, start + Duration::from_millis(tick * 25));
            if cache.entries["small"].cached_loop.is_some() {
                promoted_at = Some(tick);
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let promoted_tick = promoted_at.expect("small looping GIF must promote to CachedLoop");
        assert!(
            cache.entries["small"].stream.is_none(),
            "decoder stream must be dropped after round 1"
        );
        let loop_imgs: Vec<Arc<RenderImage>> = cache.entries["small"]
            .cached_loop
            .as_ref()
            .unwrap()
            .frames
            .iter()
            .map(|(_, img)| img.clone())
            .collect();
        assert_eq!(loop_imgs.len(), 4);

        // Round 2+ reuses the exact cached RenderImages with zero retirement.
        let mut saw_frame_advance = false;
        let first_shown = cache.entries["small"].shown_count();
        for offset in 1..15u64 {
            seen(&mut cache, "small", &image, true);
            let w = step(
                &mut cache,
                true,
                start + Duration::from_millis((promoted_tick + offset) * 50),
            );
            assert!(
                w.retired.is_empty(),
                "looping from cache must not retire frames"
            );
            if let Some(cur) = cache.frame("small") {
                assert!(loop_imgs.iter().any(|img| Arc::ptr_eq(img, &cur)));
            }
            if cache.entries["small"].shown_count() > first_shown + 4 {
                saw_frame_advance = true;
                break;
            }
        }
        assert!(saw_frame_advance, "cached loop must keep advancing frames");

        // Leaving the screen retires every cached frame and the poster.
        cache.register("small", &image, (2, 2), true, None, true);
        let w = step(&mut cache, true, start + Duration::from_secs(60));
        assert_eq!(cache.decoded_used(), 0);
        assert!(w.retired.len() >= 5);
    }

    #[test]
    fn playing_views_excludes_offscreen_tiles_in_other_regions() {
        let rail_view = EntityId::from(11u64);
        let friends_view = EntityId::from(22u64);
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(3, 10, Some(0)),
        ));
        let mut cache = Cache::default();
        // Off-screen rail icon: registered in rail_view, never marked visible.
        cache.register("rail", &image, (40, 40), true, None, true);
        cache.entries.get_mut("rail").unwrap().view = Some(rail_view);
        // On-screen friends avatar: registered in friends_view and visible.
        cache.register("friends", &image, (40, 40), true, None, true);
        cache.entries.get_mut("friends").unwrap().view = Some(friends_view);
        cache.seen.insert("friends".to_owned(), true);
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 1);
        cache.poster_decoded(
            "friends",
            work.posters[0].5,
            poster(&image, (40, 40), true, None),
        );
        // Next frame: both regions register again, only the friends avatar is on screen.
        cache.register("rail", &image, (40, 40), true, None, true);
        cache.entries.get_mut("rail").unwrap().view = Some(rail_view);
        cache.register("friends", &image, (40, 40), true, None, true);
        cache.entries.get_mut("friends").unwrap().view = Some(friends_view);
        cache.seen.insert("friends".to_owned(), true);
        let _ = step(&mut cache, true, Instant::now());
        assert_eq!(cache.playing_views(), Some(vec![friends_view]));
    }

    /// A moving avatar about to replace the still one is decoded while the still one is drawn: warmed, it counts as on
    /// screen, its first frame is decoded on the next frame, and only then does it have a picture to draw.
    #[test]
    fn a_warmed_tile_decodes_before_it_is_drawn() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(3, 10, Some(0)),
        ));
        let mut cache = Cache::default();
        assert!(cache.warm("avatar", &image, (40, 40), true));
        assert!(!cache.has_frame("avatar"));
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(
            work.posters.len(),
            1,
            "the warmed tile's first frame is decoded"
        );
        // Warmed again on the next render while the decode runs: nothing new to start.
        assert!(!cache.warm("avatar", &image, (40, 40), true));
        cache.poster_decoded(
            "avatar",
            work.posters[0].5,
            poster(&image, (40, 40), true, None),
        );
        assert!(cache.has_frame("avatar"));
    }

    #[test]
    fn a_tile_on_screen_gets_its_poster_before_others_keep_playing() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(2, 10, Some(0)),
        ));
        let size = (1024, 1024);
        let mut cache = Cache::default();
        let mut senders = Vec::new();
        // Three tiles already play and hold more than the budget between them.
        for key in ["a", "b", "c"] {
            cache.register(key, &image, size, true, None, true);
            cache.seen.insert(key.to_owned(), true);
            let (sender, frames) = sync_channel(AHEAD);
            senders.push(sender);
            let tile = cache.entries.get_mut(key).unwrap();
            tile.poster = Some(render_image(RgbaImage::new(1, 1)));
            tile.stream = Some(Stream {
                frames,
                due: None,
                last_delay: Duration::ZERO,
                shown: 0,
                recording: None,
                recorded_bytes: 0,
                shortest: Duration::MAX,
            });
        }
        assert!(cache.decoded_used() > TOTAL_DECODED);
        // A fourth scrolls into view: it gets its poster, and a playing tile gives its frames back for it.
        cache.register("z", &image, size, true, None, true);
        cache.seen.insert("z".to_owned(), true);
        for key in ["a", "b", "c"] {
            cache.register(key, &image, size, true, None, true);
            cache.seen.insert(key.to_owned(), true);
        }
        let work = cache.prepare(true, Instant::now(), &mut |_| {});
        assert_eq!(work.posters.len(), 1);
        assert_eq!(work.posters[0].0, "z");
        let playing = ["a", "b", "c"]
            .iter()
            .filter(|key| cache.entries[**key].stream.is_some())
            .count();
        assert_eq!(playing, 2);
        // The stopped tile keeps its poster.
        assert!(
            ["a", "b", "c"]
                .iter()
                .all(|key| cache.entries[*key].poster.is_some())
        );
        assert!(cache.decoded_used() <= TOTAL_DECODED);
    }

    #[test]
    fn a_tile_that_failed_to_decode_tries_again_when_it_comes_back() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(2, 10, Some(0)),
        ));
        let mut cache = Cache::default();
        seen(&mut cache, "a", &image, true);
        let work = step(&mut cache, true, Instant::now());
        cache.poster_decoded("a", work.posters[0].5, None);
        // On screen and failed: not asked again every frame.
        seen(&mut cache, "a", &image, true);
        assert!(step(&mut cache, true, Instant::now()).posters.is_empty());
        // Scrolled away and back (or the picker closed and opened): decoded again.
        cache.register("a", &image, (2, 2), true, None, true);
        step(&mut cache, true, Instant::now());
        assert!(!cache.entries["a"].failed);
        seen(&mut cache, "a", &image, true);
        assert_eq!(step(&mut cache, true, Instant::now()).posters.len(), 1);
    }

    /// `key` drawn this frame without being on screen (a picker tile scrolled out of the list's view).
    fn off_screen(cache: &mut Cache, key: &str, image: &Arc<gpui::Image>, size: (u32, u32)) {
        cache.register(key, image, size, true, None, true);
    }

    fn decode_posters(cache: &mut Cache, work: &Work) {
        for (key, image, size, cover_fit, post, generation) in &work.posters {
            let decoded = poster(image, *size, *cover_fit, post.as_ref());
            cache.poster_decoded(key, *generation, decoded);
        }
    }

    #[test]
    fn a_picker_tile_scrolled_back_shows_its_poster_at_once_and_a_chat_tile_lets_go() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(4, 10, Some(0)),
        ));
        let mut cache = Cache::default();
        for key in ["gif-result:1", "attachment:1"] {
            seen(&mut cache, key, &image, true);
        }
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 2);
        decode_posters(&mut cache, &work);
        // Both scroll out of view: neither plays, the picker tile keeps its first frame.
        for key in ["gif-result:1", "attachment:1"] {
            off_screen(&mut cache, key, &image, (2, 2));
        }
        let work = step(&mut cache, true, Instant::now());
        assert!(!cache.entries["gif-result:1"].is_playing());
        assert!(cache.entries["gif-result:1"].poster.is_some());
        assert!(cache.entries["attachment:1"].poster.is_none());
        assert!(work.posters.is_empty());
        // Back in view: the picker tile has a picture this very frame, with no decode; the chat tile decodes again.
        for key in ["gif-result:1", "attachment:1"] {
            seen(&mut cache, key, &image, true);
        }
        let work = step(&mut cache, true, Instant::now());
        assert!(cache.has_frame("gif-result:1"));
        assert_eq!(
            work.posters
                .iter()
                .map(|job| job.0.as_str())
                .collect::<Vec<_>>(),
            ["attachment:1"]
        );
        // A memory release takes the posters of tiles out of view, never those on screen.
        off_screen(&mut cache, "gif-result:1", &image, (2, 2));
        seen(&mut cache, "gif-result:2", &image, true);
        let work = step(&mut cache, true, Instant::now());
        decode_posters(&mut cache, &work);
        assert_eq!(cache.take_off_screen_posters().len(), 1);
        assert!(cache.entries["gif-result:1"].poster.is_none());
        assert!(cache.entries["gif-result:2"].poster.is_some());
        // It is not decoded ahead again right after, only once it shows.
        off_screen(&mut cache, "gif-result:1", &image, (2, 2));
        seen(&mut cache, "gif-result:2", &image, true);
        assert!(step(&mut cache, true, Instant::now()).posters.is_empty());
        seen(&mut cache, "gif-result:1", &image, true);
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 1);
        assert_eq!(work.posters[0].0, "gif-result:1");
    }

    #[test]
    fn picker_tiles_loaded_ahead_of_the_view_get_their_poster_before_they_show() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(2, 10, Some(0)),
        ));
        let mut cache = Cache::default();
        seen(&mut cache, "gif-result:shown", &image, true);
        off_screen(&mut cache, "gif-result:ahead", &image, (2, 2));
        off_screen(&mut cache, "attachment:below", &image, (2, 2));
        let work = step(&mut cache, true, Instant::now());
        let mut asked: Vec<&str> = work.posters.iter().map(|job| job.0.as_str()).collect();
        asked.sort_unstable();
        // The tile in view and the picker tile loaded ahead; a chat tile out of view waits until it shows.
        assert_eq!(asked, ["gif-result:ahead", "gif-result:shown"]);
        decode_posters(&mut cache, &work);
        seen(&mut cache, "gif-result:ahead", &image, true);
        step(&mut cache, true, Instant::now());
        assert!(cache.has_frame("gif-result:ahead"));
    }

    #[test]
    fn posters_kept_off_screen_give_way_to_the_tiles_in_view_away_longest_first() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(2, 10, Some(0)),
        ));
        // A third of the budget each.
        let size = (2048, 2730);
        let mut cache = Cache::default();
        let now = Instant::now();
        for key in ["gif-result:old", "gif-result:recent"] {
            cache.register(key, &image, size, true, None, true);
            cache.entries.get_mut(key).unwrap().poster = Some(render_image(RgbaImage::new(1, 1)));
        }
        cache.entries.get_mut("gif-result:old").unwrap().shown_at = 1;
        cache.entries.get_mut("gif-result:recent").unwrap().shown_at = 2;
        cache.epoch = 3;
        // Two tiles come into view and need room for their posters: the tile off screen longest gives its poster.
        for key in ["gif-result:old", "gif-result:recent"] {
            off_screen(&mut cache, key, &image, size);
        }
        seen(&mut cache, "gif-result:a", &image, false);
        seen(&mut cache, "gif-result:b", &image, false);
        cache.entries.get_mut("gif-result:a").unwrap().size = size;
        cache.entries.get_mut("gif-result:b").unwrap().size = size;
        let work = cache.prepare(true, now, &mut |_| {});
        let mut asked: Vec<&str> = work.posters.iter().map(|job| job.0.as_str()).collect();
        asked.sort_unstable();
        assert_eq!(asked, ["gif-result:a", "gif-result:b"]);
        assert!(cache.entries["gif-result:old"].poster.is_none());
        assert!(cache.entries["gif-result:recent"].poster.is_some());
        assert!(cache.decoded_used() <= TOTAL_DECODED);
    }

    #[test]
    fn coalesce_deadline_aligns_nearby_wakes_and_leaves_far_wakes_alone() {
        let now = Instant::now();
        let near_a = now + Duration::from_millis(80);
        let near_b = now + Duration::from_millis(100);
        assert_eq!(
            coalesce_deadline(Some(near_a), Some(near_b), now),
            Some(near_b)
        );
        let far_b = now + Duration::from_millis(140);
        assert_eq!(
            coalesce_deadline(Some(near_a), Some(far_b), now),
            Some(near_a)
        );
        assert_eq!(
            coalesce_deadline(Some(near_b), Some(near_a), now),
            Some(near_b)
        );
        // Past deadlines must always reschedule instead of locking out future wakes.
        let past = now.checked_sub(Duration::from_millis(5)).unwrap_or(now);
        assert!(should_reschedule_deadline(None, near_a, now));
        assert!(should_reschedule_deadline(Some(past), near_a, now));
        assert!(should_reschedule_deadline(Some(now), near_a, now));
        assert!(should_reschedule_deadline(Some(near_b), near_a, now));
        assert!(!should_reschedule_deadline(Some(near_a), near_b, now));
    }

    #[test]
    fn releasing_kept_loops_wakes_only_active_tiles_and_clears_deadline() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(2, 10, Some(0)),
        ));
        let frame = || render_image(RgbaImage::new(2, 2));
        let mut cache = Cache::default();
        cache.register("idle", &image, (2, 2), true, None, true);
        cache.entries.get_mut("idle").unwrap().cached_loop = Some(CachedLoop {
            frames: vec![(Duration::from_millis(50), frame())],
            bytes: 16,
            index: 0,
            due: None,
            shortest: Duration::from_millis(50),
            shown: 1,
        });
        let (images, views) = cache.take_kept_loops();
        assert_eq!(images.len(), 1);
        assert_eq!(views, Some(vec![]), "off-screen loop needs no redraw");

        cache.register("playing", &image, (2, 2), true, None, true);
        let tile = cache.entries.get_mut("playing").unwrap();
        tile.cached_loop = Some(CachedLoop {
            frames: vec![(Duration::from_millis(50), frame())],
            bytes: 16,
            index: 0,
            due: None,
            shortest: Duration::from_millis(50),
            shown: 1,
        });
        tile.playing_now = true;
        tile.view = None;
        cache.deadline = Some(Instant::now() + Duration::from_millis(50));
        let before_gen = cache.generation;
        let (images, views) = cache.take_kept_loops();
        assert_eq!(images.len(), 1);
        assert_eq!(views, None, "active loop without recorded view wakes root");
        assert!(cache.deadline.is_none());
        assert_ne!(cache.generation, before_gen);
        assert!(!cache.entries["playing"].playing_now);

        // Visible + wanted tile (e.g. AlwaysAnimate) with a known view wakes that specific view.
        cache.register("visible", &image, (2, 2), true, None, true);
        cache.visible.insert("visible".to_owned(), true);
        let view_id = EntityId::from(42u64);
        let tile = cache.entries.get_mut("visible").unwrap();
        tile.cached_loop = Some(CachedLoop {
            frames: vec![(Duration::from_millis(50), frame())],
            bytes: 16,
            index: 0,
            due: None,
            shortest: Duration::from_millis(50),
            shown: 1,
        });
        tile.view = Some(view_id);
        let (_, views) = cache.take_kept_loops();
        assert_eq!(views, Some(vec![view_id]));
    }

    #[test]
    fn warm_notifies_on_image_ptr_replacement_size_change_and_reentry_without_spinning() {
        let bytes = gif(2, 10, Some(0));
        let img1 = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            bytes.clone(),
        ));
        let img2 = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Gif, bytes));
        let mut cache = Cache::default();

        // Initial warm triggers notify; duplicate warm in the same frame does not.
        assert!(cache.warm("avatar", &img1, (40, 40), true));
        assert!(!cache.warm("avatar", &img1, (40, 40), true));
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 1);
        cache.poster_decoded(
            "avatar",
            work.posters[0].5,
            poster(&img1, (40, 40), true, None),
        );
        assert!(cache.has_frame_for("avatar", &img1, (40, 40), true));

        // Eviction + refetch produces a new Arc<gpui::Image> pointer: `has_frame_for` is false and `warm` returns true.
        assert!(!cache.has_frame_for("avatar", &img2, (40, 40), true));
        assert!(cache.warm("avatar", &img2, (40, 40), true));
        assert!(!cache.has_frame("avatar"));
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 1);
        cache.poster_decoded(
            "avatar",
            work.posters[0].5,
            poster(&img2, (40, 40), true, None),
        );
        assert!(cache.has_frame_for("avatar", &img2, (40, 40), true));

        // Size / scale change resets the poster and returns true so the new size decodes.
        assert!(!cache.has_frame_for("avatar", &img2, (80, 80), true));
        assert!(cache.warm("avatar", &img2, (80, 80), true));
        let work = step(&mut cache, true, Instant::now());
        assert_eq!(work.posters.len(), 1);
        // Simulate decode failure: staying visible with the same pointer does not spin `cx.notify()`.
        cache.poster_decoded("avatar", work.posters[0].5, None);
        assert!(!cache.warm("avatar", &img2, (80, 80), true));

        // Leaving the screen for one frame clears the poster while keeping the entry; returning requests notify once.
        let img3 = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(2, 10, Some(0)),
        ));
        assert!(cache.warm("avatar", &img3, (40, 40), true));
        let work = step(&mut cache, true, Instant::now());
        cache.poster_decoded(
            "avatar",
            work.posters[0].5,
            poster(&img3, (40, 40), true, None),
        );
        // Registered while clipped out (not painted into `seen`) drops its poster while keeping the entry;
        // returning on screen via `warm` requests a notify once without spinning.
        assert!(!cache.register("avatar", &img3, (40, 40), true, None, true));
        let _ = step(&mut cache, true, Instant::now());
        assert!(cache.entries.contains_key("avatar"));
        assert!(!cache.has_frame("avatar"));
        assert!(cache.warm("avatar", &img3, (40, 40), true));
        assert!(!cache.warm("avatar", &img3, (40, 40), true));
    }

    #[test]
    fn scale_premultiplied_preserves_bright_translucent_edges() {
        let mut image = RgbaImage::new(2, 1);
        image.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
        image.put_pixel(1, 0, image::Rgba([0, 0, 0, 0]));
        let scaled = scale_premultiplied(image, 1, 1);
        let pixel = scaled.get_pixel(0, 0).0;
        assert!(pixel[3] > 100 && pixel[3] < 160, "expected mid alpha: {pixel:?}");
        assert!(
            pixel[0] > 240 && pixel[1] > 240 && pixel[2] > 240,
            "premultiplied resize must not darken translucent edges: {pixel:?}"
        );
    }

    #[test]
    fn warm_still_decodes_poster_without_starting_playback_stream() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(3, 10, Some(0)),
        ));
        let mut cache = Cache::default();
        assert!(cache.warm_still("pe-lookahead", &image, (16, 16), false));
        let now = Instant::now();
        let work = cache.step_for_test(true, now, &HashSet::new());
        assert_eq!(work.posters.len(), 1);
        assert!(work.streams.is_empty());
        let generation = work.posters[0].5;
        cache.poster_decoded("pe-lookahead", generation, Some(RgbaImage::new(16, 16)));
        assert!(cache.has_frame_for("pe-lookahead", &image, (16, 16), false));
        // Even after poster is ready, warm_still keeps wanted=false so no stream thread spawns early.
        let _ = cache.warm_still("pe-lookahead", &image, (16, 16), false);
        let work2 = cache.step_for_test(true, now + Duration::from_millis(50), &HashSet::new());
        assert!(work2.streams.is_empty());
    }

    #[test]
    fn external_popout_views_request_main_wake_while_region_views_do_not() {
        let region_a = EntityId::from(1u64);
        let region_b = EntityId::from(2u64);
        let popout = EntityId::from(99u64);
        let is_region = |id| id == region_a || id == region_b;
        assert!(!needs_main_wake(&[region_a], is_region));
        assert!(!needs_main_wake(&[region_a, region_b], is_region));
        assert!(needs_main_wake(&[popout], is_region));
        assert!(needs_main_wake(&[region_a, popout], is_region));
    }

    #[test]
    fn focus_and_hidden_pause_preserve_cached_loop_without_respawning_stream() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(4, 5, Some(0)),
        ));
        let mut cache = Cache::default();
        let start = Instant::now();
        seen(&mut cache, "loop", &image, true);
        let work = step(&mut cache, true, start);
        cache.poster_decoded(
            "loop",
            work.posters[0].5,
            poster(&image, (2, 2), true, None),
        );
        let mut now = start;
        for tick in 0..400u64 {
            now = start + Duration::from_millis(tick * 25);
            seen(&mut cache, "loop", &image, true);
            step(&mut cache, true, now);
            if cache.entries["loop"].cached_loop.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(cache.entries["loop"].cached_loop.is_some());
        let used_with_loop = cache.decoded_used();
        let poster_img = cache.entries["loop"].poster.clone().unwrap();

        // Advance one frame so `frame` points at a known cached-loop frame.
        now += Duration::from_millis(60);
        seen(&mut cache, "loop", &image, true);
        step(&mut cache, true, now);
        let frame_before_hidden = cache.entries["loop"].frame.clone().unwrap();
        let index_before_hidden = cache.entries["loop"].cached_loop.as_ref().unwrap().index;

        // AlwaysAnimate pause while hidden (`keep_frame = true`): keeps both `cached_loop` and `frame`.
        let mut spawns = 0usize;
        now += Duration::from_millis(20);
        seen(&mut cache, "loop", &image, true);
        let hidden_work = cache.prepare_with_options(
            false,
            true,
            false,
            now,
            &HashSet::new(),
            &mut |_| spawns += 1,
        );
        assert!(hidden_work.deadline.is_none());
        assert!(hidden_work.retired.is_empty());
        assert_eq!(spawns, 0);
        assert!(!cache.any_playing_for_test());
        assert!(cache.entries["loop"].cached_loop.as_ref().unwrap().due.is_none());
        assert!(Arc::ptr_eq(
            cache.frame("loop").as_ref().unwrap(),
            &frame_before_hidden
        ));
        assert_eq!(cache.decoded_used(), used_with_loop);

        // Resume from hidden: advances cleanly by 1 step from the preserved index with zero decoder spawn.
        now += Duration::from_secs(5);
        seen(&mut cache, "loop", &image, true);
        let resume_work = cache.prepare_with_options(
            true,
            false,
            false,
            now,
            &HashSet::new(),
            &mut |_| spawns += 1,
        );
        assert!(resume_work.deadline.is_some());
        assert_eq!(spawns, 0);
        assert_eq!(
            cache.entries["loop"].cached_loop.as_ref().unwrap().index,
            (index_before_hidden + 1) % 4
        );

        // Official unfocused pause (`keep_frame = false`): shows poster, keeps `cached_loop` warm without retiring it.
        now += Duration::from_millis(20);
        seen(&mut cache, "loop", &image, true);
        let blur_work = cache.prepare_with_options(
            false,
            false,
            false,
            now,
            &HashSet::new(),
            &mut |_| spawns += 1,
        );
        assert!(blur_work.deadline.is_none());
        assert!(blur_work.retired.is_empty());
        assert!(!cache.any_playing_for_test());
        assert!(cache.entries["loop"].cached_loop.is_some());
        assert!(cache.entries["loop"].frame.is_none());
        assert!(Arc::ptr_eq(cache.frame("loop").as_ref().unwrap(), &poster_img));
        assert_eq!(cache.decoded_used(), used_with_loop);

        // Refocus resumes immediately from warm `cached_loop` with zero stream respawn.
        now += Duration::from_secs(3);
        seen(&mut cache, "loop", &image, true);
        let refocus_work = cache.prepare_with_options(
            true,
            false,
            false,
            now,
            &HashSet::new(),
            &mut |_| spawns += 1,
        );
        assert!(refocus_work.deadline.is_some());
        assert_eq!(spawns, 0);
        assert!(cache.entries["loop"].frame.is_some());

        // `Moderate` / `Critical` loop drop still frees paused `cached_loop`.
        seen(&mut cache, "loop", &image, true);
        let _ = cache.prepare_with_options(
            false,
            false,
            false,
            now + Duration::from_millis(10),
            &HashSet::new(),
            &mut |_| {},
        );
        let (retired, _) = cache.take_kept_loops();
        assert_eq!(retired.len(), 4);
        assert!(cache.entries["loop"].cached_loop.is_none());
        assert_eq!(cache.decoded_used(), cache.entries["loop"].frame_bytes());
    }

    #[test]
    fn force_stop_and_unwanted_clear_cached_loop() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(3, 5, Some(0)),
        ));
        let mut cache = Cache::default();
        let start = Instant::now();
        for key in ["held", "hover"] {
            seen(&mut cache, key, &image, true);
        }
        let work = step(&mut cache, true, start);
        decode_posters(&mut cache, &work);
        let mut now = start;
        for tick in 0..400u64 {
            now = start + Duration::from_millis(tick * 25);
            for key in ["held", "hover"] {
                seen(&mut cache, key, &image, true);
            }
            step(&mut cache, true, now);
            if cache.entries["held"].cached_loop.is_some()
                && cache.entries["hover"].cached_loop.is_some()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(cache.entries["held"].cached_loop.is_some());
        assert!(cache.entries["hover"].cached_loop.is_some());

        // `wanted = false` stops and clears `cached_loop`.
        seen(&mut cache, "held", &image, true);
        seen(&mut cache, "hover", &image, false);
        let w = cache.prepare_with_options(true, false, false, now, &HashSet::new(), &mut |_| {});
        assert!(cache.entries["hover"].cached_loop.is_none());
        assert!(cache.entries["hover"].frame.is_none());
        assert_eq!(w.retired.len(), 3);

        // `force_stop = true` (`held_still()`) stops and clears `cached_loop` even when `wanted = true`.
        seen(&mut cache, "held", &image, true);
        seen(&mut cache, "hover", &image, false);
        let w = cache.prepare_with_options(false, false, true, now, &HashSet::new(), &mut |_| {});
        assert!(cache.entries["held"].cached_loop.is_none());
        assert!(cache.entries["held"].frame.is_none());
        assert_eq!(w.retired.len(), 3);
    }

    #[test]
    fn image_bytes_borrows_arc_buffer_without_cloning() {
        let image = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Gif,
            gif(3, 5, Some(0)),
        ));
        let view = ImageBytes(Arc::clone(&image));
        assert_eq!(view.as_ref().as_ptr(), image.bytes().as_ptr());
        assert_eq!(view.as_ref().len(), image.bytes().len());
        let decoded: Vec<_> = frames_of(&image)
            .expect("animated GIF frames")
            .collect::<Result<Vec<_>, _>>()
            .expect("all frames decode");
        assert_eq!(decoded.len(), 3);
    }
}
