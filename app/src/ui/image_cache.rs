//! The decoded pictures of the app: a byte budget and a least-recently-painted order over what gpui keeps for every
//! `img()` of an encoded image (the decoded pixels in its asset cache and the sprite atlas texture on the GPU).
//!
//! The encoded images stay in `Root::images`, which is small (a few KiB each); what grows without bound is the decoded
//! side, four bytes a pixel and frame. gpui reports each picture an `Img` painted (`gpui::take_painted_images`); this
//! module remembers when each was last painted and, on a timer, drops the decoded copy of the ones that are not on
//! screen: over the budget the longest unpainted first, and anything unpainted for a while even under it. A picture
//! painted later is decoded again from its encoded bytes by the same `img()` that draws it.
//!
//! Nothing that is on screen is ever dropped: the pictures a window painted in its latest frames are protected until
//! that window paints again, so a window that stays still keeps its pictures.

use gpui::{App, PaintedImage, RenderImage};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Most decoded bytes kept for pictures that are not on screen. Off-screen decoded frames reload quickly
/// from encoded bytes or the SSD `img-cache` when scrolled back into view.
pub(super) const BUDGET: usize = 10 * 1024 * 1024;
/// A picture not painted for this long is dropped even when the cache is under its budget, so a view that was closed
/// gives its memory back.
pub(super) const IDLE_AFTER: Duration = Duration::from_secs(20);
/// While no window of the client is focused, a picture off screen goes once it was not painted for this long: nothing
/// is looked at, and what comes back on screen later is decoded again.
pub(super) const BACKGROUND_IDLE_AFTER: Duration = Duration::from_secs(10);
/// How often the cache looks at what was painted.
const PERIOD: Duration = Duration::from_secs(2);

/// Bytes of a decoded picture as the atlas holds it: 4 per pixel and frame.
pub(super) fn render_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|frame| {
            let size = image.size(frame);
            size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
        })
        .sum()
}

struct Entry<V> {
    value: V,
    bytes: usize,
    painted: Instant,
}

/// The bookkeeping, apart from gpui so it can be tested: pictures by id with their size and the moment they were last
/// painted, and per window the ids its latest frames painted.
pub(super) struct Tracker<V> {
    entries: HashMap<u64, Entry<V>>,
    on_screen: HashMap<u64, HashSet<u64>>,
    used: usize,
    budget: usize,
    idle_after: Duration,
    evicted: usize,
    partial_merges: u32,
    last_reconcile: Option<Instant>,
}

