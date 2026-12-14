//! Pictures that failed to download are asked for again.
//!
//! The official client's loader (module 776231 `yt`) retries a failed picture with the backoff of module 158390
//! (500 ms first, at most ten times that, a random share of twice the current wait added each time) while it has
//! failed fewer than five times, waiting for the network first; after that it reports the failure and forgets the
//! picture, so the next element that shows it asks again. An `<img>` that failed is asked for again by the next
//! mount as well. This module keeps the same promises for pictures decoded from bytes:
//!
//! - a transient failure (no connection, a timeout, a 5xx, a 408 or 429, a body cut short) is retried with that
//!   backoff, five times;
//! - after that the picture rests: the next time something draws it (`Images::get` misses it) or asks for it
//!   (`Root::request_image`) it goes out again, once `REST_MS` has passed, so a view that is shown again recovers
//!   and a caller that asks every frame cannot turn it into a loop;
//! - a definite answer (another 4xx, as a 404 or a 403) is not retried by itself, and a new demand sends it again
//!   only after `REST_PERMANENT_MS`;
//! - when the network comes back (the gateway connected again, or a picture arrived after failures) every picture
//!   resting after transient failures may go out at the next demand, and so may one refused (a 4xx but 404 and 410)
//!   while the network was failing: the official loader retries any error alike, and a refusal in a bad spell may
//!   come from a portal, a middlebox or the other origin.
//!
//! Nothing here blocks: the bookkeeping is a few hash lookups, and the clock is an argument so it can be tested.

use gpui::Image;
use std::borrow::Borrow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

/// Module 158390's `min` as module 776231 constructs it: the first wait.
pub(super) const BACKOFF_MIN_MS: u64 = 500;
/// Module 158390's default `max`: ten times `min`.
pub(super) const BACKOFF_MAX_MS: u64 = 10 * BACKOFF_MIN_MS;
/// Module 776231 `yt`: retried while `backoff.fails < 5`.
pub(super) const MAX_RETRIES: u32 = 5;
/// How long a picture that gave up after transient failures rests before a new demand sends it again.
pub(super) const REST_MS: u64 = 10_000;
/// How long a picture the server refused (a 404) rests before a new demand sends it again.
pub(super) const REST_PERMANENT_MS: u64 = 300_000;
/// Most encoded bytes kept for pictures not currently on screen.
pub(super) const ENCODED_BUDGET: usize = 6 * 1024 * 1024;
/// Soft target below which idle-age eviction pauses during normal periodic trims.
pub(super) const ENCODED_SOFT_BUDGET: usize = 3 * 1024 * 1024;
/// Off-screen encoded pictures untouched for this long are evicted even under `ENCODED_BUDGET`.
pub(super) const ENCODED_IDLE_MS: u64 = 20_000;
/// Recently drawn or newly arrived pictures are kept across eviction ticks for at least this long.
pub(super) const ENCODED_RECENT_MS: u64 = 10_000;
/// Minimum elapsed time before `Images::get` rewrites a key's touch timestamp.
const TOUCH_GRANULARITY_MS: u64 = 1_000;

/// Why a download failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The network, the server's state or a body cut short: worth asking again.
    Transient,
    /// The server answered that the picture is not there (404, 410).
    Permanent,
    /// The request was refused (another 4xx but 408 and 429). It rests as long as `Permanent`, unless it was answered
    /// while the network was failing, when it may have come from a captive portal, a middlebox or the other origin.
    Refused,
}

impl Failure {
    /// The class of an HTTP status (0 for a transport error or a body that does not decode).
    pub(crate) fn of_status(status: u16) -> Self {
        match status {
            408 | 429 => Self::Transient,
            404 | 410 => Self::Permanent,
            400..=499 => Self::Refused,
            _ => Self::Transient,
        }
    }
}

#[derive(Debug, PartialEq)]
enum State {
    /// A request is out.
    InFlight,
    /// A retry is scheduled and has not fired yet.
    Waiting,
    /// Nothing is scheduled; a demand after the rest sends it again. `at` is when it started resting.
    Resting { at: u64, permanent: bool },
}

#[derive(Debug)]
struct Entry {
    url: String,
    /// Failures since the last success or fresh demand (module 158390 `fails`).
    failures: u32,
    /// Module 158390 `_current`.
    current_ms: u64,
    state: State,
    /// It rests after `Failure::Refused`.
    refused: bool,
}

/// What a failure asks for: send the request again after `after_ms`.
#[derive(Debug, PartialEq)]
pub(super) struct Retry {
    pub after_ms: u64,
}

/// The answer to a new demand for a picture that was asked for before.
#[derive(Debug, PartialEq)]
pub(super) enum Demand {
    /// Send this url now; the entry is in flight again.
    Send(String),
    /// It rests until this time (ms on `now_ms`'s clock).
    Later(u64),
    /// In flight or a retry is scheduled: nothing to do.
    Busy,
}

/// The retry state of every picture asked for through `Root::request_image`.
#[derive(Default)]
pub(super) struct Retries {
    entries: HashMap<String, Entry>,
    /// The keys in `State::Resting`, for the draw-side check in `Images::get`.
    resting: HashSet<String>,
    /// The network came back at this time: transient rests started before it are over.
    online_since: u64,
    /// A transient failure happened since the last picture arrived.
    failing: bool,
    /// When the first transient failure since the network last worked happened: a refusal answered after it rests,
    /// once the network works again, like a transient failure.
    spell_since: Option<u64>,
}

impl Retries {
    /// The first request for `key` went out.
    pub(super) fn sent(&mut self, key: &str, url: &str) {
        self.resting.remove(key);
        self.entries.insert(
            key.to_owned(),
            Entry {
                url: url.to_owned(),
                failures: 0,
                current_ms: BACKOFF_MIN_MS,
                state: State::InFlight,
                refused: false,
            },
        );
    }

    /// A new demand for `key` at `now_ms` (`url`, when the caller has one, replaces the remembered one).
    pub(super) fn demand(&mut self, key: &str, url: Option<&str>, now_ms: u64) -> Demand {
        let online_since = self.online_since;
        let Some(entry) = self.entries.get_mut(key) else {
            return Demand::Busy;
        };
        let State::Resting { at, permanent } = entry.state else {
            return Demand::Busy;
        };
        // Another address for the same picture (a signed attachment link refreshed, a message fetched again) is a new
        // request, not a retry of the one that failed: it goes at once, as a new `src` loads at once in an `<img>`.
        // A backward clock jump (`now_ms < at`) also ends the rest instead of wedging behind a stale future timestamp.
        let moved = url.is_some_and(|url| url != entry.url);
        let clock_rewound = now_ms < at;
        let due = if moved || clock_rewound {
            now_ms
        } else if permanent {
            at.saturating_add(REST_PERMANENT_MS)
        } else if online_since > at {
            // The network came back after it gave up: no need to wait out the rest.
            now_ms.min(at.saturating_add(REST_MS))
        } else {
            at.saturating_add(REST_MS)
        };
        if now_ms < due {
            return Demand::Later(due);
        }
        if let Some(url) = url {
            url.clone_into(&mut entry.url);
        }
        entry.failures = 0;
        entry.current_ms = BACKOFF_MIN_MS;
        entry.state = State::InFlight;
        self.resting.remove(key);
        Demand::Send(entry.url.clone())
    }

    /// The download of `key` failed at `now_ms`. `Some` schedules a retry after the backoff (`jitter` in 0..1 is
    /// module 158390's `Math.random()`); `None` when the key is unknown, was already handled, or now rests.
    pub(super) fn failed(
        &mut self,
        key: &str,
        failure: Failure,
        now_ms: u64,
        jitter: f64,
    ) -> Option<Retry> {
        let entry = self.entries.get_mut(key)?;
        if entry.state != State::InFlight {
            // A second failure report for the same attempt.
            return None;
        }
        if failure == Failure::Transient {
            self.failing = true;
            self.spell_since.get_or_insert(now_ms);
        }
        if failure != Failure::Transient || entry.failures >= MAX_RETRIES {
            entry.state = State::Resting {
                at: now_ms,
                permanent: failure != Failure::Transient,
            };
            entry.refused = failure == Failure::Refused;
            self.resting.insert(key.to_owned());
            return None;
        }
        // Module 158390 `fail`: `n = 2 * current * random`, `current = min(current + n, max)`.
        entry.failures += 1;
        let grow = (2. * entry.current_ms as f64 * jitter.clamp(0., 1.)) as u64;
        entry.current_ms = (entry.current_ms + grow).min(BACKOFF_MAX_MS);
        entry.state = State::Waiting;
        Some(Retry {
            after_ms: entry.current_ms,
        })
    }

    /// The scheduled retry of `key` is due: the url to request again, with the entry back in flight. `None` when the
    /// picture arrived or was dropped meanwhile.
    pub(super) fn resend(&mut self, key: &str) -> Option<String> {
        let entry = self.entries.get_mut(key)?;
        if entry.state != State::Waiting {
            return None;
        }
        entry.state = State::InFlight;
        Some(entry.url.clone())
    }

    /// The picture arrived: nothing more to keep. True when pictures were failing before it, which says the network
    /// works again (the caller then lets the resting ones go out at their next demand).
    pub(super) fn arrived(&mut self, key: &str) -> bool {
        self.resting.remove(key);
        self.entries.remove(key);
        std::mem::take(&mut self.failing)
    }

    /// Drops any tracked retry or resting state for `key` without resetting `failing`.
    pub(super) fn forget(&mut self, key: &str) {
        self.resting.remove(key);
        self.entries.remove(key);
    }