impl<V> Tracker<V> {
    pub(super) fn new(budget: usize, idle_after: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            on_screen: HashMap::new(),
            used: 0,
            budget,
            idle_after,
            evicted: 0,
            partial_merges: 0,
            last_reconcile: None,
        }
    }

    /// `window` painted these pictures (id, value, size) since the last call. They count as painted at `now` and are
    /// protected until that window paints again.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn painted(
        &mut self,
        window: u64,
        pictures: impl IntoIterator<Item = (u64, V, usize)>,
        now: Instant,
    ) {
        self.painted_with(window, pictures, now, |existing, incoming| {
            *existing = incoming;
        });
    }

    pub(super) fn painted_with(
        &mut self,
        window: u64,
        pictures: impl IntoIterator<Item = (u64, V, usize)>,
        now: Instant,
        merge: impl Fn(&mut V, V),
    ) {
        self.partial_merges = 0;
        let ids = self.record_pictures_with(pictures, now, merge);
        if !ids.is_empty() {
            self.on_screen.insert(window, ids);
        }
    }

    /// Partial paint of `window` when one or more cached regions reused their previous paint output without running
    /// `Img::paint`: merges newly painted pictures into `on_screen[window]` and refreshes timestamps on already
    /// protected pictures so cached regions never lose their decoded textures while still displayed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn painted_merged(
        &mut self,
        window: u64,
        pictures: impl IntoIterator<Item = (u64, V, usize)>,
        now: Instant,
    ) {
        self.painted_merged_with(window, pictures, now, |existing, incoming| {
            *existing = incoming;
        });
    }

    pub(super) fn painted_merged_with(
        &mut self,
        window: u64,
        pictures: impl IntoIterator<Item = (u64, V, usize)>,
        now: Instant,
        merge: impl Fn(&mut V, V),
    ) {
        self.partial_merges = self.partial_merges.saturating_add(1);
        let ids = self.record_pictures_with(pictures, now, merge);
        let kept = self.on_screen.entry(window).or_default();
        for id in kept.iter() {
            if let Some(entry) = self.entries.get_mut(id) {
                entry.painted = now;
            }
        }
        kept.extend(ids);
    }

    /// Forgets what `window` last painted after it closes so its pictures stop staying pinned on screen.
    pub(super) fn window_closed(&mut self, window: u64) -> bool {
        self.on_screen.remove(&window).is_some()
    }

    /// Whether partial region merges pushed decoded usage high enough (> 1.5x budget) that a single full-region
    /// repaint should reconcile `on_screen` (at most once every 30s) so scrolled-off images can evict cleanly.
    ///
    /// In the `background`, a picture counted as on screen through partial merges alone that was not painted for
    /// [`BACKGROUND_IDLE_AFTER`] asks for the reconcile too: it may belong to a view that was left.
    pub(super) fn needs_reconcile(&mut self, now: Instant, background: bool) -> bool {
        if self.partial_merges == 0 {
            return false;
        }
        let stale_on_screen = background
            && self.on_screen.values().flatten().any(|id| {
                self.entries.get(id).is_some_and(|entry| {
                    now.saturating_duration_since(entry.painted) >= BACKGROUND_IDLE_AFTER
                })
            });
        if self.used <= self.budget + self.budget / 2 && !stale_on_screen {
            return false;
        }
        let cooled_down = self
            .last_reconcile
            .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(30));
        if !cooled_down {
            return false;
        }
        self.last_reconcile = Some(now);
        true
    }

    fn record_pictures_with(
        &mut self,
        pictures: impl IntoIterator<Item = (u64, V, usize)>,
        now: Instant,
        merge: impl Fn(&mut V, V),
    ) -> HashSet<u64> {
        let mut ids = HashSet::new();
        for (id, value, bytes) in pictures {
            ids.insert(id);
            match self.entries.get_mut(&id) {
                Some(entry) => {
                    self.used = self.used - entry.bytes + bytes;
                    merge(&mut entry.value, value);
                    entry.bytes = bytes;
                    entry.painted = now;
                }
                None => {
                    self.used += bytes;
                    self.entries.insert(
                        id,
                        Entry {
                            value,
                            bytes,
                            painted: now,
                        },
                    );
                }
            }
        }
        ids
    }

    /// Removes and returns the pictures to drop at `now`: those unpainted for the idle time, then the longest
    /// unpainted until the rest fits the budget. A picture a window painted in its latest frames is never returned.
    pub(super) fn evict(&mut self, now: Instant) -> Vec<V> {
        self.evict_idle(now, self.idle_after)
    }

    /// [`Self::evict`] with `idle_after` in place of the cache's own idle time.
    pub(super) fn evict_idle(&mut self, now: Instant, idle_after: Duration) -> Vec<V> {
        let protected: HashSet<u64> = self.on_screen.values().flatten().copied().collect();
        let mut candidates: Vec<(u64, Instant)> = self
            .entries
            .iter()
            .filter(|(id, _)| !protected.contains(id))
            .map(|(id, entry)| (*id, entry.painted))
            .collect();
        candidates.sort_by_key(|(_, painted)| *painted);
        let mut dropped = Vec::new();
        for (id, painted) in candidates {
            let stale = now.saturating_duration_since(painted) >= idle_after;
            if !stale && self.used <= self.budget {
                // Sorted oldest first: everything after this one is newer and the budget holds.
                break;
            }
            if let Some(entry) = self.entries.remove(&id) {
                self.used -= entry.bytes;
                self.evicted += 1;
                dropped.push(entry.value);
            }
        }
        dropped
    }

    /// Removes and returns these pictures, those that no window painted in its latest frames.
    pub(super) fn release(&mut self, ids: &HashSet<u64>) -> Vec<V> {
        let protected: HashSet<u64> = self.on_screen.values().flatten().copied().collect();
        let mut dropped = Vec::new();
        for id in ids {
            if protected.contains(id) {
                continue;
            }
            if let Some(entry) = self.entries.remove(id) {
                self.used -= entry.bytes;
                self.evicted += 1;
                dropped.push(entry.value);
            }
        }
        dropped
    }

    /// Removes and returns every picture, on screen or not. The windows' latest pictures stay recorded as on
    /// screen, so their encoded bytes stay pinned until those windows paint again.
    pub(super) fn take_all(&mut self) -> Vec<V> {
        self.used = 0;
        self.evicted += self.entries.len();
        self.entries.drain().map(|(_, entry)| entry.value).collect()
    }

    /// Whether a later sweep can still drop something: a picture that no window shows in its latest frames.
    /// Pictures that are on screen are only released once their window paints without them, which comes with a draw.
    pub(super) fn has_unprotected(&self) -> bool {
        let protected = self.protected_ids();
        self.entries.keys().any(|id| !protected.contains(id))
    }

    /// Image ids currently painted on screen across every window.
    pub(super) fn protected_ids(&self) -> HashSet<u64> {
        self.on_screen.values().flatten().copied().collect()
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Every picture kept, by id, to change in place (not its size or when it was painted).
    pub(super) fn values_mut(&mut self) -> impl Iterator<Item = (u64, &mut V)> {
        self.entries
            .iter_mut()
            .map(|(id, entry)| (*id, &mut entry.value))
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.values().map(|entry| &entry.value)
    }

    pub(super) fn used(&self) -> usize {
        self.used
    }

    #[cfg(any(test, feature = "capture"))]
    pub(super) fn evicted(&self) -> usize {
        self.evicted
    }
}

thread_local! {
    static CACHE: RefCell<Tracker<PaintedImage>> = RefCell::new(Tracker::new(BUDGET, IDLE_AFTER));
}

/// Merges a newly observed `(image, render)` from `PAINTED_IMAGES` into an existing entry without regressing to an
/// older empty (thin) `Image` or an older hollow `RenderImage` for the same decoded texture after a refill.
fn merge_painted_image(existing: &mut PaintedImage, incoming: PaintedImage) {
    let (old_image, old_render) = existing;
    let (new_image, new_render) = incoming;
    if !new_image.bytes().is_empty() || old_image.bytes().is_empty() {
        *old_image = new_image;
    }
    let stale_hollow =
        old_render.id == new_render.id && old_render.has_pixels() && !new_render.has_pixels();
    if !stale_hollow {
        *old_render = new_render;
    }
}

/// Drains pending `PAINTED_IMAGES` reported by GPUI since the last sync into `cache`.
fn ingest_painted(cache: &mut Tracker<PaintedImage>, now: Instant) {
    for (window, pictures) in gpui::take_painted_images() {
        let items = pictures.into_iter().map(|(image, render)| {
            let bytes = render_bytes(&render);
            (image.id, (image, render), bytes)
        });
        if super::regions::take_full_paint(window) {
            cache.painted_with(window, items, now, merge_painted_image);
        } else {
            cache.painted_merged_with(window, items, now, merge_painted_image);
        }
    }
}

/// Pulls any pictures painted since the last sweep into `CACHE` so trim/eviction checks see up-to-date frames.
pub(super) fn sync_painted() {
    let now = Instant::now();
    CACHE.with(|cache| ingest_painted(&mut cache.borrow_mut(), now));
}

/// Forgets the pictures `window` last painted after it closes so closed secondary windows stop pinning images.
pub(crate) fn window_closed(window: u64, cx: &mut App) {
    let now = Instant::now();
    let arm = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, now);
        cache.window_closed(window) && cache.has_unprotected()
    });
    if arm {
        start(cx);
    }
}

/// Reads what the windows painted since the last call and drops the decoded copies that are due: gpui's cached pixels
/// and the picture's atlas texture. Whether a later sweep may still have something to drop.
pub(super) fn sweep(cx: &mut App) -> bool {
    let now = Instant::now();
    let background = super::voice_video::client_unfocused(cx);
    let (dropped, more, reconcile, released) = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, now);
        let dropped = if background {
            cache.evict_idle(now, BACKGROUND_IDLE_AFTER)
        } else {
            cache.evict(now)
        };
        let released = if releases_pixels() {
            release_pixels(&mut cache, now)
        } else {
            Vec::new()
        };
        let reconcile = cache.needs_reconcile(now, background);
        // In the background, pictures counted on screen through partial merges may still go after a reconcile.
        let more = cache.has_unprotected()
            || (background && cache.partial_merges > 0)
            || (releases_pixels() && cache.values().any(|(_, render)| holds_pixels(render)));
        (dropped, more, reconcile, released)
    });
    drop_pictures(dropped, cx);
    for (image, hollow) in released {
        gpui::replace_decoded_image(&image, hollow, cx);
    }
    refill_wanted(cx);
    if reconcile {
        crate::latency::trigger(crate::latency::Trigger::Sweep);
        super::regions::notify_root(cx);
    } else if has_bytes_wanted() {
        super::regions::wake_main(cx);
    }
    more || reconcile
}

/// Drops what `img()` decoded for these pictures (by image id) when no window painted them: a picture laid out but
/// never painted (a card scrolled out of a list's clip) is decoded into `img()`'s cache without this cache learning of
/// it, and would keep its pixels after its encoded bytes left. Pictures this cache holds (including any painted since
/// the last sweep) are left to it.
pub(super) fn forget_unpainted(ids: &[u64], cx: &mut App) {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("unpainted") {
        return;
    }
    if ids.is_empty() {
        return;
    }
    let now = Instant::now();
    let untracked: Vec<u64> = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, now);
        ids.iter()
            .copied()
            .filter(|id| !cache.entries.contains_key(id))
            .collect()
    });
    for id in untracked {
        // `img()`'s cache knows a picture by its id alone.
        std::sync::Arc::new(gpui::Image {
            format: gpui::ImageFormat::Png,
            bytes: Vec::new(),
            id,
        })
        .remove_asset(cx);
    }
}

/// Drops the decoded copies of these pictures now, unless a window shows them: their encoded pictures left memory.
pub(super) fn release(ids: &HashSet<u64>, cx: &mut App) {
    let now = Instant::now();
    let dropped = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, now);
        cache.release(ids)
    });
    drop_pictures(dropped, cx);
}

/// Drops the decoded copies of every picture no window shows in its latest frames, now.
pub(super) fn release_not_drawn(cx: &mut App) {
    let now = Instant::now();
    let dropped = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, now);
        cache.evict_idle(now, Duration::ZERO)
    });
    drop_pictures(dropped, cx);
}

/// Drops the decoded copies of every picture, those on screen too: a window draws them again from their encoded
/// bytes, which stay.
pub(super) fn release_all(cx: &mut App) {
    let now = Instant::now();
    let dropped = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, now);
        cache.take_all()
    });
    drop_pictures(dropped, cx);
}