    /// The network is back at `now_ms` (the gateway connected, or a picture arrived after failures): the keys resting
    /// after transient failures, which their next demand now sends at once.
    pub(super) fn online(&mut self, now_ms: u64) -> Vec<String> {
        self.online_since = now_ms.max(1);
        let spell_since = self.spell_since.take();
        let mut keys = Vec::new();
        for (key, entry) in &mut self.entries {
            if let State::Resting { at, permanent } = &mut entry.state {
                // A refusal answered while the network was failing is not taken as the server's last word.
                if *permanent && entry.refused && spell_since.is_some_and(|since| *at >= since) {
                    *permanent = false;
                }
                if !*permanent {
                    keys.push(key.clone());
                }
            }
        }
        keys
    }

    /// Whether `key` has an active in-flight, waiting, or resting retry record.
    pub(super) fn is_tracked(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Whether `key` rests after failing (so a draw that misses it is a demand).
    pub(super) fn is_resting<Q>(&self, key: &Q) -> bool
    where
        String: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        !self.resting.is_empty() && self.resting.contains(key)
    }

    /// Failures recorded for `key` (0 when unknown): the harness's state line, the full profile's activity cards
    /// (UnknownGameIcon, module 263577), and the "Image failed to load." state of an attachment (module 251843).
    pub(super) fn failures(&self, key: &str) -> u32 {
        self.entries.get(key).map_or(0, |entry| entry.failures)
    }

    /// The keys with retry state that start with `prefix`, for the harness's state line.
    #[cfg(feature = "capture")]
    pub(super) fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .entries
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect();
        keys.sort_unstable();
        keys
    }

    /// A short word for the state of `key`, for the harness's state line.
    #[cfg(feature = "capture")]
    pub(super) fn state_word(&self, key: &str) -> &'static str {
        match self.entries.get(key).map(|entry| &entry.state) {
            None => "none",
            Some(State::InFlight) => "in-flight",
            Some(State::Waiting) => "waiting",
            Some(State::Resting {
                permanent: true, ..
            }) => "resting-404",
            Some(State::Resting { .. }) => "resting",
        }
    }
}

/// Pinned UI chrome icons (server rail icons, badges, rail shortcuts) are never evicted under memory pressure.
fn is_pinned_chrome_key(key: &str) -> bool {
    key.starts_with("guild:")
        || key.starts_with("badge:")
        || key.starts_with("badge-art:")
        || key.starts_with("rail-image:")
}

/// Persistent static user avatars should outlive bulk chat/GIF/shop media and never be evicted purely for idle age.
fn is_persistent_chrome_key(key: &str) -> bool {
    key.starts_with("avatar:") || key.starts_with("userpfp:")
}