thread_local! {
    /// Coalesces trailing DXGI/frame-buffer trims when multiple `drop_pictures` batches run in one deferred flush.
    static GPU_TRIM_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn schedule_trailing_gpu_trim(cx: &mut App) {
    if GPU_TRIM_PENDING.replace(true) {
        return;
    }
    cx.defer(|cx| {
        GPU_TRIM_PENDING.set(false);
        cx.trim_frame_buffers();
    });
}

fn drop_pictures(dropped: Vec<PaintedImage>, cx: &mut App) {
    if dropped.is_empty() {
        return;
    }
    let mut renders = Vec::with_capacity(dropped.len());
    for (image, render) in dropped {
        clear_awaiting_bytes(image.id);
        REFILLED.with(|refilled| refilled.borrow_mut().remove(&image.id));
        image.remove_asset(cx);
        renders.push(render);
    }
    // Defer `cx.drop_image` so window callbacks invoked while GPUI has taken a window out of `App.windows`
    // (such as `observe_window_visibility` on `Reason::Hidden`) still drop tiles from that window's sprite atlas.
    cx.defer(move |cx| {
        for render in renders {
            cx.drop_image(render, None);
        }
        schedule_trailing_gpu_trim(cx);
    });
}

/// A picture that got its pixels back keeps them this long before they go again, so one drawn at a new size on every
/// frame (a window being resized) is not decoded on every sweep. Ours.
const KEEP_REFILLED: Duration = Duration::from_secs(4);

thread_local! {
    /// When each picture (by image id) got its pixels back.
    static REFILLED: RefCell<HashMap<u64, Instant>> = RefCell::new(HashMap::new());
    /// The decoded pictures (by render id) being decoded again, with the views to notify once they are back.
    static REFILLING: RefCell<HashMap<usize, HashSet<gpui::EntityId>>> = RefCell::new(HashMap::new());
}

/// Whether the pictures' pixels are let go once the atlas holds them (a perf run can measure without it:
/// `CLOUDCORD_PERF_LEGACY=hollow`).
fn releases_pixels() -> bool {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("hollow") {
        return false;
    }
    true
}

/// A still picture whose pixels could go: an animation keeps its frames, since each is drawn in turn.
fn holds_pixels(render: &RenderImage) -> bool {
    render.has_pixels() && render.frame_count() == 1 && !render.is_transient()
}

/// Lets go of the pixels of every still picture a window drew, which the sprite atlas now holds at the sizes drawn:
/// the cache and `img()` keep the picture without them (its id, so the tiles stay its own). A size drawn later with no
/// tile asks for them again (`refill_wanted`). Returns the pictures to put into `img()`'s cache.
fn release_pixels(
    cache: &mut Tracker<PaintedImage>,
    now: Instant,
) -> Vec<(std::sync::Arc<gpui::Image>, std::sync::Arc<RenderImage>)> {
    let mut released = Vec::new();
    REFILLED.with(|refilled| {
        let mut refilled = refilled.borrow_mut();
        refilled.retain(|_, at| now.saturating_duration_since(*at) < KEEP_REFILLED);
        for (id, (image, render)) in cache.values_mut() {
            if !holds_pixels(render) || refilled.contains_key(&id) {
                continue;
            }
            let hollow = std::sync::Arc::new(render.without_pixels());
            *render = hollow.clone();
            released.push((image.clone(), hollow));
        }
    });
    released
}

/// Pictures asked for again, how many of those the cache held with their pixels or not at all, and how many got their
/// pixels back.
#[derive(Clone, Copy, Default)]
pub(super) struct Refills {
    pub asked: usize,
    pub untracked: usize,
    pub done: usize,
}

thread_local! {
    static REFILLS: std::cell::Cell<Refills> = const { std::cell::Cell::new(Refills { asked: 0, untracked: 0, done: 0 }) };
}

pub(super) fn refills() -> Refills {
    REFILLS.with(|refills| refills.get())
}

fn count_refills(change: impl FnOnce(&mut Refills)) {
    REFILLS.with(|refills| {
        let mut value = refills.get();
        change(&mut value);
        refills.set(value);
    });
}

/// Decodes again the pictures a window drew at a size the atlas has no tile for, and puts their pixels back.
fn refill_wanted(cx: &mut App) {
    let wanted = gpui::take_images_wanting_pixels();
    if wanted.is_empty() {
        return;
    }
    let asked = wanted.len();
    let views_of: HashMap<gpui::ImageId, Vec<gpui::EntityId>> = wanted.into_iter().collect();
    let found: Vec<(
        u64,
        std::sync::Arc<gpui::Image>,
        std::sync::Arc<RenderImage>,
    )> = CACHE.with(|cache| {
        cache
            .borrow()
            .values()
            .filter(|(_, render)| views_of.contains_key(&render.id) && !render.has_pixels())
            .map(|(image, render)| (image.id, image.clone(), render.clone()))
            .collect()
    });
    count_refills(|refills| {
        refills.asked += asked;
        refills.untracked += asked.saturating_sub(found.len());
    });
    // A picture that has its pixels again, or left the cache and loads whole when drawn next, needs only its views
    // drawn again: a cached view would keep the stand-in.
    let mut redraw = false;
    for (id, views) in &views_of {
        if found.iter().any(|(_, _, hollow)| hollow.id == *id) {
            continue;
        }
        for view in views {
            cx.notify(*view);
        }
        redraw = true;
    }
    if redraw {
        cx.refresh_windows();
    }
    for (id, image, hollow) in found {
        let views = views_of.get(&hollow.id).cloned().unwrap_or_default();
        if image.bytes().is_empty() {
            // Its encoded bytes went too: the main view fetches them (from the disk cache, else the network), and the
            // stand-in tile shows until they are back (`adopt_bytes`).
            let fresh = AWAITING_BYTES.with(|awaiting| {
                let mut awaiting = awaiting.borrow_mut();
                let fresh = !awaiting.contains_key(&id);
                awaiting.entry(id).or_default().extend(views);
                fresh
            });
            if fresh {
                BYTES_WANTED.with(|wanted| wanted.borrow_mut().push(id));
            }
            continue;
        }
        refill(id, image, hollow, views, cx);
    }
}

/// Decodes `image` again and puts the pixels back into its kept copy `hollow`, then notifies `views`.
fn refill(
    id: u64,
    image: std::sync::Arc<gpui::Image>,
    hollow: std::sync::Arc<RenderImage>,
    views: Vec<gpui::EntityId>,
    cx: &mut App,
) {
    {
        let started = REFILLING.with(|refilling| {
            let mut refilling = refilling.borrow_mut();
            let fresh = !refilling.contains_key(&hollow.id.0);
            refilling.entry(hollow.id.0).or_default().extend(views);
            fresh
        });
        if !started {
            return;
        }
        let renderer = cx.svg_renderer();
        let max_decode = hollow.max_decode();
        let decode = cx.background_executor().spawn({
            let image = image.clone();
            async move { image.to_image_data_max_side(renderer, max_decode) }
        });
        cx.spawn(async move |cx| {
            let decoded = decode.await;
            let views = REFILLING
                .with(|refilling| refilling.borrow_mut().remove(&hollow.id.0))
                .unwrap_or_default();
            let Ok(decoded) = decoded else {
                return;
            };
            let Some(decoded) = std::sync::Arc::into_inner(decoded) else {
                return;
            };
            let Some(full) = hollow.with_pixels_from(decoded) else {
                return;
            };
            let full = std::sync::Arc::new(full);
            cx.update(|cx| {
                let current = CACHE.with(|cache| {
                    let mut cache = cache.borrow_mut();
                    let entry = cache
                        .values_mut()
                        .find(|(key, (_, render))| *key == id && render.id == full.id);
                    match entry {
                        Some((_, (_, render))) => {
                            *render = full.clone();
                            true
                        }
                        None => false,
                    }
                });
                if current {
                    crate::latency::image_refilled(id);
                    count_refills(|refills| refills.done += 1);
                    REFILLED.with(|refilled| refilled.borrow_mut().insert(id, Instant::now()));
                    gpui::replace_decoded_image(&image, full, cx);
                    // A cached view keeps what it painted until it is notified.
                    for view in views {
                        cx.notify(view);
                    }
                    cx.refresh_windows();
                    start(cx);
                }
            });
        })
        .detach();
    }
}

thread_local! {
    /// The sweep timer runs.
    static ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Starts the timer that keeps the cache within its budget, unless it runs. It stops by itself once every picture
/// left is on screen (nothing can be dropped until a window paints again), so an idle window wakes nothing; the main
/// view arms it again on each render.
pub(crate) fn start(cx: &mut App) {
    // A window drew a picture without its pixels at a new size during the last frame: decode it now.
    refill_wanted(cx);
    if ARMED.replace(true) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(PERIOD).await;
            let more = cx.update(sweep);
            if !more {
                ARMED.set(false);
                break;
            }
        }
    })
    .detach();
}

/// Image ids painted in the latest frames of any window; their encoded bytes stay pinned while on screen.
pub(super) fn protected_ids() -> HashSet<u64> {
    CACHE.with(|cache| cache.borrow().protected_ids())
}

/// Image ids of every picture kept (on screen or not): the sprite atlas still holds their tiles.
pub(super) fn tracked_ids() -> HashSet<u64> {
    CACHE.with(|cache| cache.borrow().entries.keys().copied().collect())
}

/// Whether the picture with this image id is kept (its decoded copy, with or without pixels, and its atlas tiles).
pub(super) fn tracks(id: u64) -> bool {
    CACHE.with(|cache| cache.borrow().entries.contains_key(&id))
}

/// Image ids of the pictures kept without their pixels (only the sprite atlas holds them), whose encoded bytes are
/// still in memory.
pub(super) fn hollow_ids() -> HashSet<u64> {
    CACHE.with(|cache| {
        cache
            .borrow()
            .values()
            .filter(|(image, render)| !render.has_pixels() && !image.bytes().is_empty())
            .map(|(image, _)| image.id)
            .collect()
    })
}

/// A picture the atlas holds gives up its encoded bytes too: the cache keeps `thin`, the same image (its id and format)
/// without them. A size drawn later with no tile asks for the bytes again (`take_bytes_wanted`), and once they are
/// back (`adopt_bytes`) the picture is decoded again as any refill. Whether the picture was kept without pixels.
pub(super) fn thin(thin: &std::sync::Arc<gpui::Image>) -> bool {
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let Some(entry) = cache.entries.get_mut(&thin.id) else {
            return false;
        };
        let (image, render) = &mut entry.value;
        if render.has_pixels() {
            return false;
        }
        *image = thin.clone();
        true
    })
}

thread_local! {
    /// Pictures kept without their encoded bytes that a window drew at a size with no tile: by image id, the views to
    /// notify once the bytes are back and decoded.
    static AWAITING_BYTES: RefCell<HashMap<u64, HashSet<gpui::EntityId>>> = RefCell::new(HashMap::new());
    /// Image ids whose bytes the main view is to fetch again, in the order they were wanted.
    static BYTES_WANTED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// Whether a refill waits for encoded bytes the main view has not asked for yet.
pub(super) fn has_bytes_wanted() -> bool {
    BYTES_WANTED.with(|wanted| !wanted.borrow().is_empty())
}

/// The image ids whose encoded bytes a refill needs, since the last call.
pub(super) fn take_bytes_wanted() -> Vec<u64> {
    BYTES_WANTED.with(|wanted| std::mem::take(&mut *wanted.borrow_mut()))
}

fn take_awaiting_bytes(id: u64) -> Option<Vec<gpui::EntityId>> {
    BYTES_WANTED.with(|wanted| wanted.borrow_mut().retain(|&queued| queued != id));
    AWAITING_BYTES.with(|awaiting| {
        awaiting
            .borrow_mut()
            .remove(&id)
            .map(|views| views.into_iter().collect())
    })
}

fn wake_refill_views(views: Vec<gpui::EntityId>, cx: &mut App) {
    for view in views {
        cx.notify(view);
    }
    cx.refresh_windows();
}

/// Clears pending byte-refill tracking for `id` (after a download failure or backoff defer) so later draws can ask again.
pub(super) fn clear_awaiting_bytes(id: u64) {
    let _ = take_awaiting_bytes(id);
}

/// Clears pending byte-refill tracking for an old content-hash `id` when a refetched image arrived with a new id,
/// waking any views that were waiting on `id` so they redraw with the replacement image.
pub(super) fn forget_awaiting_bytes(id: u64, cx: &mut App) {
    if let Some(views) = take_awaiting_bytes(id) {
        wake_refill_views(views, cx);
    }
}

/// Drops any stale (e.g. failed empty-byte decode) entry in GPUI's asset cache for `image` when this cache no longer
/// tracks `image.id`.
pub(super) fn clear_untracked_asset(image: &std::sync::Arc<gpui::Image>, cx: &mut App) {
    let tracked = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, Instant::now());
        cache.entries.contains_key(&image.id)
    });
    if !tracked {
        image.clone().remove_asset(cx);
    }
}