thread_local! {
    static DRAW_MISSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times a view drew a picture that had been here (evicted or kept without bytes) and found none:
/// each is a frame that showed its placeholder.
pub(super) fn draw_misses() -> u64 {
    DRAW_MISSES.with(std::cell::Cell::get)
}

/// The downloaded pictures by key, with their retry state, LRU touch timestamps, and re-fetch URLs.
/// `get` refreshes a picture's recency and notes a draw that misses a resting or evicted picture, so
/// `Root::image_demands` asks for it again without every draw site tracking its own URL.
#[derive(Default)]
pub(super) struct Images {
    map: HashMap<String, Arc<Image>>,
    pub(super) retries: Retries,
    misses: RefCell<Vec<String>>,
    wants: RefCell<Vec<(String, String)>>,
    touched: RefCell<HashMap<String, u64>>,
    urls: HashMap<String, String>,
    evicted: HashSet<String>,
    wake: Wake,
    /// Pictures kept without their encoded bytes (`thin_drawn`) that a view drew after the decoded cache let them go:
    /// they are fetched again like an evicted picture.
    lost: RefCell<Vec<String>>,
    /// The keys `thin_drawn` left without their bytes.
    thinned: HashSet<String>,
    /// Image ids of pictures the timer let go (evicted, idle cells, lost thin ones), for [`Self::take_gone_ids`].
    gone: Vec<u64>,
    /// Untracked image ids still in `map` whose unpainted decoded asset was already cleared until next access.
    forgotten_unpainted: RefCell<HashSet<u64>>,
    /// High-water length of `map` since the last shrink: `hashbrown::HashMap::capacity` subtracts deleted
    /// tombstones, so comparing `peak_map_len` against `map.len()` reliably detects oversized bucket tables.
    peak_map_len: usize,
}

impl Images {
    /// Records the URL for `key` so it can be loaded again from disk cache or CDN if its encoded bytes are evicted.
    pub(super) fn remember_url(&mut self, key: &str, url: &str) {
        self.evicted.remove(key);
        match self.urls.get_mut(key) {
            Some(existing) if existing == url => {}
            Some(existing) => url.clone_into(existing),
            None => {
                self.urls.insert(key.to_owned(), url.to_owned());
            }
        }
    }

    pub(super) fn remembered_url(&self, key: &str) -> Option<&str> {
        self.urls.get(key).map(String::as_str)
    }

    /// Drops cached bytes, remembered URL, and retry state for `key` so an updated asset fetches immediately.
    pub(super) fn invalidate(&mut self, key: &str) {
        self.map.remove(key);
        self.thinned.remove(key);
        self.urls.remove(key);
        self.evicted.remove(key);
        self.touched.borrow_mut().remove(key);
        self.retries.forget(key);
    }

    /// Inserts a picture and stamps its recency.
    pub(super) fn insert(&mut self, key: String, image: Arc<Image>) -> Option<Arc<Image>> {
        self.insert_at(key, image, now_ms())
    }

    pub(super) fn insert_at(
        &mut self,
        key: String,
        image: Arc<Image>,
        at_ms: u64,
    ) -> Option<Arc<Image>> {
        self.evicted.remove(&key);
        self.thinned.remove(&key);
        self.forgotten_unpainted.borrow_mut().remove(&image.id);
        self.touched.borrow_mut().insert(key.clone(), at_ms);
        let prev = self.map.insert(key, image);
        self.peak_map_len = self.peak_map_len.max(self.map.len());
        prev
    }

    pub(super) fn touch_at(&self, key: &str, at_ms: u64) {
        let mut touched = self.touched.borrow_mut();
        match touched.get_mut(key) {
            Some(last) => {
                if at_ms < *last || at_ms - *last >= TOUCH_GRANULARITY_MS {
                    *last = at_ms;
                }
            }
            None => {
                touched.insert(key.to_owned(), at_ms);
            }
        }
    }

    /// Returns the currently held `Arc<Image>` if its encoded bytes are identical to `bytes`,
    /// preserving the GPU texture / GPUI `image.id` without re-decoding or flickering on refresh.
    pub(super) fn existing_if_identical(&self, key: &str, bytes: &[u8]) -> Option<Arc<Image>> {
        let existing = self.map.get(key)?;
        if existing.bytes() != bytes {
            return None;
        }
        self.touch_at(key, now_ms());
        Some(Arc::clone(existing))
    }

    /// The picture of `key`, when it arrived. A miss of a resting or evicted picture is remembered for demand flush.
    pub(super) fn get<Q>(&self, key: &Q) -> Option<&Arc<Image>>
    where
        String: Borrow<Q>,
        Q: Hash + Eq + ?Sized + AsRef<str>,
    {
        self.get_at(key, now_ms())
    }

    pub(super) fn get_at<Q>(&self, key: &Q, at_ms: u64) -> Option<&Arc<Image>>
    where
        String: Borrow<Q>,
        Q: Hash + Eq + ?Sized + AsRef<str>,
    {
        let found = self.map.get(key);
        if let Some(image) = found {
            // Without its bytes the picture only draws while the decoded cache keeps it (its atlas tiles).
            if image.bytes().is_empty()
                && self.thinned.contains(key)
                && !super::image_cache::tracks(image.id)
            {
                self.lost.borrow_mut().push(key.as_ref().to_owned());
                self.misses.borrow_mut().push(key.as_ref().to_owned());
                DRAW_MISSES.with(|count| count.set(count.get() + 1));
                return None;
            }
            self.touch_at(key.as_ref(), at_ms);
            if crate::latency::enabled() {
                note_latency(key.as_ref(), Some(image.id));
            }
            let mut forgotten = self.forgotten_unpainted.borrow_mut();
            if !forgotten.is_empty() {
                forgotten.remove(&image.id);
            }
        } else if self.evicted.contains(key) {
            self.misses.borrow_mut().push(key.as_ref().to_owned());
            DRAW_MISSES.with(|count| count.set(count.get() + 1));
        } else if self.retries.is_resting(key) {
            // A picture that failed to load and waits for its next try: not one that was shown and went away.
            self.misses.borrow_mut().push(key.as_ref().to_owned());
        }
        if found.is_none() && crate::latency::enabled() {
            crate::latency::image_wanted(key.as_ref());
            note_latency(key.as_ref(), None);
        }
        found
    }

    /// Lets the encoded bytes of drawn pictures go once the sprite atlas holds them (`hollow`, by image id): each
    /// `key` that `allowed` names keeps the same image (id and format) without its bytes, provided every key holding
    /// that same `image.id` has a remembered URL and satisfies `allowed` (so a shared non-thinnable key never loses
    /// its bytes in the decoded cache). Returns one thin image per thinned id, for the decoded cache to hold.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn thin_drawn(
        &mut self,
        hollow: &HashSet<u64>,
        allowed: impl Fn(&str, &str) -> bool,
    ) -> Vec<Arc<Image>> {
        self.thin_drawn_if(hollow, |key, url, _, _| allowed(key, url))
    }

    /// Like [`Self::thin_drawn`], passing `(key, url, image_id, encoded_byte_len)` to `allowed` so callers can
    /// apply size or active-surface rules (for instance thinning large on-screen static disk-backed stills while
    /// keeping small on-screen images warm).
    pub(super) fn thin_drawn_if(
        &mut self,
        hollow: &HashSet<u64>,
        allowed: impl Fn(&str, &str, u64, usize) -> bool,
    ) -> Vec<Arc<Image>> {
        let mut blocked: HashSet<u64> = HashSet::new();
        for (key, image) in &self.map {
            if !hollow.contains(&image.id) || blocked.contains(&image.id) {
                continue;
            }
            let bytes = image.bytes();
            let ok = image.format != gpui::ImageFormat::Gif
                && !super::gif_tiles::animated(bytes)
                && self
                    .urls
                    .get(key)
                    .is_some_and(|url| allowed(key, url, image.id, bytes.len()));
            if !ok {
                blocked.insert(image.id);
            }
        }
        let mut shared: HashMap<u64, Arc<Image>> = HashMap::new();
        let mut thinned = Vec::new();
        for (key, image) in &mut self.map {
            if image.bytes().is_empty()
                || !hollow.contains(&image.id)
                || blocked.contains(&image.id)
            {
                continue;
            }
            let id = image.id;
            let thin = shared
                .entry(id)
                .or_insert_with(|| {
                    let thin = Arc::new(Image {
                        format: image.format,
                        bytes: Vec::new(),
                        id,
                    });
                    thinned.push(thin.clone());
                    thin
                })
                .clone();
            *image = thin;
            self.thinned.insert(key.clone());
        }
        thinned
    }

    /// Whether `key` holds non-empty encoded bytes (false when absent or thinned by [`Self::thin_drawn`]).
    pub(super) fn has_bytes(&self, key: &str) -> bool {
        self.map
            .get(key)
            .is_some_and(|image| !image.bytes().is_empty())
    }

    /// The image id of `key` when it is currently held without its encoded bytes (thinned).
    pub(super) fn peek_thin_id(&self, key: &str) -> Option<u64> {
        let image = self.map.get(key)?;
        (image.bytes().is_empty() && self.thinned.contains(key)).then_some(image.id)
    }

    /// The keys holding the picture with this image id, with their addresses: where its bytes are fetched again from.
    pub(super) fn keys_of(&self, id: u64) -> Vec<(String, String)> {
        self.map
            .iter()
            .filter(|(_, image)| image.id == id)
            .filter_map(|(key, _)| Some((key.clone(), self.urls.get(key)?.clone())))
            .collect()
    }

    /// Thin pictures a view missed since the last call leave the map as evicted ones, so the miss fetches them.
    pub(super) fn forget_lost(&mut self) {
        let lost = std::mem::take(&mut *self.lost.borrow_mut());
        for key in lost {
            let gone = self.map.get(&key).is_some_and(|image| {
                image.bytes().is_empty() && !super::image_cache::tracks(image.id)
            });
            if gone && self.thinned.remove(&key) {
                if let Some(image) = self.map.remove(&key) {
                    self.gone.push(image.id);
                }
                self.touched.borrow_mut().remove(&key);
                if self.urls.contains_key(&key) {
                    self.evicted.insert(key);
                }
            }
        }
    }

    /// Queues an on-demand request for a missing picture from a `&self` draw path.
    pub(super) fn want(&self, key: String, url: String) {
        if !self.map.contains_key(&key) {
            self.wants.borrow_mut().push((key, url));
        }
    }

    /// Whether any resting/evicted misses or draw-side wants are waiting to be flushed.
    pub(super) fn has_pending_demands(&self) -> bool {
        !self.misses.borrow().is_empty() || !self.wants.borrow().is_empty()
    }

    /// The on-demand requests queued by draw paths since the last flush.
    pub(super) fn take_wants(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.wants.borrow_mut())
    }

    /// If `key` was evicted from memory, clears its evicted mark and returns its remembered URL.
    /// The keys whose remembered address passes `test`.
    pub(super) fn keys_with_url(&self, test: impl Fn(&str) -> bool) -> Vec<String> {
        self.urls
            .iter()
            .filter(|(_, url)| test(url))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Returns atlas-tracked image ids that are not `protected` and whose `(key, url)` satisfies `predicate`.
    pub(super) fn tracked_ids_matching(
        &self,
        tracked: &HashSet<u64>,
        protected: &HashSet<u64>,
        predicate: impl Fn(&str, &str) -> bool,
    ) -> HashSet<u64> {
        self.map
            .iter()
            .filter_map(|(key, image)| {
                let id = image.id;
                if protected.contains(&id)
                    || !tracked.contains(&id)
                    || is_pinned_chrome_key(key)
                    || is_persistent_chrome_key(key)
                {
                    return None;
                }
                let url = self.urls.get(key)?;
                predicate(key, url).then_some(id)
            })
            .collect()
    }

    pub(super) fn take_evicted_url(&mut self, key: &str) -> Option<String> {
        self.evicted
            .remove(key)
            .then(|| self.urls.get(key).cloned())
            .flatten()
    }

    /// Total encoded bytes held in memory for decoded image re-loads.
    pub(super) fn encoded_bytes(&self) -> usize {
        self.map.values().map(|image| image.bytes().len()).sum()
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn evict_with(
        &mut self,
        at_ms: u64,
        protected_ids: &HashSet<u64>,
        budget: usize,
        soft_budget: usize,
        idle_ms: u64,
        recent_ms: u64,
    ) -> Vec<String> {
        self.evict_with_shop_idle(
            at_ms,
            protected_ids,
            budget,
            soft_budget,
            idle_ms,
            recent_ms,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn evict_with_shop_idle(
        &mut self,
        at_ms: u64,
        protected_ids: &HashSet<u64>,
        budget: usize,
        soft_budget: usize,
        idle_ms: u64,
        recent_ms: u64,
        shop_idle_ms: Option<u64>,
    ) -> Vec<String> {
        let mut total_bytes: usize = self.encoded_bytes();
        let mut touched = self.touched.borrow_mut();
        touched.retain(|key, _| self.map.contains_key(key));
        let mut candidates: Vec<(String, u64, usize)> = self
            .map
            .iter()
            .filter_map(|(key, image)| {
                // Only evict non-pinned pictures whose URL is known so a later draw reloads them seamlessly.
                if !self.urls.contains_key(key)
                    || protected_ids.contains(&image.id)
                    || is_pinned_chrome_key(key)
                {
                    return None;
                }
                let last = touched.get(key).copied().unwrap_or(0);
                let age = at_ms.saturating_sub(last);
                let shop_expired =
                    shop_idle_ms.is_some_and(|ttl| key.starts_with("shop:img:") && age >= ttl);
                if age < recent_ms && !shop_expired {
                    return None;
                }
                Some((key.clone(), last, image.bytes().len()))
            })
            .collect();
        drop(touched);
        candidates.sort_by(|a, b| {
            let a_age = at_ms.saturating_sub(a.1);
            let b_age = at_ms.saturating_sub(b.1);
            let a_shop_expired = shop_idle_ms.is_some_and(|ttl| {
                a.0.starts_with("shop:img:") && a_age >= ttl
            });
            let b_shop_expired = shop_idle_ms.is_some_and(|ttl| {
                b.0.starts_with("shop:img:") && b_age >= ttl
            });
            let a_chrome = is_persistent_chrome_key(&a.0);
            let b_chrome = is_persistent_chrome_key(&b.0);
            let a_stale = !a_chrome && a_age >= idle_ms;
            let b_stale = !b_chrome && b_age >= idle_ms;
            b_shop_expired
                .cmp(&a_shop_expired)
                .then_with(|| b_stale.cmp(&a_stale))
                .then_with(|| a_chrome.cmp(&b_chrome))
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut dropped = Vec::new();
        for (key, last, bytes) in candidates {
            let age = at_ms.saturating_sub(last);
            let is_chrome = is_persistent_chrome_key(&key);
            let shop_expired =
                shop_idle_ms.is_some_and(|ttl| key.starts_with("shop:img:") && age >= ttl);
            let stale = !is_chrome && total_bytes > soft_budget && age >= idle_ms;
            if !shop_expired && !stale && total_bytes <= budget {
                continue;
            }
            if let Some(image) = self.map.remove(&key) {
                self.gone.push(image.id);
                self.touched.borrow_mut().remove(&key);
                self.evicted.insert(key.clone());
                total_bytes = total_bytes.saturating_sub(bytes);
                dropped.push(key);
            }
        }
        dropped
    }

    /// Evicts oldest non-pinned, unprotected encoded pictures matching `predicate` until
    /// their combined byte size is at most `budget`. Used on `Unfocused` / `Hidden` releases to
    /// drop off-screen disk-backed encoded buffers immediately while keeping on-screen assets warm.
    pub(super) fn evict_matching_to_budget(
        &mut self,
        protected_ids: &HashSet<u64>,
        budget: usize,
        predicate: impl Fn(&str, &str) -> bool,
    ) -> Vec<String> {
        let mut touched = self.touched.borrow_mut();
        touched.retain(|key, _| self.map.contains_key(key));
        let mut matching_bytes: usize = 0;
        let mut candidates: Vec<(String, u64, usize, bool)> = Vec::new();
        for (key, image) in &self.map {
            let bytes = image.bytes().len();
            if bytes == 0 || protected_ids.contains(&image.id) || is_pinned_chrome_key(key) {
                continue;
            }
            let Some(url) = self.urls.get(key) else {
                continue;
            };
            if !predicate(key, url) {
                continue;
            }
            matching_bytes = matching_bytes.saturating_add(bytes);
            let last = touched.get(key).copied().unwrap_or(0);
            candidates.push((key.clone(), last, bytes, is_persistent_chrome_key(key)));
        }
        drop(touched);
        if matching_bytes <= budget {
            return Vec::new();
        }
        candidates.sort_by(|a, b| {
            a.3.cmp(&b.3)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut dropped = Vec::new();
        for (key, _, bytes, _) in candidates {
            if matching_bytes <= budget {
                break;
            }
            if let Some(image) = self.map.remove(&key) {
                self.gone.push(image.id);
                self.touched.borrow_mut().remove(&key);
                self.evicted.insert(key.clone());
                matching_bytes = matching_bytes.saturating_sub(bytes);
                dropped.push(key);
            }
        }
        dropped
    }

    /// Whether any emoji sheet cell is held and none was drawn within `idle_ms`.
    pub(super) fn has_idle_cells(&self, at_ms: u64, idle_ms: u64) -> bool {
        let is_cell = |key: &str| key.starts_with("sprite:") || key.starts_with("dsprite:");
        let touched = self.touched.borrow();
        let newest = self
            .map
            .keys()
            .filter(|key| is_cell(key))
            .filter_map(|key| touched.get(key).copied())
            .max();
        newest.is_some_and(|newest| at_ms.saturating_sub(newest) >= idle_ms)
    }

    /// Lets go of the emoji sheet's cells once none was drawn for `idle_ms`: every surface that draws them (the picker,
    /// the autocomplete, the inventory's hotrail) is closed. Cells in `keep` (the sprite atlas still holds them) stay,
    /// so the cells last seen draw at once when a picker opens again; the rest come back from the cells' disk pack
    /// when one asks for the sheet again. Whether any went.
    pub(super) fn drop_idle_cells(&mut self, at_ms: u64, idle_ms: u64, keep: &HashSet<u64>) -> bool {
        if !self.has_idle_cells(at_ms, idle_ms) {
            return false;
        }
        let is_cell = |key: &str| key.starts_with("sprite:") || key.starts_with("dsprite:");
        let before = self.map.len();
        let mut touched = self.touched.borrow_mut();
        let ids = &mut self.gone;
        self.map.retain(|key, image| {
            let gone = is_cell(key) && !keep.contains(&image.id);
            if gone {
                touched.remove(key);
                ids.push(image.id);
            }
            !gone
        });
        self.map.len() != before
    }

    /// Evicts non-pinned pictures with a remembered URL that match `predicate`, are untouched for at least `idle_ms`,
    /// and whose image id is not in `skip_ids` (used for closed-surface untracked disk-backed stills).
    pub(super) fn evict_matching_idle(
        &mut self,
        at_ms: u64,
        idle_ms: u64,
        skip_ids: &HashSet<u64>,
        predicate: impl Fn(&str, &str) -> bool,
    ) -> Vec<String> {
        let touched = self.touched.borrow();
        let candidates: Vec<String> = self
            .map
            .iter()
            .filter_map(|(key, image)| {
                if image.bytes().is_empty()
                    || skip_ids.contains(&image.id)
                    || is_pinned_chrome_key(key)
                    || is_persistent_chrome_key(key)
                {
                    return None;
                }
                let url = self.urls.get(key)?;
                if !predicate(key, url) {
                    return None;
                }
                let last = touched.get(key).copied().unwrap_or(0);
                (at_ms.saturating_sub(last) >= idle_ms).then(|| key.clone())
            })
            .collect();
        drop(touched);
        let mut dropped = Vec::with_capacity(candidates.len());
        let mut touched = self.touched.borrow_mut();
        for key in candidates {
            if let Some(image) = self.map.remove(&key) {
                self.thinned.remove(&key);
                self.gone.push(image.id);
                touched.remove(&key);
                self.evicted.insert(key.clone());
                dropped.push(key);
            }
        }
        dropped
    }

    /// Image ids still held with full encoded bytes that are neither tracked in `image_cache` nor in `protected`, and
    /// whose every referencing key has been untouched for at least `idle_ms`. Returned once per idle spell so any
    /// unpainted decoded `RenderImage` sitting in GPUI's asset cache (e.g. off-screen list cards) can be released.
    pub(super) fn take_stale_unpainted_ids(
        &self,
        at_ms: u64,
        idle_ms: u64,
        tracked: &HashSet<u64>,
        protected: &HashSet<u64>,
    ) -> Vec<u64> {
        let touched = self.touched.borrow();
        let mut newest_by_id: HashMap<u64, u64> = HashMap::new();
        let mut blocked: HashSet<u64> = HashSet::new();
        for (key, image) in &self.map {
            let id = image.id;
            if blocked.contains(&id) {
                continue;
            }
            if image.bytes().is_empty() || tracked.contains(&id) || protected.contains(&id) {
                blocked.insert(id);
                newest_by_id.remove(&id);
                continue;
            }
            let last = touched.get(key).copied().unwrap_or(0);
            newest_by_id
                .entry(id)
                .and_modify(|cur| *cur = (*cur).max(last))
                .or_insert(last);
        }
        drop(touched);
        let mut forgotten = self.forgotten_unpainted.borrow_mut();
        let mut stale = Vec::new();
        for (id, newest) in newest_by_id {
            if at_ms.saturating_sub(newest) >= idle_ms && forgotten.insert(id) {
                stale.push(id);
            }
        }
        stale.sort_unstable();
        stale
    }

    /// Reclaims excess hash-table capacity after bulk evictions (e.g. dropping ~1,900 idle emoji sheet cells) without
    /// thrashing small tables. Uses `peak_map_len` as well as `capacity()` because `hashbrown` counts deleted
    /// tombstones against `capacity()`.
    pub(super) fn shrink_sparse(&mut self) {
        let held: HashSet<u64> = self.map.values().map(|image| image.id).collect();
        let mut forgotten = self.forgotten_unpainted.borrow_mut();
        forgotten.retain(|id| held.contains(id));
        shrink_set_if_sparse(&mut forgotten);
        drop(forgotten);
        let peak_sparse =
            self.peak_map_len > self.map.len().saturating_mul(4) && self.peak_map_len > 256;
        if peak_sparse {
            self.map.shrink_to_fit();
            self.touched.borrow_mut().shrink_to_fit();
            self.peak_map_len = self.map.len();
        } else {
            shrink_map_if_sparse(&mut self.map);
            shrink_map_if_sparse(&mut self.touched.borrow_mut());
        }
        shrink_set_if_sparse(&mut self.evicted);
        shrink_set_if_sparse(&mut self.thinned);
        shrink_map_if_sparse(&mut self.retries.entries);
        shrink_set_if_sparse(&mut self.retries.resting);
    }

    /// The image ids of the pictures let go since the last call that no key holds any more.
    pub(super) fn take_gone_ids(&mut self) -> Vec<u64> {
        let mut gone = std::mem::take(&mut self.gone);
        if gone.is_empty() {
            return gone;
        }
        let held: HashSet<u64> = self.map.values().map(|image| image.id).collect();
        gone.retain(|id| !held.contains(id));
        gone.sort_unstable();
        gone.dedup();
        gone
    }

    /// The resting or evicted pictures the views missed since the last call, each once.
    pub(super) fn take_misses(&self) -> Vec<String> {
        let mut misses = std::mem::take(&mut *self.misses.borrow_mut());
        misses.sort_unstable();
        misses.dedup();
        misses
    }

    /// A shown picture rests until `due`: the view is drawn again then.
    pub(super) fn wake_at(&mut self, due: u64) {
        self.wake.wanted = Some(self.wake.wanted.map_or(due, |at| at.min(due)));
    }

    pub(super) fn peek_id(&self, key: &str) -> Option<u64> {
        self.map.get(key).map(|image| image.id)
    }

    /// The time to set a timer for, when the earliest wanted wake is before the one already set (or none is set).
    pub(super) fn wake_to_schedule(&mut self) -> Option<u64> {
        let wanted = self.wake.wanted.take()?;
        if self.wake.scheduled.is_some_and(|at| at <= wanted) {
            return None;
        }
        self.wake.scheduled = Some(wanted);
        Some(wanted)
    }

    /// The timer set for `due` fired.
    pub(super) fn woke(&mut self, due: u64) {
        if self.wake.scheduled == Some(due) {
            self.wake.scheduled = None;
        }
    }
}

/// Shrinks `map` only when its capacity is both > 4x its length and > 256 slots, avoiding resize thrash.
pub(super) fn shrink_map_if_sparse<K: Eq + Hash, V>(map: &mut HashMap<K, V>) {
    if map.capacity() > map.len().saturating_mul(4) && map.capacity() > 256 {
        map.shrink_to_fit();
    }
}

/// Shrinks `set` only when its capacity is both > 4x its length and > 256 slots, avoiding resize thrash.
pub(super) fn shrink_set_if_sparse<T: Eq + Hash>(set: &mut HashSet<T>) {
    if set.capacity() > set.len().saturating_mul(4) && set.capacity() > 256 {
        set.shrink_to_fit();
    }
}

/// The redraw that lets a resting picture on a still view go out once its rest is over.
/// The latency spans of a picture a view asked for: one drawn from memory (`id`) when it is not on screen, and the
/// message list's avatars in the first frame of a newly opened channel.
fn note_latency(key: &str, id: Option<u64>) {
    if let Some(id) = id {
        crate::latency::image_drawn_from_memory(key, id);
    }
    if crate::latency::MessageRows::building()
        && crate::latency::ImageKind::of(key) == crate::latency::ImageKind::Avatar
    {
        crate::latency::nav_avatar(key, id);
    }
}

#[derive(Default)]
struct Wake {
    wanted: Option<u64>,
    scheduled: Option<u64>,
}

impl std::ops::Deref for Images {
    type Target = HashMap<String, Arc<Image>>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl std::ops::DerefMut for Images {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.map
    }
}

impl<'a> IntoIterator for &'a Images {
    type Item = (&'a String, &'a Arc<Image>);
    type IntoIter = std::collections::hash_map::Iter<'a, String, Arc<Image>>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

/// Module 158390's `Math.random()`: a share in 0..1 that differs between calls.
pub(super) fn jitter() -> f64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(now_ms());
    (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64
}

/// Milliseconds on a clock that only moves forward, from the first call.
pub(super) fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Whether a downloaded body is a whole picture: its format's end marker is there (a PNG's `IEND`, a JPEG's `EOI`,
/// a GIF's trailer as its last byte, a RIFF's declared length, an SVG's closed root). A body cut short would be
/// stored and fail to decode for good, or decode as the top of the picture over an empty rest; it counts as a
/// transient failure instead. Formats it does not know (Lottie, MP4) pass.
pub(crate) fn complete(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if let Some(svg) = svg_text(bytes) {
        return svg_closed(svg);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        // The IEND chunk: length 0, type, CRC; some encoders add bytes after it.
        return bytes
            .windows(8)
            .rev()
            .take(64)
            .any(|window| window == b"IEND\xaeB`\x82");
    }
    if is_jpeg(bytes) {
        return match jpeg_reaches_end(bytes) {
            Some(whole) => whole,
            // Segments that do not parse: EOI near the end, allowing for padding after it.
            None => bytes
                .windows(2)
                .rev()
                .take(64)
                .any(|window| window == [0xff, 0xd9]),
        };
    }
    if bytes.starts_with(b"GIF8") {
        // The trailer is the last byte (encoders that pad do so with zeros); a `0x3b` inside the last frame's data is
        // not it.
        return bytes.iter().rev().find(|byte| **byte != 0) == Some(&0x3b);
    }
    if bytes.starts_with(b"RIFF") && bytes.len() >= 12 {
        let declared = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        return bytes.len() >= declared.saturating_add(8);
    }
    true
}

/// Whether `bytes` starts like a JPEG (its SOI marker).
fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8])
}

/// Walks a JPEG's segments from SOI: `Some(true)` when its EOI is reached, `Some(false)` when the data ends before it
/// (a body cut short, which the decoder would still turn into a picture whose lower part is missing), `None` when the
/// segments do not parse. Segments are skipped by their declared length, so the EOI of an Exif thumbnail is not taken
/// for the file's, and whatever follows the EOI (a phone's appended video) does not matter.
fn jpeg_reaches_end(bytes: &[u8]) -> Option<bool> {
    let mut at = 2;
    loop {
        let Some(&byte) = bytes.get(at) else {
            return Some(false);
        };
        if byte != 0xff {
            return None;
        }
        let Some(&marker) = bytes.get(at + 1) else {
            return Some(false);
        };
        match marker {
            // Fill bytes before a marker.
            0xff => at += 1,
            0xd9 => return Some(true),
            // Markers without a length.
            0x01 | 0xd0..=0xd7 => at += 2,
            0x00 => return None,
            _ => {
                let (Some(&high), Some(&low)) = (bytes.get(at + 2), bytes.get(at + 3)) else {
                    return Some(false);
                };
                let length = usize::from(u16::from_be_bytes([high, low]));
                if length < 2 {
                    return None;
                }
                at += 2 + length;
                if marker == 0xda {
                    // Entropy-coded data up to the next marker: `0xff 0x00` is a stuffed byte, `0xff 0xd0..=0xd7` a
                    // restart, and `0xff 0xff` fill.
                    loop {
                        let Some(&byte) = bytes.get(at) else {
                            return Some(false);
                        };
                        if byte == 0xff {
                            let Some(&next) = bytes.get(at + 1) else {
                                return Some(false);
                            };
                            match next {
                                0x00 | 0xd0..=0xd7 => at += 2,
                                0xff => at += 1,
                                _ => break,
                            }
                        } else {
                            at += 1;
                        }
                    }
                }
            }
        }
    }
}

/// The text of an SVG document from its first tag (a byte order mark and white space before it skipped), or `None`
/// when `bytes` is not one.
fn svg_text(bytes: &[u8]) -> Option<&[u8]> {
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let start = text.iter().position(|byte| !byte.is_ascii_whitespace())?;
    let text = &text[start..];
    let head = text.get(..5)?;
    (head.eq_ignore_ascii_case(b"<?xml")
        || (head[..4].eq_ignore_ascii_case(b"<svg")
            && (head[4].is_ascii_whitespace() || matches!(head[4], b'>' | b'/'))))
    .then_some(text)
}

/// Whether an SVG document's root is closed: `</svg>` at its end (white space and comments may follow), or a root
/// element that closes itself and is all there is.
fn svg_closed(text: &[u8]) -> bool {
    let mut end = text.len();
    loop {
        while end > 0 && text[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        if text[..end].ends_with(b"-->")
            && let Some(open) = text[..end].windows(4).rposition(|window| window == b"<!--")
        {
            end = open;
            continue;
        }
        break;
    }
    let body = &text[..end];
    if body.len() >= 6 && body[body.len() - 6..].eq_ignore_ascii_case(b"</svg>") {
        return true;
    }
    let Some(root) = body
        .windows(4)
        .position(|window| window.eq_ignore_ascii_case(b"<svg"))
    else {
        return false;
    };
    // The root's start tag ends the document and closes itself (`<svg .../>`).
    body[root..]
        .iter()
        .position(|byte| *byte == b'>')
        .is_some_and(|close| root + close + 1 == body.len() && body[root + close - 1] == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed_in_flight(retries: &mut Retries, key: &str, now: u64, jitter: f64) -> Option<Retry> {
        retries.failed(key, Failure::Transient, now, jitter)
    }

    #[test]
    fn the_backoff_is_module_158390() {
        let mut retries = Retries::default();
        retries.sent("k", "u");
        // Without jitter the wait stays at the minimum; with the most jitter it triples up to the cap.
        let mut waits = Vec::new();
        for _ in 0..MAX_RETRIES {
            waits.push(failed_in_flight(&mut retries, "k", 0, 1.).unwrap().after_ms);
            assert_eq!(retries.resend("k"), Some("u".to_owned()));
        }
        assert_eq!(waits, [1_500, 4_500, 5_000, 5_000, 5_000]);
        let mut calm = Retries::default();
        calm.sent("k", "u");
        assert_eq!(
            calm.failed("k", Failure::Transient, 0, 0.),
            Some(Retry { after_ms: 500 })
        );
    }

    #[test]
    fn a_failed_picture_is_retried_five_times_then_rests() {
        let mut retries = Retries::default();
        retries.sent("badge:a", "https://cdn/a.png");
        for round in 0..MAX_RETRIES {
            assert!(
                failed_in_flight(&mut retries, "badge:a", 0, 0.5).is_some(),
                "{round}"
            );
            assert_eq!(
                retries.resend("badge:a"),
                Some("https://cdn/a.png".to_owned())
            );
        }
        assert_eq!(failed_in_flight(&mut retries, "badge:a", 1_000, 0.5), None);
        assert!(retries.is_resting("badge:a"));
        // A demand during the rest waits; after it the picture goes out with a clean count.
        assert_eq!(
            retries.demand("badge:a", None, 1_000 + REST_MS - 1),
            Demand::Later(1_000 + REST_MS)
        );
        assert_eq!(
            retries.demand("badge:a", None, 1_000 + REST_MS),
            Demand::Send("https://cdn/a.png".to_owned())
        );
        assert!(!retries.is_resting("badge:a"));
        assert_eq!(retries.failures("badge:a"), 0);
        assert_eq!(
            failed_in_flight(&mut retries, "badge:a", 20_000, 0.),
            Some(Retry { after_ms: 500 })
        );
    }

    /// An attachment whose signed link had expired (404) gets a fresh link when its message is fetched again: that
    /// address goes out at once instead of waiting out the 404's rest; the old address still waits.
    #[test]
    fn a_fresh_address_after_a_404_goes_at_once() {
        let mut retries = Retries::default();
        let old = "https://media.discordapp.net/attachments/1/2/a.png?ex=1&is=1&hm=1";
        let fresh = "https://media.discordapp.net/attachments/1/2/a.png?ex=7fffffff&is=1&hm=2";
        retries.sent("attachment:2", old);
        assert_eq!(
            retries.failed("attachment:2", Failure::Permanent, 1_000, 0.),
            None
        );
        assert!(matches!(
            retries.demand("attachment:2", Some(old), 2_000),
            Demand::Later(_)
        ));
        assert_eq!(
            retries.demand("attachment:2", Some(fresh), 2_000),
            Demand::Send(fresh.to_owned())
        );
        // In flight now: asking again sends nothing more.
        assert_eq!(
            retries.demand("attachment:2", Some(fresh), 2_016),
            Demand::Busy
        );
    }

    #[test]
    fn a_404_is_not_retried_by_itself_and_rests_longer() {
        let mut retries = Retries::default();
        retries.sent("k", "u");
        assert_eq!(retries.failed("k", Failure::Permanent, 100, 0.5), None);
        assert!(retries.is_resting("k"));
        // Even every frame asking for it sends nothing until the long rest is over.
        for now in (100..100 + REST_PERMANENT_MS).step_by(16_000) {
            assert!(matches!(retries.demand("k", None, now), Demand::Later(_)));
        }
        // Nor does the network coming back.
        retries.online(200);
        assert!(matches!(retries.demand("k", None, 300), Demand::Later(_)));
        assert_eq!(
            retries.demand("k", Some("u2"), 100 + REST_PERMANENT_MS),
            Demand::Send("u2".to_owned())
        );
    }

    #[test]
    fn the_network_coming_back_ends_the_rest_of_transient_failures() {
        let mut retries = Retries::default();
        retries.sent("k", "u");
        retries.sent("gone", "u404");
        for _ in 0..MAX_RETRIES {
            failed_in_flight(&mut retries, "k", 0, 0.);
            retries.resend("k");
        }
        assert_eq!(failed_in_flight(&mut retries, "k", 1_000, 0.), None);
        retries.failed("gone", Failure::Permanent, 1_000, 0.);
        assert!(matches!(retries.demand("k", None, 2_000), Demand::Later(_)));
        assert_eq!(retries.online(2_500), vec!["k".to_owned()]);
        assert_eq!(
            retries.demand("k", None, 2_600),
            Demand::Send("u".to_owned())
        );
        assert!(matches!(
            retries.demand("gone", None, 2_600),
            Demand::Later(_)
        ));
    }

    #[test]
    fn an_arrival_after_failures_says_the_network_works() {
        let mut retries = Retries::default();
        retries.sent("a", "u");
        retries.sent("b", "v");
        assert!(!retries.arrived("b"), "nothing failed before");
        retries.sent("b", "v");
        failed_in_flight(&mut retries, "a", 0, 0.);
        assert!(retries.arrived("b"));
        assert!(!retries.arrived("c"), "said once per failing spell");
    }

    #[test]
    fn a_picture_that_arrived_is_not_sent_again() {
        let mut retries = Retries::default();
        retries.sent("badge:a", "https://cdn/a.png");
        assert!(failed_in_flight(&mut retries, "badge:a", 0, 0.).is_some());
        retries.arrived("badge:a");
        assert_eq!(retries.resend("badge:a"), None);
        assert_eq!(failed_in_flight(&mut retries, "badge:a", 5, 0.), None);
        assert_eq!(retries.demand("badge:a", None, u64::MAX), Demand::Busy);
    }

    #[test]
    fn a_duplicate_failure_report_does_not_count_twice() {
        let mut retries = Retries::default();
        retries.sent("k", "u");
        assert!(failed_in_flight(&mut retries, "k", 0, 0.).is_some());
        assert_eq!(failed_in_flight(&mut retries, "k", 1, 0.), None);
        assert_eq!(retries.failures("k"), 1);
    }

    #[test]
    fn demand_for_a_picture_in_flight_or_waiting_does_not_send_twice() {
        let mut retries = Retries::default();
        retries.sent("k", "u");
        assert_eq!(retries.demand("k", Some("u"), u64::MAX), Demand::Busy);
        assert!(failed_in_flight(&mut retries, "k", 0, 0.).is_some());
        assert_eq!(retries.demand("k", Some("u"), u64::MAX), Demand::Busy);
        assert_eq!(retries.demand("unknown", Some("u"), u64::MAX), Demand::Busy);
    }

    #[test]
    fn statuses_are_classed() {
        assert_eq!(Failure::of_status(0), Failure::Transient);
        assert_eq!(Failure::of_status(404), Failure::Permanent);
        assert_eq!(Failure::of_status(410), Failure::Permanent);
        assert_eq!(Failure::of_status(403), Failure::Refused);
        assert_eq!(Failure::of_status(401), Failure::Refused);
        assert_eq!(Failure::of_status(408), Failure::Transient);
        assert_eq!(Failure::of_status(429), Failure::Transient);
        assert_eq!(Failure::of_status(500), Failure::Transient);
        assert_eq!(Failure::of_status(503), Failure::Transient);
    }

    #[test]
    fn a_draw_that_misses_a_resting_picture_is_noted_once() {
        let mut images = Images::default();
        images.retries.sent("rest", "u");
        images.retries.failed("rest", Failure::Permanent, 0, 0.);
        images.retries.sent("loading", "v");
        assert!(images.get("rest").is_none());
        assert!(images.get(&"rest".to_owned()).is_none());
        assert!(images.get("loading").is_none());
        assert!(images.get("never").is_none());
        assert_eq!(images.take_misses(), vec!["rest".to_owned()]);
        assert!(images.take_misses().is_empty());
    }

    #[test]
    fn a_still_view_is_woken_once_for_the_earliest_rest() {
        let mut images = Images::default();
        assert_eq!(images.wake_to_schedule(), None);
        images.wake_at(30);
        images.wake_at(20);
        assert_eq!(images.wake_to_schedule(), Some(20));
        // Every frame asking again for the same or a later time sets no second timer.
        images.wake_at(20);
        images.wake_at(25);
        assert_eq!(images.wake_to_schedule(), None);
        // An earlier one does.
        images.wake_at(10);
        assert_eq!(images.wake_to_schedule(), Some(10));
        images.woke(20);
        images.woke(10);
        images.wake_at(40);
        assert_eq!(images.wake_to_schedule(), Some(40));
    }

    #[test]
    fn bodies_cut_short_are_not_whole_pictures() {
        let png = {
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.extend_from_slice(&[0; 20]);
            bytes.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
            bytes
        };
        assert!(complete(&png));
        assert!(!complete(&png[..png.len() - 3]));
        let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xd9];
        assert!(complete(&jpeg));
        assert!(!complete(&jpeg[..6]));
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&8u32.to_le_bytes());
        webp.extend_from_slice(b"WEBPVP8 ");
        assert!(complete(&webp));
        assert!(!complete(&webp[..14]));
        assert!(complete(b"GIF89a....;"));
        assert!(!complete(b"GIF89a...."));
        assert!(complete(b"<svg/>"));
        assert!(!complete(b""));
    }

    /// A small picture in `format`, encoded by the `image` crate as a server would send it.
    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let picture = image::RgbaImage::from_fn(96, 96, |x, y| {
            image::Rgba([(x * 2) as u8, (y * 2) as u8, (x ^ y) as u8, 255])
        });
        let picture = if format == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(picture).to_rgb8())
        } else {
            image::DynamicImage::ImageRgba8(picture)
        };
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn real_pictures_cut_anywhere_are_not_whole() {
        for format in [
            image::ImageFormat::Jpeg,
            image::ImageFormat::Png,
            image::ImageFormat::WebP,
            image::ImageFormat::Gif,
        ] {
            let whole = encoded(format);
            assert!(complete(&whole), "{format:?} whole");
            for share in [10, 25, 50, 75, 90, 99] {
                let cut = &whole[..whole.len() * share / 100];
                assert!(!complete(cut), "{format:?} cut at {share}%");
            }
        }
    }

    #[test]
    fn a_jpeg_is_whole_when_its_segments_reach_the_end_marker() {
        let main = encoded(image::ImageFormat::Jpeg);
        // A camera file: an Exif segment holding a whole thumbnail (its own SOI to EOI) before the picture.
        let thumbnail = [0xff, 0xd8, 0xff, 0xe0, 0, 4, 7, 7, 0xff, 0xd9];
        let mut exif = vec![0xff, 0xe1];
        exif.extend_from_slice(&u16::try_from(thumbnail.len() + 8).unwrap().to_be_bytes());
        exif.extend_from_slice(b"Exif\0\0");
        exif.extend_from_slice(&thumbnail);
        let camera = [&main[..2], exif.as_slice(), &main[2..]].concat();
        assert!(complete(&camera));
        // Cut just after the thumbnail: its EOI is near the end, but the picture is missing.
        assert!(!complete(&camera[..2 + exif.len() + 20]));
        // A phone's file with a video appended after the picture's EOI is whole.
        let appended = [main.as_slice(), &[0x42; 300]].concat();
        assert!(complete(&appended));
        assert!(is_jpeg(&main));
    }

    #[test]
    fn a_gif_is_whole_only_with_its_trailer_last() {
        // Image data that happens to hold a `;` near the end is not the trailer.
        assert!(!complete(b"GIF89a\x2c\x00\x3b\x01\x02\x03"));
        assert!(complete(b"GIF89a\x2c\x00\x01\x02\x00\x3b"));
        assert!(complete(b"GIF89a\x2c\x00\x01\x02\x00\x3b\x00\x00"));
    }

    #[test]
    fn an_svg_is_whole_only_with_its_root_closed() {
        let emoji = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 36 36\"><path fill=\"#FFCC4D\" \
d=\"M36 18c0 9.941-8.059 18-18 18S0 27.941 0 18 8.059 0 18 0s18 8.059 18 18\"/><path d=\"M1 2\"/></svg>";
        assert!(complete(emoji));
        assert!(complete(&[emoji.as_slice(), b"\r\n"].concat()));
        assert!(complete(
            &[emoji.as_slice(), b"\n<!-- generated -->\n"].concat()
        ));
        assert!(complete(
            &[b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n".as_slice(), emoji].concat()
        ));
        assert!(complete(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
        assert!(complete(b"<SVG></SVG>"));
        for end in [emoji.len() - 1, emoji.len() - 6, 120, 98, 60, 10] {
            assert!(!complete(&emoji[..end]), "cut at {end}");
        }
        // Cut right after a child that closes itself.
        let child = emoji.windows(2).position(|window| window == b"/>").unwrap();
        assert!(!complete(&emoji[..child + 2]));
    }

    #[test]
    fn a_refusal_while_the_network_failed_is_asked_again_once_it_works() {
        let mut retries = Retries::default();
        // Refused before anything failed: the server's answer, resting its long rest.
        retries.sent("gone", "u404");
        retries.failed("gone", Failure::Permanent, 0, 0.);
        // Then the network fails, and another picture is refused in the middle of it (a portal or a middlebox).
        retries.sent("flaky", "u");
        assert!(failed_in_flight(&mut retries, "flaky", 1_000, 0.).is_some());
        retries.sent("refused", "v");
        retries.failed("refused", Failure::Refused, 2_000, 0.);
        // A picture that is not there stays so, spell or not.
        retries.sent("missing", "x");
        retries.failed("missing", Failure::Permanent, 2_500, 0.);
        assert!(matches!(
            retries.demand("refused", None, 3_000),
            Demand::Later(_)
        ));
        let mut back = retries.online(4_000);
        back.sort_unstable();
        assert_eq!(back, vec!["refused".to_owned()]);
        assert_eq!(
            retries.demand("refused", None, 4_100),
            Demand::Send("v".to_owned())
        );
        assert!(matches!(
            retries.demand("gone", None, 4_100),
            Demand::Later(_)
        ));
        assert!(matches!(
            retries.demand("missing", None, 4_100),
            Demand::Later(_)
        ));
        // The spell is over: a refusal after it rests its long rest again.
        retries.sent("later", "w");
        retries.failed("later", Failure::Refused, 5_000, 0.);
        assert!(retries.online(6_000).is_empty());
    }

    fn dummy_image(seed: u8, bytes: usize) -> Arc<Image> {
        Arc::new(Image::from_bytes(gpui::ImageFormat::Png, vec![seed; bytes]))
    }

    #[test]
    fn encoded_lru_evicts_oldest_over_budget_and_keeps_protected_and_recent() {
        let mut images = Images::default();
        let protected_img = dummy_image(1, 60);
        let protected_id = protected_img.id;
        images.remember_url("a", "https://cdn/a.png");
        images.remember_url("b", "https://cdn/b.png");
        images.remember_url("c", "https://cdn/c.png");
        images.remember_url("d", "https://cdn/d.png");
        images.insert_at("a".into(), protected_img, 1_000);
        images.insert_at("b".into(), dummy_image(2, 60), 2_000);
        images.insert_at("c".into(), dummy_image(3, 60), 3_000);
        images.insert_at("d".into(), dummy_image(4, 60), 9_000);
        // Synthetic picture without a remembered URL is never evicted.
        images.insert_at("sprite:0".into(), dummy_image(5, 60), 1_000);

        let protected = HashSet::from([protected_id]);
        // Budget 200, total 300: `b` (t=2000) and `c` (t=3000) are oldest eligible; dropping both brings total to 180.
        let dropped = images.evict_with(10_000, &protected, 200, 200, 60_000, 5_000);
        assert_eq!(dropped, vec!["b".to_owned(), "c".to_owned()]);
        assert!(images.contains_key("a"), "on-screen picture stays");
        assert!(images.contains_key("d"), "recently inserted picture stays");
        assert!(images.contains_key("sprite:0"), "non-URL picture stays");
        assert!(!images.contains_key("b"));
        assert!(!images.contains_key("c"));
    }

    #[test]
    fn gone_ids_name_the_pictures_let_go_that_no_other_key_holds() {
        let mut images = Images::default();
        let (shared, alone) = (dummy_image(1, 60), dummy_image(2, 60));
        for key in ["a", "b", "c"] {
            images.remember_url(key, "https://cdn/x.png");
        }
        images.insert_at("a".into(), shared.clone(), 1_000);
        images.insert_at("b".into(), shared.clone(), 9_500);
        images.insert_at("c".into(), alone.clone(), 1_000);
        let dropped = images.evict_with(10_000, &HashSet::new(), 0, 0, 1_000, 1_000);
        assert_eq!(dropped, vec!["a".to_owned(), "c".to_owned()]);
        // `b` still holds the picture `a` held.
        assert_eq!(images.take_gone_ids(), vec![alone.id]);
        assert!(images.take_gone_ids().is_empty());
    }

    #[test]
    fn thin_pictures_keep_their_id_and_come_back_as_evicted_once_the_decoded_cache_lets_them_go() {
        let mut images = Images::default();
        let (art, other, page) = (dummy_image(1, 60), dummy_image(2, 60), dummy_image(3, 60));
        images.remember_url("nitro-art:a", "https://cdn/a.png");
        images.remember_url("other", "https://cdn/o.png");
        images.remember_url("nitro-art:b", "https://cdn/b.png");
        images.insert_at("nitro-art:a".into(), art.clone(), 1_000);
        images.insert_at("other".into(), other.clone(), 1_000);
        images.insert_at("nitro-art:b".into(), page, 1_000);
        // `nitro-art:b` is not hollow (it still holds its pixels), `other` is not allowed.
        let hollow = HashSet::from([art.id, other.id]);
        let thin = images.thin_drawn(&hollow, |key, _| key.starts_with("nitro-art:"));
        assert_eq!(thin.len(), 1);
        assert_eq!(thin[0].id, art.id);
        assert!(thin[0].bytes().is_empty());
        assert_eq!(images.encoded_bytes(), 120);
        assert_eq!(
            images.keys_of(art.id),
            vec![("nitro-art:a".to_owned(), "https://cdn/a.png".to_owned())]
        );
        // Nothing tracks the picture here (no decoded cache): a draw finds none and asks for it again.
        let misses = draw_misses();
        assert!(images.get_at("nitro-art:a", 2_000).is_none());
        assert_eq!(draw_misses(), misses + 1);
        images.forget_lost();
        assert!(!images.contains_key("nitro-art:a"));
        assert_eq!(images.take_misses(), vec!["nitro-art:a".to_owned()]);
        assert_eq!(
            images.take_evicted_url("nitro-art:a").as_deref(),
            Some("https://cdn/a.png")
        );
        // Its bytes arriving again make it whole.
        images.insert_at("nitro-art:a".into(), art.clone(), 3_000);
        assert_eq!(images.get_at("nitro-art:a", 3_000).map(|image| image.id), Some(art.id));
    }

    #[test]
    fn thin_drawn_skips_id_shared_with_non_thinnable_key_and_exposes_has_bytes() {
        let mut images = Images::default();
        let shared = dummy_image(1, 60);
        let solo = dummy_image(2, 60);
        images.remember_url("nitro-art:shared", "https://cdn/shared.png");
        images.remember_url("attachment:shared", "https://cdn/shared.png");
        images.remember_url("nitro-art:solo-a", "https://cdn/solo.png");
        images.remember_url("nitro-art:solo-b", "https://cdn/solo.png");
        images.insert_at("nitro-art:shared".into(), shared.clone(), 1_000);
        images.insert_at("attachment:shared".into(), shared.clone(), 1_000);
        images.insert_at("nitro-art:solo-a".into(), solo.clone(), 1_000);
        images.insert_at("nitro-art:solo-b".into(), solo.clone(), 1_000);

        let hollow = HashSet::from([shared.id, solo.id]);
        let thin = images.thin_drawn(&hollow, |key, _| key.starts_with("nitro-art:"));
        assert_eq!(thin.len(), 1, "one deduplicated thin Arc for solo id");
        assert_eq!(thin[0].id, solo.id);
        assert!(images.has_bytes("nitro-art:shared"));
        assert!(images.has_bytes("attachment:shared"));
        assert_eq!(images.peek_thin_id("nitro-art:shared"), None);
        // Thinned key reports `has_bytes == false` so failure retry does not early-return.
        assert!(images.contains_key("nitro-art:solo-a"));
        assert!(!images.has_bytes("nitro-art:solo-a"));
        assert!(!images.has_bytes("nitro-art:solo-b"));
        assert_eq!(images.peek_thin_id("nitro-art:solo-a"), Some(solo.id));
        // Retry tracking works on the thinned key after a transient failure.
        images.retries.sent("nitro-art:solo-a", "https://cdn/solo.png");
        assert!(
            images
                .retries
                .failed("nitro-art:solo-a", Failure::Transient, 2_000, 0.0)
                .is_some()
        );
        assert_eq!(
            images.retries.resend("nitro-art:solo-a").as_deref(),
            Some("https://cdn/solo.png")
        );
    }

    #[test]
    fn stale_unpainted_ids_wait_for_idle_report_once_and_reset_on_touch() {
        let mut images = Images::default();
        let (stale, shared, tracked_img) = (dummy_image(1, 32), dummy_image(2, 32), dummy_image(3, 32));
        images.insert_at("stale".into(), stale.clone(), 1_000);
        images.insert_at("shared-old".into(), shared.clone(), 1_000);
        images.insert_at("shared-new".into(), shared.clone(), 18_000);
        images.insert_at("tracked".into(), tracked_img.clone(), 1_000);
        let tracked = HashSet::from([tracked_img.id]);
        let protected = HashSet::new();

        // Only `stale` is untracked and has every referencing key idle >= 15s at t=20_000.
        assert_eq!(
            images.take_stale_unpainted_ids(20_000, 15_000, &tracked, &protected),
            vec![stale.id]
        );
        // Reported once until re-accessed.
        assert!(
            images
                .take_stale_unpainted_ids(25_000, 15_000, &tracked, &protected)
                .is_empty()
        );
        // Accessing `stale` at 26_000 clears its forgotten mark and resets its idle timer, while `shared` (last
        // touched at 18_000) crosses 15s idle by 35_000.
        assert!(images.get_at("stale", 26_000).is_some());
        assert_eq!(
            images.take_stale_unpainted_ids(35_000, 15_000, &tracked, &protected),
            vec![shared.id]
        );
        assert_eq!(
            images.take_stale_unpainted_ids(42_000, 15_000, &tracked, &protected),
            vec![stale.id]
        );
    }

    #[test]
    fn evict_matching_idle_and_shrink_sparse_reclaim_untracked_closed_surface_entries() {
        let mut images = Images::default();
        let make =
            |n: u64| Arc::new(Image::from_bytes(gpui::ImageFormat::Png, n.to_le_bytes().to_vec()));
        let tracked_img = make(0);
        let tracked_id = tracked_img.id;
        images.remember_url("sticker:0", "https://discord.com/stickers/0.json");
        images.insert_at("sticker:0".into(), tracked_img, 1_000);
        for i in 1..400u64 {
            let key = format!("sticker:{i}");
            images.remember_url(&key, &format!("https://discord.com/stickers/{i}.json"));
            images.insert_at(key, make(i), 1_000);
        }
        assert_eq!(images.peak_map_len, 400);
        let cap_at_peak = images.map.capacity();
        assert!(cap_at_peak >= 400);
        let skip = HashSet::from([tracked_id]);
        let dropped = images.evict_matching_idle(35_000, 30_000, &skip, |k, _| {
            k.starts_with("sticker:")
        });
        assert_eq!(dropped.len(), 399);
        assert!(images.contains_key("sticker:0"), "tracked sticker stays");
        images.shrink_sparse();
        assert_eq!(images.peak_map_len, 1);
        assert!(images.map.capacity() <= 16, "capacity={}", images.map.capacity());
    }

    #[test]
    fn sheet_cells_go_once_none_was_drawn_for_a_while_except_those_the_atlas_holds() {
        let mut images = Images::default();
        let drawn = dummy_image(1, 60);
        let keep = HashSet::from([drawn.id]);
        images.insert_at("sprite:0".into(), drawn, 1_000);
        images.insert_at("sprite:1".into(), dummy_image(2, 60), 1_000);
        images.insert_at("dsprite:0".into(), dummy_image(3, 60), 1_000);
        images.insert_at("avatar:1".into(), dummy_image(4, 60), 1_000);
        // One cell drawn recently keeps them all.
        images.touch_at("sprite:1", 20_000);
        assert!(!images.drop_idle_cells(40_000, 30_000, &keep));
        assert_eq!(images.values().count(), 4);
        assert!(images.drop_idle_cells(50_001, 30_000, &keep));
        assert!(images.contains_key("sprite:0"), "the atlas still holds it");
        assert!(!images.contains_key("sprite:1"));
        assert!(!images.contains_key("dsprite:0"));
        assert!(images.contains_key("avatar:1"), "not a cell");
        // Once the atlas let it go, the last cell goes too.
        assert!(images.drop_idle_cells(60_000, 30_000, &HashSet::new()));
        assert!(!images.contains_key("sprite:0"));
        assert!(!images.drop_idle_cells(70_000, 30_000, &HashSet::new()));
    }

    #[test]
    fn encoded_idle_evicts_stale_entries_and_reloads_on_miss() {
        let mut images = Images::default();
        images.remember_url("old", "https://cdn/old.png");
        images.remember_url("refreshed", "https://cdn/refreshed.png");
        images.insert_at("old".into(), dummy_image(10, 10), 1_000);
        images.insert_at("refreshed".into(), dummy_image(11, 10), 1_000);
        // Reading `refreshed` at t=40_000 refreshes its recency.
        assert!(images.get_at("refreshed", 40_000).is_some());

        let dropped = images.evict_with(50_000, &HashSet::new(), 1024, 0, 45_000, 5_000);
        assert_eq!(dropped, vec!["old".to_owned()]);
        assert!(images.contains_key("refreshed"));

        // A later draw that misses `old` queues it for transparent reload from its remembered URL.
        assert!(images.get_at("old", 55_000).is_none());
        assert_eq!(images.take_misses(), vec!["old".to_owned()]);
        assert_eq!(
            images.take_evicted_url("old"),
            Some("https://cdn/old.png".to_owned())
        );
        assert_eq!(images.take_evicted_url("old"), None);
    }

    #[test]
    fn encoded_idle_preserves_entries_under_soft_budget() {
        let mut images = Images::default();
        images.remember_url("old", "https://cdn/old.png");
        images.insert_at("old".into(), dummy_image(10, 100), 1_000);
        // Total 100 <= soft_budget 512: idle age alone does not evict below half-budget.
        let dropped = images.evict_with(500_000, &HashSet::new(), 1024, 512, 45_000, 5_000);
        assert!(dropped.is_empty());
        assert!(images.contains_key("old"));
    }

    #[test]
    fn persistent_chrome_icons_survive_idle_and_bulk_eviction() {
        let mut images = Images::default();
        images.remember_url("guild:1", "https://cdn/icons/1/a.png");
        images.remember_url("avatar:2", "https://cdn/avatars/2/b.png");
        images.remember_url("attachment:3", "https://cdn/attachments/3/4/big.png");
        images.insert_at("guild:1".into(), dummy_image(20, 40), 1_000);
        images.insert_at("avatar:2".into(), dummy_image(21, 40), 1_000);
        images.insert_at("attachment:3".into(), dummy_image(22, 600), 2_000);

        // Over soft_budget (100) and past idle_ms: only the attachment is evicted; chrome icons survive.
        let dropped = images.evict_with(500_000, &HashSet::new(), 1000, 100, 45_000, 5_000);
        assert_eq!(dropped, vec!["attachment:3".to_owned()]);
        assert!(images.contains_key("guild:1"));
        assert!(images.contains_key("avatar:2"));
    }

    #[test]
    fn pinned_guild_and_badge_icons_never_evict_even_over_hard_budget() {
        let mut images = Images::default();
        images.remember_url("guild:1", "https://cdn/icons/1/a.png");
        images.remember_url("badge:staff", "https://cdn/badge-icons/staff.png");
        images.remember_url("badge-art:staff", "https://cdn/badge-icons/staff-art.png");
        images.remember_url("rail-image:home", "https://cdn/assets/home.png");
        images.remember_url("avatar:2", "https://cdn/avatars/2/b.png");
        images.insert_at("guild:1".into(), dummy_image(1, 200), 1_000);
        images.insert_at("badge:staff".into(), dummy_image(2, 200), 1_000);
        images.insert_at("badge-art:staff".into(), dummy_image(3, 200), 1_000);
        images.insert_at("rail-image:home".into(), dummy_image(4, 200), 1_000);
        images.insert_at("avatar:2".into(), dummy_image(5, 200), 1_000);

        // Hard budget 500 is below 1000 total bytes, yet pinned server/badge/rail icons are never dropped.
        let dropped = images.evict_with(500_000, &HashSet::new(), 500, 250, 45_000, 5_000);
        assert_eq!(dropped, vec!["avatar:2".to_owned()]);
        assert!(images.contains_key("guild:1"));
        assert!(images.contains_key("badge:staff"));
        assert!(images.contains_key("badge-art:staff"));
        assert!(images.contains_key("rail-image:home"));
    }

    #[test]
    fn existing_if_identical_preserves_image_id_when_bytes_match() {
        let mut images = Images::default();
        let original = dummy_image(7, 32);
        let original_id = original.id;
        images.insert_at("guild:1".into(), original, 1_000);

        let same = images
            .existing_if_identical("guild:1", &[7u8; 32])
            .expect("matching bytes should reuse existing Arc<Image>");
        assert_eq!(same.id, original_id);
        assert!(images.existing_if_identical("guild:1", &[8u8; 32]).is_none());
        assert!(
            images
                .existing_if_identical("guild:missing", &[7u8; 32])
                .is_none()
        );
    }

    #[test]
    fn shop_img_evicts_after_short_idle_even_under_soft_budget() {
        let mut images = Images::default();
        images.remember_url("shop:img:banner", "https://cdn/banner.png");
        images.remember_url("avatar:2", "https://cdn/avatars/2/b.png");
        images.insert_at("shop:img:banner".into(), dummy_image(1, 200), 1_000);
        images.insert_at("avatar:2".into(), dummy_image(2, 200), 1_000);

        let dropped = images.evict_with_shop_idle(
            70_000,
            &HashSet::new(),
            10_000,
            5_000,
            900_000,
            15_000,
            Some(60_000),
        );
        assert_eq!(dropped, vec!["shop:img:banner".to_owned()]);
        assert!(!images.contains_key("shop:img:banner"));
        assert!(images.contains_key("avatar:2"));
    }

    #[test]
    fn stale_non_chrome_evicts_to_soft_budget_even_behind_older_chrome() {
        let mut images = Images::default();
        images.remember_url("avatar:old", "https://cdn/avatars/1/a.png");
        images.remember_url("attachment:stale", "https://cdn/attachments/1/a.png");
        images.remember_url("attachment:fresh", "https://cdn/attachments/2/b.png");
        images.insert_at("avatar:old".into(), dummy_image(1, 300), 1_000);
        images.insert_at("attachment:stale".into(), dummy_image(2, 300), 2_000);
        images.insert_at("attachment:fresh".into(), dummy_image(3, 300), 25_000);

        // Total is 900 (<= hard budget 1000, > soft budget 600); stale attachment must evict down to soft_budget.
        let dropped = images.evict_with_shop_idle(
            30_000,
            &HashSet::new(),
            1_000,
            600,
            20_000,
            10_000,
            None,
        );
        assert_eq!(dropped, vec!["attachment:stale".to_owned()]);
        assert!(images.contains_key("avatar:old"));
        assert!(images.contains_key("attachment:fresh"));
    }

    #[test]
    fn evict_matching_to_budget_respects_protected_and_order() {
        let mut images = Images::default();
        images.remember_url("attachment:1", "https://cdn/attachments/1/a.png");
        images.remember_url("attachment:2", "https://cdn/attachments/2/b.png");
        images.remember_url("attachment:3", "https://cdn/attachments/3/c.png");
        let kept = dummy_image(1, 300);
        let kept_id = kept.id;
        images.insert_at("attachment:1".into(), kept, 1_000);
        images.insert_at("attachment:2".into(), dummy_image(2, 300), 2_000);
        images.insert_at("attachment:3".into(), dummy_image(3, 300), 3_000);

        let protected = HashSet::from([kept_id]);
        let dropped = images.evict_matching_to_budget(&protected, 300, |k, _| {
            k.starts_with("attachment:")
        });
        assert_eq!(dropped, vec!["attachment:2".to_owned()]);
        assert!(images.contains_key("attachment:1"));
        assert!(images.contains_key("attachment:3"));
    }
}