/// The encoded bytes of a picture kept without them arrived again: the cache keeps them from now on, and a refill that
/// waited for them is decoded.
pub(super) fn adopt_bytes(full: &std::sync::Arc<gpui::Image>, cx: &mut App) {
    if full.bytes().is_empty() {
        return;
    }
    gpui::clear_failed_image_asset(full, cx);
    let adopted = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        ingest_painted(&mut cache, Instant::now());
        let (image, render) = &mut cache.entries.get_mut(&full.id)?.value;
        if image.bytes().is_empty() {
            *image = full.clone();
        }
        Some((full.id, image.clone(), render.clone()))
    });
    let Some((id, image, render)) = adopted else {
        if let Some(views) = take_awaiting_bytes(full.id) {
            full.clone().remove_asset(cx);
            wake_refill_views(views, cx);
        }
        return;
    };
    let Some(views) = take_awaiting_bytes(id) else {
        return;
    };
    if render.has_pixels() {
        wake_refill_views(views, cx);
    } else {
        refill(id, image, render, views, cx);
    }
}

/// Decoded image bytes currently tracked across all windows.
pub(super) fn used_bytes() -> usize {
    CACHE.with(|cache| cache.borrow().used)
}

/// The pictures that still hold their pixels and those pixels' bytes, for the memory report (the others are only in
/// the sprite atlas).
pub(super) fn pixels_size() -> crate::mem_size::Size {
    CACHE.with(|cache| {
        let cache = cache.borrow();
        let mut size = crate::mem_size::Size::default();
        for (_, render) in cache.values().filter(|(_, render)| render.has_pixels()) {
            size.add(1, render_bytes(render));
        }
        size
    })
}

/// The pictures kept and their decoded bytes, for the memory report.
pub(super) fn size() -> crate::mem_size::Size {
    CACHE.with(|cache| {
        let cache = cache.borrow();
        crate::mem_size::Size {
            items: cache.len(),
            bytes: cache.used(),
        }
    })
}

/// The pictures kept and their decoded bytes, for the perf harness.
#[cfg(feature = "capture")]
pub(super) fn perf_size() -> (crate::perf::Size, usize) {
    CACHE.with(|cache| {
        let cache = cache.borrow();
        (
            crate::perf::Size {
                items: cache.len(),
                bytes: cache.used(),
            },
            cache.evicted(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker() -> (Tracker<u64>, Instant) {
        (Tracker::new(100, Duration::from_secs(60)), Instant::now())
    }

    fn at(base: Instant, seconds: u64) -> Instant {
        base + Duration::from_secs(seconds)
    }

    /// Released pictures go at once, before their idle time, unless a window still shows them.
    #[test]
    fn released_pictures_go_unless_on_screen() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 10), (2, 2, 10)], at(base, 0));
        cache.painted(1, [(2, 2, 10)], at(base, 1));
        let dropped = cache.release(&HashSet::from([1, 2]));
        assert_eq!(dropped, vec![1], "picture 2 is on screen");
        assert_eq!(cache.used(), 10);
    }

    /// A release of what is not drawn keeps the latest frame's pictures however recent the others are; a release of
    /// everything takes those too but keeps them counted on screen.
    #[test]
    fn releases_take_what_is_not_drawn_or_everything() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 10), (2, 2, 10)], at(base, 0));
        cache.painted(1, [(2, 2, 10)], at(base, 1));
        let mut dropped = cache.evict_idle(at(base, 1), Duration::ZERO);
        dropped.sort_unstable();
        assert_eq!(dropped, vec![1]);
        cache.painted(1, [(2, 2, 10), (3, 3, 10)], at(base, 2));
        let mut all = cache.take_all();
        all.sort_unstable();
        assert_eq!(all, vec![2, 3]);
        assert_eq!(cache.used(), 0);
        assert_eq!(cache.protected_ids(), HashSet::from([2, 3]));
    }

    /// The sweep timer stops once every picture left is on screen: nothing can go until a window paints again.
    #[test]
    fn only_pictures_off_screen_keep_the_sweep_running() {
        let (mut cache, base) = tracker();
        assert!(!cache.has_unprotected());
        cache.painted(1, [(1, 1, 10), (2, 2, 10)], at(base, 0));
        assert!(!cache.has_unprotected(), "both are on screen");
        cache.painted(1, [(2, 2, 10)], at(base, 1));
        assert!(
            cache.has_unprotected(),
            "picture 1 left the screen and waits to be dropped"
        );
        cache.evict(at(base, 120));
        assert!(!cache.has_unprotected());
    }

    #[test]
    fn stays_under_the_budget_by_dropping_the_longest_unpainted() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 60)], at(base, 0));
        cache.painted(1, [(2, 2, 60)], at(base, 1));
        // Window 1 now shows only picture 2, so 1 is the one to go.
        let dropped = cache.evict(at(base, 2));
        assert_eq!(dropped, vec![1]);
        assert!(cache.used() <= 100);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn never_drops_what_a_window_just_painted() {
        let (mut cache, base) = tracker();
        // Three pictures of 60 bytes on one screen: 180 bytes against a budget of 100.
        cache.painted(1, [(1, 1, 60), (2, 2, 60), (3, 3, 60)], at(base, 0));
        assert!(cache.evict(at(base, 1)).is_empty());
        assert_eq!(cache.used(), 180);
        // Not even after a long time: the window has not painted again, so its frame is still what is on screen.
        assert!(cache.evict(at(base, 600)).is_empty());
    }

    #[test]
    fn a_window_that_stays_still_keeps_its_pictures_while_another_paints() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 60)], at(base, 0));
        cache.painted(2, [(2, 2, 60)], at(base, 100));
        cache.painted(2, [(3, 3, 60)], at(base, 101));
        let dropped = cache.evict(at(base, 102));
        assert_eq!(dropped, vec![2]);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn drops_in_least_recently_painted_order() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 40)], at(base, 0));
        cache.painted(1, [(2, 2, 40)], at(base, 1));
        cache.painted(1, [(3, 3, 40)], at(base, 2));
        cache.painted(1, [(4, 4, 40)], at(base, 3));
        // 160 bytes, budget 100, window 1 shows only 4: 1 and 2 go first, then it fits.
        assert_eq!(cache.evict(at(base, 4)), vec![1, 2]);
        assert_eq!(cache.used(), 80);
    }

    #[test]
    fn painting_again_makes_a_picture_recent() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 60)], at(base, 0));
        cache.painted(1, [(2, 2, 60)], at(base, 1));
        cache.painted(1, [(1, 1, 60)], at(base, 2));
        cache.painted(1, [(3, 3, 10)], at(base, 3));
        // 130 bytes: 2 is the longest unpainted, and dropping it is enough.
        assert_eq!(cache.evict(at(base, 4)), vec![2]);
    }

    #[test]
    fn an_idle_picture_goes_even_under_the_budget() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 10)], at(base, 0));
        cache.painted(1, [(2, 2, 10)], at(base, 30));
        assert!(cache.evict(at(base, 31)).is_empty());
        assert_eq!(cache.evict(at(base, 61)), vec![1]);
        assert_eq!(cache.used(), 10);
    }

    #[test]
    fn a_picture_painted_after_its_drop_is_tracked_again() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 60)], at(base, 0));
        cache.painted(1, [(2, 2, 60)], at(base, 1));
        assert_eq!(cache.evict(at(base, 2)), vec![1]);
        // Picture 1 comes back on screen (decoded again, so a new value): it is known and sized again.
        cache.painted(1, [(1, 11, 60)], at(base, 3));
        assert_eq!(cache.used(), 120);
        assert_eq!(cache.evicted(), 1);
        assert_eq!(cache.evict(at(base, 4)), vec![2]);
    }

    #[test]
    fn the_budget_is_never_exceeded_by_pictures_off_screen() {
        let (mut cache, base) = tracker();
        for step in 0..50u64 {
            cache.painted(1, [(step, step, 30)], at(base, step));
            cache.evict(at(base, step));
            // Everything but the picture on screen fits in the budget.
            assert!(cache.used() <= 100 || cache.len() == 1);
        }
    }

    #[test]
    fn partial_paint_keeps_reused_region_pictures_protected_and_fresh() {
        let (mut cache, base) = tracker();
        // Full paint draws images 1 (messages) and 2 (sidebar), 60 bytes each (over 100 budget).
        cache.painted(1, [(1, 1, 60), (2, 2, 60)], at(base, 0));
        // Partial paint redraws only sidebar (image 2) while messages (image 1) is reused.
        cache.painted_merged(1, [(2, 2, 60)], at(base, 30));
        assert!(cache.evict(at(base, 120)).is_empty());
        assert_eq!(cache.len(), 2);
        // Full paint after switching channels sees only image 3; now 1 and 2 can be evicted.
        cache.painted(1, [(3, 3, 60)], at(base, 121));
        let mut dropped = cache.evict(at(base, 122));
        dropped.sort();
        assert_eq!(dropped, vec![1, 2]);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn partial_merge_over_high_watermark_schedules_throttled_reconcile() {
        let (mut cache, base) = tracker();
        // Budget 100 -> high watermark is 150.
        cache.painted(1, [(1, 1, 80)], at(base, 0));
        cache.painted_merged(1, [(2, 2, 80)], at(base, 1));
        assert_eq!(cache.used(), 160);
        assert!(cache.needs_reconcile(at(base, 2), false));
        assert!(
            !cache.needs_reconcile(at(base, 10), false),
            "cooldown within 30s"
        );
        assert!(
            cache.needs_reconcile(at(base, 33), false),
            "cooldown elapsed"
        );
        // Full paint resets partial merge counter.
        cache.painted(1, [(1, 1, 80), (2, 2, 80)], at(base, 34));
        assert!(!cache.needs_reconcile(at(base, 70), false));
    }

    #[test]
    fn in_the_background_pictures_off_screen_go_sooner() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 10)], at(base, 0));
        cache.painted(1, [(2, 2, 10)], at(base, 1));
        // Under the budget and short of the idle time of 20s, but not painted for the background's 10s.
        assert!(
            cache
                .evict_idle(at(base, 5), BACKGROUND_IDLE_AFTER)
                .is_empty()
        );
        assert_eq!(
            cache.evict_idle(at(base, 11), BACKGROUND_IDLE_AFTER),
            vec![1]
        );
        // What is on screen stays, however long ago it was painted.
        assert!(
            cache
                .evict_idle(at(base, 600), BACKGROUND_IDLE_AFTER)
                .is_empty()
        );
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn in_the_background_a_left_view_counted_on_screen_asks_for_a_reconcile() {
        let (mut cache, base) = tracker();
        // A full paint of a page, then partial paints of another page: the first page's picture still counts as on
        // screen. Under the budget, so only the background asks to look again, once it was not painted for 10s.
        cache.painted(1, [(1, 1, 10)], at(base, 0));
        cache.painted_merged(1, [(2, 2, 10)], at(base, 1));
        assert!(!cache.needs_reconcile(at(base, 15), false));
        assert!(!cache.needs_reconcile(at(base, 5), true));
        assert!(cache.needs_reconcile(at(base, 15), true));
    }

    fn picture(frames: usize) -> PaintedImage {
        let image =
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, Vec::new()));
        let frames: Vec<image::Frame> = (0..frames)
            .map(|_| image::Frame::new(image::RgbaImage::new(4, 4)))
            .collect();
        (image, std::sync::Arc::new(RenderImage::new(frames)))
    }

    #[test]
    fn a_still_picture_drawn_gives_its_pixels_up_once_and_keeps_its_id() {
        let mut cache: Tracker<PaintedImage> = Tracker::new(BUDGET, IDLE_AFTER);
        let now = Instant::now();
        let still = picture(1);
        let animation = picture(2);
        let still_id = still.1.id;
        cache.painted(
            1,
            [(1, still.clone(), 64), (2, animation.clone(), 128)],
            now,
        );
        let released = release_pixels(&mut cache, now);
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].1.id, still_id);
        assert!(!released[0].1.has_pixels());
        assert_eq!(released[0].1.size(0), still.1.size(0));
        // The animation keeps its frames; nothing goes twice.
        assert!(
            cache
                .values()
                .any(|(_, render)| render.frame_count() == 2 && render.has_pixels())
        );
        assert!(release_pixels(&mut cache, now).is_empty());
    }

    #[test]
    fn a_picture_that_just_got_its_pixels_back_keeps_them_for_a_while() {
        let mut cache: Tracker<PaintedImage> = Tracker::new(BUDGET, IDLE_AFTER);
        let now = Instant::now();
        let still = picture(1);
        let key = still.0.id;
        cache.painted(1, [(key, still, 64)], now);
        REFILLED.with(|refilled| refilled.borrow_mut().insert(key, now));
        assert!(release_pixels(&mut cache, now + Duration::from_secs(1)).is_empty());
        assert_eq!(release_pixels(&mut cache, now + KEEP_REFILLED).len(), 1);
    }

    #[test]
    fn closing_a_window_unpins_its_pictures_only() {
        let (mut cache, base) = tracker();
        cache.painted(1, [(1, 1, 10), (2, 2, 10)], at(base, 0));
        cache.painted(2, [(2, 2, 10), (3, 3, 10)], at(base, 1));
        assert!(!cache.has_unprotected());
        assert!(cache.window_closed(2));
        assert!(!cache.window_closed(2));
        assert_eq!(cache.protected_ids(), HashSet::from([1, 2]));
        assert!(cache.has_unprotected());
        assert_eq!(cache.evict_idle(at(base, 1), Duration::ZERO), vec![3]);
    }

    #[test]
    fn stale_painted_entry_never_overwrites_full_bytes_or_refilled_pixels() {
        let full_image =
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![1, 2, 3]));
        let thin_image = std::sync::Arc::new(gpui::Image {
            format: gpui::ImageFormat::Png,
            bytes: Vec::new(),
            id: full_image.id,
        });
        let full_render = std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(4, 4),
        )]));
        let hollow_render = std::sync::Arc::new(full_render.without_pixels());
        let mut cache: Tracker<PaintedImage> = Tracker::new(BUDGET, IDLE_AFTER);
        let now = Instant::now();
        cache.painted_with(
            1,
            [(full_image.id, (full_image.clone(), full_render.clone()), 64)],
            now,
            merge_painted_image,
        );
        // Older frame from PAINTED_IMAGES carries thin image bytes and hollow render for the same render id.
        cache.painted_with(
            1,
            [(full_image.id, (thin_image, hollow_render), 64)],
            now + Duration::from_secs(1),
            merge_painted_image,
        );
        let (kept_image, kept_render) = cache.entries.get(&full_image.id).expect("kept").value.clone();
        assert_eq!(kept_image.bytes(), &[1, 2, 3]);
        assert!(kept_render.has_pixels());
        assert_eq!(kept_render.id, full_render.id);
    }

    #[test]
    fn clear_awaiting_bytes_removes_pending_and_queued_entries() {
        let id = 0xfeed_face_u64;
        AWAITING_BYTES.with(|awaiting| {
            awaiting.borrow_mut().insert(id, HashSet::new());
        });
        BYTES_WANTED.with(|wanted| {
            wanted.borrow_mut().push(id);
        });
        assert!(has_bytes_wanted());
        clear_awaiting_bytes(id);
        assert!(AWAITING_BYTES.with(|awaiting| !awaiting.borrow().contains_key(&id)));
        assert!(BYTES_WANTED.with(|wanted| !wanted.borrow().contains(&id)));
    }

    #[test]
    fn default_budget_and_idle_thresholds_match_focused_and_background_targets() {
        assert_eq!(BUDGET, 10 * 1024 * 1024);
        assert_eq!(IDLE_AFTER, Duration::from_secs(20));
        assert_eq!(BACKGROUND_IDLE_AFTER, Duration::from_secs(10));
    }
}
